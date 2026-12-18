//! Behavioural parity: replays `tests/fixtures/repository-parity.json` through
//! `PostgresBackend` and compares every result with the TypeScript implementation's recording.
//!
//! Run with `--ignored` and `PARITY_ADMIN_URL` set; `scripts/storage-parity.sh` does both.
//! The test creates the database if absent and runs the migrator, so this target and
//! `migrations.rs` have no ordering dependency.
//!
//! The 51 method arms live in `common`, shared with the LMDB arm. What stays here is what
//! only this backend can reach: raw SQL on `users.tos_accepted_at` and the serializable
//! transaction groups.

#![cfg(feature = "postgres")]
// This integration-test target may unwrap: a failed assertion here is a failed test,
// which is the point. The allowance names this file rather than exempting test targets
// workspace-wide, so a new test file still has to ask.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use sqlx::Executor;
use sqlx::postgres::PgPool;

use common::{Repos, fixture, settings_from_fixture};
use nostream_storage::postgres::PostgresBackend;
use nostream_storage::repositories::EventRepository;

mod common;

const DATABASE: &str = "nostream_parity_rust";

fn admin_url() -> String {
    std::env::var("PARITY_ADMIN_URL").expect(
        "PARITY_ADMIN_URL must name an administrative database, e.g. \
         postgres://postgres:postgres@host:5432/postgres",
    )
}

fn with_database(url: &str, database: &str) -> String {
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

/// One script entry: the two probes this backend owns, then the shared executor.
async fn run_op(
    backend: &PostgresBackend,
    repos: Repos<'_>,
    op: &Value,
    refs: &mut HashMap<String, String>,
) -> Result<Value, nostream_storage::StorageError> {
    if op["op"].as_str() == Some("user.tos_accepted_at") {
        return user_tos_accepted_at(backend, &op["request"]).await;
    }
    common::run_op(repos, op, refs).await
}

/// `users.tos_accepted_at` has no seam form (`fromDBUser` omits the column), so this probe is
/// raw SQL against the master pool and stays in the Postgres arm.
async fn user_tos_accepted_at(
    backend: &PostgresBackend,
    request: &Value,
) -> Result<Value, nostream_storage::StorageError> {
    let pubkey = parse_pubkey(&request["pubkey"]);
    let row = sqlx::query("SELECT tos_accepted_at FROM users WHERE pubkey = $1")
        .bind(pubkey.as_bytes().to_vec())
        .fetch_optional(backend.master())
        .await?;
    let value = match row {
        None => Value::Null,
        Some(row) => {
            let value: Option<chrono::NaiveDateTime> = sqlx::Row::try_get(&row, "tos_accepted_at")?;
            value
                .map(|value| common::iso(&value.and_utc()))
                .unwrap_or(Value::Null)
        }
    };
    Ok(json!({ "value": value }))
}

fn parse_pubkey(value: &Value) -> nostream_core::Pubkey {
    value
        .as_str()
        .expect("a pubkey")
        .parse()
        .expect("a valid pubkey")
}

/// The capture's four serializable transaction groups. Each nested call runs against the
/// transaction for the three traits it carries and against the backend for the rest.
async fn run_transaction(
    backend: &PostgresBackend,
    op: &Value,
    refs: &mut HashMap<String, String>,
) -> Value {
    let ops = op["request"]["ops"].as_array().expect("transaction ops");
    let transaction = backend.begin().await.expect("a serializable transaction");
    let mut results = Vec::new();
    let mut failed_at = None;

    // One map for the whole group: an enqueue's id has to be addressable by the
    // next op in the same transaction, exactly as the top-level script does.
    // A fresh map per nested op loses it, and `mark_delivered` then has no row
    // to address.
    for (index, nested) in ops.iter().enumerate() {
        let repos = Repos {
            invoices: &transaction,
            users: &transaction,
            outbox: &transaction,
            ..Repos::all(backend)
        };
        match run_op(backend, repos, nested, refs).await {
            Ok(result) => results.push(result),
            Err(_) => {
                failed_at = Some(index);
                break;
            }
        }
    }

    match failed_at {
        None => {
            transaction.commit().await.expect("the transaction commits");
            json!({ "failed": false, "results": results })
        }
        Some(index) => {
            drop(transaction);
            json!({ "failed": true, "at": index })
        }
    }
}

/// The TLS feature is compiled in (#911). A server that does not offer TLS has
/// to refuse the upgrade; this build must not refuse it first. With `tls-none`
/// sqlx fails before any handshake with "built without TLS support", which is
/// the regression the feature change closes. A server that does offer TLS is the
/// stronger case: the connection succeeds and `SELECT 1` answers.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn a_tls_connection_is_attempted_rather_than_refused_by_this_build() {
    let admin = admin_url();
    let base = admin.split('?').next().unwrap_or(admin.as_str());
    let url = format!("{base}?sslmode=require");
    match PgPool::connect(&url).await {
        Ok(pool) => {
            let one: i32 = sqlx::query_scalar("SELECT 1")
                .fetch_one(&pool)
                .await
                .expect("SELECT 1 over TLS");
            assert_eq!(one, 1);
            pool.close().await;
        }
        Err(error) => {
            let message = error.to_string();
            assert!(
                !message.contains("built without TLS support"),
                "sqlx refused to negotiate TLS locally: {message}"
            );
        }
    }
}

/// Run the capture's script against a fresh database created through `admin_url`, and return
/// each op's result in order. The one helper both the plaintext and the TLS leg call, so the
/// two runs differ only in how the connection is made.
async fn replay(admin_url: &str, database: &str) -> Vec<Value> {
    let fixture = fixture();
    let admin = PgPool::connect(admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await
        .expect("the parity database drops");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .expect("the parity database is created");
    drop(admin);

    let backend = PostgresBackend::connect(&with_database(admin_url, database))
        .await
        .expect("the parity database is reachable")
        .with_settings(Arc::new(settings_from_fixture(&fixture)));
    backend.migrate().await.expect("the schema migrates");

    let corpus: Vec<nostream_storage::repositories::EventRecord> = fixture["corpus"]
        .as_array()
        .expect("corpus")
        .iter()
        .map(common::event_record)
        .collect();
    EventRepository::create_many(&backend, &corpus)
        .await
        .expect("the corpus inserts");

    let mut refs = HashMap::new();
    let mut results = Vec::new();
    for (index, op) in fixture["script"]
        .as_array()
        .expect("script")
        .iter()
        .enumerate()
    {
        let name = op["op"].as_str().expect("an op name");
        let actual = if name == "transaction" {
            run_transaction(&backend, op, &mut refs).await
        } else {
            run_op(&backend, Repos::all(&backend), op, &mut refs)
                .await
                .unwrap_or_else(|error| panic!("op {index} ({name}) failed: {error}"))
        };
        results.push(actual);
    }
    results
}

/// Compare each op's result with the TypeScript capture's.
fn assert_matches_capture(actual: &[Value]) {
    let fixture = fixture();
    let script = fixture["script"].as_array().expect("script");
    assert_eq!(actual.len(), script.len(), "the replay ran every op");
    for (index, (op, got)) in script.iter().zip(actual).enumerate() {
        let name = op["op"].as_str().expect("an op name");
        assert_eq!(
            got, &op["result"]["compare"],
            "op {index} ({name}) differs from the TypeScript capture"
        );
    }
}

#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn the_typescript_script_replays_with_an_empty_diff() {
    let actual = replay(&admin_url(), DATABASE).await;
    assert_matches_capture(&actual);
}

/// The same script over TLS and over plaintext, compared op by op (#911).
///
/// `sslmode=require` cannot fall back: a build without the TLS feature fails to connect
/// here rather than downgrading, which is the regression the leg exists to catch. The
/// connection-string option is not taken on trust either: `pg_stat_ssl` reports what the
/// server sees for this session, so a silently plaintext connection fails the leg too.
#[tokio::test]
#[ignore = "needs PARITY_TLS_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn the_same_replay_over_tls_matches_the_capture_and_the_plaintext_run() {
    // CI runs every ignored test with only the plaintext URL, so the leg skips there.
    // scripts/storage-parity.sh sets PARITY_TLS_REQUIRED, under which a skip is a failure:
    // the oracle must not report a green run for a leg that never executed.
    let tls_admin_url = match std::env::var("PARITY_TLS_ADMIN_URL") {
        Ok(url) => url,
        Err(_) if std::env::var_os("PARITY_TLS_REQUIRED").is_some() => {
            panic!("PARITY_TLS_REQUIRED is set but PARITY_TLS_ADMIN_URL is not")
        }
        Err(_) => {
            eprintln!(
                "PARITY_TLS_ADMIN_URL is unset: the TLS leg runs from scripts/storage-parity.sh"
            );
            return;
        }
    };

    let admin = PgPool::connect(&tls_admin_url)
        .await
        .expect("the TLS administrative database is reachable (is ssl=on?)");
    let encrypted: bool =
        sqlx::query_scalar("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
            .fetch_one(&admin)
            .await
            .expect("pg_stat_ssl answers");
    assert!(
        encrypted,
        "the server reports a plaintext session for a sslmode=require URL"
    );
    drop(admin);

    let over_tls = replay(&tls_admin_url, "nostream_parity_tls").await;
    assert_matches_capture(&over_tls);

    let over_plain = replay(&admin_url(), "nostream_parity_plain").await;
    if over_plain != over_tls {
        let index = over_plain
            .iter()
            .zip(&over_tls)
            .position(|(plain, tls)| plain != tls)
            .unwrap_or(0);
        let fixture = fixture();
        let name = fixture["script"]
            .get(index)
            .and_then(|op| op["op"].as_str())
            .unwrap_or("?");
        panic!(
            "op {index} ({name}) differs between plaintext and TLS: plaintext {:?}, TLS {:?}",
            over_plain.get(index),
            over_tls.get(index)
        );
    }
    // Read by scripts/storage-parity.sh with --nocapture as proof the assertions ran.
    println!("TLS_PARITY_COMPLETE");
}

/// The Postgres arm of the report setter, on a scratch database of its own: one `UPDATE` flips
/// every row of the report event, and the partial indexes the NIP-56 gate reads maintain
/// themselves, so the reported event returns to `find_by_filters` at once.
///
/// The LMDB arm's four cases (`tests/parity_lmdb.rs`) are the ones `cargo test --workspace` runs;
/// this one needs the CI database, like the two replays above.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn set_actionable_flips_the_column_and_the_gate() {
    use nostream_core::{EventId, Filter, Pubkey};
    use nostream_storage::repositories::{NewReport, ReportRepository, ReportType};

    let admin_url = admin_url();
    let database = "nostream_parity_set_actionable";
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await
        .expect("the scratch database drops");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .expect("the scratch database is created");
    drop(admin);

    let fixture = fixture();
    let backend = PostgresBackend::connect(&with_database(&admin_url, database))
        .await
        .expect("the scratch database is reachable")
        .with_settings(Arc::new(settings_from_fixture(&fixture)));
    backend.migrate().await.expect("the schema migrates");

    let record = common::event_record(&fixture["corpus"][0]);
    EventRepository::create(&backend, &record)
        .await
        .expect("the event stores");
    let report = ReportRepository::create(
        &backend,
        &NewReport {
            event_id: EventId::from_byte_array([70; 32]),
            reporter_pubkey: Pubkey::from_byte_array([71; 32]),
            reported_pubkey: Some(record.event.pubkey),
            reported_event_id: Some(record.event.id),
            report_type: ReportType::Spam,
            weight: 1.0,
            actionable: true,
        },
    )
    .await
    .expect("the report stores");

    let filter = Filter {
        ids: Some(vec![record.event.id.to_string()]),
        ..Filter::default()
    };
    assert!(
        page_of_pg(&backend, std::slice::from_ref(&filter))
            .await
            .is_empty(),
        "the gate withholds the reported event"
    );

    assert_eq!(
        backend
            .set_actionable(&report.event_id, false)
            .await
            .unwrap(),
        1
    );
    assert!(backend.find_actionable(10).await.unwrap().is_empty());
    assert!(backend.find_actionable_targets().await.unwrap().is_empty());
    assert_eq!(
        page_of_pg(&backend, std::slice::from_ref(&filter))
            .await
            .len(),
        1,
        "the event returns once no actionable report names it"
    );
}

/// `find_stored` answers a row the NIP-56 gate withholds, and answers it after the soft delete
/// with the store's own timestamp — the read `delete_event` resolves its row through.
///
/// The arm is one `SELECT ... WHERE event_id = $1`; this case is what proves it exists and CI runs
/// it, the same rule the setter's case follows.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn find_stored_answers_a_hidden_and_a_deleted_row() {
    use nostream_core::{EventId, Filter, Pubkey};
    use nostream_storage::repositories::{NewReport, ReportRepository, ReportType};

    let admin_url = admin_url();
    let database = "nostream_parity_find_stored";
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await
        .expect("the scratch database drops");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .expect("the scratch database is created");
    drop(admin);

    let fixture = fixture();
    let backend = PostgresBackend::connect(&with_database(&admin_url, database))
        .await
        .expect("the scratch database is reachable")
        .with_settings(Arc::new(settings_from_fixture(&fixture)));
    backend.migrate().await.expect("the schema migrates");

    let record = common::event_record(&fixture["corpus"][0]);
    EventRepository::create(&backend, &record)
        .await
        .expect("the event stores");
    let filter = Filter {
        ids: Some(vec![record.event.id.to_string()]),
        ..Filter::default()
    };
    assert!(
        EventRepository::find_stored(&backend, &record.event.id)
            .await
            .unwrap()
            .is_some(),
        "a live row answers"
    );
    assert!(
        EventRepository::find_stored(&backend, &EventId::from_byte_array([72; 32]))
            .await
            .unwrap()
            .is_none(),
        "an id nothing carries answers none"
    );

    ReportRepository::create(
        &backend,
        &NewReport {
            event_id: EventId::from_byte_array([73; 32]),
            reporter_pubkey: Pubkey::from_byte_array([74; 32]),
            reported_pubkey: Some(record.event.pubkey),
            reported_event_id: Some(record.event.id),
            report_type: ReportType::Spam,
            weight: 1.0,
            actionable: true,
        },
    )
    .await
    .expect("the report stores");
    assert!(
        page_of_pg(&backend, std::slice::from_ref(&filter))
            .await
            .is_empty(),
        "the gate withholds the row the next assertion reaches"
    );
    assert!(
        EventRepository::find_stored(&backend, &record.event.id)
            .await
            .unwrap()
            .is_some(),
        "the ungated read answers a hidden row"
    );

    assert_eq!(
        EventRepository::delete_by_pubkey_and_ids(
            &backend,
            &record.event.pubkey,
            &[record.event.id]
        )
        .await
        .unwrap(),
        1
    );
    let deleted = EventRepository::find_stored(&backend, &record.event.id)
        .await
        .unwrap()
        .expect("the ungated read answers a deleted row");
    assert!(
        deleted.deleted_at.is_some(),
        "and it carries the store's own timestamp"
    );
}

#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn a_geohash_prefix_with_an_underscore_selects_only_the_literal_prefix() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let database = format!("nostream_parity_g_{}_{}_{}", std::process::id(), stamp, seq);

    let admin_url = admin_url();
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .expect("the scratch database is created");

    let db_url = with_database(&admin_url, &database);
    let outcome = tokio::spawn(async move {
        let fixture = fixture();
        let backend = PostgresBackend::connect(&db_url)
            .await
            .expect("the scratch database is reachable")
            .with_settings(Arc::new(settings_from_fixture(&fixture)));
        backend.migrate().await.expect("the schema migrates");

        let mut corpus = common::assert_geohash_prefix_matches_literally(&backend).await;

        // Positive and one-vs-two backslash prefix matching on the trigger's own rows: since
        // 20261207120000 the trigger stores the decoded form, so no hand-written fix-up is
        // needed. Two distinct one-backslash rows ensure `count_by_filters` also changes
        // cardinality if escaping is removed.
        let one_backslash_a = common::signed_geohash_event(88, 1_700_000_008, r"a\bc");
        let one_backslash_b = common::signed_geohash_event(89, 1_700_000_009, r"a\bd");
        let two_backslashes = common::signed_geohash_event(90, 1_700_000_010, r"a\\bc");
        EventRepository::create_many(
            &backend,
            &[
                one_backslash_a.clone(),
                one_backslash_b.clone(),
                two_backslashes.clone(),
            ],
        )
        .await
        .expect("backslash events insert");
        let stored: String = sqlx::query_scalar(
            "SELECT tag_value FROM event_tags WHERE event_id = $1 AND tag_name = 'g'",
        )
        .bind(one_backslash_a.event.id.as_bytes().as_slice())
        .fetch_one(backend.master())
        .await
        .expect("the trigger stored a tag row");
        assert_eq!(stored, r"a\bc", "the trigger stores the decoded tag value");
        corpus.push(one_backslash_a.clone());
        corpus.push(one_backslash_b.clone());
        corpus.push(two_backslashes.clone());

        common::assert_geohash_criteria_match(
            &backend,
            &corpus,
            &[r"a\b*"],
            &[&one_backslash_a, &one_backslash_b],
        )
        .await;
        common::assert_geohash_criteria_match(&backend, &corpus, &[r"a\\b*"], &[&two_backslashes])
            .await;
        common::assert_geohash_criteria_match(
            &backend,
            &corpus,
            &[r"a\*"],
            &[&one_backslash_a, &one_backslash_b, &two_backslashes],
        )
        .await;

        backend.master().close().await;
    })
    .await;

    let drop_result = admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await;
    admin.close().await;

    if let Err(join_error) = outcome {
        if let Err(drop_error) = drop_result {
            eprintln!("failed to drop scratch database {database}: {drop_error}");
        }
        if join_error.is_panic() {
            std::panic::resume_unwind(join_error.into_panic());
        }
        panic!("geohash prefix parity task failed: {join_error}");
    }
    drop_result.expect("the scratch database drops");
}

/// The users revision advances on every users write and holds on every read, so the
/// membership-list publisher can trust an unchanged counter across both backends.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn the_users_revision_advances_on_writes_and_holds_on_reads() {
    use chrono::{TimeZone, Utc};
    use nostream_core::Pubkey;
    use nostream_storage::repositories::{FieldUpdate, UserPatch, UserRepository};

    let admin_url = admin_url();
    let database = "nostream_parity_users_revision";
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await
        .expect("the scratch database drops");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .expect("the scratch database is created");
    drop(admin);

    let fixture = fixture();
    let backend = PostgresBackend::connect(&with_database(&admin_url, database))
        .await
        .expect("the scratch database is reachable")
        .with_settings(Arc::new(settings_from_fixture(&fixture)));
    backend.migrate().await.expect("the schema migrates");

    let pubkey = Pubkey::from_byte_array([71; 32]);
    let missing = Pubkey::from_byte_array([72; 32]);
    let admitted_at = Utc
        .with_ymd_and_hms(2026, 12, 17, 12, 0, 0)
        .single()
        .expect("a fixture instant");

    let start = backend
        .users_revision()
        .await
        .expect("the revision is readable before any write");
    backend
        .find_admitted_pubkeys(10)
        .await
        .expect("the admitted-set scan succeeds");
    backend
        .find_by_pubkey(&pubkey)
        .await
        .expect("the absent user read succeeds");
    assert_eq!(
        backend
            .users_revision()
            .await
            .expect("the revision is readable after the reads"),
        start,
        "reads leave the revision alone"
    );

    backend
        .admit_user(&pubkey, admitted_at)
        .await
        .expect("the admission");
    let admitted = backend
        .users_revision()
        .await
        .expect("the revision is readable after the admission");
    assert!(admitted > start, "an admission advances the revision");

    // The sequence advances before the writer commits. That value cannot yet label
    // the old admitted set read by another connection.
    let mut writer = backend.master().begin().await.expect("a separate writer");
    sqlx::query("UPDATE users SET is_vanished = true WHERE pubkey = $1")
        .bind(pubkey.as_bytes().as_slice())
        .execute(&mut *writer)
        .await
        .expect("the pending vanish");
    let pending = tokio::time::timeout(std::time::Duration::from_secs(5), backend.users_revision())
        .await
        .expect("the revision read never waits for a user write");
    assert!(pending.is_err());
    assert_eq!(
        backend
            .find_admitted_pubkeys(10)
            .await
            .expect("the committed rows"),
        vec![pubkey]
    );
    writer.commit().await.expect("the vanish commits");
    assert!(
        backend
            .users_revision()
            .await
            .expect("the committed revision")
            > admitted
    );
    assert!(
        backend
            .find_admitted_pubkeys(10)
            .await
            .expect("the new set")
            .is_empty()
    );
    backend
        .set_vanished(&pubkey, false)
        .await
        .expect("the unvanish");
    let admitted = backend
        .users_revision()
        .await
        .expect("the restored revision");

    backend
        .find_admitted_pubkeys(10)
        .await
        .expect("the admitted-set scan succeeds after the admission");
    backend
        .find_by_pubkey(&pubkey)
        .await
        .expect("the admitted user read succeeds");
    assert_eq!(
        backend
            .users_revision()
            .await
            .expect("the revision is readable after the post-admission reads"),
        admitted,
        "reads after the admission hold the revision"
    );

    backend
        .set_vanished(&pubkey, true)
        .await
        .expect("the vanish write succeeds");
    let vanished = backend
        .users_revision()
        .await
        .expect("the revision is readable after the vanish write");
    assert!(vanished > admitted, "a vanish write advances the revision");
    assert_eq!(
        backend
            .set_vanished(&pubkey, true)
            .await
            .expect("the repeated vanish"),
        1
    );
    assert_eq!(
        backend.users_revision().await.expect("the revision"),
        vanished,
        "a repeated vanish leaves the revision alone"
    );

    backend
        .revoke_admission(&pubkey)
        .await
        .expect("the revoke succeeds");
    let revoked = backend
        .users_revision()
        .await
        .expect("the revision is readable after the revoke");
    assert!(revoked > vanished, "a revoke advances the revision");

    assert_eq!(
        backend
            .revoke_admission(&missing)
            .await
            .expect("the absent revoke succeeds"),
        0,
        "an absent revoke writes no row"
    );
    assert_eq!(
        backend
            .users_revision()
            .await
            .expect("the revision is readable after the absent revoke"),
        revoked,
        "an absent revoke advances nothing"
    );

    UserRepository::upsert(
        &backend,
        &UserPatch {
            pubkey,
            is_admitted: FieldUpdate::Set(true),
            is_vanished: FieldUpdate::Absent,
            tos_accepted_at: FieldUpdate::Absent,
        },
    )
    .await
    .expect("the upsert succeeds");
    assert!(
        backend
            .users_revision()
            .await
            .expect("the revision is readable after the upsert")
            > revoked,
        "an upsert advances the revision"
    );

    backend.master().close().await;
}

/// The invoice repository round-trips the peering columns through `upsert` and `rows::invoice`,
/// not only through the schema's own SQL: a peering invoice keeps its populated terms and an
/// admission invoice keeps absent ones, and confirming a peering invoice credits no balance.
///
/// `migrations.rs` proves the `confirm_invoice` body and the raw column types; this case is the
/// arm the application actually calls (`InvoiceRepository`), so a regression in
/// `INVOICE_COLUMNS`, the upsert bind list or the decoder fails here too.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn invoices_round_trip_purpose_and_terms_through_the_repository() {
    use chrono::{TimeZone, Utc};
    use nostream_core::Pubkey;
    use nostream_storage::repositories::{
        Invoice, InvoicePurpose, InvoiceRepository, InvoiceStatus, InvoiceUnit, UserRepository,
    };

    let admin_url = admin_url();
    let database = "nostream_parity_invoice_terms";
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await
        .expect("the scratch database drops");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .expect("the scratch database is created");
    drop(admin);

    let fixture = fixture();
    let backend = PostgresBackend::connect(&with_database(&admin_url, database))
        .await
        .expect("the scratch database is reachable")
        .with_settings(Arc::new(settings_from_fixture(&fixture)));
    backend.migrate().await.expect("the schema migrates");

    let now = Utc
        .with_ymd_and_hms(2026, 12, 13, 12, 0, 0)
        .single()
        .expect("a fixture instant");
    let admission_pubkey = Pubkey::from_byte_array([21; 32]);
    let peering_pubkey = Pubkey::from_byte_array([22; 32]);

    // An admission invoice is the pre-peering shape: no terms, and the purpose column's default.
    let admission = Invoice {
        id: "invoice-admission-terms".to_owned(),
        pubkey: admission_pubkey,
        bolt11: "lnbc-admission".to_owned(),
        amount_requested: 1_000,
        amount_paid: None,
        unit: InvoiceUnit::Msats,
        status: InvoiceStatus::Pending,
        purpose: InvoicePurpose::Admission,
        term_amount_msats: None,
        term_period_seconds: None,
        description: "admission".to_owned(),
        confirmed_at: None,
        expires_at: None,
        updated_at: now,
        created_at: now,
        verify_url: Some("https://relay.example/verify".to_owned()),
    };
    assert_eq!(
        InvoiceRepository::upsert(&backend, &admission)
            .await
            .unwrap(),
        1
    );
    let stored = backend
        .find_by_id("invoice-admission-terms")
        .await
        .unwrap()
        .expect("the admission invoice reads back");
    assert_eq!(stored.purpose, InvoicePurpose::Admission);
    assert_eq!(stored.term_amount_msats, None, "a NULL term amount");
    assert_eq!(stored.term_period_seconds, None, "a NULL term period");
    assert_eq!(stored.verify_url, admission.verify_url);

    // A peering invoice carries populated terms through the same write and read paths.
    backend.admit_user(&peering_pubkey, now).await.unwrap();
    let peering = Invoice {
        id: "invoice-peering-terms".to_owned(),
        pubkey: peering_pubkey,
        bolt11: "lnbc-peering".to_owned(),
        amount_requested: 21_000,
        amount_paid: None,
        unit: InvoiceUnit::Msats,
        status: InvoiceStatus::Pending,
        purpose: InvoicePurpose::Peering,
        term_amount_msats: Some(21_000),
        term_period_seconds: Some(2_592_000),
        description: "peering".to_owned(),
        confirmed_at: None,
        expires_at: None,
        updated_at: now,
        created_at: now,
        verify_url: None,
    };
    assert_eq!(
        InvoiceRepository::upsert(&backend, &peering).await.unwrap(),
        1
    );
    let stored = backend
        .find_by_id("invoice-peering-terms")
        .await
        .unwrap()
        .expect("the peering invoice reads back");
    assert_eq!(stored.purpose, InvoicePurpose::Peering);
    assert_eq!(stored.term_amount_msats, Some(21_000));
    assert_eq!(stored.term_period_seconds, Some(2_592_000));

    // The confirm path is the repository's too, and a peering invoice must not credit its payee.
    backend
        .confirm_invoice("invoice-peering-terms", 21_000, now)
        .await
        .unwrap();
    let confirmed = backend
        .find_by_id("invoice-peering-terms")
        .await
        .unwrap()
        .expect("the confirmed peering invoice reads back");
    assert_eq!(confirmed.purpose, InvoicePurpose::Peering);
    assert_eq!(confirmed.term_amount_msats, Some(21_000));
    assert_eq!(confirmed.term_period_seconds, Some(2_592_000));
    assert_eq!(confirmed.amount_paid, Some(21_000));
    assert_eq!(
        backend
            .get_balance_by_pubkey(&peering_pubkey)
            .await
            .unwrap(),
        0,
        "a peering invoice must not credit a user balance"
    );

    // The pending read selects the new columns too, and both rows still carry their purpose.
    // Both rows share `created_at`, so the tiebreak between them is the database's, not this
    // test's: look each one up rather than asserting an order.
    let pending = backend.find_pending_invoices(0, 10).await.unwrap();
    let pending_admission = pending
        .iter()
        .find(|invoice| invoice.id == "invoice-admission-terms")
        .expect("the admission invoice is pending");
    assert_eq!(pending_admission.purpose, InvoicePurpose::Admission);
    assert_eq!(pending_admission.term_amount_msats, None);
    assert_eq!(pending_admission.term_period_seconds, None);
    let pending_peering = pending
        .iter()
        .find(|invoice| invoice.id == "invoice-peering-terms")
        .expect("the peering invoice is pending");
    assert_eq!(pending_peering.purpose, InvoicePurpose::Peering);
    assert_eq!(pending_peering.term_amount_msats, Some(21_000));
    assert_eq!(pending_peering.term_period_seconds, Some(2_592_000));

    backend.master().close().await;
}

/// The peering payment repository: the composite key and idempotent `ensure_row`, a full
/// field round-trip, state transitions through `save`, the transactional peer lock, and
/// cursor paging ordered by `(period_end, peer_pubkey)`.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn peering_payments_round_trip_state_transitions_and_cursor_paging() {
    use chrono::{Duration, TimeZone, Utc};
    use nostream_core::Pubkey;
    use nostream_storage::repositories::{
        PeeringPayment, PeeringPaymentCursor, PeeringPaymentDirection, PeeringPaymentRepository,
        PeeringPaymentStatus,
    };

    let admin_url = admin_url();
    let database = "nostream_parity_peering_payments";
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
        )))
        .await
        .expect("the scratch database drops");
    admin
        .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .await
        .expect("the scratch database is created");
    drop(admin);

    let fixture = fixture();
    let backend = PostgresBackend::connect(&with_database(&admin_url, database))
        .await
        .expect("the scratch database is reachable")
        .with_settings(Arc::new(settings_from_fixture(&fixture)));
    backend.migrate().await.expect("the schema migrates");

    let now = Utc
        .with_ymd_and_hms(2026, 12, 16, 12, 0, 0)
        .single()
        .expect("a fixture instant");
    let peer = Pubkey::from_byte_array([61; 32]);

    // ensure_row creates one unpaid sell row and repeated calls are idempotent.
    backend.ensure_row(&peer).await.unwrap();
    backend.ensure_row(&peer).await.unwrap();
    let created = backend
        .find_by_peer(&peer)
        .await
        .unwrap()
        .expect("ensure_row creates the sell row");
    assert_eq!(created.peer_pubkey, peer);
    assert_eq!(created.direction, PeeringPaymentDirection::Sell);
    assert_eq!(created.status, PeeringPaymentStatus::Unpaid);
    assert_eq!(created.current_invoice_id, None);
    assert_eq!(created.renewal_invoice_id, None);
    assert_eq!(created.period_start, None);
    assert_eq!(created.period_end, None);
    assert_eq!(created.term_amount_msats, None);
    assert_eq!(created.term_period_seconds, None);
    assert_eq!(created.last_settled_invoice_id, None);
    assert_eq!(created.last_settled_at, None);
    assert_eq!(created.last_checked_at, None);
    assert_eq!(created.last_error, None);
    assert_eq!(backend.list().await.unwrap().len(), 1);

    // The primary key is (peer_pubkey, direction): the same peer may have a separate buy
    // row, but a second sell row is refused.
    sqlx::query(
        "INSERT INTO peering_payments (peer_pubkey, direction, status) \
         VALUES ($1, 'buy', 'active')",
    )
    .bind(peer.as_bytes().as_slice())
    .execute(backend.master())
    .await
    .expect("a separate buy row inserts");
    let duplicate = sqlx::query(
        "INSERT INTO peering_payments (peer_pubkey, direction, status) \
         VALUES ($1, 'sell', 'unpaid')",
    )
    .bind(peer.as_bytes().as_slice())
    .execute(backend.master())
    .await;
    assert!(
        duplicate.is_err(),
        "the (peer_pubkey, direction) key is unique"
    );

    // A full field set round-trips through save/find_by_peer.
    let period_end = now + Duration::days(30);
    let mut payment = created.clone();
    payment.status = PeeringPaymentStatus::Invoiced;
    payment.current_invoice_id = Some("inv-current".to_owned());
    payment.renewal_invoice_id = Some("inv-renewal".to_owned());
    payment.period_start = Some(now);
    payment.period_end = Some(period_end);
    payment.term_amount_msats = Some(21_000);
    payment.term_period_seconds = Some(2_592_000);
    payment.last_settled_invoice_id = Some("inv-settled".to_owned());
    payment.last_settled_at = Some(now);
    payment.last_checked_at = Some(now);
    payment.last_error = Some("processor pending".to_owned());
    let saved = backend.save(&payment).await.unwrap();
    assert_eq!(saved.status, PeeringPaymentStatus::Invoiced);
    assert!(saved.updated_at >= payment.updated_at);

    let stored = backend
        .find_by_peer(&peer)
        .await
        .unwrap()
        .expect("the saved row reads back");
    assert_eq!(stored.status, PeeringPaymentStatus::Invoiced);
    assert_eq!(stored.current_invoice_id, payment.current_invoice_id);
    assert_eq!(stored.renewal_invoice_id, payment.renewal_invoice_id);
    assert_eq!(stored.period_start, payment.period_start);
    assert_eq!(stored.period_end, payment.period_end);
    assert_eq!(stored.term_amount_msats, payment.term_amount_msats);
    assert_eq!(stored.term_period_seconds, payment.term_period_seconds);
    assert_eq!(
        stored.last_settled_invoice_id,
        payment.last_settled_invoice_id
    );
    assert_eq!(stored.last_settled_at, payment.last_settled_at);
    assert_eq!(stored.last_checked_at, payment.last_checked_at);
    assert_eq!(stored.last_error, payment.last_error);
    assert_eq!(
        stored.created_at, created.created_at,
        "save preserves created_at"
    );

    // Every billing state persists through save, with the term snapshot intact.
    for status in [
        PeeringPaymentStatus::Active,
        PeeringPaymentStatus::RenewalPending,
        PeeringPaymentStatus::Lapsed,
    ] {
        let mut next = stored.clone();
        next.status = status;
        let saved = backend.save(&next).await.unwrap();
        assert_eq!(saved.status, status);
        let reread = backend
            .find_by_peer(&peer)
            .await
            .unwrap()
            .expect("the row still exists");
        assert_eq!(reread.status, status);
        assert_eq!(reread.term_amount_msats, Some(21_000));
        assert_eq!(reread.term_period_seconds, Some(2_592_000));
    }

    // save rejects a missing (peer_pubkey, direction) pair on the pool and inside a
    // transaction instead of reporting a row that was not stored.
    let missing = PeeringPayment {
        peer_pubkey: Pubkey::from_byte_array([99; 32]),
        ..created.clone()
    };
    let error = backend
        .save(&missing)
        .await
        .expect_err("a missing row is not saved");
    assert!(
        matches!(
            error,
            nostream_storage::StorageError::InvalidArgument {
                message: "peering payment row does not exist"
            }
        ),
        "unexpected error: {error:?}"
    );

    // lock_by_peer runs FOR UPDATE inside a serializable transaction: a competing write
    // from another connection waits until that transaction commits.
    let lock_peer = Pubkey::from_byte_array([91; 32]);
    backend.ensure_row(&lock_peer).await.unwrap();
    let transaction = backend.begin().await.expect("a serializable transaction");
    let locked = transaction
        .lock_by_peer(&lock_peer)
        .await
        .unwrap()
        .expect("the locked row reads back");
    assert_eq!(locked.peer_pubkey, lock_peer);
    assert_eq!(locked.status, PeeringPaymentStatus::Unpaid);
    let error = transaction
        .save(&missing)
        .await
        .expect_err("a transaction save rejects a missing row");
    assert!(
        matches!(
            error,
            nostream_storage::StorageError::InvalidArgument {
                message: "peering payment row does not exist"
            }
        ),
        "unexpected error: {error:?}"
    );
    let competing_pool = backend.master().clone();
    let mut competing = tokio::spawn(async move {
        sqlx::query(
            "UPDATE peering_payments SET last_error = 'competing write' \
             WHERE peer_pubkey = $1 AND direction = 'sell'",
        )
        .bind(lock_peer.as_bytes().to_vec())
        .execute(&competing_pool)
        .await
    });
    let early = tokio::time::timeout(std::time::Duration::from_millis(200), &mut competing).await;
    assert!(
        early.is_err(),
        "the competing update must wait for the row lock"
    );
    transaction.commit().await.expect("the transaction commits");
    let updated = tokio::time::timeout(std::time::Duration::from_secs(5), competing)
        .await
        .expect("the competing update finishes after commit")
        .expect("the update task does not panic")
        .expect("the competing update succeeds");
    assert_eq!(updated.rows_affected(), 1);
    let reread = backend
        .find_by_peer(&lock_peer)
        .await
        .unwrap()
        .expect("the locked row still exists");
    assert_eq!(reread.last_error.as_deref(), Some("competing write"));

    // Cursor paging is total and stable by (period_end, peer_pubkey). Two rows share t1,
    // ordered by the peer pubkey; t2 is included, t3/lapsed/null-period rows are not.
    let t1 = now;
    let t2 = now + Duration::hours(1);
    let t3 = now + Duration::days(1);
    let rows = [
        (
            Pubkey::from_byte_array([71; 32]),
            PeeringPaymentStatus::Active,
            Some(t1),
        ),
        (
            Pubkey::from_byte_array([72; 32]),
            PeeringPaymentStatus::RenewalPending,
            Some(t1),
        ),
        (
            Pubkey::from_byte_array([73; 32]),
            PeeringPaymentStatus::Active,
            Some(t2),
        ),
        (
            Pubkey::from_byte_array([74; 32]),
            PeeringPaymentStatus::Active,
            Some(t3),
        ),
        (
            Pubkey::from_byte_array([75; 32]),
            PeeringPaymentStatus::Lapsed,
            Some(t1),
        ),
        (
            Pubkey::from_byte_array([76; 32]),
            PeeringPaymentStatus::Active,
            None,
        ),
    ];
    for (peer, status, period_end) in rows {
        backend.ensure_row(&peer).await.unwrap();
        let mut row = backend
            .find_by_peer(&peer)
            .await
            .unwrap()
            .expect("the ensured row exists");
        row.status = status;
        row.period_end = period_end;
        backend.save(&row).await.unwrap();
    }

    let first_page = backend.find_period_ended(t2, 2, None).await.unwrap();
    let first_peers: Vec<Pubkey> = first_page.iter().map(|row| row.peer_pubkey).collect();
    assert_eq!(
        first_peers,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32])
        ]
    );
    let cursor = PeeringPaymentCursor {
        period_end: first_page[1]
            .period_end
            .expect("a paged row has period_end"),
        peer_pubkey: first_page[1].peer_pubkey,
    };
    let second_page = backend
        .find_period_ended(t2, 2, Some(cursor))
        .await
        .unwrap();
    let second_peers: Vec<Pubkey> = second_page.iter().map(|row| row.peer_pubkey).collect();
    assert_eq!(second_peers, vec![Pubkey::from_byte_array([73; 32])]);
    let cursor = PeeringPaymentCursor {
        period_end: second_page[0]
            .period_end
            .expect("a paged row has period_end"),
        peer_pubkey: second_page[0].peer_pubkey,
    };
    assert!(
        backend
            .find_period_ended(t2, 2, Some(cursor))
            .await
            .unwrap()
            .is_empty(),
        "the walk ends without repeating or skipping a row"
    );

    let due: Vec<Pubkey> = backend
        .find_due_for_renewal(t2, 10, None)
        .await
        .unwrap()
        .iter()
        .map(|row| row.peer_pubkey)
        .collect();
    assert_eq!(
        due,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32]),
            Pubkey::from_byte_array([73; 32])
        ]
    );

    // list returns only seller-side rows, ordered by peer pubkey.
    let listed = backend.list().await.unwrap();
    assert!(
        listed
            .iter()
            .all(|row| row.direction == PeeringPaymentDirection::Sell)
    );
    assert_eq!(listed.len(), 8);
    let mut ordered = listed.clone();
    ordered.sort_by(|left, right| {
        left.peer_pubkey
            .as_bytes()
            .cmp(right.peer_pubkey.as_bytes())
    });
    assert_eq!(listed, ordered);

    backend.master().close().await;
}

/// One Postgres filter read, drained into its rows.
async fn page_of_pg(
    backend: &PostgresBackend,
    filters: &[nostream_core::Filter],
) -> Vec<nostream_storage::repositories::EventRecord> {
    nostream_storage::repositories::collect_records(
        backend.find_by_filters(filters).await.expect("the page"),
    )
    .await
    .expect("the stream")
}
