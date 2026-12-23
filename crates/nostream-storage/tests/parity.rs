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

async fn with_scratch_database<F>(check: fn(PostgresBackend) -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let database = format!("nostream_parity_{}_{}_{}", std::process::id(), stamp, seq);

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

        check(backend.clone()).await;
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
        panic!("parity task failed: {join_error}");
    }
    drop_result.expect("the scratch database drops");
}

#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn a_geohash_prefix_with_an_underscore_selects_only_the_literal_prefix() {
    with_scratch_database(|backend| async move {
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn a_search_page_is_in_rank_order_then_event_id_order() {
    with_scratch_database(|backend| async move {
        let note = |secret, content| common::event_with_content(secret, 1, 1_700_000_000, content);
        let first = note(1, "a relay for nostr");
        let second = note(2, "nostr relay");
        let repeated = note(3, "nostr nostr nostr");

        // The highest ts_rank has the largest id. Insert the tied rows in reverse id order.
        let expected = [repeated.event.id, first.event.id, second.event.id];
        assert!(first.event.id < second.event.id && second.event.id < repeated.event.id);
        EventRepository::create_many(&backend, &[second, note(4, "bitcoin"), repeated, first])
            .await
            .expect("the events store");

        let page = page_of_pg(&backend, &[common::search("nostr")]).await;
        assert_eq!(common::ids_of(&page), expected);
    })
    .await;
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

/// Duplicate settlement is idempotent across the invoice and payment rows: replaying the same
/// confirmed peering invoice and settled ledger row leaves the first confirmation, period and
/// payee balance unchanged.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn duplicate_peering_settlement_is_idempotent() {
    let admin_url = admin_url();
    let database = "nostream_parity_duplicate_settlement";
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

    common::assert_duplicate_peering_settlement_is_idempotent(&backend, &backend, &backend).await;

    backend.master().close().await;
}

/// Two overlapping settlements of the same invoice: the second transaction waits on the
/// first's `FOR UPDATE` lock, then retries after the committed update raises SQLSTATE 40001
/// and returns `Duplicate` without extending the period again.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn overlapping_settlements_retry_serialization_failure_and_return_duplicate() {
    use chrono::{Duration, TimeZone, Utc};
    use nostream_core::Pubkey;
    use nostream_storage::repositories::{
        PeeringPaymentRepository, PeeringPaymentStatus, PeeringSettlementOutcome,
    };

    let admin_url = admin_url();
    let database = "nostream_parity_overlapping_settlement";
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
    let period_end = now + Duration::days(30);
    let peer = Pubkey::from_byte_array([92; 32]);
    let invoice_id = "invoice-overlapping-settlement";
    backend.ensure_row(&peer).await.expect("ensure_row");

    // First settlement holds the row lock and writes the applied invoice in its transaction.
    let first = backend.begin().await.expect("the first transaction begins");
    let first_outcome = first
        .settle_invoice(&peer, invoice_id, 21_000, 21_000, 2_592_000, now)
        .await
        .expect("the first settlement applies");
    assert!(matches!(
        first_outcome,
        PeeringSettlementOutcome::Applied(_)
    ));

    // The second transaction starts while the first still holds the row lock, so its
    // serializable snapshot predates the committed settlement and its lock attempt blocks.
    let second_backend = backend.clone();
    let second = tokio::spawn(async move {
        second_backend
            .settle_invoice(&peer, invoice_id, 21_000, 21_000, 2_592_000, now)
            .await
    });
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(backend.master())
        .await
        .expect("pg_stat_activity is readable");
        if waiting >= 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the second settlement never blocked on the first transaction's row lock"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    first.commit().await.expect("the first settlement commits");
    let second_outcome = tokio::time::timeout(std::time::Duration::from_secs(5), second)
        .await
        .expect("the second settlement finishes")
        .expect("the second settlement task does not panic")
        .expect("the serialization failure is retried into a duplicate outcome");
    let duplicate = match second_outcome {
        PeeringSettlementOutcome::Duplicate(payment) => payment,
        other => panic!("expected Duplicate after retrying SQLSTATE 40001, got {other:?}"),
    };
    assert_eq!(duplicate.status, PeeringPaymentStatus::Active);
    assert_eq!(duplicate.period_start, Some(now));
    assert_eq!(duplicate.period_end, Some(period_end));
    assert_eq!(
        duplicate.settled_invoice_ids,
        vec![invoice_id.to_owned()],
        "the retried duplicate did not apply the invoice a second time"
    );

    backend.master().close().await;
}

/// The peering payment repository: the shared ledger contract, then the Postgres-only
/// composite-key uniqueness and transactional row lock.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn peering_payments_round_trip_state_transitions_and_cursor_paging() {
    use nostream_core::Pubkey;
    use nostream_storage::repositories::{PeeringPaymentRepository, PeeringPaymentStatus};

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

    common::assert_peering_payment_ledger(&backend).await;

    // The primary key is (peer_pubkey, direction): the same peer may have a separate buy
    // row, but a second sell row is refused.
    let unique_peer = Pubkey::from_byte_array([90; 32]);
    backend.ensure_row(&unique_peer).await.unwrap();
    sqlx::query(
        "INSERT INTO peering_payments (peer_pubkey, direction, status) \
         VALUES ($1, 'buy', 'active')",
    )
    .bind(unique_peer.as_bytes().as_slice())
    .execute(backend.master())
    .await
    .expect("a separate buy row inserts");
    let duplicate = sqlx::query(
        "INSERT INTO peering_payments (peer_pubkey, direction, status) \
         VALUES ($1, 'sell', 'unpaid')",
    )
    .bind(unique_peer.as_bytes().as_slice())
    .execute(backend.master())
    .await;
    assert!(
        duplicate.is_err(),
        "the (peer_pubkey, direction) key is unique"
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

/// The Postgres arm of the fixed-clock boundary tests in `tests/clock_threading.rs`: the
/// resolvers receive `now` from the backend clock, so expiry, purge, invite and outbox
/// boundaries move with the injected instant.
#[tokio::test]
#[ignore = "needs PARITY_ADMIN_URL; scripts/storage-parity.sh sets it"]
async fn postgres_expiry_boundaries_follow_the_injected_clock() {
    use chrono::{DateTime, Duration, Utc};
    use nostream_core::clock::TestClock;
    use nostream_core::{Event, EventId, Filter, Kind, Pubkey, Signature};
    use nostream_storage::repositories::{
        CreateInviteCodeOptions, EventRecord, EventRepository, EventRetentionOptions, FieldUpdate,
        InviteCodeRepository, NotificationOutboxRepository, collect_records, collect_scan,
    };

    const CLOCK_DATABASE: &str = "nostream_parity_clock_threading";
    const NOW_SECS: i64 = 1_700_000_000;
    const NOW_MS: u64 = 1_700_000_000_000;

    fn pg_event(secret: u8, created_at: i64, content: &str) -> EventRecord {
        let mut event = Event {
            id: EventId::from_byte_array([0; 32]),
            pubkey: Pubkey::from_byte_array([0; 32]),
            created_at,
            kind: Kind(1),
            tags: Vec::new(),
            content: content.to_owned(),
            sig: Signature::from_byte_array([0; 64]),
        };
        nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
        EventRecord::from_event(&event)
    }

    let admin_url = admin_url();
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {CLOCK_DATABASE} WITH (FORCE)"
        )))
        .await
        .expect("the scratch database drops");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE {CLOCK_DATABASE}"
        )))
        .await
        .expect("the scratch database is created");
    drop(admin);

    let clock = Arc::new(TestClock::new(NOW_MS));
    let backend = PostgresBackend::connect(&with_database(&admin_url, CLOCK_DATABASE))
        .await
        .expect("the scratch database is reachable")
        .with_clock(clock.clone());
    backend.migrate().await.expect("the schema migrates");

    let rows = [
        pg_event(1, NOW_SECS, "minus").with_expires_at(NOW_SECS - 1),
        pg_event(2, NOW_SECS, "at").with_expires_at(NOW_SECS),
        pg_event(3, NOW_SECS, "plus").with_expires_at(NOW_SECS + 1),
        pg_event(4, NOW_SECS, "none"),
    ];
    EventRepository::create_many(&backend, &rows)
        .await
        .expect("the rows store");
    let all = [Filter::default()];
    assert_eq!(
        EventRepository::count_by_filters(&backend, &all)
            .await
            .unwrap(),
        2
    );
    let scanned = collect_scan(
        EventRepository::scan_live(&backend, None, 100)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(scanned.len(), 2);
    let page = collect_records(
        EventRepository::find_by_filters(&backend, &all)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        page.len(),
        4,
        "find_by_filters withholds expired rows on neither backend"
    );
    let reconciliation = common::collect(
        EventRepository::find_reconciliation_items(&backend, &Filter::default())
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(reconciliation.len(), 2);

    clock.advance(1000);
    assert_eq!(
        EventRepository::count_by_filters(&backend, &all)
            .await
            .unwrap(),
        1
    );
    let scanned = collect_scan(
        EventRepository::scan_live(&backend, None, 100)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(scanned.len(), 1);

    EventRepository::delete_all_events(&backend).await.unwrap();
    clock.set(NOW_MS);
    let expired = pg_event(10, NOW_SECS, "expired").with_expires_at(NOW_SECS - 1);
    let at_now = pg_event(11, NOW_SECS, "at now").with_expires_at(NOW_SECS);
    let after_now = pg_event(12, NOW_SECS, "after now").with_expires_at(NOW_SECS + 1);
    let at_limit = pg_event(13, NOW_SECS - 86_400, "at retention limit");
    let past_limit = pg_event(14, NOW_SECS - 86_401, "past retention limit");
    EventRepository::create_many(
        &backend,
        &[
            expired.clone(),
            at_now.clone(),
            after_now.clone(),
            at_limit.clone(),
            past_limit.clone(),
        ],
    )
    .await
    .expect("the rows store");

    for max_days in [Some(0), None] {
        let counts = EventRepository::delete_expired_and_retained(
            &backend,
            &EventRetentionOptions {
                max_days,
                kind_whitelist: None,
                pubkey_whitelist: None,
            },
        )
        .await
        .unwrap();
        assert_eq!((counts.deleted, counts.expired, counts.retained), (0, 0, 0));
    }
    let counts = EventRepository::delete_expired_and_retained(
        &backend,
        &EventRetentionOptions {
            max_days: Some(1),
            kind_whitelist: None,
            pubkey_whitelist: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (counts.deleted, counts.expired, counts.retained),
        (0, 1, 1),
        "expires_at < now and created_at < retention limit are strict"
    );
    for survivor in [&at_now, &after_now, &at_limit] {
        assert!(
            EventRepository::find_stored(&backend, &survivor.event.id)
                .await
                .unwrap()
                .is_some()
        );
    }
    for removed in [&expired, &past_limit] {
        assert!(
            EventRepository::find_stored(&backend, &removed.event.id)
                .await
                .unwrap()
                .is_none()
        );
    }

    clock.set(NOW_MS);
    let pubkey = Pubkey::from_byte_array([5; 32]);
    let options = |seconds: i64| CreateInviteCodeOptions {
        expires_at: Some(DateTime::<Utc>::from_timestamp(seconds, 0).expect("a whole second")),
        remaining_uses: FieldUpdate::Set(5),
        created_by: None,
    };
    InviteCodeRepository::create(&backend, "pg-at-now", &options(NOW_SECS))
        .await
        .unwrap();
    InviteCodeRepository::create(&backend, "pg-after-now", &options(NOW_SECS + 1))
        .await
        .unwrap();
    assert!(
        !InviteCodeRepository::claim_code(&backend, "pg-at-now", &pubkey)
            .await
            .unwrap()
    );
    assert!(
        InviteCodeRepository::claim_code(&backend, "pg-after-now", &pubkey)
            .await
            .unwrap()
    );
    let active = InviteCodeRepository::find_active_codes(&backend, 10)
        .await
        .unwrap();
    assert_eq!(
        active
            .iter()
            .map(|code| code.code.as_str())
            .collect::<Vec<_>>(),
        vec!["pg-after-now"]
    );
    assert_eq!(
        InviteCodeRepository::delete_expired_codes(&backend)
            .await
            .unwrap(),
        1
    );
    assert!(
        InviteCodeRepository::find_by_code(&backend, "pg-at-now")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        InviteCodeRepository::find_by_code(&backend, "pg-after-now")
            .await
            .unwrap()
            .is_some()
    );
    clock.advance(1000);
    assert!(
        !InviteCodeRepository::claim_code(&backend, "pg-after-now", &pubkey)
            .await
            .unwrap()
    );
    assert_eq!(
        InviteCodeRepository::delete_expired_codes(&backend)
            .await
            .unwrap(),
        1
    );

    clock.set(NOW_MS);
    let instant = DateTime::<Utc>::from_timestamp_millis(NOW_MS as i64).expect("an instant");
    let message = NotificationOutboxRepository::enqueue(
        &backend,
        "note.created",
        &json!({ "id": "pg-clock" }),
    )
    .await
    .unwrap();
    assert_eq!(message.created_at, instant);
    assert_eq!(message.available_at, instant);
    assert_eq!(message.updated_at, instant);
    let claimed = NotificationOutboxRepository::claim_batch(&backend, 10)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, message.id);
    assert_eq!(claimed[0].updated_at, instant);
    NotificationOutboxRepository::mark_failed(&backend, &message.id, "boom", 1, 5, 1000)
        .await
        .unwrap();
    assert!(
        NotificationOutboxRepository::claim_batch(&backend, 10)
            .await
            .unwrap()
            .is_empty()
    );
    clock.advance(1000);
    let due = NotificationOutboxRepository::claim_batch(&backend, 10)
        .await
        .unwrap();
    assert_eq!(due.len(), 1, "available_at <= now at exactly +1000 ms");
    assert_eq!(due[0].available_at, instant + Duration::milliseconds(1000));
    assert_eq!(due[0].updated_at, instant + Duration::milliseconds(1000));
    clock.advance(300_000);
    assert!(
        NotificationOutboxRepository::claim_batch(&backend, 10)
            .await
            .unwrap()
            .is_empty(),
        "updated_at == now - lease is not reclaimed (strict <)"
    );
    clock.advance(1);
    assert_eq!(
        NotificationOutboxRepository::claim_batch(&backend, 10)
            .await
            .unwrap()
            .len(),
        1
    );

    backend.master().close().await;
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("the administrative database is reachable");
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {CLOCK_DATABASE} WITH (FORCE)"
        )))
        .await
        .expect("the scratch database drops");
    admin.close().await;
}
