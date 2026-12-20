//! The schema contract: the 41 sqlx migrations apply cleanly from empty, are idempotent, and
//! produce the same `public` catalogue as the capture's knex migrations.
//!
//! Run with `--ignored` and `PARITY_ADMIN_URL` set (for example
//! `postgres://postgres:postgres@host:port/postgres`); `scripts/storage-parity.sh` does both.
//! The test creates and migrates its own scratch databases, so either database-backed target
//! can run alone.

#![cfg(feature = "postgres")]
// This integration-test target may unwrap: a failed assertion here is a failed test,
// which is the point. The allowance names this file rather than exempting test targets
// workspace-wide, so a new test file still has to ask.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use serde_json::{Value, json};
use sqlx::postgres::PgPool;
use sqlx::{Executor, Row};

use nostream_core::{Event, EventId, Kind, Pubkey, Signature};
use nostream_storage::postgres::{PostgresBackend, migrate_pool};
use nostream_storage::repositories::{
    EventRecord, EventRepository, InvoicePurpose, InvoiceRepository, PeeringPaymentRepository,
    PeeringPaymentStatus, UserRepository,
};

const RUST_DATABASE: &str = "nostream_parity_rust";
const CUCUMBER_DATABASE: &str = "nostream_parity_cucumber";
const UPGRADE_DATABASE: &str = "nostream_parity_upgrade";
const PREVIOUS_SCHEMA_DATABASE: &str = "nostream_parity_previous_schema";
const EXPECTED_MIGRATIONS: i64 = 41;
/// The last migration before the peering invoice fields and `peering_payments` table.
const PRE_PEERING_MIGRATION: i64 = 20261207120000;

fn admin_url() -> String {
    std::env::var("PARITY_ADMIN_URL").expect(
        "PARITY_ADMIN_URL must name an administrative database, e.g. \
         postgres://postgres:postgres@host:5432/postgres",
    )
}

/// Replaces the database segment of a URL, keeping scheme, authority and parameters.
fn with_database(url: &str, database: &str) -> String {
    assert!(
        database
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'),
        "a scratch database name is interpolated as an identifier"
    );

    let (prefix, query) = match url.split_once('?') {
        Some((prefix, query)) => (prefix, Some(query)),
        None => (url, None),
    };
    let base = match prefix.rfind('/') {
        Some(index) if index > "postgres://".len() => &prefix[..index],
        _ => prefix,
    };
    match query {
        Some(query) => format!("{base}/{database}?{query}"),
        None => format!("{base}/{database}"),
    }
}

async fn recreate_database(admin: &PgPool, database: &str) {
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await
        .unwrap_or_else(|error| panic!("drop {database}: {error}"));
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .unwrap_or_else(|error| panic!("create {database}: {error}"));
}

async fn applied_migrations(pool: &PgPool) -> Vec<(i64, bool)> {
    sqlx::query("SELECT version, success FROM _sqlx_migrations ORDER BY version")
        .fetch_all(pool)
        .await
        .expect("the migrations table is readable")
        .iter()
        .map(|row| (row.get::<i64, _>("version"), row.get::<bool, _>("success")))
        .collect()
}

/// EXPLAINs the composer's own search statement, prepared with the same binds the backend
/// sends. Sequential scans are disabled, so the only way to answer it is the GIN index the
/// migrations built on `to_tsvector('simple', event_content)`; a configuration the index was
/// not built with shows up here as a scan and fails the target.
async fn composer_search_plan(pool: &PgPool) -> String {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/repository-parity.json"))
        .expect("the parity fixture is valid JSON");
    let settings = common::settings_from_fixture(&fixture);
    let backend =
        nostream_storage::PostgresBackend::connect(&with_database(&admin_url(), RUST_DATABASE))
            .await
            .expect("the parity database is reachable")
            .with_settings(std::sync::Arc::new(settings));
    let filter = nostream_core::Filter {
        search: Some("bitcoin lightning".to_owned()),
        ..Default::default()
    };
    let composed = backend
        .event_query_sql(std::slice::from_ref(&filter))
        .expect("the composer builds the search statement");
    assert!(
        composed.contains("to_tsvector('simple'::regconfig, events.event_content)"),
        "the composer's NIP-50 predicate is not the indexed expression: {composed}"
    );

    let mut transaction = pool.begin().await.expect("a transaction");
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(&mut *transaction)
        .await
        .expect("sequential scans can be disabled");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PREPARE nip50_plan AS {composed}"
    )))
    .execute(&mut *transaction)
    .await
    .expect("the composed statement prepares");
    let rows = sqlx::query(
        "EXPLAIN (ANALYZE, BUFFERS) EXECUTE nip50_plan('bitcoin lightning', \
         'bitcoin lightning', 500)",
    )
    .fetch_all(&mut *transaction)
    .await
    .expect("the search plan is explainable");
    let plan = rows
        .iter()
        .map(|row| row.get::<String, _>("QUERY PLAN"))
        .collect::<Vec<_>>()
        .join("\n");
    transaction
        .rollback()
        .await
        .expect("the plan transaction rolls back");
    plan
}

async fn catalogue(pool: &PgPool) -> Value {
    let excluded = "'knex_migrations','knex_migrations_lock','_sqlx_migrations'";

    let columns: Vec<Value> = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT table_name, column_name, ordinal_position::int AS position, data_type, \
         udt_name, is_nullable, column_default, character_maximum_length::int AS max_length, \
         numeric_precision::int AS numeric_precision, numeric_scale::int AS numeric_scale, \
         datetime_precision::int AS datetime_precision \
         FROM information_schema.columns \
         WHERE table_schema = 'public' AND table_name NOT IN ({excluded}) \
         ORDER BY table_name, ordinal_position"
    )))
    .fetch_all(pool)
    .await
    .expect("columns are readable")
    .iter()
    .map(|row| {
        json!([
            row.get::<String, _>("table_name"),
            row.get::<String, _>("column_name"),
            row.get::<i32, _>("position"),
            row.get::<String, _>("data_type"),
            row.get::<String, _>("udt_name"),
            row.get::<String, _>("is_nullable"),
            row.get::<Option<String>, _>("column_default"),
            row.get::<Option<i32>, _>("max_length"),
            row.get::<Option<i32>, _>("numeric_precision"),
            row.get::<Option<i32>, _>("numeric_scale"),
            row.get::<Option<i32>, _>("datetime_precision"),
        ])
    })
    .collect();

    let indexes: Vec<Value> = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT tablename AS table_name, indexname AS index_name, indexdef AS definition \
         FROM pg_indexes WHERE schemaname = 'public' AND tablename NOT IN ({excluded}) \
         ORDER BY tablename, indexname"
    )))
    .fetch_all(pool)
    .await
    .expect("indexes are readable")
    .iter()
    .map(|row| {
        json!([
            row.get::<String, _>("table_name"),
            row.get::<String, _>("index_name"),
            row.get::<String, _>("definition"),
        ])
    })
    .collect();

    let constraints: Vec<Value> = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT c.relname AS table_name, con.conname AS constraint_name, \
         pg_get_constraintdef(con.oid) AS definition \
         FROM pg_constraint con \
         JOIN pg_class c ON c.oid = con.conrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relname NOT IN ({excluded}) \
         ORDER BY c.relname, con.conname"
    )))
    .fetch_all(pool)
    .await
    .expect("constraints are readable")
    .iter()
    .map(|row| {
        json!([
            row.get::<String, _>("table_name"),
            row.get::<String, _>("constraint_name"),
            row.get::<String, _>("definition"),
        ])
    })
    .collect();

    let functions: Vec<Value> = sqlx::query(
        "SELECT p.proname AS name, pg_get_function_identity_arguments(p.oid) AS identity_arguments, \
         pg_get_functiondef(p.oid) AS definition \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = 'public' \
         AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') \
         ORDER BY p.proname, pg_get_function_identity_arguments(p.oid)",
    )
    .fetch_all(pool)
    .await
    .expect("functions are readable")
    .iter()
    .map(|row| {
        json!([
            row.get::<String, _>("name"),
            row.get::<String, _>("identity_arguments"),
            row.get::<String, _>("definition"),
        ])
    })
    .collect();

    let triggers: Vec<Value> = sqlx::query(
        "SELECT c.relname AS table_name, t.tgname AS trigger_name, \
         pg_get_triggerdef(t.oid) AS definition \
         FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE NOT t.tgisinternal AND n.nspname = 'public' \
         ORDER BY c.relname, t.tgname",
    )
    .fetch_all(pool)
    .await
    .expect("triggers are readable")
    .iter()
    .map(|row| {
        json!([
            row.get::<String, _>("table_name"),
            row.get::<String, _>("trigger_name"),
            row.get::<String, _>("definition"),
        ])
    })
    .collect();

    let extensions: Vec<Value> = sqlx::query(
        "SELECT extname AS name, extversion AS version FROM pg_extension ORDER BY extname",
    )
    .fetch_all(pool)
    .await
    .expect("extensions are readable")
    .iter()
    .map(|row| {
        json!([
            row.get::<String, _>("name"),
            row.get::<String, _>("version"),
        ])
    })
    .collect();

    let sequences: Vec<Value> = sqlx::query(
        "SELECT sequence_name AS name, data_type, start_value::text, minimum_value::text, \
         maximum_value::text, increment::text, cycle_option \
         FROM information_schema.sequences \
         WHERE sequence_schema = 'public' AND sequence_name NOT LIKE 'knex_migrations%' \
         ORDER BY sequence_name",
    )
    .fetch_all(pool)
    .await
    .expect("sequences are readable")
    .iter()
    .map(|row| {
        json!([
            row.get::<String, _>("name"),
            row.get::<String, _>("data_type"),
            row.get::<String, _>("start_value"),
            row.get::<String, _>("minimum_value"),
            row.get::<String, _>("maximum_value"),
            row.get::<String, _>("increment"),
            row.get::<String, _>("cycle_option"),
        ])
    })
    .collect();

    json!({
        "columns": columns,
        "indexes": indexes,
        "constraints": constraints,
        "functions": functions,
        "triggers": triggers,
        "extensions": extensions,
        "sequences": sequences,
    })
}

fn fixture() -> Value {
    let raw = include_str!("fixtures/schema.json");
    serde_json::from_str(raw).expect("tests/fixtures/schema.json is valid JSON")
}

/// Prints the first differing entry per section, so a drift names the object that changed.
fn assert_same(actual: &Value, expected: &Value) {
    for section in [
        "columns",
        "indexes",
        "constraints",
        "functions",
        "triggers",
        "extensions",
        "sequences",
    ] {
        let actual_section = &actual[section];
        let expected_section = &expected[section];
        if actual_section == expected_section {
            continue;
        }
        let actual_len = actual_section.as_array().map_or(0, Vec::len);
        let expected_len = expected_section.as_array().map_or(0, Vec::len);
        let mut first_difference = None;
        for index in 0..actual_len.max(expected_len) {
            let left = actual_section.get(index);
            let right = expected_section.get(index);
            if left != right {
                first_difference = Some((index, left, right));
                break;
            }
        }
        match first_difference {
            Some((index, left, right)) => panic!(
                "schema drift in `{section}` at entry {index} of {actual_len} (expected \
                 {expected_len}):\n  sqlx:  {left:?}\n  knex:  {right:?}"
            ),
            None => panic!("schema drift in `{section}`: {actual_len} vs {expected_len} entries"),
        }
    }
}

#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn the_migrations_apply_from_empty_are_idempotent_and_match_the_capture_schema() {
    let admin = PgPool::connect(&admin_url())
        .await
        .expect("the administrative database is reachable");
    recreate_database(&admin, RUST_DATABASE).await;
    recreate_database(&admin, CUCUMBER_DATABASE).await;

    let backend = PostgresBackend::connect(&with_database(&admin_url(), RUST_DATABASE))
        .await
        .expect("the scratch database is reachable");

    migrate_pool(backend.master())
        .await
        .expect("the migrations apply to an empty database");
    let first = applied_migrations(backend.master()).await;
    assert_eq!(
        first.len() as i64,
        EXPECTED_MIGRATIONS,
        "_sqlx_migrations holds one row per migration"
    );
    assert!(
        first.iter().all(|(_, success)| *success),
        "every migration row is successful"
    );

    // A second run changes nothing: same versions, same success flags.
    migrate_pool(backend.master())
        .await
        .expect("a second migration run is a no-op");
    assert_eq!(applied_migrations(backend.master()).await, first);

    let actual = catalogue(backend.master()).await;
    assert_same(&actual, &fixture());

    // The NIP-50 predicate must be able to use the GIN index: the configuration is inlined
    // as a constant (not a `text` bind, which would make the expression non-constant). This
    // EXPLAINs the composer's statement at the fixture's settings, so a configuration the
    // index was not built with fails here rather than as a slower search in production.
    let plan = composer_search_plan(backend.master()).await;
    assert!(
        plan.contains("events_content_fts_idx"),
        "the NIP-50 predicate does not use the FTS index:\n{plan}"
    );

    // The Cucumber target needs the migrated schema too; this target owns that database.
    let cucumber = PgPool::connect(&with_database(&admin_url(), CUCUMBER_DATABASE))
        .await
        .expect("the Cucumber database is reachable");
    migrate_pool(&cucumber)
        .await
        .expect("the migrations apply to the Cucumber database");
    assert_eq!(
        applied_migrations(&cucumber).await.len() as i64,
        EXPECTED_MIGRATIONS
    );
}

/// The peering migrations apply on a database carrying the previous schema: an existing
/// invoice is backfilled as an admission invoice with absent terms, the updated
/// `confirm_invoice` still credits an admission payment, and the new seller ledger is usable.
/// The resulting catalogue is the same one the empty-database migration produces.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn the_peering_migrations_apply_on_the_previous_schema() {
    let admin = PgPool::connect(&admin_url())
        .await
        .expect("the administrative database is reachable");
    recreate_database(&admin, PREVIOUS_SCHEMA_DATABASE).await;
    let backend = PostgresBackend::connect(&with_database(&admin_url(), PREVIOUS_SCHEMA_DATABASE))
        .await
        .expect("the scratch database is reachable");

    let migrator = sqlx::migrate!("./migrations");
    migrator
        .run_to(PRE_PEERING_MIGRATION, backend.master())
        .await
        .expect("the previous schema migrates");
    let previous = applied_migrations(backend.master()).await;
    assert_eq!(
        previous.len() as i64,
        EXPECTED_MIGRATIONS - 3,
        "the previous schema stops before the three peering-era migrations"
    );
    assert!(
        previous
            .iter()
            .all(|(version, success)| *version <= PRE_PEERING_MIGRATION && *success),
        "every previous-schema migration succeeded"
    );

    // Rows an existing deployment can hold before the peering columns exist.
    let legacy_pubkey = vec![44u8; 32];
    sqlx::query("INSERT INTO users (pubkey) VALUES ($1)")
        .bind(&legacy_pubkey)
        .execute(backend.master())
        .await
        .expect("the legacy user inserts");
    sqlx::query(
        "INSERT INTO invoices (id, pubkey, bolt11, amount_requested, unit, status, \
         description, created_at, updated_at) \
         VALUES ('legacy-invoice', $1, 'lnbc-legacy', 1000, 'msats', 'pending', \
         'legacy admission', now(), now())",
    )
    .bind(&legacy_pubkey)
    .execute(backend.master())
    .await
    .expect("the legacy invoice inserts");

    migrate_pool(backend.master())
        .await
        .expect("the peering migrations apply on the previous schema");
    let applied = applied_migrations(backend.master()).await;
    assert_eq!(applied.len() as i64, EXPECTED_MIGRATIONS);
    assert!(
        applied.iter().all(|(_, success)| *success),
        "every migration is successful after the upgrade"
    );

    let legacy = backend
        .find_by_id("legacy-invoice")
        .await
        .expect("the legacy invoice reads through the repository")
        .expect("the legacy invoice still exists");
    assert_eq!(legacy.purpose, InvoicePurpose::Admission);
    assert_eq!(legacy.term_amount_msats, None);
    assert_eq!(legacy.term_period_seconds, None);
    assert_eq!(legacy.amount_paid, None);
    assert!(legacy.confirmed_at.is_none());

    // The replaced confirmation function still credits an admission payment after the
    // previous row was backfilled to `admission`.
    backend
        .confirm_invoice("legacy-invoice", 1_000, chrono::Utc::now())
        .await
        .expect("the legacy admission invoice confirms");
    assert_eq!(
        backend
            .get_balance_by_pubkey(&Pubkey::from_byte_array([44; 32]))
            .await
            .expect("the legacy balance reads"),
        1_000,
        "an admission invoice still credits its payee after the peering migration"
    );

    // The new seller ledger table and constraints are ready on the upgraded schema.
    let peer = Pubkey::from_byte_array([45; 32]);
    backend
        .ensure_row(&peer)
        .await
        .expect("the peering ledger is usable");
    let payment = backend
        .find_by_peer(&peer)
        .await
        .expect("the peering ledger reads")
        .expect("ensure_row created the seller row");
    assert_eq!(payment.status, PeeringPaymentStatus::Unpaid);

    assert_same(&catalogue(backend.master()).await, &fixture());

    backend.master().close().await;
}

/// The trigger as `20240108130100_add_event_tags_table.sql` defined it, kept verbatim so the
/// repair has legacy rows to rewrite.
const ESCAPED_TRIGGER: &str = r#"CREATE OR REPLACE FUNCTION process_event_tags() RETURNS TRIGGER AS $$
    DECLARE
      tag_element jsonb;
      tag_name text;
      tag_value text;
    BEGIN
      DELETE FROM event_tags WHERE event_id = OLD.event_id;

      IF TG_OP = 'INSERT' OR TG_OP = 'UPDATE' THEN
        FOR tag_element IN SELECT jsonb_array_elements(NEW.event_tags)
        LOOP
          tag_name := trim((tag_element->0)::text, '"');
          tag_value := trim((tag_element->1)::text, '"');
          IF length(tag_name) = 1 AND tag_value IS NOT NULL AND tag_value <> '' THEN
            INSERT INTO event_tags (event_id, tag_name, tag_value) VALUES (NEW.event_id, tag_name, tag_value);
          END IF;
        END LOOP;
      END IF;

      RETURN NEW;
    END;
    $$ LANGUAGE plpgsql;"#;

fn signed_event_with_tags(secret: u8, created_at: i64, tags: &[&[&str]]) -> EventRecord {
    let mut event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at,
        kind: Kind::TEXT_NOTE,
        tags: tags
            .iter()
            .map(|tag| tag.iter().map(|part| (*part).to_owned()).collect())
            .collect(),
        content: format!("event-tags-{secret}-{created_at}"),
        sig: Signature::from_byte_array([0; 64]),
    };
    nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
    EventRecord::from_event(&event)
}

async fn tag_values(pool: &PgPool, record: &EventRecord, name: &str) -> Vec<String> {
    let mut values: Vec<String> = sqlx::query_scalar(
        "SELECT tag_value FROM event_tags WHERE event_id = $1 AND tag_name = $2",
    )
    .bind(record.event.id.as_bytes().as_slice())
    .bind(name)
    .fetch_all(pool)
    .await
    .expect("event_tags rows read");
    values.sort();
    values
}

async fn event_tags_snapshot(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT encode(event_id, 'hex') || ' ' || tag_name || '=' || tag_value \
         FROM event_tags ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .expect("event_tags snapshot")
}

#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn a_peering_invoice_confirmation_does_not_credit_a_user_balance() {
    let admin = PgPool::connect(&admin_url())
        .await
        .expect("the administrative database is reachable");
    recreate_database(&admin, RUST_DATABASE).await;
    let backend = PostgresBackend::connect(&with_database(&admin_url(), RUST_DATABASE))
        .await
        .expect("the scratch database is reachable");
    migrate_pool(backend.master())
        .await
        .expect("the schema migrates");
    let pool = backend.master();

    let payee = vec![12u8; 32];
    sqlx::query("INSERT INTO users (pubkey, is_admitted) VALUES ($1, true)")
        .bind(&payee)
        .execute(pool)
        .await
        .expect("the user inserts");
    sqlx::query(
        "INSERT INTO invoices (id, pubkey, bolt11, amount_requested, unit, status, purpose, \
         term_amount_msats, term_period_seconds) \
         VALUES ('invoice-peering', $1, 'lnbc1', 1000, 'msats', 'pending', 'peering', \
         21000, 2592000)",
    )
    .bind(&payee)
    .execute(pool)
    .await
    .expect("the peering invoice inserts");

    // `confirm_invoice` asserts a serializable transaction (the capture's ASSERT_SERIALIZED).
    let mut transaction = pool.begin().await.expect("a transaction");
    sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
        .execute(&mut *transaction)
        .await
        .expect("the transaction is serializable");
    sqlx::query("SELECT confirm_invoice('invoice-peering', 1000, now()::timestamp)")
        .execute(&mut *transaction)
        .await
        .expect("the invoice confirms");
    transaction.commit().await.expect("the transaction commits");

    let balance: i64 = sqlx::query_scalar("SELECT balance FROM users WHERE pubkey = $1")
        .bind(&payee)
        .fetch_one(pool)
        .await
        .expect("the balance reads");
    assert_eq!(
        balance, 0,
        "a peering invoice must not credit a user balance"
    );

    let row = sqlx::query(
        "SELECT purpose, term_amount_msats, term_period_seconds, confirmed_at, amount_paid \
         FROM invoices WHERE id = 'invoice-peering'",
    )
    .fetch_one(pool)
    .await
    .expect("the invoice reads");
    assert_eq!(row.get::<String, _>("purpose"), "peering");
    assert_eq!(row.get::<Option<i64>, _>("term_amount_msats"), Some(21_000));
    assert_eq!(
        row.get::<Option<i32>, _>("term_period_seconds"),
        Some(2_592_000)
    );
    assert!(
        row.get::<Option<chrono::NaiveDateTime>, _>("confirmed_at")
            .is_some()
    );
    assert_eq!(row.get::<Option<i64>, _>("amount_paid"), Some(1_000));
}

#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn the_event_tags_repair_rewrites_rows_the_escaped_trigger_wrote() {
    let admin = PgPool::connect(&admin_url())
        .await
        .expect("the administrative database is reachable");
    recreate_database(&admin, UPGRADE_DATABASE).await;
    let backend = PostgresBackend::connect(&with_database(&admin_url(), UPGRADE_DATABASE))
        .await
        .expect("the scratch database is reachable");
    migrate_pool(backend.master())
        .await
        .expect("the schema migrates");

    // Write the events through the trigger as it was, so their rows hold the escaped spelling.
    sqlx::raw_sql(ESCAPED_TRIGGER)
        .execute(backend.master())
        .await
        .expect("the escaped trigger installs");

    let backslash = signed_event_with_tags(91, 1_700_000_011, &[&["g", r"a\bc"]]);
    // A tag name twice on one event, both values escaped: the rebuild cannot pair rows by name.
    let repeated = signed_event_with_tags(92, 1_700_000_012, &[&["p", r"a\b"], &["p", r"a\\b"]]);
    EventRepository::create_many(&backend, &[backslash.clone(), repeated.clone()])
        .await
        .expect("the events insert");
    assert_eq!(
        tag_values(backend.master(), &backslash, "g").await,
        vec![r"a\\bc".to_owned()]
    );
    // `tag_values` sorts bytewise, and `\` (0x5c) orders before `b` (0x62), so the value with
    // more backslashes comes first.
    assert_eq!(
        tag_values(backend.master(), &repeated, "p").await,
        vec![r"a\\\\b".to_owned(), r"a\\b".to_owned()]
    );

    // A tag element whose value is JSON null: the escaped trigger stored the four characters.
    let null_value = signed_event_with_tags(93, 1_700_000_013, &[&["g", r"a\bc"]]);
    EventRepository::create_many(&backend, std::slice::from_ref(&null_value))
        .await
        .expect("the event inserts");
    sqlx::query("UPDATE events SET event_tags = $1::jsonb WHERE event_id = $2")
        .bind(r#"[["g", "a\\bc"], ["g", null]]"#)
        .bind(null_value.event.id.as_bytes().as_slice())
        .execute(backend.master())
        .await
        .expect("a tag value of JSON null is written");
    assert_eq!(
        tag_values(backend.master(), &null_value, "g").await,
        vec![r"a\\bc".to_owned(), "null".to_owned()]
    );

    let migration = include_str!("../migrations/20261207120000_store_event_tags_decoded.sql");
    sqlx::raw_sql(migration)
        .execute(backend.master())
        .await
        .expect("the repair applies");

    assert_eq!(
        tag_values(backend.master(), &backslash, "g").await,
        vec![r"a\bc".to_owned()],
        "the escaped value is decoded"
    );
    assert_eq!(
        tag_values(backend.master(), &repeated, "p").await,
        vec![r"a\\b".to_owned(), r"a\b".to_owned()],
        "both rows of a repeated tag name are decoded"
    );
    assert_eq!(
        tag_values(backend.master(), &null_value, "g").await,
        vec![r"a\bc".to_owned()],
        "a JSON null value loses its row"
    );

    // A second application is a no-op: the repair is rebuilt from the source, not re-escaped.
    let repaired = event_tags_snapshot(backend.master()).await;
    sqlx::raw_sql(migration)
        .execute(backend.master())
        .await
        .expect("the repair applies again");
    assert_eq!(event_tags_snapshot(backend.master()).await, repaired);

    backend.master().close().await;
}

#[test]
fn a_scratch_url_replaces_only_the_database() {
    assert_eq!(
        with_database("postgres://u:p@host:5432/postgres", "nostream_parity_rust"),
        "postgres://u:p@host:5432/nostream_parity_rust"
    );
    assert_eq!(
        with_database(
            "postgres://u:p@host:5432/postgres?sslmode=disable",
            "scratch"
        ),
        "postgres://u:p@host:5432/scratch?sslmode=disable"
    );
}

/// The failure path must not echo the credentials: sqlx redacts the connection string in
/// its `Display`/`Debug`, and this test is the guard. A panicking test that formatted the
/// environment value itself would leak, so the assertion runs on the error, not the URL.
#[tokio::test]
async fn a_failed_connection_does_not_echo_the_password() {
    let password = "leak-marker-9f3a1c";
    let url = format!("postgres://postgres:{password}@127.0.0.1:1/postgres");
    // A refused connection retries until the acquire timeout; keep the probe short.
    let error = sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_secs(2))
        .connect(&url)
        .await
        .expect_err("nothing listens on port 1");
    let rendered = format!("{error}\n{error:?}");
    assert!(
        !rendered.contains(password),
        "the connection error echoed the password: {rendered}"
    );
}
