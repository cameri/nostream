//! The `migrate pg-to-lmdb` command's contract: the copy, the manifest, resume, verify and the
//! run's own throughput measurement.
//!
//! Every test drives `migrate_with`/`verify_with` over a constructed source and a real
//! `LmdbBackend` on a `TempDir`, so no database and no process is involved; the one test that
//! needs a process runs the binary and reads its stderr.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// The copy drives the Unix-only half of the command; the refusal on other platforms is pinned in
// `migrate_cli_unsupported.rs`, which is the only file that compiles there.
#![cfg(unix)]

use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use heed::types::Bytes;
use serde_json::{Value, json};

use nostream_cli::commands::migrate::{self, MigrateOptions};
use nostream_core::{Event, EventId, Filter, Kind, Pubkey, Signature};
use nostream_storage::LmdbBackend;
use nostream_storage::StorageError;
use nostream_storage::migration::{
    MigratedTable, MigratedUser, MigrationRow, MigrationSource, MigrationTarget,
};
use nostream_storage::repositories::{
    DeliveryLogEntry, DeliveryLogFilters, DvmJob, DvmJobRepository, DvmJobStatus, EventRecord,
    EventRepository, InviteCode, InviteCodeRepository, Invoice, InvoicePurpose, InvoiceRepository,
    InvoiceStatus, InvoiceUnit, NewReport, Nip05Verification, Nip05VerificationRepository,
    NotificationDeliveryLogRepository, NotificationDeliveryStatus, NotificationTargetType,
    OutboxMessage, OutboxStatus, PeeringPayment, PeeringPaymentDirection, PeeringPaymentRepository,
    PeeringPaymentStatus, Report, ReportRepository, ReportType, StorageFuture, User,
    UserRepository, collect_records,
};

// ---------------------------------------------------------------------------------------
// Fixtures.
// ---------------------------------------------------------------------------------------

/// One whole-second instant, 2020-01-01T00:00:00Z plus `offset` seconds, so every fixture
/// timestamp is at the microsecond precision the store keeps.
fn at(offset: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_577_836_800 + offset, 0)
        .single()
        .expect("a whole second")
}

fn instant(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .expect("a fixture instant")
        .with_timezone(&Utc)
}

fn event_id(seed: u8) -> EventId {
    EventId::from_byte_array([seed; 32])
}

fn pubkey(seed: u8) -> Pubkey {
    Pubkey::from_byte_array([seed; 32])
}

/// A live, unexpiring text note.
fn event_record(seed: u8, content: &str) -> EventRecord {
    EventRecord {
        row_id: None,
        event: Event {
            id: event_id(seed),
            pubkey: pubkey(1),
            created_at: 1_600_000_000 + i64::from(seed),
            kind: Kind::TEXT_NOTE,
            tags: Vec::new(),
            content: content.to_owned(),
            sig: Signature::from_byte_array([9; 64]),
        },
        first_seen: Some(at(0)),
        deleted_at: None,
        expires_at: None,
        event_deduplication: None,
        remote_address: None,
    }
}

fn dvm_job(seed: u8) -> DvmJob {
    DvmJob {
        id: event_id(seed),
        requester_pubkey: pubkey(2),
        kind: Kind(5100),
        worker_index: Some(1),
        status: DvmJobStatus::Completed,
        result_event_id: Some(event_id(200 + seed)),
        error: None,
        picked_up_at: Some(at(10)),
        completed_at: Some(at(20)),
        created_at: at(i64::from(seed)),
        updated_at: at(30),
    }
}

fn invite(seed: u8) -> InviteCode {
    InviteCode {
        code: format!("code-{seed}"),
        created_by: Some(pubkey(3)),
        claimed_by: None,
        expires_at: Some(at(100)),
        remaining_uses: Some(2),
        created_at: at(i64::from(seed)),
        updated_at: at(40),
    }
}

/// The third invoice is the pending one, which is the row the pending index has to hold.
fn invoice(seed: u8) -> Invoice {
    let pending = seed == 3;
    Invoice {
        id: format!("00000000-0000-4000-8000-00000000000{seed}"),
        pubkey: pubkey(4),
        bolt11: format!("lnbc1invoice{seed}"),
        amount_requested: 1_000,
        amount_paid: (!pending).then_some(1_000),
        unit: InvoiceUnit::Msats,
        status: if pending {
            InvoiceStatus::Pending
        } else {
            InvoiceStatus::Completed
        },
        purpose: InvoicePurpose::Admission,
        term_amount_msats: None,
        term_period_seconds: None,
        description: "an invoice".to_owned(),
        confirmed_at: (!pending).then(|| at(50)),
        expires_at: Some(at(60)),
        updated_at: at(70),
        created_at: at(i64::from(seed)),
        verify_url: None,
    }
}

fn nip05(seed: u8) -> Nip05Verification {
    Nip05Verification {
        pubkey: pubkey(20 + seed),
        nip05: format!("user{seed}@example.com"),
        domain: "example.com".to_owned(),
        is_verified: true,
        last_verified_at: Some(at(80)),
        last_checked_at: at(90),
        failure_count: 1,
        created_at: at(i64::from(seed)),
        updated_at: at(100),
    }
}

fn outbox_id(seed: u8) -> String {
    format!("10000000-0000-4000-8000-00000000000{seed}")
}

fn outbox(seed: u8) -> OutboxMessage {
    OutboxMessage {
        id: outbox_id(seed),
        event_type: "invoice.paid".to_owned(),
        payload: json!({ "amount": 1_000 }),
        status: OutboxStatus::Delivered,
        attempt_count: 1,
        available_at: at(120),
        last_error: None,
        delivered_at: Some(at(130)),
        created_at: at(i64::from(seed)),
        updated_at: at(140),
    }
}

fn delivery_log(seed: u8) -> DeliveryLogEntry {
    DeliveryLogEntry {
        id: format!("20000000-0000-4000-8000-00000000000{seed}"),
        outbox_id: Some(outbox_id(seed)),
        event_type: "invoice.paid".to_owned(),
        target_id: "telegram:7175022".to_owned(),
        target_type: NotificationTargetType::Telegram,
        status: NotificationDeliveryStatus::Success,
        attempt_number: 1,
        error_snippet: None,
        created_at: at(110 + i64::from(seed)),
    }
}

/// Three rows across the seller/buyer split and statuses the sweep index distinguishes.
fn peering_payment(seed: u8) -> PeeringPayment {
    let buy = seed == 2;
    let renewal = seed == 3;
    PeeringPayment {
        peer_pubkey: pubkey(40 + seed),
        direction: if buy {
            PeeringPaymentDirection::Buy
        } else {
            PeeringPaymentDirection::Sell
        },
        status: if renewal {
            PeeringPaymentStatus::RenewalPending
        } else {
            PeeringPaymentStatus::Active
        },
        current_invoice_id: Some(format!("payment-invoice-{seed}")),
        renewal_invoice_id: renewal.then(|| format!("renewal-invoice-{seed}")),
        period_start: Some(at(200)),
        period_end: Some(at(300 + i64::from(seed) * 10)),
        term_amount_msats: Some(21_000),
        term_period_seconds: Some(2_592_000),
        last_settled_invoice_id: Some(format!("settled-invoice-{seed}")),
        last_settled_at: Some(at(210)),
        last_checked_at: Some(at(220)),
        last_error: None,
        created_at: at(i64::from(seed)),
        updated_at: at(230),
        settled_invoice_ids: vec![
            format!("earlier-invoice-{seed}"),
            format!("settled-invoice-{seed}"),
        ],
    }
}

fn report(seed: u8) -> Report {
    Report {
        id: i32::from(seed),
        event_id: event_id(40 + seed),
        reporter_pubkey: pubkey(5),
        reported_pubkey: Some(pubkey(6)),
        reported_event_id: None,
        report_type: ReportType::Spam,
        weight: 1.5,
        actionable: true,
        created_at: at(i64::from(seed)),
    }
}

fn user(seed: u8) -> MigratedUser {
    MigratedUser {
        user: User {
            pubkey: pubkey(30 + seed),
            is_admitted: true,
            is_vanished: false,
            balance: 0,
            created_at: at(i64::from(seed)),
            updated_at: at(150),
        },
        tos_accepted_at: None,
    }
}

/// Three rows per table, which is the source every whole-run test copies.
fn source_rows() -> Vec<MigrationRow> {
    let mut rows = Vec::new();
    for seed in 1..=3 {
        rows.push(MigrationRow::DvmJob(dvm_job(seed)));
        rows.push(MigrationRow::Event(event_record(seed, "hello")));
        rows.push(MigrationRow::InviteCode(invite(seed)));
        rows.push(MigrationRow::Invoice(invoice(seed)));
        rows.push(MigrationRow::Nip05Verification(nip05(seed)));
        rows.push(MigrationRow::DeliveryLogEntry(delivery_log(seed)));
        rows.push(MigrationRow::OutboxMessage(outbox(seed)));
        rows.push(MigrationRow::PeeringPayment(peering_payment(seed)));
        rows.push(MigrationRow::Report(report(seed)));
        rows.push(MigrationRow::User(user(seed)));
    }
    rows
}

fn rows_of(rows: &[MigrationRow], table: MigratedTable) -> Vec<MigrationRow> {
    let mut selected: Vec<MigrationRow> = rows
        .iter()
        .filter(|row| row.table() == table)
        .cloned()
        .collect();
    selected.sort_by_key(MigrationRow::key);
    selected
}

// ---------------------------------------------------------------------------------------
// The injected source.
// ---------------------------------------------------------------------------------------

/// A source that serves a fixed row set, in key order, and records every call it is asked for.
struct StubSource {
    rows: Vec<MigrationRow>,
    /// The ordinal of the read call that answers `Err`, if any.
    fail_at: Option<usize>,
    /// A table whose page is cut short while rows remain, and the rows it serves.
    short_at: Option<(MigratedTable, usize)>,
    /// A table whose count answers `Err`, if any.
    fail_count: Option<MigratedTable>,
    /// Whether `check_schema` refuses this source, as an older Postgres schema does.
    schema_error: Option<&'static str>,
    calls: Mutex<Vec<(MigratedTable, Option<Vec<u8>>)>>,
    counts: Mutex<Vec<MigratedTable>>,
}

impl StubSource {
    fn new(rows: Vec<MigrationRow>) -> Self {
        Self {
            rows,
            fail_at: None,
            short_at: None,
            fail_count: None,
            schema_error: None,
            calls: Mutex::new(Vec::new()),
            counts: Mutex::new(Vec::new()),
        }
    }

    fn failing_at(rows: Vec<MigrationRow>, ordinal: usize) -> Self {
        Self {
            fail_at: Some(ordinal),
            ..Self::new(rows)
        }
    }

    fn short(rows: Vec<MigrationRow>, table: MigratedTable, served: usize) -> Self {
        Self {
            short_at: Some((table, served)),
            ..Self::new(rows)
        }
    }

    fn failing_count(rows: Vec<MigrationRow>, table: MigratedTable) -> Self {
        Self {
            fail_count: Some(table),
            ..Self::new(rows)
        }
    }

    fn outdated_schema(rows: Vec<MigrationRow>, missing: &'static str) -> Self {
        Self {
            schema_error: Some(missing),
            ..Self::new(rows)
        }
    }

    fn calls(&self) -> Vec<(MigratedTable, Option<Vec<u8>>)> {
        self.calls
            .lock()
            .expect("the counter is not poisoned")
            .clone()
    }

    fn counts(&self) -> Vec<MigratedTable> {
        self.counts
            .lock()
            .expect("the counter is not poisoned")
            .clone()
    }
}

impl MigrationSource for StubSource {
    fn check_schema<'a>(&'a self) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            if let Some(missing) = self.schema_error {
                return Err(StorageError::OutdatedSource { missing });
            }
            Ok(())
        })
    }

    fn count_rows<'a>(&'a self, table: MigratedTable) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.counts
                .lock()
                .expect("the counter is not poisoned")
                .push(table);
            if self.fail_count == Some(table) {
                return Err(StorageError::InvalidArgument {
                    message: "the stub's count failed",
                });
            }
            Ok(rows_of(&self.rows, table).len() as u64)
        })
    }

    fn read_batch<'a>(
        &'a self,
        table: MigratedTable,
        after: Option<&'a [u8]>,
        limit: usize,
    ) -> StorageFuture<'a, Vec<MigrationRow>> {
        Box::pin(async move {
            let ordinal = {
                let mut calls = self.calls.lock().expect("the counter is not poisoned");
                calls.push((table, after.map(<[u8]>::to_vec)));
                calls.len() - 1
            };
            if self.fail_at == Some(ordinal) {
                return Err(StorageError::InvalidArgument {
                    message: "the stub's read failed",
                });
            }

            let mut rows = rows_of(&self.rows, table);
            if let Some(after) = after {
                rows.retain(|row| row.key().as_slice() > after);
            }
            rows.truncate(limit);
            if let Some((short_table, served)) = self.short_at
                && table == short_table
            {
                rows.truncate(served);
            }
            Ok(rows)
        })
    }
}

// ---------------------------------------------------------------------------------------
// Helpers.
// ---------------------------------------------------------------------------------------

fn options(directory: &std::path::Path, batch_size: usize) -> MigrateOptions {
    MigrateOptions {
        target: directory.to_owned(),
        batch_size,
        verify: false,
    }
}

/// The 30 named databases of a store written before peering payments were added.
const LEGACY_DATABASE_NAMES: [&str; 30] = [
    "events",
    "events_by_created_at",
    "events_by_author",
    "events_deleted",
    "events_expiring",
    "replaceable",
    "tags",
    "users",
    "invoices",
    "invoices_pending",
    "nip05_verifications",
    "nip05_by_last_checked_at",
    "invite_codes",
    "invite_codes_by_created_at",
    "invite_codes_by_expires_at",
    "dvm_jobs",
    "dvm_jobs_by_status_created_at",
    "reports",
    "reports_by_event_id",
    "reports_actionable_by_created_at",
    "reports_actionable_event",
    "reports_actionable_pubkey",
    "notification_outbox",
    "outbox_by_status_created_at",
    "outbox_by_status_updated_at",
    "notification_delivery_log",
    "delivery_log_by_created_at",
    "delivery_log_by_outbox",
    "events_by_term",
    "meta",
];

/// Writes an LMDB store with the pre-peering named-database set, then closes it completely so
/// the test can later open it read-only through a separate process or writable in-process.
fn write_legacy_store_without_peering_databases(directory: &std::path::Path) {
    let store = nostream_storage::backend::store_dir(directory);
    let environment =
        nostream_storage::LmdbEnv::open(&store, nostream_storage::lmdb::LMDB_MAP_SIZE)
            .expect("the legacy store opens");
    {
        let mut transaction = environment
            .env()
            .write_txn()
            .expect("the legacy write transaction opens");
        for name in LEGACY_DATABASE_NAMES {
            environment
                .env()
                .create_database::<Bytes, Bytes>(&mut transaction, Some(name))
                .expect("a legacy named database creates");
        }
        transaction.commit().expect("the legacy schema commits");
    }
    let env = environment.env().clone();
    drop(environment);
    env.prepare_for_closing().wait();
}

fn manifest_bytes(directory: &std::path::Path) -> Vec<u8> {
    std::fs::read(directory.join("migration-manifest.json")).expect("the manifest is written")
}

/// The manifest of the shape R6 writes: ten entries carrying `rows: 0`, a defaulted
/// `source_rows`, the zero checksum, `after: ""`, and `complete` as the caller asks.
fn write_manifest_fixture(directory: &std::path::Path, complete: bool) {
    let manifest = json!({
        "format": 4,
        "not_migrated": MigratedTable::NOT_MIGRATED,
        "tables": MigratedTable::ALL
            .iter()
            .map(|table| (
                table.name().to_owned(),
                json!({"rows": 0, "checksum": "0".repeat(64), "after": "", "complete": complete}),
            ))
            .collect::<BTreeMap<_, _>>(),
    });
    std::fs::write(
        directory.join("migration-manifest.json"),
        serde_json::to_vec(&manifest).expect("the fixture manifest serialises"),
    )
    .expect("the fixture manifest is written");
}

fn manifest(directory: &std::path::Path) -> Value {
    serde_json::from_slice(&manifest_bytes(directory)).expect("the manifest is JSON")
}

fn output_text(out: Vec<u8>) -> String {
    String::from_utf8(out).expect("the command writes utf-8")
}

/// `time_key`: the flip-signed seconds, then the event id — the shape the two event tail
/// indexes are keyed by.
fn time_key(seconds: i64, id: EventId) -> Vec<u8> {
    let mut key = ((seconds as u64) ^ (1 << 63)).to_be_bytes().to_vec();
    key.extend_from_slice(id.as_bytes());
    key
}

/// Every key in one named database, through the public environment handle.
fn database_entries(backend: &LmdbBackend, name: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    let txn = backend.env().read_txn().expect("a read transaction");
    let database = backend
        .env()
        .open_database::<Bytes, Bytes>(&txn, Some(name))
        .expect("the database opens")
        .expect("the database exists");
    database
        .iter(&txn)
        .expect("the database iterates")
        .map(|entry| {
            let (key, value) = entry.expect("a stored entry");
            (key.to_vec(), value.to_vec())
        })
        .collect()
}

fn database_keys(backend: &LmdbBackend, name: &str) -> Vec<Vec<u8>> {
    database_entries(backend, name)
        .into_iter()
        .map(|(key, _)| key)
        .collect()
}

/// Pages one table of the store to its end.
async fn scan_all(target: &dyn MigrationTarget, table: MigratedTable) -> Vec<MigrationRow> {
    let mut rows = Vec::new();
    let mut after: Option<Vec<u8>> = None;
    loop {
        let page = target
            .scan_batch(table, after.as_deref(), 100)
            .await
            .expect("the store scans");
        let count = page.len();
        if let Some(last) = page.last() {
            after = Some(last.key());
        }
        rows.extend(page);
        if count < 100 {
            return rows;
        }
    }
}

// ---------------------------------------------------------------------------------------
// AC2: the whole copy, and a second run that verifies.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_clean_run_copies_every_table_and_a_second_run_writes_nothing() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let source = StubSource::new(source_rows());
    let options = options(directory.path(), 1_000);

    let mut out = Vec::new();
    let output = migrate::migrate_with(&source, &target, &options.target, &options, &mut out)
        .await
        .expect("the copy runs");
    assert_eq!(output.exit_code, 0);

    let written = manifest(directory.path());
    assert_eq!(written["format"], 4);
    assert_eq!(
        written["not_migrated"],
        json!(["event_tags", "user_subscriptions"])
    );
    let tables = written["tables"]
        .as_object()
        .expect("the manifest names tables");
    assert_eq!(tables.len(), 10, "one entry per migrated table");
    for table in MigratedTable::ALL {
        let entry = &tables[table.name()];
        assert_eq!(entry["rows"], 3, "{} rows", table.name());
        assert_eq!(entry["source_rows"], 3, "{} source rows", table.name());
        assert_eq!(entry["complete"], true, "{} is complete", table.name());
    }

    // Each table scans to exactly the source's rows.
    for table in MigratedTable::ALL {
        assert_eq!(
            scan_all(&target, table).await,
            rows_of(&source_rows(), table),
            "{} scans to the source's rows",
            table.name()
        );
    }

    // One row per table read back through that table's own read.
    let filters = [Filter {
        limit: Some(10),
        ..Filter::default()
    }];
    let events = collect_records(
        EventRepository::find_by_filters(&target, &filters)
            .await
            .expect("the filter read opens"),
    )
    .await
    .expect("the filter read drains");
    assert_eq!(events.len(), 3);
    for seed in 1..=3 {
        assert!(
            events.contains(&event_record(seed, "hello")),
            "event {seed} reads back"
        );
    }

    assert_eq!(
        UserRepository::find_by_pubkey(&target, &pubkey(31))
            .await
            .expect("the user reads")
            .expect("the user is stored"),
        user(1).user
    );
    assert_eq!(
        InvoiceRepository::find_by_id(&target, &invoice(1).id)
            .await
            .expect("the invoice reads")
            .expect("the invoice is stored"),
        invoice(1)
    );
    assert_eq!(
        InvoiceRepository::find_pending_invoices(&target, 0, 10)
            .await
            .expect("the pending index reads"),
        vec![invoice(3)]
    );
    assert_eq!(
        Nip05VerificationRepository::find_by_pubkey(&target, &nip05(1).pubkey)
            .await
            .expect("the verification reads"),
        Some(nip05(1))
    );
    assert_eq!(
        InviteCodeRepository::find_by_code(&target, &invite(1).code)
            .await
            .expect("the code reads"),
        Some(invite(1))
    );
    assert_eq!(
        DvmJobRepository::find_by_id(&target, &dvm_job(1).id)
            .await
            .expect("the job reads"),
        Some(dvm_job(1))
    );
    assert_eq!(
        ReportRepository::find_by_event_id(&target, &report(1).event_id)
            .await
            .expect("the report reads"),
        vec![report(1)]
    );
    let mut logged: Vec<String> =
        NotificationDeliveryLogRepository::find_recent(&target, 10, &DeliveryLogFilters::default())
            .await
            .expect("the log reads")
            .into_iter()
            .map(|entry| entry.id)
            .collect();
    logged.sort();
    assert_eq!(
        logged,
        vec![delivery_log(1).id, delivery_log(2).id, delivery_log(3).id]
    );

    assert_eq!(
        PeeringPaymentRepository::find_by_peer(&target, &peering_payment(1).peer_pubkey)
            .await
            .expect("the peering payment reads")
            .expect("the seller payment is stored"),
        peering_payment(1)
    );
    let peering_values = database_entries(&target, "peering_payments");
    assert_eq!(peering_values.len(), 3, "three payment rows were copied");
    for (_, value) in &peering_values {
        assert_eq!(
            value.first(),
            Some(&2),
            "the copy writes peering rows at the format version older writers refuse"
        );
    }
    assert_eq!(
        PeeringPaymentRepository::find_due_for_renewal(&target, at(400), 10, None)
            .await
            .expect("the peering sweep reads"),
        vec![peering_payment(1), peering_payment(3)],
        "the migrated sweep index answers the same page as the rows"
    );

    // The second run: a source that would answer rows and counts its calls.
    let counting = StubSource::new(Vec::new());
    let before = manifest_bytes(directory.path());
    let usage = target
        .map_usage()
        .await
        .expect("the usage reads")
        .used_bytes;
    let mut out = Vec::new();
    let output = migrate::migrate_with(&counting, &target, &options.target, &options, &mut out)
        .await
        .expect("the second run succeeds");
    assert_eq!(output.exit_code, 0);
    assert_eq!(
        counting.calls().len(),
        0,
        "the second run never asked the source for a row"
    );
    assert_eq!(
        counting.counts().len(),
        0,
        "the second run never asked the source for a count"
    );
    assert_eq!(
        manifest_bytes(directory.path()),
        before,
        "the manifest is unchanged"
    );
    for table in MigratedTable::ALL {
        assert_eq!(
            scan_all(&target, table).await.len(),
            3,
            "{} still holds three rows",
            table.name()
        );
    }
    assert_eq!(
        target
            .map_usage()
            .await
            .expect("the usage reads")
            .used_bytes,
        usage,
        "the store was not written"
    );
    assert_eq!(
        output_text(out),
        "Verified 10 tables, 30 rows: the store matches the manifest, and the copy read every \
         source row\n",
        "the second run verified rather than short-circuiting"
    );

    // The one read that writes is made after that second run, because it would move a checksum.
    let created = ReportRepository::create(
        &target,
        &NewReport {
            event_id: event_id(1),
            reporter_pubkey: pubkey(2),
            reported_pubkey: None,
            reported_event_id: None,
            report_type: ReportType::Spam,
            weight: 1.0,
            actionable: true,
        },
    )
    .await
    .expect("a report is created");
    assert_eq!(created.id, 4, "the migrated ids raised the sequence");
}

// ---------------------------------------------------------------------------------------
// D13: the copy reports progress as it goes.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_copy_over_two_tables_prints_progress_before_the_closing_lines() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let all = source_rows();
    let dvm = rows_of(&all, MigratedTable::DvmJobs);
    let events = rows_of(&all, MigratedTable::Events);
    let j1 = hex::encode(dvm[0].key());
    let j2 = hex::encode(dvm[1].key());
    let e1 = hex::encode(events[0].key());
    let e2 = hex::encode(events[1].key());
    let mut rows = dvm[..2].to_vec();
    rows.extend(events[..2].iter().cloned());
    let options = options(directory.path(), 1);

    let mut out = Vec::new();
    migrate::migrate_with(
        &StubSource::new(rows),
        &target,
        &options.target,
        &options,
        &mut out,
    )
    .await
    .expect("the copy succeeds");

    let text = output_text(out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        16,
        "twelve progress lines and then the four closing lines"
    );
    assert_eq!(lines[0], format!("dvm_jobs: 1/2 rows, after {j1}"));
    assert_eq!(lines[1], format!("dvm_jobs: 2/2 rows, after {j2}"));
    assert_eq!(lines[2], format!("events: 1/2 rows, after {e1}"));
    assert_eq!(lines[3], format!("events: 2/2 rows, after {e2}"));
    assert_eq!(
        &lines[4..12],
        &[
            "invite_codes: 0/0 rows, after none",
            "invoices: 0/0 rows, after none",
            "nip05_verifications: 0/0 rows, after none",
            "notification_delivery_log: 0/0 rows, after none",
            "notification_outbox: 0/0 rows, after none",
            "peering_payments: 0/0 rows, after none",
            "reports: 0/0 rows, after none",
            "users: 0/0 rows, after none",
        ],
        "the eight empty tables each report once"
    );
    assert!(
        lines[12].starts_with("Migrated 4 rows in ") && lines[12].ends_with(" ms"),
        "{}",
        lines[12]
    );
    assert!(
        lines[13].starts_with("Events throughput: ") && lines[13].ends_with(" events/s"),
        "{}",
        lines[13]
    );
    assert_eq!(
        lines[14],
        format!(
            "Store: {}",
            std::fs::canonicalize(directory.path().join("lmdb"))
                .expect("the store exists")
                .display()
        )
    );
    assert_eq!(lines[15], "Migration total: 4 rows (4 this run)");
    assert!(
        !text.lines().any(|line| line.starts_with("Resuming ")),
        "a fresh run resumes nothing"
    );
    assert!(text.ends_with('\n'), "the total line ends the stream");
}

#[tokio::test]
async fn an_invite_code_cursor_is_never_printed() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let options = options(directory.path(), 1);

    let mut out = Vec::new();
    migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options.target,
        &options,
        &mut out,
    )
    .await
    .expect("the copy succeeds");

    let text = output_text(out);
    let invite_lines: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("invite_codes: "))
        .collect();
    assert_eq!(
        invite_lines.len(),
        2,
        "the first batch and the completing read"
    );
    assert_eq!(invite_lines[0], "invite_codes: 1/3 rows, after redacted");
    assert_eq!(invite_lines[1], "invite_codes: 3/3 rows, after redacted");

    for seed in 1..=3 {
        let code = invite(seed).code;
        assert!(
            !text.contains(hex::encode(code.as_bytes()).as_str()),
            "the invite code's hex reached the output: {code}"
        );
        assert!(
            !text.contains(code.as_str()),
            "the invite code itself reached the output: {code}"
        );
    }

    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        24,
        "twenty progress lines and then the four closing lines"
    );
    assert!(
        lines[20].starts_with("Migrated 30 rows in "),
        "{}",
        lines[18]
    );
    assert!(
        lines[21].starts_with("Events throughput: "),
        "{}",
        lines[19]
    );
    assert!(lines[22].starts_with("Store: "), "{}", lines[20]);
    assert_eq!(lines[23], "Migration total: 30 rows (30 this run)");

    assert_eq!(
        manifest(directory.path())["tables"]["invite_codes"]["after"],
        hex::encode(invite(3).code.as_bytes()),
        "the redaction is in the output only; the manifest still records the real cursor"
    );
}

#[tokio::test]
async fn a_resumed_invite_code_table_redacts_its_resumed_cursor() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let options = options(directory.path(), 1);

    // The interrupted run: dvm_jobs (empty) and events complete, then the seventh read fails
    // after invite_codes' first row. The tables after it are never reached.
    let all = source_rows();
    let mut partial = rows_of(&all, MigratedTable::Events);
    partial.extend(rows_of(&all, MigratedTable::InviteCodes));
    let error = migrate::migrate_with(
        &StubSource::failing_at(partial, 6),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("the seventh read fails");
    assert!(matches!(error, nostream_cli::CliError::MigrateResumable(_)));
    let interrupted = manifest(directory.path());
    assert_eq!(interrupted["tables"]["invite_codes"]["rows"], 1);
    assert_eq!(interrupted["tables"]["invite_codes"]["complete"], false);

    // The resumed run over the full source: the six tables the interrupted run never reached are
    // incomplete, so it copies them too; `events` is complete and skipped, and its rows stay in
    // the manifest's total.
    let resumed = StubSource::new(source_rows());
    let mut out = Vec::new();
    migrate::migrate_with(&resumed, &target, &options.target, &options, &mut out)
        .await
        .expect("the resumed run succeeds");

    let text = output_text(out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        20,
        "a resume line, fifteen progress lines and the four closing lines"
    );
    assert_eq!(
        lines[0], "Resuming invite_codes from 1/3 rows, after redacted",
        "the resumed cursor is redacted on the resume line too"
    );
    assert_eq!(lines[1], "invite_codes: 3/3 rows, after redacted");
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("invite_codes: "))
            .count(),
        1,
        "the batches writing the second and third codes print nothing"
    );
    assert!(
        !text.contains(hex::encode(invite(1).code.as_bytes()).as_str()),
        "the cursor the run resumed from reached the output"
    );
    assert!(
        !text.contains("code-"),
        "no invite code, and no prefix of one, reached the output"
    );
    assert!(
        lines[16].starts_with("Migrated 23 rows in "),
        "{}",
        lines[16]
    );
    assert!(
        lines[17].starts_with("Events throughput: "),
        "{}",
        lines[17]
    );
    assert!(lines[18].starts_with("Store: "), "{}", lines[18]);
    assert_eq!(
        lines[19], "Migration total: 27 rows (23 this run)",
        "the total includes events' 3 rows, which this run never visited"
    );
    assert_eq!(
        manifest(directory.path())["tables"]["invite_codes"]["after"],
        hex::encode(invite(3).code.as_bytes()),
        "the manifest still records the real cursor after the resumed run"
    );
}

// ---------------------------------------------------------------------------------------
// AC3: resume.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn an_interrupted_run_resumes_to_the_clean_run_manifest() {
    // The clean run over source S at --batch-size 1.
    let clean_directory = tempfile::tempdir().expect("a temporary directory");
    let clean_target = LmdbBackend::open(clean_directory.path())
        .await
        .expect("the store opens");
    let clean_options = options(clean_directory.path(), 1);
    migrate::migrate_with(
        &StubSource::new(source_rows()),
        &clean_target,
        &clean_options.target,
        &clean_options,
        &mut Vec::new(),
    )
    .await
    .expect("the clean run succeeds");
    let clean = manifest_bytes(clean_directory.path());

    // The interrupted run: the second read_batch answers Err.
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let options = options(directory.path(), 1);
    let failing = StubSource::failing_at(source_rows(), 1);
    let error = migrate::migrate_with(
        &failing,
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("the second read fails");
    assert!(
        matches!(error, nostream_cli::CliError::MigrateResumable(_)),
        "a failed copy during migration produces the resumable failure variant"
    );
    assert_eq!(
        error.to_string(),
        "dvm_jobs: invalid argument: the stub's read failed"
    );

    let interrupted = manifest(directory.path());
    let dvm = &interrupted["tables"]["dvm_jobs"];
    assert_eq!(dvm["rows"], 1);
    assert_eq!(dvm["complete"], false);
    let first_key = dvm_job(1).id.as_bytes().to_vec();
    assert_eq!(dvm["after"], hex::encode(&first_key));

    // The healthy source over the same target, at --batch-size 1 too.
    let resumed = StubSource::new(source_rows());
    let mut out = Vec::new();
    let output = migrate::migrate_with(&resumed, &target, &options.target, &options, &mut out)
        .await
        .expect("the resumed run succeeds");
    let calls = resumed.calls();

    // 1. The run measured the resume rather than restarting the table.
    assert_eq!(calls[0].0, MigratedTable::DvmJobs);
    assert_eq!(
        calls[0].1,
        Some(first_key),
        "the first call resumes at the manifest's cursor"
    );
    // 2. The cursor advances per batch.
    assert_eq!(calls[1].0, MigratedTable::DvmJobs);
    assert_eq!(calls[1].1, Some(dvm_job(2).id.as_bytes().to_vec()));

    // 3. The resumed run lands on the clean run's manifest, byte for byte.
    assert_eq!(output.exit_code, 0);
    assert_eq!(manifest_bytes(directory.path()), clean);

    // 4. The resumed run says which table it continues and from which cursor, and prints the
    // manifest's total beside its own.
    let text = output_text(out);
    let resuming: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("Resuming "))
        .collect();
    assert_eq!(resuming.len(), 1, "one table records progress");
    assert_eq!(
        resuming[0],
        format!(
            "Resuming dvm_jobs from 1/3 rows, after {}",
            hex::encode(dvm_job(1).id.as_bytes())
        ),
        "the resume line names the table, its counts and the cursor it continues from"
    );
    assert_eq!(
        text.lines().next(),
        Some(resuming[0]),
        "the resume line comes before the first batch's"
    );
    assert_eq!(
        text.lines().last(),
        Some("Migration total: 30 rows (29 this run)"),
        "the total is the manifest's, beside this run's, and ends the stream"
    );
}

// ---------------------------------------------------------------------------------------
// AC4: one changed column moves only its table's checksum.
// ---------------------------------------------------------------------------------------

/// Copies `rows` into a fresh store and answers its manifest.
async fn manifest_of(rows: Vec<MigrationRow>) -> Value {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let options = options(directory.path(), 1_000);
    migrate::migrate_with(
        &StubSource::new(rows),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect("the copy succeeds");
    manifest(directory.path())
}

#[tokio::test]
async fn one_changed_source_row_changes_only_its_table_checksum() {
    let clean = manifest_of(source_rows()).await;

    let mut richer = source_rows();
    for row in &mut richer {
        if let MigrationRow::User(migrated) = row
            && migrated.user.pubkey == user(1).user.pubkey
        {
            migrated.user.balance = 999;
        }
    }
    let balance = manifest_of(richer).await;

    let mut accepted = source_rows();
    for row in &mut accepted {
        if let MigrationRow::User(migrated) = row
            && migrated.user.pubkey == user(1).user.pubkey
        {
            migrated.tos_accepted_at = Some(at(7));
        }
    }
    let tos = manifest_of(accepted).await;

    for variant in [&balance, &tos] {
        assert_eq!(
            variant["tables"]["users"]["rows"],
            clean["tables"]["users"]["rows"]
        );
        assert_ne!(
            variant["tables"]["users"]["checksum"],
            clean["tables"]["users"]["checksum"]
        );
        for table in MigratedTable::ALL {
            if table == MigratedTable::Users {
                continue;
            }
            assert_eq!(
                variant["tables"][table.name()]["checksum"],
                clean["tables"][table.name()]["checksum"],
                "{} is unchanged",
                table.name()
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// AC5: verify pages the whole table.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn verify_accepts_the_runs_own_target_and_rejects_a_changed_row() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let rows: Vec<MigrationRow> = (1..=5)
        .map(|seed| MigrationRow::Event(event_record(seed, "hello")))
        .collect();
    // Five events at --batch-size 2 is three pages, so a verify that reads one page sees two.
    let options = options(directory.path(), 2);
    migrate::migrate_with(
        &StubSource::new(rows),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect("the copy succeeds");

    let before = target
        .map_usage()
        .await
        .expect("the usage reads")
        .used_bytes;
    let mut out = Vec::new();
    let output = migrate::verify_with(&target, &options.target, &options, &mut out)
        .await
        .expect("the verify runs");
    assert_eq!(output.exit_code, 0);
    assert!(output_text(out).contains("Verified 10 tables"));

    // A same-length content change under the same key: the count cannot move.
    let mut changed = event_record(1, "hello");
    changed.event.content = "jello".to_owned();
    target
        .write_batch(&[MigrationRow::Event(changed)])
        .await
        .expect("the changed row is written");

    let mut out = Vec::new();
    let output = migrate::verify_with(&target, &options.target, &options, &mut out)
        .await
        .expect("the verify runs");
    assert_eq!(output.exit_code, 1);
    let text = output_text(out);
    let line = text
        .lines()
        .find(|line| line.starts_with("[events] checksum mismatch (manifest "))
        .unwrap_or_else(|| panic!("a checksum line is printed, got:\n{text}"));
    let body = line
        .strip_prefix("[events] checksum mismatch (manifest ")
        .expect("the line's prefix")
        .trim_end_matches(')');
    let (manifest_hex, target_hex) = body.split_once(", target ").expect("both checksums");
    assert_eq!(manifest_hex.len(), 64, "the manifest's checksum: {line}");
    assert_eq!(target_hex.len(), 64, "the target's checksum: {line}");

    assert_eq!(
        target
            .map_usage()
            .await
            .expect("the usage reads")
            .used_bytes,
        before,
        "verify wrote nothing to the store"
    );
}

// ---------------------------------------------------------------------------------------
// A source page that ends early is recorded as the source's count and refused by verify.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_short_page_from_the_source_is_refused_by_verify() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    // Three events in the source, of which the events table's first page serves one while more
    // remain: the page is short, so the copy marks the table complete at one row.
    let source = StubSource::short(source_rows(), MigratedTable::Events, 1);
    let options = options(directory.path(), 1_000);

    let mut out = Vec::new();
    let output = migrate::migrate_with(&source, &target, &options.target, &options, &mut out)
        .await
        .expect("the copy runs");
    assert_eq!(output.exit_code, 0, "the copy does not refuse a short read");

    let written = manifest(directory.path());
    let events = &written["tables"][MigratedTable::Events.name()];
    assert_eq!(events["rows"], 1, "the short page is what was written");
    assert_eq!(
        events["source_rows"], 3,
        "the source's own count is recorded"
    );
    assert_eq!(events["complete"], true, "the short page ends the table");
    for table in MigratedTable::ALL {
        if table == MigratedTable::Events {
            continue;
        }
        let entry = &written["tables"][table.name()];
        assert_eq!(entry["source_rows"], 3, "{} source rows", table.name());
        assert_eq!(entry["rows"], 3, "{} rows", table.name());
    }
    assert_eq!(
        source.counts(),
        MigratedTable::ALL.to_vec(),
        "the source was asked its count once per table, in the copy's order"
    );

    let mut out = Vec::new();
    let output = migrate::verify_with(&target, &options.target, &options, &mut out)
        .await
        .expect("the verify runs");
    assert_eq!(output.exit_code, 1, "the short copy does not verify");
    assert_eq!(
        output_text(out),
        "[events] source 3 rows, target 1 rows\n",
        "the store matches its manifest, and the source count is what fails"
    );
}

// ---------------------------------------------------------------------------------------
// AC6: no manifest.
// ---------------------------------------------------------------------------------------

/// The directory's entries with their kind, sorted by name: what a verify must leave as it found
/// it.
fn entries(path: &std::path::Path) -> Vec<(String, bool)> {
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(path)
        .expect("the directory reads")
        .map(|entry| {
            let entry = entry.expect("an entry reads");
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.file_type().expect("the entry's type").is_dir(),
            )
        })
        .collect();
    entries.sort();
    entries
}

/// Every entry below `path`, recursively, with its relative path and bytes; a directory is
/// recorded with no bytes so added or removed directories show up too. Sorting the map by path
/// makes the snapshots deterministic, and descending into `lmdb/` catches a refusal that adds or
/// rewrites a store file. `lmdb/lock.mdb` is left out: LMDB's read-only open is allowed to
/// recreate or update that lock file, as ADR 0011 records.
fn tree_snapshot(path: &std::path::Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    fn walk(
        base: &std::path::Path,
        directory: &std::path::Path,
        out: &mut BTreeMap<std::path::PathBuf, Vec<u8>>,
    ) {
        for entry in std::fs::read_dir(directory).expect("the directory reads") {
            let entry = entry.expect("an entry reads");
            let path = entry.path();
            let relative = path
                .strip_prefix(base)
                .expect("the entry is under the snapshot root")
                .to_path_buf();
            if relative == std::path::Path::new("lmdb").join("lock.mdb") {
                continue;
            }
            let file_type = entry.file_type().expect("the entry's type");
            if file_type.is_dir() {
                out.insert(relative, Vec::new());
                walk(base, &path, out);
            } else if file_type.is_file() {
                out.insert(relative, std::fs::read(&path).expect("the file reads"));
            } else {
                out.insert(relative, format!("special:{file_type:?}").into_bytes());
            }
        }
    }

    let mut snapshot = BTreeMap::new();
    walk(path, path, &mut snapshot);
    snapshot
}

// `run` builds a runtime of its own, so this test cannot be a `#[tokio::test]`: the async half
// is driven by a runtime this test owns, and the two `run` calls happen outside any `block_on`.
#[test]
fn verify_creates_nothing_and_rejects_a_target_with_no_store_or_no_manifest() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test runtime builds");
    let directory = tempfile::tempdir().expect("a temporary directory");

    // Half one: a target with no store. The listing is the same afterwards.
    let before = entries(directory.path());
    let mut out = Vec::new();
    let output = migrate::run(
        MigrateOptions {
            verify: true,
            ..options(directory.path(), 1_000)
        },
        &mut out,
    )
    .expect("a missing store is an answer, not a failure");
    assert_eq!(output.exit_code, 1);
    let text = output_text(out);
    assert!(text.contains("No store at"), "got: {text}");
    assert!(
        text.contains(&directory.path().join("lmdb").display().to_string()),
        "the line names the store it looked for: {text}"
    );
    assert_eq!(entries(directory.path()), before, "verify created nothing");

    // Half two: a store a copy filled, and whose manifest has since been removed.
    let copy = options(directory.path(), 1_000);
    let (usage, counts) = runtime.block_on(async {
        let target = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        migrate::migrate_with(
            &StubSource::new(source_rows()),
            &target,
            &copy.target,
            &copy,
            &mut Vec::new(),
        )
        .await
        .expect("the copy succeeds");
        let usage = target
            .map_usage()
            .await
            .expect("the usage reads")
            .used_bytes;
        let mut counts = Vec::new();
        for table in MigratedTable::ALL {
            counts.push(scan_all(&target, table).await.len());
        }
        (usage, counts)
    });
    std::fs::remove_file(directory.path().join("migration-manifest.json"))
        .expect("the manifest is removed");

    let mut out = Vec::new();
    let output = migrate::run(
        MigrateOptions {
            verify: true,
            ..options(directory.path(), 1_000)
        },
        &mut out,
    )
    .expect("a missing manifest is an answer, not a failure");
    assert_eq!(output.exit_code, 1);
    let text = output_text(out);
    assert!(text.contains("No manifest at"), "got: {text}");
    assert!(
        text.contains(
            &directory
                .path()
                .join("migration-manifest.json")
                .display()
                .to_string()
        ),
        "the line names the manifest it looked for: {text}"
    );

    runtime.block_on(async {
        let reopened = LmdbBackend::open(directory.path())
            .await
            .expect("the store reopens");
        for (table, count) in MigratedTable::ALL.iter().zip(counts) {
            assert_eq!(
                scan_all(&reopened, *table).await.len(),
                count,
                "{} is unchanged",
                table.name()
            );
        }
        assert_eq!(
            reopened
                .map_usage()
                .await
                .expect("the usage reads")
                .used_bytes,
            usage,
            "the store's bytes are unchanged"
        );
    });
}

// ---------------------------------------------------------------------------------------
// A source that cannot answer its count stops the copy before the first page.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_failing_source_count_stops_the_copy() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let usage = target
        .map_usage()
        .await
        .expect("the usage reads")
        .used_bytes;
    // `dvm_jobs` is the first table, so a count that fails there leaves every later table
    // untouched.
    let source = StubSource::failing_count(source_rows(), MigratedTable::DvmJobs);
    let options = options(directory.path(), 1_000);

    let error = migrate::migrate_with(&source, &target, &options.target, &options, &mut Vec::new())
        .await
        .expect_err("a failed count stops the copy");
    assert!(
        matches!(error, nostream_cli::CliError::MigrateResumable(_)),
        "a failed count is resumable like a failed read"
    );
    assert!(
        error.to_string().contains(MigratedTable::DvmJobs.name()),
        "the failure names the table: {error}"
    );
    assert_eq!(
        source.calls().len(),
        0,
        "the count is asked before the table's first page"
    );
    assert_eq!(
        target
            .map_usage()
            .await
            .expect("the usage reads")
            .used_bytes,
        usage,
        "nothing was written to the store"
    );
}

// ---------------------------------------------------------------------------------------
// AC17: a crash between the first batch's commit and its manifest write.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_crash_between_the_first_batch_and_the_manifest_write_resumes_to_the_clean_manifest() {
    let table = MigratedTable::ALL[0];

    // The uninterrupted run: the manifest and the counts a resume has to land on.
    let clean = tempfile::tempdir().expect("a temporary directory");
    let clean_store = LmdbBackend::open(clean.path())
        .await
        .expect("the store opens");
    let clean_options = options(clean.path(), 1_000);
    migrate::migrate_with(
        &StubSource::new(source_rows()),
        &clean_store,
        &clean_options.target,
        &clean_options,
        &mut Vec::new(),
    )
    .await
    .expect("the clean copy succeeds");
    let clean_manifest = manifest_bytes(clean.path());
    let mut clean_counts = Vec::new();
    for table in MigratedTable::ALL {
        clean_counts.push(scan_all(&clean_store, table).await.len());
    }
    drop(clean_store);

    // The crash state, reproduced rather than killed: the fresh manifest R6 writes before its
    // first batch, then that batch's rows, and nothing else. A source that fails on its first
    // read leaves exactly that manifest behind, and its entries are asserted below.
    let crashed = tempfile::tempdir().expect("a temporary directory");
    let store = LmdbBackend::open(crashed.path())
        .await
        .expect("the store opens");
    let options = options(crashed.path(), 1_000);
    let error = migrate::migrate_with(
        &StubSource::failing_at(source_rows(), 0),
        &store,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("the first read fails");
    assert!(
        matches!(error, nostream_cli::CliError::MigrateResumable(_)),
        "a source failure during copy produces the resumable failure variant"
    );

    let fresh = manifest_bytes(crashed.path());
    let fresh: Value = serde_json::from_slice(&fresh).expect("the fresh manifest is json");
    assert_eq!(fresh["format"], 4);
    assert_eq!(
        fresh["not_migrated"],
        json!(["event_tags", "user_subscriptions"])
    );
    let tables = fresh["tables"].as_object().expect("the tables object");
    assert_eq!(tables.len(), 10, "one entry per table");
    for entry in tables.values() {
        assert_eq!(entry["rows"], 0);
        assert_eq!(entry["checksum"], "0".repeat(64));
        assert_eq!(entry["after"], "");
        assert_eq!(entry["complete"], false);
    }

    let source = StubSource::new(source_rows());
    let first = MigrationSource::read_batch(&source, table, None, 200)
        .await
        .expect("the first batch reads");
    assert!(!first.is_empty(), "the first table has rows");
    store
        .write_batch(&first)
        .await
        .expect("the first batch is stored");

    // The resume replays that batch from the fresh manifest's own cursor.
    let resumed = StubSource::new(source_rows());
    let output =
        migrate::migrate_with(&resumed, &store, &options.target, &options, &mut Vec::new())
            .await
            .expect("the resume succeeds");
    assert_eq!(output.exit_code, 0);
    assert_eq!(
        resumed.calls().first(),
        Some(&(table, None)),
        "the resume starts at the fresh manifest's empty cursor"
    );
    for (table, count) in MigratedTable::ALL.iter().zip(clean_counts) {
        assert_eq!(
            scan_all(&store, *table).await.len(),
            count,
            "{} count",
            table.name()
        );
    }
    assert_eq!(
        manifest_bytes(crashed.path()),
        clean_manifest,
        "the resume lands on the uninterrupted run's manifest"
    );
}

// ---------------------------------------------------------------------------------------
// AC7: the run's own measurement.
// ---------------------------------------------------------------------------------------

/// One event whose id is its index, so a thousand of them are a thousand keys in key order.
fn indexed_event(index: u64) -> MigrationRow {
    let mut record = event_record(1, "hello");
    let mut id = [0u8; 32];
    id[..8].copy_from_slice(&index.to_be_bytes());
    record.event.id = EventId::from_byte_array(id);
    MigrationRow::Event(record)
}

/// The closing block, parsed: the three lines the run has always printed plus the migration's
/// total. Read from the end of the stream, so the progress lines before them do not have to be
/// counted, and a line landing after the total fails the last line's shape.
fn summary(text: &str) -> (u64, u64, u64, String) {
    let mut lines = text.lines().rev();
    let fourth = lines.next().expect("the migration total line");
    let third = lines.next().expect("the store line");
    let second = lines.next().expect("the throughput line");
    let first = lines.next().expect("the rows line");

    let (rows_text, rest) = first
        .strip_prefix("Migrated ")
        .and_then(|rest| rest.split_once(" rows in "))
        .expect("the rows line's shape");
    let ms_text = rest.strip_suffix(" ms").expect("the milliseconds");
    let rate_text = second
        .strip_prefix("Events throughput: ")
        .and_then(|rest| rest.strip_suffix(" events/s"))
        .expect("the throughput line's shape");
    let store = third
        .strip_prefix("Store: ")
        .expect("the store line's shape")
        .to_owned();
    let (migrated_text, this_run_text) = fourth
        .strip_prefix("Migration total: ")
        .and_then(|rest| rest.split_once(" rows ("))
        .and_then(|(migrated, rest)| {
            rest.strip_suffix(" this run)")
                .map(|this_run| (migrated, this_run))
        })
        .expect("the migration total line's shape");

    let rows: u64 = rows_text.parse().expect("a row count");
    let _migrated: u64 = migrated_text.parse().expect("the migration's total");
    assert_eq!(
        this_run_text.parse::<u64>().expect("this run's count"),
        rows,
        "the total line's own count is the rows line's"
    );

    (
        rows,
        ms_text.parse().expect("a millisecond count"),
        rate_text.parse().expect("a rate"),
        store,
    )
}

/// A target that sleeps inside every batch it writes, so the run has work its own clock cannot
/// miss: five batches of 200 rows pay at least 100 ms.
struct SleepingTarget {
    inner: LmdbBackend,
}

impl MigrationTarget for SleepingTarget {
    fn write_batch<'a>(&'a self, rows: &'a [MigrationRow]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            MigrationTarget::write_batch(&self.inner, rows).await
        })
    }

    fn scan_batch<'a>(
        &'a self,
        table: MigratedTable,
        after: Option<&'a [u8]>,
        limit: usize,
    ) -> StorageFuture<'a, Vec<MigrationRow>> {
        MigrationTarget::scan_batch(&self.inner, table, after, limit)
    }
}

#[tokio::test]
async fn the_run_prints_a_rate_consistent_with_its_own_events_and_milliseconds() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let store = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let target = SleepingTarget { inner: store };
    // 1 000 events at --batch-size 200 is five full batches plus the closing short read, and the
    // target sleeps 20 ms in each, so the copy cannot finish in less than 100 ms.
    let rows: Vec<MigrationRow> = (0..1_000).map(indexed_event).collect();
    let options = options(directory.path(), 200);

    let mut out = Vec::new();
    migrate::migrate_with(
        &StubSource::new(rows),
        &target,
        &options.target,
        &options,
        &mut out,
    )
    .await
    .expect("the copy succeeds");
    let (rows, ms, rate, store) = summary(&output_text(out));
    assert_eq!(
        store,
        std::fs::canonicalize(directory.path().join("lmdb"))
            .expect("the store exists")
            .display()
            .to_string(),
        "the summary names the canonical store the copy landed in"
    );

    assert_eq!(rows, 1_000);
    assert!(
        ms >= 100,
        "the run's clock includes the 100 ms the target slept: printed {ms} ms"
    );
    assert_eq!(
        rate,
        1_000 * 1_000 / ms.max(1),
        "the rate is the printed numbers'"
    );
    assert!(rate > 0);
}

// ---------------------------------------------------------------------------------------
// AC8: a migrated event keeps what the traits would lose.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_migrated_event_keeps_first_seen_deduplication_and_its_deleted_state() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    let mut live = event_record(1, "live");
    live.first_seen = Some(instant("2020-01-01T00:00:00Z"));
    live.remote_address = Some("203.0.113.7".parse().expect("a fixture address"));
    live.event_deduplication = Some(vec![json!("abc")]);
    live.expires_at = Some(1_893_456_000);

    let mut deleted = event_record(2, "deleted");
    deleted.deleted_at = Some(at(500));

    let mut expired = event_record(3, "expired");
    expired.expires_at = Some(1_577_836_800);

    let rows = vec![
        MigrationRow::Event(live.clone()),
        MigrationRow::Event(deleted.clone()),
        MigrationRow::Event(expired.clone()),
    ];
    migrate::migrate_with(
        &StubSource::new(rows.clone()),
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect("the copy succeeds");

    assert_eq!(
        scan_all(&target, MigratedTable::Events).await,
        rows_of(&rows, MigratedTable::Events)
    );

    // The criterion's split is the store's own: `lmdb/events.rs:775-807` builds a filter page with
    // `live: false`, so a soft-deleted or expired row is readable by filter, and
    // `count_by_filters` is the read that applies the live predicate (ADR 0011 D4, pinned by
    // `parity_lmdb::a_soft_deleted_event_is_readable_by_filter_and_excluded_from_count`). The
    // count is the half that proves B and C are stored *and* marked.
    //
    // A copy that read its **source** through `find_by_filters` would lose B and C instead: the
    // Postgres composer adds `deleted_at IS NULL AND (expires_at IS NULL OR expires_at > $now)`
    // (`postgres/sql.rs:265`), which is why the seam's reader has no filter at all.
    let filters = [Filter {
        limit: Some(10),
        ..Filter::default()
    }];
    let read = collect_records(
        EventRepository::find_by_filters(&target, &filters)
            .await
            .expect("the filter read opens"),
    )
    .await
    .expect("the filter read drains");
    assert_eq!(read.len(), 3, "every stored row reads back by filter");
    let live_read = read
        .iter()
        .find(|record| record.event.id == live.event.id)
        .expect("the live row reads back");
    assert_eq!(live_read.first_seen, live.first_seen);
    assert_eq!(live_read.remote_address, live.remote_address);
    assert_eq!(live_read.event_deduplication, live.event_deduplication);
    assert_eq!(live_read.expires_at, live.expires_at);
    let deleted_read = read
        .iter()
        .find(|record| record.event.id == deleted.event.id)
        .expect("the soft-deleted row reads back");
    assert_eq!(deleted_read.deleted_at, deleted.deleted_at);
    let expired_read = read
        .iter()
        .find(|record| record.event.id == expired.event.id)
        .expect("the expired row reads back");
    assert_eq!(expired_read.expires_at, expired.expires_at);
    assert_eq!(
        EventRepository::count_by_filters(&target, &filters)
            .await
            .expect("the count runs"),
        1,
        "the live predicate holds for the count, so only the live row is counted"
    );

    // Both tail indexes are stated separately: a value-only copy passes every read above.
    let deleted_at = deleted.deleted_at.expect("the fixture is deleted");
    assert_eq!(
        database_keys(&target, "events_deleted"),
        vec![time_key(deleted_at.timestamp(), deleted.event.id)],
        "one entry, keyed by the deleted instant in whole seconds"
    );

    let mut expiring = database_keys(&target, "events_expiring");
    let mut expected = vec![
        time_key(
            live.expires_at.expect("the live row expires"),
            live.event.id,
        ),
        time_key(
            expired.expires_at.expect("the expired row expires"),
            expired.event.id,
        ),
    ];
    expiring.sort();
    expected.sort();
    assert_eq!(expiring, expected);
}

// ---------------------------------------------------------------------------------------
// AC9: a refused row stops the run.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_refused_row_stops_the_run_and_keeps_the_resume_point() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    /// A tag whose key is past LMDB's 511-byte bound: `2 + 601 + 8 + 32` bytes.
    fn refused(seed: u8) -> EventRecord {
        let mut record = event_record(seed, "refused");
        record.event.tags = vec![vec!["t".to_owned(), "a".repeat(600)]];
        record
    }

    let rows: Vec<MigrationRow> = (1..=2)
        .map(|seed| MigrationRow::Event(event_record(seed, "fine")))
        .chain(std::iter::once(MigrationRow::Event(refused(3))))
        .collect();
    // The refused row is in the second batch of two.
    let options = options(directory.path(), 2);
    let error = migrate::migrate_with(
        &StubSource::new(rows),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("the refused key fails the batch");
    assert!(
        matches!(error, nostream_cli::CliError::MigrateResumable(_)),
        "a refused row during copy produces the resumable failure variant"
    );
    assert!(
        error.to_string().starts_with("events: "),
        "the message names the table whose write failed, not a batch ordinal: {error}"
    );

    let written = manifest(directory.path());
    let events = &written["tables"]["events"];
    assert_eq!(events["complete"], false);
    assert_eq!(events["rows"], 2);
    assert_eq!(
        events["after"],
        hex::encode(event_record(2, "fine").event.id.as_bytes())
    );
    assert_eq!(
        scan_all(&target, MigratedTable::Events).await.len(),
        2,
        "the first batch is the store's content"
    );

    // The resume point is usable: a healthy source continues where the refused row stopped.
    let resumed = StubSource::new(vec![MigrationRow::Event(event_record(3, "fine"))]);
    let output = migrate::migrate_with(
        &resumed,
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect("the run resumes after the refusal");
    assert_eq!(output.exit_code, 0);
    assert_eq!(resumed.calls()[0].0, MigratedTable::Events);
    assert_eq!(
        resumed.calls()[0].1,
        Some(event_record(2, "fine").event.id.as_bytes().to_vec())
    );
}

// ---------------------------------------------------------------------------------------
// AC16: a target that already holds rows and carries no manifest.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_target_with_rows_and_no_manifest_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    // Three rows in one table, through the seam's own write, and no manifest anywhere.
    let seeded: Vec<MigrationRow> = (1..=3)
        .map(|seed| MigrationRow::Event(event_record(seed, "seeded")))
        .collect();
    assert_eq!(
        target.write_batch(&seeded).await.expect("the seed writes"),
        3
    );
    let manifest = directory.path().join("migration-manifest.json");
    assert!(!manifest.exists(), "the seed writes no manifest");

    let source = StubSource::new(source_rows());
    let error = migrate::migrate_with(
        &source,
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect_err("a target with rows and no manifest is refused");
    assert!(
        matches!(error, nostream_cli::CliError::Migrate(_)),
        "a migration failure is the variant `main` prints as `Migration failed:` and exits 1 for"
    );
    let message = error.to_string();
    assert!(message.contains("already holds rows"), "{message}");
    assert!(
        message.contains(&directory.path().display().to_string()),
        "the message names the target: {message}"
    );
    assert_eq!(source.calls().len(), 0, "nothing was read");
    assert_eq!(
        scan_all(&target, MigratedTable::Events).await.len(),
        3,
        "the seeded rows are untouched"
    );
    for table in MigratedTable::ALL {
        if table == MigratedTable::Events {
            continue;
        }
        assert_eq!(
            scan_all(&target, table).await.len(),
            0,
            "{} is untouched",
            table.name()
        );
    }
    assert!(!manifest.exists(), "no manifest was written");

    // The control: the same source into an empty directory proceeds.
    let empty = tempfile::tempdir().expect("a temporary directory");
    let clean = LmdbBackend::open(empty.path())
        .await
        .expect("the store opens");
    let output = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &clean,
        &options(empty.path(), 1_000).target,
        &options(empty.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect("an empty target proceeds");
    assert_eq!(output.exit_code, 0);
    assert!(
        empty.path().join("migration-manifest.json").exists(),
        "the control run wrote its manifest"
    );
}

// ---------------------------------------------------------------------------------------
// A manifest of another format, a batch of zero, and a verify with no store.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_manifest_of_another_format_is_refused_before_anything_is_written() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    std::fs::write(
        directory.path().join("migration-manifest.json"),
        br#"{"format":1,"not_migrated":[],"tables":{}}"#,
    )
    .expect("the fixture manifest is written");
    let usage = target
        .map_usage()
        .await
        .expect("the usage reads")
        .used_bytes;

    let source = StubSource::new(source_rows());
    let error = migrate::migrate_with(
        &source,
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect_err("format 1 is refused");
    let message = error.to_string();
    assert!(message.contains("migration-manifest.json"), "{message}");
    assert!(message.contains("format 1"), "{message}");
    assert!(message.contains("reads and writes 4"), "{message}");
    assert_eq!(source.calls().len(), 0, "nothing was read");
    assert_eq!(
        target
            .map_usage()
            .await
            .expect("the usage reads")
            .used_bytes,
        usage,
        "nothing was written"
    );

    let verify_options = options(directory.path(), 1_000);
    let error = migrate::verify_with(
        &target,
        &verify_options.target,
        &verify_options,
        &mut Vec::new(),
    )
    .await
    .expect_err("format 1 is refused by verify too");
    assert!(error.to_string().contains("format 1"), "{error}");
}

// An old manifest whose entries carry no `source_rows` must reach the format refusal rather
// than a serde `missing field` error that names no format.
#[tokio::test]
async fn an_old_manifest_without_a_source_count_is_refused_by_format() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let manifest = directory.path().join("migration-manifest.json");
    let mut tables = serde_json::Map::new();
    for table in MigratedTable::ALL {
        tables.insert(
            table.name().to_owned(),
            json!({"rows": 0, "checksum": "0".repeat(64), "after": "", "complete": false}),
        );
    }
    let fixture =
        json!({"format": 1, "not_migrated": MigratedTable::NOT_MIGRATED, "tables": tables});
    std::fs::write(
        &manifest,
        serde_json::to_vec(&fixture).expect("the fixture serialises"),
    )
    .expect("the fixture manifest is written");
    let usage = target
        .map_usage()
        .await
        .expect("the usage reads")
        .used_bytes;

    let source = StubSource::new(source_rows());
    let options = options(directory.path(), 1_000);
    let error = migrate::migrate_with(&source, &target, &options.target, &options, &mut Vec::new())
        .await
        .expect_err("format 1 is refused");
    assert!(
        matches!(error, nostream_cli::CliError::Migrate(_)),
        "the refusal is a migration error"
    );
    let message = error.to_string();
    assert!(message.contains("migration-manifest.json"), "{message}");
    assert!(message.contains("format 1"), "{message}");
    assert!(message.contains("reads and writes 4"), "{message}");
    assert!(
        !message.contains("source_rows"),
        "the refusal names the format, not a missing field: {message}"
    );
    assert_eq!(source.calls().len(), 0, "nothing was read");
    assert_eq!(source.counts().len(), 0, "nothing was counted");
    assert_eq!(
        target
            .map_usage()
            .await
            .expect("the usage reads")
            .used_bytes,
        usage,
        "nothing was written"
    );

    let error = migrate::verify_with(&target, &options.target, &options, &mut Vec::new())
        .await
        .expect_err("format 1 is refused by verify too");
    assert!(
        matches!(error, nostream_cli::CliError::Migrate(_)),
        "the refusal is a migration error"
    );
    let message = error.to_string();
    assert!(message.contains("format 1"), "{message}");
    assert!(message.contains("reads and writes 4"), "{message}");
}

#[tokio::test]
async fn a_format_3_manifest_from_a_pre_history_copy_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let manifest = directory.path().join("migration-manifest.json");
    std::fs::write(
        &manifest,
        br#"{"format":3,"not_migrated":["event_tags","user_subscriptions"],"tables":{}}"#,
    )
    .expect("the fixture manifest is written");
    let options = options(directory.path(), 1_000);
    let error = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("a format-3 copy predates settlement-history verification");
    let message = error.to_string();
    assert!(message.contains("format 3"), "{message}");
    assert!(message.contains("reads and writes 4"), "{message}");
    assert!(message.contains("fresh --target"), "{message}");
}

#[tokio::test]
async fn an_older_source_schema_is_refused_before_any_row_or_manifest_is_written() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let usage = target
        .map_usage()
        .await
        .expect("the usage reads")
        .used_bytes;
    let options = options(directory.path(), 1_000);
    let source = StubSource::outdated_schema(source_rows(), "peering_payments.settled_invoice_ids");
    let error = migrate::migrate_with(&source, &target, &options.target, &options, &mut Vec::new())
        .await
        .expect_err("a pre-settlement-history source is refused");
    assert!(
        matches!(error, nostream_cli::CliError::Migrate(_)),
        "a fresh target is not told to resume a manifest that was never written"
    );
    let message = error.to_string();
    assert!(message.contains("source schema is older"), "{message}");
    assert!(message.contains("settled_invoice_ids"), "{message}");
    assert!(
        message.contains("embedded Postgres migrations"),
        "{message}"
    );
    assert_eq!(source.calls().len(), 0, "nothing was read");
    assert_eq!(source.counts().len(), 0, "nothing was counted");
    assert_eq!(
        target
            .map_usage()
            .await
            .expect("the usage reads")
            .used_bytes,
        usage,
        "nothing was written"
    );
    assert!(
        !directory.path().join("migration-manifest.json").exists(),
        "no checkpoint was written"
    );
}

#[tokio::test]
async fn an_outdated_source_on_a_resumable_target_keeps_the_resume_hint_and_manifest() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let options = options(directory.path(), 2);
    let partial = migrate::migrate_with(
        &StubSource::failing_at(source_rows(), 1),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("the first run stops mid-copy");
    assert!(matches!(
        partial,
        nostream_cli::CliError::MigrateResumable(_)
    ));
    let before = manifest_bytes(directory.path());

    let source = StubSource::outdated_schema(source_rows(), "peering_payments.settled_invoice_ids");
    let error = migrate::migrate_with(&source, &target, &options.target, &options, &mut Vec::new())
        .await
        .expect_err("the outdated source is refused before resuming");
    assert!(
        matches!(error, nostream_cli::CliError::MigrateResumable(_)),
        "an existing checkpoint keeps the resume instruction"
    );
    let message = error.to_string();
    assert!(message.contains("settled_invoice_ids"), "{message}");
    assert_eq!(
        manifest_bytes(directory.path()),
        before,
        "the manifest records no progress for the refused run"
    );
    assert_eq!(source.calls().len(), 0, "nothing was read");
    assert_eq!(source.counts().len(), 0, "nothing was counted");
}

#[tokio::test]
async fn a_manifest_checksum_covers_settlement_history() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let options = options(directory.path(), 1_000);
    migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect("the copy succeeds");

    let copied = peering_payment(1);
    assert_eq!(
        copied.settled_invoice_ids,
        vec!["earlier-invoice-1", "settled-invoice-1"]
    );
    let tampered = MigrationRow::PeeringPayment(PeeringPayment {
        settled_invoice_ids: Vec::new(),
        ..copied
    });
    target
        .write_batch(&[tampered])
        .await
        .expect("the target row loses its history");

    let mut out = Vec::new();
    let output = migrate::verify_with(&target, &options.target, &options, &mut out)
        .await
        .expect("verify returns its failure output");
    assert_eq!(output.exit_code, 1);
    let text = output_text(out);
    assert!(
        text.contains("[peering_payments] checksum mismatch"),
        "losing settlement history must fail verification: {text}"
    );
}

#[tokio::test]
async fn a_format_2_manifest_is_refused_after_the_peering_payments_table_joined() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let manifest = directory.path().join("migration-manifest.json");
    std::fs::write(
        &manifest,
        br#"{"format":2,"not_migrated":["event_tags","user_subscriptions"],"tables":{}}"#,
    )
    .expect("the fixture manifest is written");
    let options = options(directory.path(), 1_000);
    let error = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("format 2 is refused");
    let message = error.to_string();
    assert!(message.contains("format 2"), "{message}");
    assert!(message.contains("reads and writes 4"), "{message}");
    assert!(message.contains("fresh --target"), "{message}");
}

// #1571: an older store missing the newer peering databases is refused by both --verify and a
// rerun against a completed manifest, naming every missing database and the writable-open
// prerequisite, without creating anything; a writable open with this build then makes verify
// pass.
#[tokio::test]
async fn verify_refuses_an_older_store_missing_newer_databases_with_the_upgrade_prerequisite() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    write_legacy_store_without_peering_databases(directory.path());
    write_manifest_fixture(directory.path(), true);
    let data_file = nostream_storage::backend::store_file(directory.path());
    let before_data = std::fs::read(&data_file).expect("the legacy data.mdb reads");
    let before_tree = tree_snapshot(directory.path());

    for verify in [true, false] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nostream-cli"));
        command
            .args(["migrate", "pg-to-lmdb", "--target"])
            .arg(directory.path());
        if verify {
            command.arg("--verify");
        }
        let output = command
            .env_clear()
            .output()
            .expect("the migration binary runs");

        assert_eq!(
            output.status.code(),
            Some(1),
            "verify = {verify}, stdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stderr.lines().count(),
            1,
            "the refusal is one line: {stderr:?}"
        );
        assert!(stderr.contains("Migration failed:"), "{stderr}");
        assert!(
            stderr.contains("peering_payments, peering_payments_by_status_period_end"),
            "the refusal names every missing database: {stderr}"
        );
        assert!(
            stderr.contains("Upgrade prerequisite"),
            "the refusal names the upgrade prerequisite: {stderr}"
        );
        assert!(
            stderr.contains("writable build") && stderr.contains("`LmdbBackend::open`"),
            "the prerequisite names the writable open: {stderr}"
        );
        assert!(
            stderr.contains("initialization-only writable open with the relay stopped"),
            "the prerequisite names an initialization-only open with the relay offline: {stderr}"
        );
        assert!(
            stderr.contains("not `nostreamd`") && stderr.contains("relay.restarted"),
            "the prerequisite refuses daemon startup and says why: {stderr}"
        );
        assert!(
            stderr.contains("not `--verify`"),
            "the prerequisite does not tell the operator to repeat verify: {stderr}"
        );
        assert!(
            stderr.contains("fresh --target"),
            "the refusal names the fresh-target alternative: {stderr}"
        );
        assert_eq!(
            std::fs::read(&data_file).expect("the data.mdb reads after refusal"),
            before_data,
            "verify = {verify} must not create named databases or mutate rows"
        );
        assert_eq!(
            tree_snapshot(directory.path()),
            before_tree,
            "verify = {verify} must create or rewrite no files other than lmdb/lock.mdb"
        );
    }

    // The prerequisite itself: a writable open creates the missing databases, and the same
    // manifest then verifies clean.
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the writable open creates the missing databases");
    let options = options(directory.path(), 1_000);
    let mut out = Vec::new();
    let output = migrate::verify_with(&target, &options.target, &options, &mut out)
        .await
        .expect("verify succeeds after the writable upgrade");
    assert_eq!(output.exit_code, 0);
    assert!(
        output_text(out).contains("Verified 10 tables, 0 rows"),
        "the upgraded store verifies clean"
    );
}

#[tokio::test]
async fn the_format_refusal_names_the_next_move() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let manifest = directory.path().join("migration-manifest.json");
    std::fs::write(&manifest, br#"{"format":1,"not_migrated":[],"tables":{}}"#)
        .expect("the fixture manifest is written");
    let options = options(directory.path(), 1_000);
    let expected = format!(
        "{}: manifest format 1 is not supported; this tool reads and writes 4; restart on a \
         fresh --target",
        manifest.display()
    );

    let error = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options.target,
        &options,
        &mut Vec::new(),
    )
    .await
    .expect_err("format 1 is refused");
    assert_eq!(error.to_string(), expected);

    let error = migrate::verify_with(&target, &options.target, &options, &mut Vec::new())
        .await
        .expect_err("format 1 is refused by verify too");
    assert_eq!(error.to_string(), expected);
}

#[tokio::test]
async fn a_manifest_that_does_not_name_the_ten_tables_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    // A store with three rows already in it: a partial manifest must not let a copy restart
    // every table at `rows: 0` over them, which is what R7's refusal exists to prevent.
    let seeded: Vec<MigrationRow> = (1..=3)
        .map(|seed| MigrationRow::Event(event_record(seed, "seeded")))
        .collect();
    assert_eq!(
        target.write_batch(&seeded).await.expect("the seed writes"),
        3
    );
    let manifest = directory.path().join("migration-manifest.json");

    std::fs::write(&manifest, br#"{"format":4,"not_migrated":[],"tables":{}}"#)
        .expect("the fixture manifest is written");
    let source = StubSource::new(source_rows());
    let error = migrate::migrate_with(
        &source,
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect_err("a manifest that names no tables is refused");
    let message = error.to_string();
    assert!(message.contains("ten tables"), "got: {message}");
    for table in MigratedTable::ALL {
        assert!(
            message.contains(table.name()),
            "the refusal names {}: {message}",
            table.name()
        );
    }
    assert_eq!(source.calls().len(), 0, "nothing was read");
    assert_eq!(
        scan_all(&target, MigratedTable::Events).await.len(),
        3,
        "the seeded rows are untouched"
    );

    // The ten tables, and a `not_migrated` that is not this tool's.
    let mut tables = serde_json::Map::new();
    for table in MigratedTable::ALL {
        tables.insert(
            table.name().to_owned(),
            json!({"rows": 0, "checksum": "0".repeat(64), "after": "", "complete": false}),
        );
    }
    let fixture = json!({"format": 4, "not_migrated": ["event_tags"], "tables": tables});
    std::fs::write(
        &manifest,
        serde_json::to_vec(&fixture).expect("the fixture serialises"),
    )
    .expect("the fixture manifest is written");
    let error = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect_err("the wrong not_migrated list is refused");
    assert!(error.to_string().contains("not_migrated"), "{error}");
    assert_eq!(
        scan_all(&target, MigratedTable::Events).await.len(),
        3,
        "the seeded rows are untouched"
    );

    // Ten names, one of them swapped for a name that is not a table. A check that counted the
    // entries would accept this, so the refusal has to be about which names they are.
    let mut tables = serde_json::Map::new();
    for table in MigratedTable::ALL.iter().skip(1) {
        tables.insert(
            table.name().to_owned(),
            json!({"rows": 0, "checksum": "0".repeat(64), "after": "", "complete": false}),
        );
    }
    tables.insert(
        "not_a_table".to_owned(),
        json!({"rows": 0, "checksum": "0".repeat(64), "after": "", "complete": false}),
    );
    let fixture =
        json!({"format": 4, "not_migrated": MigratedTable::NOT_MIGRATED, "tables": tables});
    std::fs::write(
        &manifest,
        serde_json::to_vec(&fixture).expect("the fixture serialises"),
    )
    .expect("the fixture manifest is written");
    let error = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect_err("one swapped name is refused even though the count is right");
    let message = error.to_string();
    assert!(message.contains("not_a_table"), "{message}");
    assert!(
        message.contains(MigratedTable::ALL[0].name()),
        "the refusal names the table that is missing: {message}"
    );
}

#[tokio::test]
async fn a_zero_batch_is_refused_instead_of_looping() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    let zero = options(directory.path(), 0);
    let source = StubSource::new(source_rows());
    let error = migrate::migrate_with(&source, &target, &zero.target, &zero, &mut Vec::new())
        .await
        .expect_err("a batch of zero is refused");
    assert!(error.to_string().contains("--batch-size"), "{error}");
    assert_eq!(source.calls().len(), 0, "nothing was read");

    let error = migrate::verify_with(&target, &zero.target, &zero, &mut Vec::new())
        .await
        .expect_err("a batch of zero is refused by verify too");
    assert!(error.to_string().contains("--batch-size"), "{error}");
}

#[test]
fn verify_refuses_a_manifest_without_a_store_instead_of_creating_one() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    write_manifest_fixture(directory.path(), true);
    let store = directory.path().join("lmdb");

    for verify in [true, false] {
        let mut out = Vec::new();
        let output = migrate::run(
            MigrateOptions {
                verify,
                ..options(directory.path(), 1_000)
            },
            &mut out,
        )
        .expect("a missing store is an answer, not a failure");
        assert_eq!(output.exit_code, 1);
        let text = output_text(out);
        assert!(text.contains("No store at"), "{text}");
        assert!(
            text.contains(&store.display().to_string()),
            "the line names the store: {text}"
        );
        assert!(
            !store.exists(),
            "verify created no store (verify = {verify})"
        );
    }
}

// ---------------------------------------------------------------------------------------
// The seam's index writes, asserted where the store keeps them.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_migrated_replaceable_event_writes_the_pointer_its_kind_index_is_keyed_by() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    let mut record = event_record(7, "the first value");
    record.event.kind = Kind(10000);
    // A stored, empty deduplication list: the author and kind alone, with no `d` element.
    record.event_deduplication = Some(Vec::new());
    target
        .write_batch(&[MigrationRow::Event(record.clone())])
        .await
        .expect("the event writes");

    let entries = database_entries(&target, "replaceable");
    assert_eq!(entries.len(), 1, "one pointer for the author and kind");
    let (key, value) = &entries[0];
    assert_eq!(
        value.as_slice(),
        record.event.id.as_bytes(),
        "the pointer carries the event id"
    );
    assert_eq!(
        key.len(),
        36,
        "pubkey ++ kind, with no deduplication element"
    );
    assert_eq!(&key[..32], record.event.pubkey.as_bytes());

    // A second event of the same author and kind replaces the pointer at the same key, so the
    // key is the author and kind rather than the id.
    let mut second = record.clone();
    second.event.id = event_id(9);
    target
        .write_batch(&[MigrationRow::Event(second.clone())])
        .await
        .expect("the replacement writes");
    let entries = database_entries(&target, "replaceable");
    assert_eq!(entries.len(), 1, "one pointer per author and kind");
    assert_eq!(entries[0].0, *key, "the same key");
    assert_eq!(entries[0].1.as_slice(), second.event.id.as_bytes());
}

#[tokio::test]
async fn a_migrated_delivery_without_an_outbox_id_stores_no_outbox_pointer() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    let mut orphan = delivery_log(1);
    orphan.outbox_id = None;
    let linked = delivery_log(2);
    target
        .write_batch(&[
            MigrationRow::DeliveryLogEntry(orphan.clone()),
            MigrationRow::DeliveryLogEntry(linked.clone()),
        ])
        .await
        .expect("the rows write");

    let rows = scan_all(&target, MigratedTable::NotificationDeliveryLog).await;
    let stored = rows
        .iter()
        .find_map(|row| match row {
            MigrationRow::DeliveryLogEntry(entry) if entry.id == orphan.id => Some(entry),
            _ => None,
        })
        .expect("the row without an outbox id is stored");
    assert_eq!(stored.outbox_id, None, "the NULL outbox id survives");
    assert_eq!(stored.event_type, orphan.event_type);

    let pointers = database_entries(&target, "delivery_log_by_outbox");
    assert_eq!(pointers.len(), 1, "only the row with an outbox id has one");
    assert!(
        pointers[0]
            .0
            .windows(linked.id.len())
            .any(|window| window == linked.id.as_bytes()),
        "the pointer names the linked row"
    );
}

#[tokio::test]
async fn a_migrated_job_writes_the_status_index_its_finder_reads() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    // Same `created_at`, one status apart, so the keys can differ only in the status.
    let mut submitted = dvm_job(3);
    submitted.status = DvmJobStatus::Submitted;
    submitted.created_at = at(5);
    let mut completed = dvm_job(4);
    completed.created_at = at(5);
    for job in [&submitted, &completed] {
        target
            .write_batch(&[MigrationRow::DvmJob(job.clone())])
            .await
            .expect("the job writes");
    }

    let entries = database_entries(&target, "dvm_jobs_by_status_created_at");
    assert_eq!(entries.len(), 2, "one pointer per job");
    let pointer_for = |job: &DvmJob| {
        entries
            .iter()
            .find(|(key, _)| key.ends_with(job.id.as_bytes()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .expect("a pointer for the job")
    };
    for job in [&submitted, &completed] {
        let (_, value) = pointer_for(job);
        assert!(value.is_empty(), "a status pointer carries no value");
    }

    // Both jobs have the same `created_at`, so the bytes before the id are the status: they
    // differ, and the finder's status prefix is what the writer put there.
    let submitted_prefix = {
        let (key, _) = pointer_for(&submitted);
        key[..key.len() - 32].to_vec()
    };
    let completed_prefix = {
        let (key, _) = pointer_for(&completed);
        key[..key.len() - 32].to_vec()
    };
    assert_ne!(
        submitted_prefix, completed_prefix,
        "the status leads the key, after the timestamp part"
    );
}

// ---------------------------------------------------------------------------------------
// AC18: a manifest that records progress over a missing store.
// ---------------------------------------------------------------------------------------

// The first half needs the binary's stderr and `run` builds a runtime of its own, so this is a
// plain test with a runtime it owns.
#[test]
fn a_manifest_that_records_progress_over_a_missing_store_is_refused() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test runtime builds");

    // Half one: a copy at --batch-size 2 that stops after its first batch, then its store gone.
    let partial = tempfile::tempdir().expect("a temporary directory");
    let partial_options = options(partial.path(), 2);
    let error = runtime.block_on(async {
        let target = LmdbBackend::open(partial.path())
            .await
            .expect("the store opens");
        migrate::migrate_with(
            &StubSource::failing_at(source_rows(), 1),
            &target,
            &partial_options.target,
            &partial_options,
            &mut Vec::new(),
        )
        .await
    });
    assert!(
        matches!(error, Err(nostream_cli::CliError::MigrateResumable(_))),
        "the stub fails the second read_batch"
    );
    let manifest: Value = serde_json::from_slice(&manifest_bytes(partial.path()))
        .expect("the partial run's manifest parses");
    let dvm = &manifest["tables"]["dvm_jobs"];
    assert_eq!(dvm["rows"], 2, "the first batch is recorded");
    assert!(
        !dvm["after"].as_str().expect("a hex cursor").is_empty(),
        "and so is its cursor"
    );
    let store = partial.path().join("lmdb");
    std::fs::remove_dir_all(&store).expect("the store is removed");
    assert!(!store.exists());

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(partial.path())
        .args(["--batch-size", "2"])
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Migration failed:"), "got: {stderr}");
    assert!(
        stderr.contains(&store.display().to_string()),
        "the line names <target>/lmdb: {stderr}"
    );
    assert!(!store.exists(), "the refused run created nothing");
    assert!(
        stderr.contains("a fresh --target"),
        "the refusal names the remedy: {stderr}"
    );
    assert!(
        !stderr.contains("run the same command to resume"),
        "a refused resume target must not tell the operator to re-run the same command: {stderr}"
    );

    // Half two: the manifest R6 writes, with no progress in it, over an empty directory.
    let fresh = tempfile::tempdir().expect("a temporary directory");
    write_manifest_fixture(fresh.path(), false);
    let fresh_store = fresh.path().join("lmdb");

    // `run` takes the copy path rather than the guard: a source it cannot parse fails it, not a
    // store, and it creates nothing. The URL is unparsable so no dial is attempted.
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(fresh.path())
        .env_clear()
        .env("DB_URI", "not-a-url")
        .output()
        .expect("the binary runs");
    assert_eq!(
        output.status.code(),
        Some(1),
        "there is no database to read"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("No store"),
        "a zero-progress manifest is not refused: {stderr}"
    );
    assert!(
        !stderr.contains(&fresh_store.display().to_string()),
        "the failure is not about the store: {stderr}"
    );
    assert!(!fresh_store.exists());

    // And the copy that run would have driven completes over the same target.
    let copy = options(fresh.path(), 2);
    let (counts, complete) = runtime.block_on(async {
        let target = LmdbBackend::open(fresh.path())
            .await
            .expect("the store opens");
        let output = migrate::migrate_with(
            &StubSource::new(source_rows()),
            &target,
            &copy.target,
            &copy,
            &mut Vec::new(),
        )
        .await
        .expect("the copy succeeds");
        assert_eq!(output.exit_code, 0);
        let mut counts = Vec::new();
        for table in MigratedTable::ALL {
            counts.push(scan_all(&target, table).await.len());
        }
        let manifest: Value = serde_json::from_slice(&manifest_bytes(fresh.path()))
            .expect("the finished manifest parses");
        let complete = manifest["tables"]
            .as_object()
            .expect("the tables object")
            .values()
            .all(|entry| entry["complete"] == true);
        (counts, complete)
    });
    for count in counts {
        assert_eq!(count, 3, "ten tables at three rows");
    }
    assert!(complete, "every table is complete");
}

/// The process boundary the failure tests stop at: `main` prints `Migration failed: {message}`
/// and exits 1. No manifest exists on an empty directory, so no resume instruction is appended.
#[test]
fn a_failed_run_reports_migration_failed_and_exits_1() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env("DB_URI", "postgres://127.0.0.1:1/nostream")
        // Nothing listens on port 1, so the failure is immediate; without this the pool still
        // retries to the 60 s acquire timeout, and this one test would be a minute of every run.
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with("Migration failed: "),
        "the failure is reported as one: {stderr}"
    );
    assert!(
        !stderr.contains("run the same command to resume"),
        "a run with no saved manifest does not tell the operator to resume: {stderr}"
    );
}

#[test]
fn a_failed_resumable_run_prints_the_manifest_resume_instruction() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test runtime builds");
    let partial_options = options(directory.path(), 2);
    let error = runtime.block_on(async {
        let target = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        migrate::migrate_with(
            &StubSource::failing_at(source_rows(), 1),
            &target,
            &partial_options.target,
            &partial_options,
            &mut Vec::new(),
        )
        .await
    });
    assert!(
        matches!(error, Err(nostream_cli::CliError::MigrateResumable(_))),
        "a mid-copy failure returns the resumable error variant"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env("DB_URI", "postgres://127.0.0.1:1/nostream")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    let failure_line = stderr.lines().next().unwrap_or("");
    assert!(
        failure_line.starts_with("Migration failed: "),
        "the failure line begins with Migration failed: {stderr}"
    );
    assert!(
        failure_line.contains("manifest")
            && failure_line.contains(
                "the manifest records the last committed batch; run the same command to resume"
            ),
        "the failure line tells the operator a re-run resumes from the manifest: {stderr}"
    );
}

// ---------------------------------------------------------------------------------------
// A process that never opened the store verifies it.
// ---------------------------------------------------------------------------------------

// Every other verify test runs in the process that opened the store writable, where heed's
// process-global registry already holds valid database handles, so a read-only opener that
// never commits its read transaction looks fine. The binary is the only way to get a process
// that has never opened the store, which is the shape a real `--verify` runs in.
#[test]
fn the_binary_verifies_a_store_this_process_wrote() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test runtime builds");

    let exit_code = runtime.block_on(async {
        let target = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let output = migrate::migrate_with(
            &StubSource::new(source_rows()),
            &target,
            &options(directory.path(), 1_000).target,
            &options(directory.path(), 1_000),
            &mut Vec::new(),
        )
        .await
        .expect("the copy succeeds");
        output.exit_code
    });
    assert_eq!(exit_code, 0, "the copy completes");

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .arg("--verify")
        .env("DB_URI", "not-a-url")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "a fresh process verifies what the store holds: stdout {stdout} stderr {stderr}"
    );
    assert_eq!(
        stdout.as_ref(),
        "Verified 10 tables, 30 rows: the store matches the manifest, and the copy read every \
         source row\n",
        "the verify names the claim it proves: {stdout}"
    );
}

// ---------------------------------------------------------------------------------------
// The checksum is the number the document says it is.
// ---------------------------------------------------------------------------------------

// D4 states the row sum as the sum of `SHA-256(len32 ‖ key ‖ canonical)` per row, modulo 2^256,
// and the value exists so an independent checker can be written from that sentence. This
// literal was computed outside this crate from a single `events` row's bytes on exactly that
// framing, so a missing length prefix or a different order fails here instead of passing every
// criterion: the unit tests pin `sum_words`, not `add`.
#[tokio::test]
async fn the_row_checksum_matches_an_independent_computation() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let source = StubSource::new(vec![MigrationRow::Event(event_record(1, "golden"))]);
    migrate::migrate_with(
        &source,
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect("the copy succeeds");

    let written = manifest(directory.path());
    let events = &written["tables"][MigratedTable::Events.name()];
    assert_eq!(events["rows"], 1, "one row was copied");
    assert_eq!(
        events["checksum"], "d81f052af7bfeb879aca5d630db8730d7168d6ca5cb2f5fc59f1a1c749150fbe",
        "the checksum an independent checker computes for this row"
    );
}

// ---------------------------------------------------------------------------------------
// A manifest that counts rows must find them in the store beside it.
// ---------------------------------------------------------------------------------------

// Asking about the store by its file tells a missing store from a present one, not a store the
// run wrote from one that lost its tables: a `data.mdb` can be there with none of the ten
// tables in it, and the copy would then add the remaining rows to a table that never held the
// ones the manifest counts, reporting success over a store missing them.
#[tokio::test]
async fn a_manifest_that_counts_rows_over_a_store_without_them_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");

    let mut tables = serde_json::Map::new();
    for table in MigratedTable::ALL {
        let entry = if table.name() == MigratedTable::Events.name() {
            json!({"rows": 5, "checksum": "ab".repeat(32), "after": "", "complete": false})
        } else {
            json!({"rows": 0, "checksum": "0".repeat(64), "after": "", "complete": false})
        };
        tables.insert(table.name().to_owned(), entry);
    }
    let fixture =
        json!({"format": 4, "not_migrated": MigratedTable::NOT_MIGRATED, "tables": tables});
    std::fs::write(
        directory.path().join("migration-manifest.json"),
        serde_json::to_vec(&fixture).expect("the fixture serialises"),
    )
    .expect("the fixture manifest is written");

    let error = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect_err("a store that never held the counted rows is refused");
    let message = error.to_string();
    assert!(message.contains("counts 5 rows"), "{message}");
    assert!(message.contains(MigratedTable::Events.name()), "{message}");
}

// ---------------------------------------------------------------------------------------
// The target and the manifest are not readable by anyone else.
// ---------------------------------------------------------------------------------------

// The manifest records the last key written per table, and for `invite_codes` that key is the
// invite code itself - a bearer credential NIP-43 accepts. The store's files are heed's 0600, so
// the manifest was the world-readable copy of it. The planted link is the second half: a
// temporary path that already exists must not be written through and renamed into place.
#[tokio::test]
async fn the_manifest_is_private_and_its_temporary_path_is_not_followed() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let victim = directory.path().join("victim");
    std::fs::write(&victim, b"not the manifest").expect("the victim file is written");
    let temporary = directory.path().join("migration-manifest.json.tmp");
    std::os::unix::fs::symlink(&victim, &temporary).expect("the link is planted");

    migrate::migrate_with(
        &StubSource::new(vec![MigrationRow::Event(event_record(1, "golden"))]),
        &target,
        &options(directory.path(), 1_000).target,
        &options(directory.path(), 1_000),
        &mut Vec::new(),
    )
    .await
    .expect("the copy succeeds");

    assert_eq!(
        std::fs::read(&victim).expect("the victim still reads"),
        b"not the manifest",
        "the planted link's target is untouched"
    );
    let manifest = std::fs::symlink_metadata(directory.path().join("migration-manifest.json"))
        .expect("the manifest exists");
    assert!(
        !manifest.file_type().is_symlink(),
        "the manifest is a file, not the link"
    );
    assert_eq!(
        manifest.permissions().mode() & 0o777,
        0o600,
        "the manifest is readable by its owner alone"
    );
}

// A group- or world-writable target lets another local user pre-place the store and read what
// lands in it, so the copy refuses before opening anything.
#[test]
fn a_group_writable_target_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("a temporary directory");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o777))
        .expect("the target is made world-writable");

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "not-a-url")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("writable by group or other"),
        "the refusal says why: {stderr}"
    );
}

// A symlinked target sends the copy somewhere the operator did not name.
#[test]
fn a_symlinked_target_is_refused() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let real = root.path().join("real");
    std::fs::create_dir(&real).expect("the real directory is made");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("the link is planted");

    let link_slash = std::path::PathBuf::from(format!("{}/", link.display()));
    let link_dot = link.join(".");
    for variant in [&link, &link_slash, &link_dot] {
        let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
            .args(["migrate", "pg-to-lmdb", "--target"])
            .arg(variant)
            .env_clear()
            .env("DB_URI", "not-a-url")
            .output()
            .expect("the binary runs");

        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("is a symlink"),
            "{}: {stderr}",
            variant.display()
        );
    }
}

// ---------------------------------------------------------------------------------------
// AC19: the source is named, and an unconfigured one fails at once.
// ---------------------------------------------------------------------------------------

// The capture's `from_env`, whose defaults this port inherits, falls back to
// `postgres@localhost:5432/postgres` when nothing is set, and the copy reaches those defaults
// through `master_only_from_env` → `master_only_from_lookup`, so
// a run with no `DB_URI` would dial whatever local server is listening and copy it, and when
// nothing is listening it would wait out the pool's acquire timeout.
#[test]
fn an_unconfigured_source_is_refused_at_once() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let started = std::time::Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DB_URI"), "the refusal names it: {stderr}");
    assert!(stderr.contains("DB_HOST"), "and the parts: {stderr}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "the refusal does not wait out the pool: {:?}",
        started.elapsed()
    );
}

// An unreachable host is reported as the database it could not read, with the password dropped.
#[test]
fn an_unreachable_source_is_named_without_its_password() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgres://alice:secret@127.0.0.1:1/nostream")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("127.0.0.1:1/nostream"),
        "the failure names the host and database it resolved to: {stderr}"
    );
    assert!(stderr.contains("DB_URI"), "and the setting: {stderr}");
    assert!(
        !stderr.contains("secret"),
        "the password is not printed: {stderr}"
    );
    assert!(
        !stderr.contains("alice"),
        "the role is not printed either, only the host and database: {stderr}"
    );
}

// A URI can carry the password in a query parameter instead of the userinfo, and the description
// is printed into an error that reaches stderr and any captured log.
#[test]
fn a_query_string_password_is_not_printed() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env(
            "DB_URI",
            "postgres://127.0.0.1:1/nostream?password=secret&sslmode=require",
        )
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("127.0.0.1:1/nostream"),
        "the failure still names the source: {stderr}"
    );
    assert!(
        !stderr.contains("secret"),
        "the query-string password is not printed: {stderr}"
    );
}

// The probe reports the driver's own reason at once. This test proves the *message* and that the
// fast path is taken at the shipped timeout; it cannot see the cap, because a refused port
// answers in milliseconds whatever the bound is - the cap is what turns a black-holed host into
// ten seconds, and `#1122` carries that measurement. Inverting the cap leaves this test green.
#[test]
fn an_unreachable_source_fails_in_seconds_at_the_default_timeout() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let started = std::time::Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgres://127.0.0.1:1/nostream")
        // The value the shipped `.env.example` carries: the probe must cap it, not inherit it.
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "60000")
        .output()
        .expect("the binary runs");

    let elapsed = started.elapsed();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        elapsed < std::time::Duration::from_secs(25),
        "a refused source is reported in seconds, not at the pool's minute: {elapsed:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("could not read the source at postgres://127.0.0.1:1/nostream"),
        "the failure names the source: {stderr}"
    );
    assert!(
        !stderr.contains("pool timed out"),
        "the driver's reason is what prints, not the pool's acquire message: {stderr}"
    );
}

// A libpq keyword string has no userinfo to strip, so an echo of what was set would print the
// password. The refusal names the shape and nothing else.
#[test]
fn a_keyword_value_source_uri_is_refused_without_echoing_it() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "host=127.0.0.1 port=1 user=alice password=s3cret")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("is not a URL with a host"),
        "the refusal names the shape: {stderr}"
    );
    assert!(
        !stderr.contains("s3cret"),
        "nothing of the value is echoed: {stderr}"
    );
}

// The check is stricter than sqlx in one direction only: `postgres:////` parses in sqlx to
// `host=localhost`, and a cutover must not guess which server to copy from.
#[test]
fn a_uri_that_would_default_to_localhost_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    for uri in ["postgres:/", "postgres://", "postgres:////"] {
        let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
            .args(["migrate", "pg-to-lmdb", "--target"])
            .arg(directory.path())
            .env_clear()
            .env("DB_URI", uri)
            .output()
            .expect("the binary runs");

        assert_eq!(output.status.code(), Some(1), "{uri}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("is not a URL with a host"),
            "{uri} is refused rather than sent to localhost: {stderr}"
        );
    }
}

// A `?` after a `#` is inside the fragment, which sqlx ignores: `postgres://#?host=/sock` has no
// host and no query, so the check must refuse it rather than accept it on the strength of a
// parameter the parser never reads - otherwise it dials localhost without saying so.
#[test]
fn a_query_inside_a_fragment_is_not_a_host() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgres://#?host=/var/run/postgresql&dbname=x")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("is not a URL with a host"),
        "a fragment is not a query: {stderr}"
    );
}

// A libpq keyword string can contain `://` by accident, and sqlx reads `password=ab` as the
// scheme and `cd` as the host. Only the two Postgres schemes are a URL to this check.
#[test]
fn a_non_postgres_scheme_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    for uri in [
        "password=ab://cd",
        "mysql://127.0.0.1:1/d",
        "http://127.0.0.1:1/d",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
            .args(["migrate", "pg-to-lmdb", "--target"])
            .arg(directory.path())
            .env_clear()
            .env("DB_URI", uri)
            .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
            .output()
            .expect("the binary runs");

        assert_eq!(output.status.code(), Some(1), "{uri}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("is not a URL with a host"),
            "{uri} is not a Postgres URL: {stderr}"
        );
    }
}

// `user@:5432` carries no host, only a port: sqlx reports `empty host` and dials nothing, so the
// gate refuses it rather than counting the port as an authority.
#[test]
fn a_port_without_a_host_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgres://user@:5432/db")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("is not a URL with a host"),
        "a port is not a host: {stderr}"
    );
}

// An IPv6 literal is bracketed, and the brackets are what separate it from the port.
#[test]
fn an_ipv6_literal_is_dialled() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgres://[::1]:1/d")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("is not a URL with a host"),
        "an IPv6 literal is a host: {stderr}"
    );
}

// The other spelling sqlx accepts is `postgresql://`, and it must keep working.
#[test]
fn a_postgresql_url_is_dialled() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgresql://127.0.0.1:1/d")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("is not a URL with a host"),
        "postgresql:// is a Postgres URL: {stderr}"
    );
    assert!(
        stderr.contains("Connection refused"),
        "the host in it is dialled: {stderr}"
    );
}

// The refusal judges the shape only. sqlx dials a URL whose authority is empty when the query
// names the host, and both of these reached the server before the refusal existed: `?host=` opens
// a Unix socket, `?hostaddr=` dials the address given. A rule that read only the authority refused
// them, so a relay whose Postgres listens on a socket could no longer be migrated at all.
#[test]
fn a_socket_source_uri_is_not_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        // A socket that does not exist here: the point is the shape, not the connection.
        .env(
            "DB_URI",
            "postgres:///?host=/var/run/postgresql&dbname=nostream",
        )
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("is not a URL with a host"),
        "a socket source is dialled, not refused: {stderr}"
    );
}

#[test]
fn a_hostaddr_source_uri_is_dialled() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        // Port 1 is refused: the failure has to come from the dial, not from the shape check.
        .env(
            "DB_URI",
            "postgres:///?hostaddr=127.0.0.1&port=1&dbname=nostream",
        )
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("is not a URL with a host"),
        "a hostaddr source is dialled, not refused: {stderr}"
    );
    assert!(
        stderr.contains("Connection refused"),
        "the address in the query is the one dialled: {stderr}"
    );
}

// AC20: the remedy is in the command's own help, not only in the behaviour.
#[test]
fn the_help_names_the_resume_and_the_restart() {
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--help"])
        .output()
        .expect("the binary runs");

    assert!(output.status.success(), "{}", output.status);
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(
        help.contains("resumes"),
        "the help says a re-run resumes: {help}"
    );
    assert!(
        help.contains("fresh `--target`"),
        "and what starting over actually takes: {help}"
    );
    assert!(
        help.contains("relay must be stopped"),
        "and that the relay must be stopped: {help}"
    );
    assert!(
        help.contains("Verify the store against the manifest and recorded source counts"),
        "the --verify option names the claim it checks: {help}"
    );
}

// AC7: the summary names the store the copy landed in, so a path that went through a link is
// visible as the real one rather than echoed back as the argument.
#[tokio::test]
async fn the_summary_names_the_canonical_store_not_the_argument() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let real = root.path().join("real");
    std::fs::create_dir(&real).expect("the real directory is made");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("the link is planted");
    let argument = link.join("store");
    std::fs::create_dir(&argument).expect("the target is made through the link");

    let target = LmdbBackend::open(&argument).await.expect("the store opens");
    let mut out = Vec::new();
    migrate::migrate_with(
        &StubSource::new(vec![MigrationRow::Event(event_record(1, "golden"))]),
        &target,
        &options(&argument, 1_000).target,
        &options(&argument, 1_000),
        &mut out,
    )
    .await
    .expect("the copy succeeds");

    let (_, _, _, store) = summary(&output_text(out));
    assert_ne!(
        store,
        argument.join("lmdb").display().to_string(),
        "the argument went through a link, so it is not what is reported"
    );
    assert_eq!(
        store,
        std::fs::canonicalize(real.join("store").join("lmdb"))
            .expect("the store exists")
            .display()
            .to_string(),
        "the summary names the real store"
    );
}

// U4: a `--target` that is a file is named as one, rather than reported as the operating
// system's `Not a directory (os error 20)` from a path the operator never wrote.
#[test]
fn a_target_that_is_a_file_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let file = directory.path().join("not-a-dir");
    std::fs::write(&file, b"x").expect("the file is written");

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(&file)
        .env_clear()
        .env("DB_URI", "not-a-url")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("is not a directory"), "{stderr}");
}

// sqlx parses a schemeless string as a URL with no base: the opaque path becomes the database
// name and the host falls back to localhost, so the copy would dial the wrong server and a
// failure would echo the credentials back as a database name. The shape is refused before
// anything is dialled - which is stronger than redacting it.
#[test]
fn a_schemeless_source_uri_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgres:alice:secret@127.0.0.1:1/nostream")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "1000")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("is not a URL with a host"),
        "the refusal names the shape: {stderr}"
    );
    assert!(
        !stderr.contains("secret"),
        "the password is not printed: {stderr}"
    );
}

// ---------------------------------------------------------------------------------------
// The descriptor: the store, the manifest and the summary follow the pinned directory.
// ---------------------------------------------------------------------------------------

// The attack's own order, so the store's open is the one under test: the target is pinned, the
// pin's descriptor becomes the root, the target is renamed away through its parent and a fresh
// directory takes the name, and only then is the store opened. A path-based open would put the
// store, the manifest and the summary in the replacement.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_copy_through_the_descriptor_writes_the_manifest_into_the_pinned_directory() {
    use std::os::unix::fs::PermissionsExt;

    let temporary = tempfile::tempdir().expect("a temporary directory");
    let target = temporary.path().join("target");
    std::fs::create_dir(&target).expect("the target is created");
    let pin = std::fs::File::open(&target).expect("the target is pinned");
    let root = std::path::PathBuf::from(format!("/proc/self/fd/{}", pin.as_raw_fd()));

    let moved = temporary.path().join("moved");
    std::fs::rename(&target, &moved).expect("the target is renamed away");
    std::fs::create_dir(&target).expect("the replacement is created");

    let store = LmdbBackend::open(&root).await.expect("the store opens");
    let mut out = Vec::new();
    let output = migrate::migrate_with(
        &StubSource::new(source_rows()),
        &store,
        &root,
        &options(&target, 1_000),
        &mut out,
    )
    .await
    .expect("the copy succeeds");

    // The narrowing, recorded rather than tested: heed resolved the descriptor spelling to an
    // absolute name before it mapped the store, so the environment is named by the pinned
    // directory's current path.
    let landed = std::fs::canonicalize(moved.join("lmdb")).expect("the store exists");
    assert_eq!(store.env().path(), landed.as_path());
    assert_eq!(output.exit_code, 0);
    let manifest = std::fs::symlink_metadata(moved.join("migration-manifest.json"))
        .expect("the manifest is in the pinned directory");
    assert!(
        !manifest.file_type().is_symlink(),
        "the manifest is a file, not a link"
    );
    assert_eq!(
        manifest.permissions().mode() & 0o777,
        0o600,
        "the manifest is readable by its owner alone"
    );
    assert!(
        entries(&target).is_empty(),
        "nothing was written into the replacement"
    );
    let text = output_text(out);
    assert!(
        text.contains(&format!("Store: {}", landed.display())),
        "the summary names where the store landed, got:\n{text}"
    );
}

// The verify half: the manifest it reads is the pinned directory's, which after the swap the
// operator's path no longer holds. A path-based verify answers `No manifest at …` here.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_verify_through_the_descriptor_reads_the_pinned_store() {
    let temporary = tempfile::tempdir().expect("a temporary directory");
    let target = temporary.path().join("target");
    std::fs::create_dir(&target).expect("the target is created");
    let pin = std::fs::File::open(&target).expect("the target is pinned");
    let root = std::path::PathBuf::from(format!("/proc/self/fd/{}", pin.as_raw_fd()));

    let store = LmdbBackend::open(&root).await.expect("the store opens");
    migrate::migrate_with(
        &StubSource::new(source_rows()),
        &store,
        &root,
        &options(&target, 1_000),
        &mut Vec::new(),
    )
    .await
    .expect("the copy succeeds");

    let moved = temporary.path().join("moved");
    std::fs::rename(&target, &moved).expect("the target is renamed away");
    std::fs::create_dir(&target).expect("the replacement is created");

    let mut out = Vec::new();
    let output = migrate::verify_with(&store, &root, &options(&target, 1_000), &mut out)
        .await
        .expect("the verify reads the pinned manifest");

    assert_eq!(output.exit_code, 0);
    assert!(
        output_text(out).contains("Verified 10 tables"),
        "the verify read the manifest through the descriptor"
    );
}

// A store that will not open names the target the operator typed, not the descriptor the command
// opened it through: `/proc/self/fd/<n>` dies with this process and means nothing in their shell.
#[cfg(target_os = "linux")]
#[test]
fn a_store_that_will_not_open_names_the_target_not_the_descriptor() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = directory.path().join("target");
    std::fs::create_dir(&target).expect("the target is created");
    let store = target.join("lmdb");
    {
        use std::os::unix::fs::DirBuilderExt;

        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&store)
            .expect("the store directory is made");
    }
    std::fs::write(store.join("data.mdb"), b"not an lmdb file").expect("the file is written");
    // A complete manifest, so both pre-checks pass and the run reaches the store's open.
    write_manifest_fixture(&target, true);

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(&target)
        .arg("--verify")
        .env("DB_URI", "not-a-url")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&store.display().to_string()),
        "the failure names the store the operator named: {stderr}"
    );
    assert!(
        stderr.contains("failed to open the lmdb environment at"),
        "the failure must come from heed opening the invalid data.mdb, not an early directory refusal: {stderr}"
    );
    assert!(
        !stderr.contains("/proc/self/fd"),
        "and never the descriptor: {stderr}"
    );
}

#[test]
fn a_0755_store_child_under_a_0755_target_is_refused_before_contacting_the_source() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("a temporary directory");
    let target = directory.path().join("target");
    std::fs::create_dir(&target).expect("create target");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
        .expect("chmod target 0755");
    let store = target.join("lmdb");
    std::fs::create_dir(&store).expect("create store child");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o755))
        .expect("chmod store 0755");

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(&target)
        .env_clear()
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&store.display().to_string()) && stderr.contains("0755"),
        "preflight must refuse the 0755 lmdb child before checking the source: {stderr}"
    );
    assert!(
        !stderr.contains("DB_URI"),
        "source validation must not supersede the store-directory refusal: {stderr}"
    );

    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o700))
        .expect("chmod store 0700");
    let control = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(&target)
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(control.status.code(), Some(1));
    let control_stderr = String::from_utf8_lossy(&control.stderr);
    assert!(
        control_stderr.contains("DB_URI"),
        "a 0755 parent with a 0700 lmdb child must pass preflight to source validation: {control_stderr}"
    );

    let newline_target = directory.path().join("target\nforged: ok");
    let newline_store = newline_target.join("lmdb");
    std::fs::create_dir_all(&newline_store).expect("create newline target");
    std::fs::set_permissions(&newline_target, std::fs::Permissions::from_mode(0o755))
        .expect("chmod newline target 0755");
    std::fs::set_permissions(&newline_store, std::fs::Permissions::from_mode(0o755))
        .expect("chmod newline store 0755");

    let newline_output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(&newline_target)
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(newline_output.status.code(), Some(1));
    let newline_stderr = String::from_utf8_lossy(&newline_output.stderr);
    assert_eq!(newline_stderr.lines().count(), 1, "{newline_stderr:?}");
    assert!(
        newline_stderr.contains(r"target\nforged: ok/lmdb") && newline_stderr.contains("0755"),
        "{newline_stderr:?}"
    );

    std::fs::set_permissions(&newline_target, std::fs::Permissions::from_mode(0o777))
        .expect("chmod newline target 0777");
    let parent_output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(&newline_target)
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(parent_output.status.code(), Some(1));
    let parent_stderr = String::from_utf8_lossy(&parent_output.stderr);
    assert_eq!(parent_stderr.lines().count(), 1, "{parent_stderr:?}");
    assert!(
        parent_stderr.contains(r"target\nforged: ok") && parent_stderr.contains("0777"),
        "{parent_stderr:?}"
    );

    std::fs::set_permissions(&newline_target, std::fs::Permissions::from_mode(0o700))
        .expect("chmod newline target 0700");
    std::fs::set_permissions(&newline_store, std::fs::Permissions::from_mode(0o700))
        .expect("chmod newline store 0700");

    let no_store_verify = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--verify", "--target"])
        .arg(&newline_target)
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(no_store_verify.status.code(), Some(1));
    let no_store_stdout = String::from_utf8_lossy(&no_store_verify.stdout);
    assert_eq!(no_store_stdout.lines().count(), 1, "{no_store_stdout:?}");
    assert!(
        no_store_stdout.contains("No store at ")
            && no_store_stdout.contains(r"target\nforged: ok/lmdb")
            && no_store_stdout.contains(r"target\nforged: ok/migration-manifest.json"),
        "{no_store_stdout:?}"
    );

    write_manifest_fixture(&newline_target, false);
    let mut partial = manifest(&newline_target);
    partial["tables"]["events"]["rows"] = json!(1);
    std::fs::write(
        newline_target.join("migration-manifest.json"),
        serde_json::to_vec(&partial).expect("serialise partial manifest"),
    )
    .expect("write partial manifest");

    let no_store_resume = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(&newline_target)
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(no_store_resume.status.code(), Some(1));
    let no_store_stderr = String::from_utf8_lossy(&no_store_resume.stderr);
    assert_eq!(no_store_stderr.lines().count(), 1, "{no_store_stderr:?}");
    assert!(
        no_store_stderr.contains("No store at ")
            && no_store_stderr.contains(r"target\nforged: ok/lmdb")
            && no_store_stderr.contains(r"target\nforged: ok/migration-manifest.json"),
        "{no_store_stderr:?}"
    );

    std::fs::remove_file(newline_target.join("migration-manifest.json"))
        .expect("remove partial manifest");
    std::fs::write(newline_store.join("data.mdb"), b"").expect("create placeholder data.mdb");

    let no_manifest = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--verify", "--target"])
        .arg(&newline_target)
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(no_manifest.status.code(), Some(1));
    let no_manifest_stdout = String::from_utf8_lossy(&no_manifest.stdout);
    assert_eq!(
        no_manifest_stdout.lines().count(),
        1,
        "{no_manifest_stdout:?}"
    );
    assert!(
        no_manifest_stdout.contains("No manifest at ")
            && no_manifest_stdout.contains(r"target\nforged: ok/migration-manifest.json"),
        "{no_manifest_stdout:?}"
    );
}

#[test]
#[ignore = "connects to RFC 5737 TEST-NET-1 black-holed host (192.0.2.1) for ~10s; run with --ignored"]
fn the_migration_connect_cap_bounds_a_black_holed_host() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let started = std::time::Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["migrate", "pg-to-lmdb", "--target"])
        .arg(directory.path())
        .env_clear()
        .env("DB_URI", "postgres://192.0.2.1:5432/nostream")
        .env("DB_ACQUIRE_CONNECTION_TIMEOUT", "60000")
        .output()
        .expect("the binary runs");
    let elapsed = started.elapsed();

    assert_eq!(output.status.code(), Some(1));
    assert!(
        elapsed < Duration::from_secs(25),
        "connect cap must fail in under 25s rather than waiting 60s, took {elapsed:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("did not answer within the connect budget"),
        "expected connect budget timeout on stderr, got: {stderr}"
    );
}
