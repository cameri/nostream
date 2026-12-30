//! The backend seam: the enum, the data directory, and the dyn-compatible trait surface.

// This integration-test target may unwrap: a failed assertion here is a failed test,
// which is the point. The allowance names this file rather than exempting test targets
// workspace-wide, so a new test file still has to ask.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use nostream_core::EventStoreBackend;
use nostream_storage::data_dir;

#[test]
fn the_backend_parses_the_settings_spelling() {
    assert_eq!(
        EventStoreBackend::parse("postgres"),
        Some(EventStoreBackend::Postgres)
    );
    assert_eq!(
        EventStoreBackend::parse("lmdb"),
        Some(EventStoreBackend::Lmdb)
    );
    assert_eq!(EventStoreBackend::parse("mongodb"), None);
    assert_eq!(EventStoreBackend::parse("LMDB"), None);
    assert_eq!(EventStoreBackend::Lmdb.to_string(), "lmdb");
}

#[test]
fn the_lmdb_backend_keeps_a_data_directory_of_its_own() {
    assert_eq!(
        data_dir(Path::new("/data"), EventStoreBackend::Lmdb),
        Some(PathBuf::from("/data/lmdb"))
    );
    assert_eq!(
        data_dir(Path::new("/data"), EventStoreBackend::Postgres),
        None
    );
}

#[tokio::test]
async fn the_repository_traits_are_dyn_compatible() {
    // The seam exists so a backend can be picked at runtime: the trait objects must compile.
    // The noop stub proves every vtable exists without touching a database.
    use std::sync::Arc;

    use nostream_core::{EventId, Filter, Kind, Pubkey};
    use nostream_storage::StorageError;
    use nostream_storage::repositories::{
        ActionableTarget, CreateInviteCodeOptions, DeliveryLogEntry, DeliveryLogFilters, DvmJob,
        DvmJobRepository, DvmJobUpdate, EventCleanCriteria, EventPurgeCounts, EventRecord,
        EventRepository, EventRetentionOptions, InviteCode, InviteCodeRepository, Invoice,
        InvoiceRepository, InvoiceStatus, NewDeliveryLogEntry, NewReport, Nip05Verification,
        Nip05VerificationRepository, NotificationDeliveryLogRepository,
        NotificationOutboxRepository, OutboxMessage, OutboxPayload, PeeringPayment,
        PeeringPaymentCursor, PeeringPaymentRepository, PeeringSettlementOutcome, QueryStream,
        ReconciliationItem, Report, ReportRepository, ScanCursor, StorageFuture, StreamedEvent,
        User, UserPatch, UserRepository,
    };

    struct Noop;

    fn unsupported<T>(module: &'static str) -> StorageFuture<'static, T> {
        Box::pin(async move { Err(StorageError::NotImplemented { module }) })
    }

    impl EventRepository for Noop {
        fn create<'a>(&'a self, _record: &'a EventRecord) -> StorageFuture<'a, u64> {
            unsupported("noop::events::create")
        }

        fn create_many<'a>(&'a self, _records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
            unsupported("noop::events::create_many")
        }

        fn upsert<'a>(&'a self, _record: &'a EventRecord) -> StorageFuture<'a, u64> {
            unsupported("noop::events::upsert")
        }

        fn upsert_many<'a>(&'a self, _records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
            unsupported("noop::events::upsert_many")
        }

        fn find_by_filters<'a>(
            &'a self,
            _filters: &'a [Filter],
        ) -> StorageFuture<'a, QueryStream<'a, StreamedEvent>> {
            unsupported("noop::events::find_by_filters")
        }

        fn count_by_filters<'a>(&'a self, _filters: &'a [Filter]) -> StorageFuture<'a, u64> {
            unsupported("noop::events::count_by_filters")
        }

        fn find_reconciliation_items<'a>(
            &'a self,
            _filter: &'a Filter,
        ) -> StorageFuture<'a, QueryStream<'a, ReconciliationItem>> {
            unsupported("noop::events::find_reconciliation_items")
        }

        fn find_stored<'a>(&'a self, _id: &'a EventId) -> StorageFuture<'a, Option<EventRecord>> {
            unsupported("noop::events::find_stored")
        }

        fn find_stored_replaceable<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
            _kind: Kind,
        ) -> StorageFuture<'a, Option<ReconciliationItem>> {
            unsupported("noop::events::find_stored_replaceable")
        }

        fn delete_by_pubkey_and_ids<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
            _ids: &'a [EventId],
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::events::delete_by_pubkey_and_ids")
        }

        fn delete_by_addresses<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
            _addresses: &'a [(Kind, String)],
            _not_after: i64,
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::events::delete_by_addresses")
        }

        fn delete_by_pubkey_except_kinds<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
            _excluded_kinds: &'a [Kind],
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::events::delete_by_pubkey_except_kinds")
        }

        fn has_active_request_to_vanish<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
        ) -> StorageFuture<'a, bool> {
            unsupported("noop::events::has_active_request_to_vanish")
        }

        fn delete_expired_and_retained<'a>(
            &'a self,
            _options: &'a EventRetentionOptions,
        ) -> StorageFuture<'a, EventPurgeCounts> {
            unsupported("noop::events::delete_expired_and_retained")
        }

        fn scan_live<'a>(
            &'a self,
            _after: Option<ScanCursor>,
            _limit: u64,
        ) -> StorageFuture<'a, QueryStream<'a, EventRecord>> {
            unsupported("noop::events::scan_live")
        }

        fn count_by_criteria<'a>(
            &'a self,
            _criteria: &'a EventCleanCriteria,
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::events::count_by_criteria")
        }

        fn delete_by_criteria<'a>(
            &'a self,
            _criteria: &'a EventCleanCriteria,
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::events::delete_by_criteria")
        }

        fn delete_all_events(&self) -> StorageFuture<'_, ()> {
            unsupported("noop::events::delete_all_events")
        }
    }

    impl InvoiceRepository for Noop {
        fn find_by_id<'a>(&'a self, _id: &'a str) -> StorageFuture<'a, Option<Invoice>> {
            unsupported("noop::invoices::find_by_id")
        }

        fn upsert<'a>(&'a self, _invoice: &'a Invoice) -> StorageFuture<'a, u64> {
            unsupported("noop::invoices::upsert")
        }

        fn update_status<'a>(
            &'a self,
            _id: &'a str,
            _status: InvoiceStatus,
        ) -> StorageFuture<'a, Option<Invoice>> {
            unsupported("noop::invoices::update_status")
        }

        fn confirm_invoice<'a>(
            &'a self,
            _invoice_id: &'a str,
            _amount_received: i64,
            _confirmed_at: chrono::DateTime<chrono::Utc>,
        ) -> StorageFuture<'a, ()> {
            unsupported("noop::invoices::confirm_invoice")
        }

        fn find_pending_invoices<'a>(
            &'a self,
            _offset: u64,
            _limit: u64,
        ) -> StorageFuture<'a, Vec<Invoice>> {
            unsupported("noop::invoices::find_pending_invoices")
        }
    }

    impl PeeringPaymentRepository for Noop {
        fn find_by_peer<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
        ) -> StorageFuture<'a, Option<PeeringPayment>> {
            unsupported("noop::peering_payments::find_by_peer")
        }

        fn ensure_row<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, ()> {
            unsupported("noop::peering_payments::ensure_row")
        }

        fn lock_by_peer<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
        ) -> StorageFuture<'a, Option<PeeringPayment>> {
            unsupported("noop::peering_payments::lock_by_peer")
        }

        fn save<'a>(&'a self, _payment: &'a PeeringPayment) -> StorageFuture<'a, PeeringPayment> {
            unsupported("noop::peering_payments::save")
        }

        fn settle_invoice<'a>(
            &'a self,
            _peer_pubkey: &'a Pubkey,
            _invoice_id: &'a str,
            _amount_paid_msats: i64,
            _term_amount_msats: i64,
            _term_period_seconds: i32,
            _settled_at: chrono::DateTime<chrono::Utc>,
        ) -> StorageFuture<'a, PeeringSettlementOutcome> {
            unsupported("noop::peering_payments::settle_invoice")
        }

        fn list<'a>(&'a self) -> StorageFuture<'a, Vec<PeeringPayment>> {
            unsupported("noop::peering_payments::list")
        }

        fn find_due_for_renewal<'a>(
            &'a self,
            _before: chrono::DateTime<chrono::Utc>,
            _limit: u64,
            _after: Option<PeeringPaymentCursor>,
        ) -> StorageFuture<'a, Vec<PeeringPayment>> {
            unsupported("noop::peering_payments::find_due_for_renewal")
        }

        fn find_period_ended<'a>(
            &'a self,
            _now: chrono::DateTime<chrono::Utc>,
            _limit: u64,
            _after: Option<PeeringPaymentCursor>,
        ) -> StorageFuture<'a, Vec<PeeringPayment>> {
            unsupported("noop::peering_payments::find_period_ended")
        }
    }

    impl UserRepository for Noop {
        fn find_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, Option<User>> {
            unsupported("noop::users::find_by_pubkey")
        }

        fn upsert<'a>(&'a self, _user: &'a UserPatch) -> StorageFuture<'a, u64> {
            unsupported("noop::users::upsert")
        }

        fn get_balance_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, i64> {
            unsupported("noop::users::get_balance_by_pubkey")
        }

        fn is_vanished<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
            unsupported("noop::users::is_vanished")
        }

        fn set_vanished<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
            _vanished: bool,
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::users::set_vanished")
        }

        fn admit_user<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
            _admitted_at: chrono::DateTime<chrono::Utc>,
        ) -> StorageFuture<'a, ()> {
            unsupported("noop::users::admit_user")
        }

        fn revoke_admission<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
            unsupported("noop::users::revoke_admission")
        }

        fn find_admitted_pubkeys<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Pubkey>> {
            unsupported("noop::users::find_admitted_pubkeys")
        }

        fn users_revision<'a>(&'a self) -> StorageFuture<'a, u64> {
            unsupported("noop::users::users_revision")
        }
    }

    impl Nip05VerificationRepository for Noop {
        fn find_by_pubkey<'a>(
            &'a self,
            _pubkey: &'a Pubkey,
        ) -> StorageFuture<'a, Option<Nip05Verification>> {
            unsupported("noop::nip05::find_by_pubkey")
        }

        fn upsert<'a>(&'a self, _verification: &'a Nip05Verification) -> StorageFuture<'a, u64> {
            unsupported("noop::nip05::upsert")
        }

        fn find_pending_verifications<'a>(
            &'a self,
            _update_frequency_ms: i64,
            _max_failures: i32,
            _limit: u64,
        ) -> StorageFuture<'a, Vec<Nip05Verification>> {
            unsupported("noop::nip05::find_pending_verifications")
        }

        fn list_verifications<'a>(
            &'a self,
            _limit: u64,
        ) -> StorageFuture<'a, Vec<Nip05Verification>> {
            unsupported("noop::nip05::list_verifications")
        }

        fn delete_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
            unsupported("noop::nip05::delete_by_pubkey")
        }
    }

    impl InviteCodeRepository for Noop {
        fn create<'a>(
            &'a self,
            _code: &'a str,
            _options: &'a CreateInviteCodeOptions,
        ) -> StorageFuture<'a, InviteCode> {
            unsupported("noop::invites::create")
        }

        fn find_by_code<'a>(&'a self, _code: &'a str) -> StorageFuture<'a, Option<InviteCode>> {
            unsupported("noop::invites::find_by_code")
        }

        fn claim_code<'a>(
            &'a self,
            _code: &'a str,
            _pubkey: &'a Pubkey,
        ) -> StorageFuture<'a, bool> {
            unsupported("noop::invites::claim_code")
        }

        fn find_active_codes<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<InviteCode>> {
            unsupported("noop::invites::find_active_codes")
        }

        fn delete_expired_codes<'a>(&'a self) -> StorageFuture<'a, u64> {
            unsupported("noop::invites::delete_expired_codes")
        }
    }

    impl DvmJobRepository for Noop {
        fn create<'a>(
            &'a self,
            _id: &'a EventId,
            _requester: &'a Pubkey,
            _kind: Kind,
        ) -> StorageFuture<'a, DvmJob> {
            unsupported("noop::dvm::create")
        }

        fn find_by_id<'a>(&'a self, _id: &'a EventId) -> StorageFuture<'a, Option<DvmJob>> {
            unsupported("noop::dvm::find_by_id")
        }

        fn assign_worker<'a>(
            &'a self,
            _id: &'a EventId,
            _worker_index: i32,
        ) -> StorageFuture<'a, bool> {
            unsupported("noop::dvm::assign_worker")
        }

        fn update_status<'a>(
            &'a self,
            _update: &'a DvmJobUpdate,
        ) -> StorageFuture<'a, Option<DvmJob>> {
            unsupported("noop::dvm::update_status")
        }

        fn update_status_if_pending<'a>(
            &'a self,
            _update: &'a DvmJobUpdate,
        ) -> StorageFuture<'a, Option<DvmJob>> {
            unsupported("noop::dvm::update_status_if_pending")
        }

        fn find_pending_jobs<'a>(
            &'a self,
            _limit: u64,
            _kinds: Option<&'a [Kind]>,
        ) -> StorageFuture<'a, Vec<DvmJob>> {
            unsupported("noop::dvm::find_pending_jobs")
        }

        fn find_claimable_jobs<'a>(
            &'a self,
            _limit: u64,
            _kinds: Option<&'a [Kind]>,
        ) -> StorageFuture<'a, Vec<DvmJob>> {
            unsupported("noop::dvm::find_claimable_jobs")
        }
    }

    impl ReportRepository for Noop {
        fn create<'a>(&'a self, _report: &'a NewReport) -> StorageFuture<'a, Report> {
            unsupported("noop::reports::create")
        }

        fn create_many<'a>(&'a self, _reports: &'a [NewReport]) -> StorageFuture<'a, Vec<Report>> {
            unsupported("noop::reports::create_many")
        }

        fn find_by_event_id<'a>(
            &'a self,
            _event_id: &'a EventId,
        ) -> StorageFuture<'a, Vec<Report>> {
            unsupported("noop::reports::find_by_event_id")
        }

        fn find_actionable<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Report>> {
            unsupported("noop::reports::find_actionable")
        }

        fn find_actionable_targets<'a>(&'a self) -> StorageFuture<'a, Vec<ActionableTarget>> {
            unsupported("noop::reports::find_actionable_targets")
        }

        fn set_actionable<'a>(
            &'a self,
            _event_id: &'a EventId,
            _actionable: bool,
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::reports::set_actionable")
        }
    }

    impl NotificationDeliveryLogRepository for Noop {
        fn append<'a>(&'a self, _entry: &'a NewDeliveryLogEntry) -> StorageFuture<'a, ()> {
            unsupported("noop::delivery_log::append")
        }

        fn find_recent<'a>(
            &'a self,
            _limit: u64,
            _filters: &'a DeliveryLogFilters,
        ) -> StorageFuture<'a, Vec<DeliveryLogEntry>> {
            unsupported("noop::delivery_log::find_recent")
        }

        fn find_successful_target_ids<'a>(
            &'a self,
            _outbox_id: &'a str,
        ) -> StorageFuture<'a, Vec<String>> {
            unsupported("noop::delivery_log::find_successful_target_ids")
        }

        fn delete_older_than<'a>(
            &'a self,
            _cutoff: chrono::DateTime<chrono::Utc>,
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::delivery_log::delete_older_than")
        }
    }

    impl NotificationOutboxRepository for Noop {
        fn enqueue<'a>(
            &'a self,
            _event_type: &'a str,
            _payload: &'a OutboxPayload,
        ) -> StorageFuture<'a, OutboxMessage> {
            unsupported("noop::outbox::enqueue")
        }

        fn claim_batch<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<OutboxMessage>> {
            unsupported("noop::outbox::claim_batch")
        }

        fn mark_delivered<'a>(&'a self, _id: &'a str) -> StorageFuture<'a, ()> {
            unsupported("noop::outbox::mark_delivered")
        }

        fn mark_failed<'a>(
            &'a self,
            _id: &'a str,
            _error: &'a str,
            _attempt_count: i32,
            _max_attempts: i32,
            _base_delay_ms: i64,
        ) -> StorageFuture<'a, ()> {
            unsupported("noop::outbox::mark_failed")
        }

        fn delete_terminal_older_than<'a>(
            &'a self,
            _cutoff: chrono::DateTime<chrono::Utc>,
        ) -> StorageFuture<'a, u64> {
            unsupported("noop::outbox::delete_terminal_older_than")
        }
    }

    let noop = Arc::new(Noop);
    let _: Arc<dyn EventRepository> = noop.clone();
    let _: Arc<dyn InvoiceRepository> = noop.clone();
    let _: Arc<dyn UserRepository> = noop.clone();
    let _: Arc<dyn Nip05VerificationRepository> = noop.clone();
    let _: Arc<dyn InviteCodeRepository> = noop.clone();
    let _: Arc<dyn DvmJobRepository> = noop.clone();
    let _: Arc<dyn ReportRepository> = noop.clone();
    let _: Arc<dyn NotificationDeliveryLogRepository> = noop.clone();
    let _: Arc<dyn PeeringPaymentRepository> = noop.clone();
    let _: Arc<dyn NotificationOutboxRepository> = noop;
}

/// The real backend coerces into the same ten forms without a database. Separate from the
/// `Noop` check so the seam still compiles and is tested with the `postgres` feature off.
#[cfg(feature = "postgres")]
#[tokio::test]
async fn the_postgres_backend_coerces_to_all_ten_trait_objects() {
    use nostream_storage::PostgresBackend;
    use nostream_storage::repositories::{
        DvmJobRepository, EventRepository, InviteCodeRepository, InvoiceRepository,
        Nip05VerificationRepository, NotificationDeliveryLogRepository,
        NotificationOutboxRepository, PeeringPaymentRepository, ReportRepository, UserRepository,
    };

    let backend = PostgresBackend::connect_lazy("postgres://postgres:postgres@127.0.0.1/postgres")
        .expect("a lazy backend");
    let _: &dyn EventRepository = &backend;
    let _: &dyn InvoiceRepository = &backend;
    let _: &dyn UserRepository = &backend;
    let _: &dyn Nip05VerificationRepository = &backend;
    let _: &dyn InviteCodeRepository = &backend;
    let _: &dyn DvmJobRepository = &backend;
    let _: &dyn ReportRepository = &backend;
    let _: &dyn NotificationDeliveryLogRepository = &backend;
    let _: &dyn NotificationOutboxRepository = &backend;
    let _: &dyn PeeringPaymentRepository = &backend;
}

/// The embedded backend coerces into the same ten forms, from a store it opens itself.
#[cfg(feature = "lmdb")]
#[tokio::test]
async fn the_lmdb_backend_coerces_to_all_ten_trait_objects() {
    use nostream_storage::LmdbBackend;
    use nostream_storage::repositories::{
        DvmJobRepository, EventRepository, InviteCodeRepository, InvoiceRepository,
        Nip05VerificationRepository, NotificationDeliveryLogRepository,
        NotificationOutboxRepository, PeeringPaymentRepository, ReportRepository, UserRepository,
    };

    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    assert!(
        data_dir(directory.path(), EventStoreBackend::Lmdb)
            .expect("a data directory")
            .is_dir()
    );
    let _: &dyn EventRepository = &backend;
    let _: &dyn InvoiceRepository = &backend;
    let _: &dyn UserRepository = &backend;
    let _: &dyn Nip05VerificationRepository = &backend;
    let _: &dyn InviteCodeRepository = &backend;
    let _: &dyn DvmJobRepository = &backend;
    let _: &dyn ReportRepository = &backend;
    let _: &dyn NotificationDeliveryLogRepository = &backend;
    let _: &dyn NotificationOutboxRepository = &backend;
    let _: &dyn PeeringPaymentRepository = &backend;
}

/// The opened repository bundle carries the peering payment ledger on a live backend.
#[cfg(feature = "lmdb")]
#[tokio::test]
async fn the_opened_repositories_expose_the_peering_payment_ledger() {
    use nostream_core::Pubkey;
    use nostream_storage::repositories::PeeringPaymentStatus;
    use nostream_storage::{LmdbBackend, Repositories};

    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let repositories = Repositories::over(backend);
    let peer = Pubkey::from_byte_array([97; 32]);

    repositories
        .peering_payments
        .ensure_row(&peer)
        .await
        .expect("ensure_row");
    let row = repositories
        .peering_payments
        .find_by_peer(&peer)
        .await
        .expect("find_by_peer")
        .expect("the ensured row is visible through Repositories");
    assert_eq!(row.peer_pubkey, peer);
    assert_eq!(row.status, PeeringPaymentStatus::Unpaid);
    let ledger = repositories
        .peering_payments
        .list()
        .await
        .expect("the operator read is exposed through Repositories");
    assert_eq!(ledger, vec![row]);
}

#[cfg(all(feature = "lmdb", unix))]
#[tokio::test]
async fn a_store_directory_that_admits_group_or_other_access_is_refused() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    use nostream_storage::{LmdbBackend, LmdbEnv, StorageError, StoreDirectoryIssue, backend};

    let loose_root = tempfile::tempdir().expect("tempdir");
    let loose_store = backend::store_dir(loose_root.path());
    std::fs::create_dir(&loose_store).expect("create loose store dir");
    std::fs::set_permissions(&loose_store, std::fs::Permissions::from_mode(0o755))
        .expect("chmod 0755");

    let error = LmdbBackend::open(loose_root.path())
        .await
        .expect_err("0755 store directory must be refused by LmdbBackend::open");
    assert!(
        matches!(
            error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o755 },
            } if path == &loose_store
        ),
        "unexpected error: {error:?}"
    );
    let rendered = error.to_string();
    assert!(
        rendered.contains(&loose_store.display().to_string()),
        "error must name the store path: {rendered}"
    );
    assert!(
        rendered.contains("0755"),
        "error must name the directory mode: {rendered}"
    );
    assert!(
        !backend::store_exists(loose_root.path()),
        "refused open must not create data.mdb"
    );
    assert_eq!(
        std::fs::symlink_metadata(&loose_store)
            .expect("loose store metadata")
            .permissions()
            .mode()
            & 0o777,
        0o755,
        "refused open must not silently chmod the directory"
    );

    let env_error = LmdbEnv::open(&loose_store, 1 << 20)
        .expect_err("0755 store directory must be refused by LmdbEnv::open");
    assert!(
        matches!(
            env_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o755 },
            } if path == &loose_store
        ),
        "unexpected LmdbEnv::open error: {env_error:?}"
    );

    for bad_mode in [
        0o750, 0o740, 0o720, 0o710, 0o705, 0o704, 0o702, 0o701, 0o777, 0o2755,
    ] {
        std::fs::set_permissions(&loose_store, std::fs::Permissions::from_mode(bad_mode))
            .expect("chmod bad mode");
        let actual_mode = std::fs::symlink_metadata(&loose_store)
            .expect("store metadata")
            .permissions()
            .mode()
            & 0o7777;
        let error = LmdbEnv::open(&loose_store, 1 << 20)
            .expect_err("any group or other permission bit must be refused");
        assert!(
            matches!(
                error,
                StorageError::InsecureStoreDirectory {
                    ref path,
                    issue: StoreDirectoryIssue::GroupOrOtherAccess { mode },
                } if path == &loose_store && mode == actual_mode
            ),
            "unexpected error for mode {bad_mode:04o}: {error:?}"
        );
    }

    // Copy only `data.mdb` (no `lock.mdb`) so refusal proves LMDB never recreated `lock.mdb`,
    // and writable recovery afterwards proves heed never cached a `READ_ONLY` env (`BadOpenOptions`).
    let seeded_root = tempfile::tempdir().expect("seeded tempdir");
    let _seeded = LmdbBackend::open(seeded_root.path())
        .await
        .expect("seeded store opens");
    let copied_root = tempfile::tempdir().expect("copied tempdir");
    let copied_store = backend::store_dir(copied_root.path());
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&copied_store)
        .expect("create copied store dir");
    std::fs::copy(
        backend::store_file(seeded_root.path()),
        backend::store_file(copied_root.path()),
    )
    .expect("copy data.mdb only");
    std::fs::set_permissions(&copied_store, std::fs::Permissions::from_mode(0o755))
        .expect("chmod copied store 0755");

    let existing_error = LmdbBackend::open_existing(copied_root.path())
        .await
        .expect_err("0755 store directory must be refused by LmdbBackend::open_existing");
    assert!(
        matches!(
            existing_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o755 },
            } if path == &copied_store
        ),
        "unexpected open_existing error: {existing_error:?}"
    );
    let existing_rendered = existing_error.to_string();
    assert!(existing_rendered.contains(&copied_store.display().to_string()));
    assert!(existing_rendered.contains("0755"));
    assert!(
        !copied_store.join("lock.mdb").exists(),
        "refused open_existing must not let LMDB recreate lock.mdb"
    );

    let env_existing_error = LmdbEnv::open_existing(&copied_store, 1 << 20)
        .expect_err("0755 store directory must be refused by LmdbEnv::open_existing");
    assert!(
        matches!(
            env_existing_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o755 },
            } if path == &copied_store
        ),
        "unexpected LmdbEnv::open_existing error: {env_existing_error:?}"
    );
    assert!(
        !copied_store.join("lock.mdb").exists(),
        "refused LmdbEnv::open_existing must not let LMDB recreate lock.mdb"
    );

    std::fs::set_permissions(&copied_store, std::fs::Permissions::from_mode(0o700))
        .expect("restore copied store to 0700");
    LmdbBackend::open(copied_root.path())
        .await
        .expect("writable open succeeds after 0700 fix, proving refused read-only open never touched heed's registry");

    let readonly_root = tempfile::tempdir().expect("readonly tempdir");
    let readonly_store = backend::store_dir(readonly_root.path());
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&readonly_store)
        .expect("create readonly store dir");
    std::fs::copy(
        backend::store_file(seeded_root.path()),
        backend::store_file(readonly_root.path()),
    )
    .expect("copy data.mdb");
    std::fs::set_permissions(&readonly_store, std::fs::Permissions::from_mode(0o755))
        .expect("chmod readonly store 0755");
    LmdbBackend::open_existing(readonly_root.path())
        .await
        .expect_err("0755 readonly copy must be refused");
    std::fs::set_permissions(&readonly_store, std::fs::Permissions::from_mode(0o700))
        .expect("restore readonly store to 0700");
    LmdbBackend::open_existing(readonly_root.path())
        .await
        .expect("fixing the mode to 0700 lets open_existing succeed");

    let newline_parent = tempfile::tempdir().expect("newline tempdir");
    let newline_root = newline_parent.path().join("store\nforged: ok");
    let newline_store = backend::store_dir(&newline_root);
    std::fs::create_dir_all(&newline_store).expect("create newline store dir");
    std::fs::set_permissions(&newline_store, std::fs::Permissions::from_mode(0o755))
        .expect("chmod newline store 0755");
    let newline_error = LmdbBackend::open(&newline_root)
        .await
        .expect_err("newline-bearing 0755 store must be refused");
    let newline_rendered = newline_error.to_string();
    assert_eq!(
        newline_rendered.lines().count(),
        1,
        "rendered error must stay on one line: {newline_rendered:?}"
    );
    assert!(
        !newline_rendered.chars().any(char::is_control),
        "rendered error must escape control characters: {newline_rendered:?}"
    );
    assert!(newline_rendered.contains(r"store\nforged: ok"));

    let seeded_store = backend::store_dir(seeded_root.path());
    std::fs::set_permissions(&seeded_store, std::fs::Permissions::from_mode(0o755))
        .expect("widen already-opened store to 0755");
    let reopen_error = LmdbBackend::open(seeded_root.path())
        .await
        .expect_err("widening an already-opened store must still be refused on reopen");
    assert!(
        matches!(
            reopen_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o755 },
            } if path == &seeded_store
        ),
        "unexpected reopen error: {reopen_error:?}"
    );

    let setgid_root = tempfile::tempdir().expect("setgid tempdir");
    let setgid_store = backend::store_dir(setgid_root.path());
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&setgid_store)
        .expect("create store dir");
    std::fs::set_permissions(&setgid_store, std::fs::Permissions::from_mode(0o2700))
        .expect("set 02700");
    LmdbBackend::open(setgid_root.path())
        .await
        .expect("02700 carries no group/other access and must still open");
}

#[cfg(all(feature = "lmdb", unix))]
#[tokio::test]
async fn a_symlinked_store_directory_is_refused() {
    use std::os::unix::fs::DirBuilderExt;

    use nostream_storage::{LmdbBackend, LmdbEnv, StorageError, StoreDirectoryIssue, backend};

    let root = tempfile::tempdir().expect("tempdir");
    let target = tempfile::tempdir().expect("target tempdir");
    let real_store = target.path().join("real-lmdb");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&real_store)
        .expect("create 0700 target dir");

    let link_store = backend::store_dir(root.path());
    std::os::unix::fs::symlink(&real_store, &link_store).expect("create symlink");

    let open_error = LmdbBackend::open(root.path())
        .await
        .expect_err("symlinked store directory must be refused by LmdbBackend::open");
    assert!(
        matches!(
            open_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::Symlink,
            } if path == &link_store
        ),
        "unexpected open error: {open_error:?}"
    );
    assert!(
        std::fs::read_dir(&real_store)
            .expect("read real store")
            .next()
            .is_none(),
        "refused open must not create files inside the symlink target"
    );

    let existing_error = LmdbBackend::open_existing(root.path())
        .await
        .expect_err("symlinked store directory must be refused by LmdbBackend::open_existing");
    assert!(
        matches!(
            existing_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::Symlink,
            } if path == &link_store
        ),
        "unexpected open_existing error: {existing_error:?}"
    );

    let trailing_slash = PathBuf::from(format!("{}/", link_store.display()));
    let trailing_dot = link_store.join(".");
    for variant in [&trailing_slash, &trailing_dot] {
        let error = LmdbEnv::open(variant, 1 << 20)
            .expect_err("trailing slash/dot on a symlink must still be refused by open");
        assert!(
            matches!(
                error,
                StorageError::InsecureStoreDirectory {
                    issue: StoreDirectoryIssue::Symlink,
                    ..
                }
            ),
            "unexpected open error for {}: {error:?}",
            variant.display()
        );
        let error = LmdbEnv::open_existing(variant, 1 << 20)
            .expect_err("trailing slash/dot on a symlink must still be refused by open_existing");
        assert!(
            matches!(
                error,
                StorageError::InsecureStoreDirectory {
                    issue: StoreDirectoryIssue::Symlink,
                    ..
                }
            ),
            "unexpected open_existing error for {}: {error:?}",
            variant.display()
        );
    }

    let dangling_root = tempfile::tempdir().expect("dangling tempdir");
    let dangling_target = dangling_root.path().join("missing-target");
    let dangling_store = backend::store_dir(dangling_root.path());
    std::os::unix::fs::symlink(&dangling_target, &dangling_store).expect("create dangling symlink");

    let dangling_open_error = LmdbBackend::open(dangling_root.path())
        .await
        .expect_err("dangling symlink must be refused by open");
    assert!(
        matches!(
            dangling_open_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::Symlink,
            } if path == &dangling_store
        ),
        "unexpected dangling open error: {dangling_open_error:?}"
    );
    assert!(
        !dangling_target.exists(),
        "refusing a dangling symlink must not create its target"
    );

    let dangling_existing_error = LmdbEnv::open_existing(&dangling_store, 1 << 20)
        .expect_err("dangling symlink must be refused by open_existing");
    assert!(
        matches!(
            dangling_existing_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::Symlink,
            } if path == &dangling_store
        ),
        "unexpected dangling open_existing error: {dangling_existing_error:?}"
    );
}

#[cfg(feature = "lmdb")]
#[tokio::test]
async fn a_non_directory_store_path_is_refused() {
    use nostream_storage::{LmdbBackend, StorageError, StoreDirectoryIssue, backend};

    let root = tempfile::tempdir().expect("tempdir");
    let file_store = backend::store_dir(root.path());
    std::fs::write(&file_store, b"not a directory").expect("write regular file");

    let open_error = LmdbBackend::open(root.path())
        .await
        .expect_err("regular file at store path must be refused by open");
    assert!(
        matches!(
            open_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::NotADirectory,
            } if path == &file_store
        ),
        "unexpected open error: {open_error:?}"
    );

    let existing_error = LmdbBackend::open_existing(root.path())
        .await
        .expect_err("regular file at store path must be refused by open_existing");
    assert!(
        matches!(
            existing_error,
            StorageError::InsecureStoreDirectory {
                ref path,
                issue: StoreDirectoryIssue::NotADirectory,
            } if path == &file_store
        ),
        "unexpected open_existing error: {existing_error:?}"
    );
}

#[cfg(feature = "lmdb")]
#[test]
fn open_existing_on_a_missing_store_directory_keeps_the_open_lmdb_error() {
    use nostream_storage::{LmdbEnv, StorageError, backend};

    let root = tempfile::tempdir().expect("tempdir");
    let missing_store = backend::store_dir(root.path());

    let error = LmdbEnv::open_existing(&missing_store, 1 << 20)
        .expect_err("missing store directory must fail open_existing");
    assert!(
        matches!(error, StorageError::OpenLmdb { ref path, .. } if path == &missing_store),
        "unexpected error: {error:?}"
    );
    assert!(
        !missing_store.exists(),
        "open_existing must not create a missing directory"
    );
}

#[cfg(feature = "lmdb")]
#[tokio::test]
async fn open_existing_names_missing_newer_databases_and_creates_nothing() {
    use heed::types::Bytes;

    use nostream_storage::lmdb::LMDB_MAP_SIZE;
    use nostream_storage::{LmdbBackend, LmdbEnv, StorageError, backend};

    // The 30 named databases of a store written before peering payments were added.
    const LEGACY_DATABASES: [&str; 30] = [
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

    let root = tempfile::tempdir().expect("tempdir");
    let store = backend::store_dir(root.path());
    let environment = LmdbEnv::open(&store, LMDB_MAP_SIZE).expect("legacy store opens");
    {
        let mut transaction = environment
            .env()
            .write_txn()
            .expect("legacy write transaction opens");
        for name in LEGACY_DATABASES {
            environment
                .env()
                .create_database::<Bytes, Bytes>(&mut transaction, Some(name))
                .expect("legacy database creates");
        }
        transaction.commit().expect("legacy schema commits");
    }
    let env = environment.env().clone();
    drop(environment);
    env.prepare_for_closing().wait();

    let data_file = backend::store_file(root.path());
    let before = std::fs::read(&data_file).expect("the legacy data file reads");
    let error = LmdbBackend::open_existing(root.path())
        .await
        .expect_err("a store missing newer databases must be refused");
    assert!(
        matches!(error, StorageError::OutdatedStore { .. }),
        "unexpected error: {error:?}"
    );
    let rendered = error.to_string();
    assert!(
        rendered.contains("peering_payments, peering_payments_by_status_period_end"),
        "the refusal names every missing database: {rendered}"
    );
    assert!(
        rendered.contains("Upgrade prerequisite"),
        "the refusal names the upgrade prerequisite: {rendered}"
    );
    assert!(
        rendered.contains("writable build") && rendered.contains("`LmdbBackend::open`"),
        "the prerequisite gives the operator a writable open: {rendered}"
    );
    assert!(
        rendered.contains("initialization-only writable open with the relay stopped"),
        "the prerequisite names an initialization-only open with the relay offline: {rendered}"
    );
    assert!(
        rendered.contains("not `nostreamd`") && rendered.contains("relay.restarted"),
        "the prerequisite refuses daemon startup and says why: {rendered}"
    );
    assert!(
        rendered.contains("not `--verify`"),
        "the prerequisite is explicit that verification is not the writable open: {rendered}"
    );
    assert!(
        rendered.contains(&store.display().to_string()),
        "the refusal names the store: {rendered}"
    );
    assert_eq!(
        std::fs::read(&data_file).expect("the data file reads after refusal"),
        before,
        "read-only open_existing did not create the missing named databases or mutate rows"
    );
}
