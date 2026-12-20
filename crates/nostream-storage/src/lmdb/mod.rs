//! The LMDB backend: one environment, the 32 named databases, and the ten repository traits.
//! Mirrors `src/repositories/` through the seam the Postgres backend also implements, and
//! `docs/rewrite/decisions/0011-lmdb-backend.md` records why each choice below was made.
//!
//! Every heed call runs inside `tokio::task::spawn_blocking`, because `Env::write_txn` blocks
//! its thread on the single writer's mutex and a read transaction must not be held across an
//! await. A repository method is one whole write transaction, so it is atomic across every
//! database it touches.

mod encoding;
mod events;
mod invoices;
mod metadata;
mod migration;
mod notifications;
mod peering_payments;
mod rows;
mod search;
mod users;

pub use search::{
    SEARCH_INDEX_DB, SEARCH_INDEX_MARKER, SEARCH_INDEX_VERSION, term_key, term_range,
};
#[doc(hidden)]
pub use search::{SearchQuery, terms as search_terms};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use chrono::Utc;
use heed::types::Bytes;
use heed::{Database, Env, RoTxn, RwTxn};
use nostream_config::Settings;
use nostream_core::{EventId, Filter, Kind, Pubkey};

use crate::backend::LmdbEnv;
use crate::error::StorageError;
use crate::repositories::{
    ActionableTarget, CreateInviteCodeOptions, DeliveryLogEntry, DeliveryLogFilters, DvmJob,
    DvmJobRepository, DvmJobUpdate, EmptyTagRule, EventCleanCriteria, EventPurgeCounts,
    EventRecord, EventRepository, EventRetentionOptions, InviteCode, InviteCodeRepository, Invoice,
    InvoiceRepository, InvoiceStatus, NewDeliveryLogEntry, NewReport, Nip05Verification,
    Nip05VerificationRepository, NotificationDeliveryLogRepository, NotificationOutboxRepository,
    OutboxMessage, OutboxPayload, PeeringPayment, PeeringPaymentCursor, PeeringPaymentRepository,
    QueryStream, ReconciliationItem, Report, ReportRepository, ScanCursor, SearchRule,
    StorageFuture, StreamedEvent, User, UserPatch, UserRepository,
};

/// The fixed map size every environment is opened with: `Env::resize` is `unsafe` and this
/// crate has one audited `unsafe` call, so the map is preallocated at 64 GiB and never grown.
///
/// shortcut: the map is fixed at 64 GiB and never grown; upgrade when a deployment's data can
/// approach it, which needs `Env::resize` (a second `unsafe` call) or a refusal at open.
pub const LMDB_MAP_SIZE: usize = 64 << 30;

/// The number of named databases the environment reserves, comfortably above the 32 it opens.
///
/// shortcut: 32 databases open under a reserve of 64; upgrade when the next repository or a
/// new query path crosses that reserve, which moves this value and every store's reopen path.
pub const LMDB_MAX_DBS: u32 = 64;

/// The number of concurrent read transactions the environment reserves.
pub const LMDB_MAX_READERS: u32 = 512;

/// The largest page a read materialises, however large a limit the wire asks for.
///
/// `limits.client.subscription.maxLimit` is the relay's own bound, but it is applied only when
/// the deployment sets it, and a request reaches the store before some of those gates; this is
/// the backend's bound, so no page a read materialises exceeds it. A multi-filter read holds one
/// such page per filter, and a reconciliation over `ids` holds the request's own id list when
/// its criteria are exact — a prefix criterion is a byte range over the id field, so it takes
/// the bounded scan instead. 5 000 is exactly the shipped `maxLimit`
/// (`resources/default-settings.yaml`), so the clamp cannot shorten a page a configured relay
/// would have served.
pub(crate) const MAX_PAGE_KEYS: usize = 5_000;

/// The retention batch size (`RETENTION_BATCH_SIZE`).
pub(crate) const RETENTION_BATCH_SIZE: usize = 1_000;

/// How many rows one stream poll copies before it drops its read transaction.
pub(crate) const STREAM_BATCH_ITEMS: usize = 256;

/// How many index keys one reconciliation poll evaluates before it drops its read transaction.
/// A filter that matches few of the keys it walks ends a batch on this count rather than on
/// [`STREAM_BATCH_ITEMS`], so the transaction never spans a whole range.
pub(crate) const STREAM_BATCH_KEYS: usize = 256;

/// The settings gates the capture reads per query.
///
/// The NIP-50 pair is what a search has to be answered under: whether the feature is on, how
/// many characters of the query survive `nip50.maxQueryLength`, and whether `nip50.language` is
/// the one text-search configuration this store's index reproduces. The language travels as that
/// flag rather than by name so the struct stays `Copy`, and the refusal's message is static.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gates {
    pub(crate) nip50: bool,
    pub(crate) max_query_length: u64,
    pub(crate) language_simple: bool,
    pub(crate) nip56: bool,
}

impl Default for Gates {
    fn default() -> Self {
        Self {
            nip50: false,
            max_query_length: search::DEFAULT_MAX_SEARCH_QUERY_LENGTH,
            language_simple: true,
            nip56: false,
        }
    }
}

/// The named databases of one environment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Databases {
    pub(crate) events: Database<Bytes, Bytes>,
    pub(crate) events_by_created_at: Database<Bytes, Bytes>,
    pub(crate) events_by_author: Database<Bytes, Bytes>,
    pub(crate) events_deleted: Database<Bytes, Bytes>,
    pub(crate) events_expiring: Database<Bytes, Bytes>,
    pub(crate) replaceable: Database<Bytes, Bytes>,
    pub(crate) tags: Database<Bytes, Bytes>,
    pub(crate) users: Database<Bytes, Bytes>,
    pub(crate) invoices: Database<Bytes, Bytes>,
    pub(crate) invoices_pending: Database<Bytes, Bytes>,
    pub(crate) nip05: Database<Bytes, Bytes>,
    pub(crate) nip05_by_last_checked_at: Database<Bytes, Bytes>,
    pub(crate) invite_codes: Database<Bytes, Bytes>,
    pub(crate) invite_codes_by_created_at: Database<Bytes, Bytes>,
    pub(crate) invite_codes_by_expires_at: Database<Bytes, Bytes>,
    pub(crate) dvm_jobs: Database<Bytes, Bytes>,
    pub(crate) dvm_jobs_by_status_created_at: Database<Bytes, Bytes>,
    pub(crate) reports: Database<Bytes, Bytes>,
    pub(crate) reports_by_event_id: Database<Bytes, Bytes>,
    pub(crate) reports_actionable_by_created_at: Database<Bytes, Bytes>,
    pub(crate) reports_actionable_event: Database<Bytes, Bytes>,
    pub(crate) reports_actionable_pubkey: Database<Bytes, Bytes>,
    pub(crate) outbox: Database<Bytes, Bytes>,
    pub(crate) outbox_by_status_created_at: Database<Bytes, Bytes>,
    pub(crate) outbox_by_status_updated_at: Database<Bytes, Bytes>,
    pub(crate) notification_delivery_log: Database<Bytes, Bytes>,
    pub(crate) delivery_log_by_created_at: Database<Bytes, Bytes>,
    pub(crate) delivery_log_by_outbox: Database<Bytes, Bytes>,
    pub(crate) peering_payments: Database<Bytes, Bytes>,
    pub(crate) peering_payments_by_status_period_end: Database<Bytes, Bytes>,
    pub(crate) events_by_term: Database<Bytes, Bytes>,
    pub(crate) meta: Database<Bytes, Bytes>,
}

impl Databases {
    /// Creates (or opens) every database inside the caller's write transaction.
    fn create(env: &Env, txn: &mut RwTxn<'_>) -> Result<Self, StorageError> {
        Ok(Self {
            events: env.create_database(txn, Some("events"))?,
            events_by_created_at: env.create_database(txn, Some("events_by_created_at"))?,
            events_by_author: env.create_database(txn, Some("events_by_author"))?,
            events_deleted: env.create_database(txn, Some("events_deleted"))?,
            events_expiring: env.create_database(txn, Some("events_expiring"))?,
            replaceable: env.create_database(txn, Some("replaceable"))?,
            tags: env.create_database(txn, Some("tags"))?,
            users: env.create_database(txn, Some("users"))?,
            invoices: env.create_database(txn, Some("invoices"))?,
            invoices_pending: env.create_database(txn, Some("invoices_pending"))?,
            nip05: env.create_database(txn, Some("nip05_verifications"))?,
            nip05_by_last_checked_at: env.create_database(txn, Some("nip05_by_last_checked_at"))?,
            invite_codes: env.create_database(txn, Some("invite_codes"))?,
            invite_codes_by_created_at: env
                .create_database(txn, Some("invite_codes_by_created_at"))?,
            invite_codes_by_expires_at: env
                .create_database(txn, Some("invite_codes_by_expires_at"))?,
            dvm_jobs: env.create_database(txn, Some("dvm_jobs"))?,
            dvm_jobs_by_status_created_at: env
                .create_database(txn, Some("dvm_jobs_by_status_created_at"))?,
            reports: env.create_database(txn, Some("reports"))?,
            reports_by_event_id: env.create_database(txn, Some("reports_by_event_id"))?,
            reports_actionable_by_created_at: env
                .create_database(txn, Some("reports_actionable_by_created_at"))?,
            reports_actionable_event: env.create_database(txn, Some("reports_actionable_event"))?,
            reports_actionable_pubkey: env
                .create_database(txn, Some("reports_actionable_pubkey"))?,
            outbox: env.create_database(txn, Some("notification_outbox"))?,
            outbox_by_status_created_at: env
                .create_database(txn, Some("outbox_by_status_created_at"))?,
            outbox_by_status_updated_at: env
                .create_database(txn, Some("outbox_by_status_updated_at"))?,
            notification_delivery_log: env
                .create_database(txn, Some("notification_delivery_log"))?,
            delivery_log_by_created_at: env
                .create_database(txn, Some("delivery_log_by_created_at"))?,
            delivery_log_by_outbox: env.create_database(txn, Some("delivery_log_by_outbox"))?,
            peering_payments: env.create_database(txn, Some("peering_payments"))?,
            peering_payments_by_status_period_end: env
                .create_database(txn, Some("peering_payments_by_status_period_end"))?,
            events_by_term: env.create_database(txn, Some(search::SEARCH_INDEX_DB))?,
            meta: env.create_database(txn, Some("meta"))?,
        })
    }
    /// Opens every database by name, refusing a store that lacks one.
    ///
    /// The migration tool's verify reads a store it did not create, so `create_database` is
    /// wrong there: a missing database must be an error rather than a new one.
    fn open(env: &Env, txn: &RoTxn<'_>) -> Result<Self, StorageError> {
        Ok(Self {
            events: open_named(env, txn, "events")?,
            events_by_created_at: open_named(env, txn, "events_by_created_at")?,
            events_by_author: open_named(env, txn, "events_by_author")?,
            events_deleted: open_named(env, txn, "events_deleted")?,
            events_expiring: open_named(env, txn, "events_expiring")?,
            replaceable: open_named(env, txn, "replaceable")?,
            tags: open_named(env, txn, "tags")?,
            users: open_named(env, txn, "users")?,
            invoices: open_named(env, txn, "invoices")?,
            invoices_pending: open_named(env, txn, "invoices_pending")?,
            nip05: open_named(env, txn, "nip05_verifications")?,
            nip05_by_last_checked_at: open_named(env, txn, "nip05_by_last_checked_at")?,
            invite_codes: open_named(env, txn, "invite_codes")?,
            invite_codes_by_created_at: open_named(env, txn, "invite_codes_by_created_at")?,
            invite_codes_by_expires_at: open_named(env, txn, "invite_codes_by_expires_at")?,
            dvm_jobs: open_named(env, txn, "dvm_jobs")?,
            dvm_jobs_by_status_created_at: open_named(env, txn, "dvm_jobs_by_status_created_at")?,
            reports: open_named(env, txn, "reports")?,
            reports_by_event_id: open_named(env, txn, "reports_by_event_id")?,
            reports_actionable_by_created_at: open_named(
                env,
                txn,
                "reports_actionable_by_created_at",
            )?,
            reports_actionable_event: open_named(env, txn, "reports_actionable_event")?,
            reports_actionable_pubkey: open_named(env, txn, "reports_actionable_pubkey")?,
            outbox: open_named(env, txn, "notification_outbox")?,
            outbox_by_status_created_at: open_named(env, txn, "outbox_by_status_created_at")?,
            outbox_by_status_updated_at: open_named(env, txn, "outbox_by_status_updated_at")?,
            notification_delivery_log: open_named(env, txn, "notification_delivery_log")?,
            delivery_log_by_created_at: open_named(env, txn, "delivery_log_by_created_at")?,
            delivery_log_by_outbox: open_named(env, txn, "delivery_log_by_outbox")?,
            peering_payments: open_named(env, txn, "peering_payments")?,
            peering_payments_by_status_period_end: open_named(
                env,
                txn,
                "peering_payments_by_status_period_end",
            )?,
            events_by_term: open_named(env, txn, search::SEARCH_INDEX_DB)?,
            meta: open_named(env, txn, "meta")?,
        })
    }
}

/// One named database of an existing environment, or [`StorageError::MissingDatabase`] when the
/// store does not hold it.
fn open_named(
    env: &Env,
    txn: &RoTxn<'_>,
    name: &'static str,
) -> Result<Database<Bytes, Bytes>, StorageError> {
    env.open_database(txn, Some(name))?
        .ok_or(StorageError::MissingDatabase { name })
}

/// How much of the fixed map one store has used (`Env::non_free_pages_size`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapUsage {
    /// The ceiling the store never grows past.
    pub map_size: usize,
    /// The bytes the pages in use occupy, as of the last committed transaction.
    pub used_bytes: u64,
}

/// One lock per store path, held by [`LmdbBackend::open`] across the marker read, its comparison
/// and the whole rebuild, so two opens of one store cannot both decide the index is stale.
///
/// Per path rather than one process-wide lock, because a single lock would hold one store's cold
/// start against every other store's open and buy nothing. An entry is created per store path and
/// left in place after use: the map is bounded by the number of distinct store paths a process
/// opens, which is the number of stores it owns, so it is not a leak.
///
/// `LazyLock` rather than a `const` initialiser because `HashMap::new` is not a `const fn` on this
/// toolchain; it is the standard library's only way to hold a map in a `static`.
static INDEX_REBUILDS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The lock that serialises index rebuilds at `path`, keyed by the canonical path heed itself
/// keys its own environment cache by, so two spellings of one directory share one lock.
fn rebuild_lock(path: &Path) -> Arc<Mutex<()>> {
    let mut locks = INDEX_REBUILDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Arc::clone(locks.entry(path.to_path_buf()).or_default())
}

/// The file beside `data.mdb` whose exclusive lock serialises the search-index check and rebuild
/// between processes.
pub const REBUILD_LOCK_FILE: &str = "search-index.lock";

/// Takes the exclusive, process-wide advisory lock on `<path>/search-index.lock`, waiting for a
/// holder in another process. The lock goes with the returned file, and with the process.
fn lock_rebuild_file(path: &Path) -> Result<std::fs::File, StorageError> {
    let lock_path = path.join(REBUILD_LOCK_FILE);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // 0600, matching the LMDB dataset files beside it rather than taking the host umask.
        options.mode(0o600);
    }
    let locked = options
        .open(&lock_path)
        .and_then(|file| file.lock().map(|()| file));
    locked.map_err(|source| StorageError::RebuildLock {
        path: lock_path,
        source,
    })
}
/// An embedded LMDB event store with its metadata tail, built from the root a caller supplies.
#[derive(Debug, Clone)]
pub struct LmdbBackend {
    env: Env,
    databases: Databases,
    settings: Option<Arc<Settings>>,
}

impl LmdbBackend {
    /// Opens (creating if needed) the store under `<root>/lmdb` and creates every database.
    ///
    /// The usage it reports is what the map's approach to [`LMDB_MAP_SIZE`] is read from: the
    /// store never grows, so an operator sees it coming here rather than at the first failed
    /// write.
    ///
    /// Two opens of one store serialise on the per-path rebuild lock across the marker read and
    /// any rebuild, so one store's index is rebuilt once however many callers open it at the
    /// same time; the comparison below is only sound while nothing else moves the marker.
    pub async fn open(root: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let root = root.into();
        // One home for the shape, shared with the writable opener and the CLI.
        let path = crate::backend::store_dir(&root);
        let opened = tokio::task::spawn_blocking(move || {
            let environment = LmdbEnv::open(&path, LMDB_MAP_SIZE)?;
            let handle = environment.env().clone();
            #[cfg(test)]
            rendezvous::await_partner(handle.path());
            // A `std::sync::Mutex` taken here and dropped before the usage read: the whole of it
            // runs on this blocking thread, so nothing holds it across an await, and no other
            // code takes it, so it orders against nothing else.
            let rebuilding = rebuild_lock(handle.path());
            let rebuilding = rebuilding
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // The same section, across processes: the relay and a `--mcp-stdio` sidecar open one
            // store (#1206), and LMDB serialises their write transactions but not this
            // read-modify-write. The operating system drops the lock with its holder, so a
            // process killed mid-rebuild leaves nothing to recover (ADR 0012 D9).
            let across_processes = lock_rebuild_file(handle.path())?;
            let mut transaction = handle.write_txn()?;
            let databases = Databases::create(&handle, &mut transaction)?;
            let marker = databases
                .meta
                .get(&transaction, search::SEARCH_INDEX_MARKER)?
                .map(<[u8]>::to_vec);
            transaction.commit()?;
            // An index that was never built, or one a previous tokeniser wrote, is replaced
            // before the store is handed out, so no search can read a half-built index.
            if marker.as_deref() != Some(&[search::SEARCH_INDEX_VERSION][..]) {
                search::rebuild(&handle, &databases)?;
            }
            drop(across_processes);
            drop(rebuilding);
            let used_bytes = handle.non_free_pages_size()?;
            Ok::<_, StorageError>((environment, databases, used_bytes))
        })
        .await
        .map_err(|_| StorageError::LmdbTaskCancelled)??;
        let (environment, databases, used_bytes) = opened;

        tracing::info!(
            path = %environment.path().display(),
            map_size = LMDB_MAP_SIZE,
            used_bytes,
            used_percent = used_bytes as f64 / LMDB_MAP_SIZE as f64 * 100.0,
            "the lmdb store is open"
        );

        Ok(Self {
            env: environment.env().clone(),
            databases,
            settings: None,
        })
    }

    /// Opens the existing store under `<root>/lmdb` for reading only, and creates nothing.
    ///
    /// The migration tool's verify path uses this instead of [`open`](Self::open): that one
    /// `create_dir_all`s and `create_database`s, so verifying a store that is not there answers
    /// with a fresh empty environment and every table short. Here a missing environment or a
    /// missing database is an error.
    ///
    /// heed's process-global registry answers `BadOpenOptions` for a second open of one path
    /// with different options, and it keeps the environment registered for the life of the
    /// process, so dropping a handle does not free the path: a process that holds this root
    /// writable cannot also open it read-only, and one that needs the writable root afterwards
    /// must not open it here first.
    pub async fn open_existing(root: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let root = root.into();
        // One home for the shape, shared with the writable opener and the CLI.
        let path = crate::backend::store_dir(&root);
        let opened = tokio::task::spawn_blocking(move || {
            let environment = LmdbEnv::open_existing(&path, LMDB_MAP_SIZE)?;
            let handle = environment.env().clone();
            let transaction = handle.read_txn()?;
            let databases = Databases::open(&handle, &transaction)?;
            // heed only publishes the database handles a transaction opened once that
            // transaction commits; a dropped read transaction leaves them unusable, and a
            // fresh process - which has no earlier committed open to inherit them from -
            // answers `Invalid argument` on its first read.
            transaction.commit()?;
            Ok::<_, StorageError>((environment, databases))
        })
        .await
        .map_err(|_| StorageError::LmdbTaskCancelled)??;
        let (environment, databases) = opened;

        tracing::info!(
            path = %environment.path().display(),
            "the lmdb store is open for reading"
        );

        Ok(Self {
            env: environment.env().clone(),
            databases,
            settings: None,
        })
    }

    /// How much of the fixed map the store has used, for an operator's tooling and the log
    /// line [`open`](Self::open) writes.
    ///
    /// `Env::non_free_pages_size` opens a read transaction and walks every named database, so
    /// it runs on the blocking pool (D7) rather than on the caller's runtime worker.
    pub async fn map_usage(&self) -> Result<MapUsage, StorageError> {
        let env = self.env.clone();
        tokio::task::spawn_blocking(move || {
            Ok(MapUsage {
                map_size: LMDB_MAP_SIZE,
                used_bytes: env.non_free_pages_size()?,
            })
        })
        .await
        .map_err(|_| StorageError::LmdbTaskCancelled)?
    }

    /// Supplies the `nip50`/`nip56` gates. Absent settings mean both features are off.
    pub fn with_settings(mut self, settings: Arc<Settings>) -> Self {
        self.settings = Some(settings);
        self
    }

    /// The environment handle, for an operator's tooling.
    pub fn env(&self) -> &Env {
        &self.env
    }

    pub(crate) fn gates(&self) -> Gates {
        let Some(settings) = &self.settings else {
            return Gates::default();
        };
        Gates {
            nip50: settings
                .nip50
                .as_ref()
                .is_some_and(|nip50| nip50.enabled == Some(true)),
            max_query_length: settings
                .nip50
                .as_ref()
                .and_then(|nip50| nip50.max_query_length)
                .unwrap_or(search::DEFAULT_MAX_SEARCH_QUERY_LENGTH),
            language_simple: settings
                .nip50
                .as_ref()
                .and_then(|nip50| nip50.language.as_deref())
                .is_none_or(|language| language == search::SEARCH_LANGUAGE),
            nip56: settings
                .nip56
                .as_ref()
                .is_some_and(|nip56| nip56.enabled && nip56.hide_actionable_reports),
        }
    }

    /// Runs one write transaction on the blocking pool; an error rolls it back.
    pub(crate) async fn write<T, F>(&self, work: F) -> Result<T, StorageError>
    where
        T: Send + 'static,
        F: FnOnce(&mut RwTxn<'_>, &Databases) -> Result<T, StorageError> + Send + 'static,
    {
        let env = self.env.clone();
        let databases = self.databases;
        tokio::task::spawn_blocking(move || {
            let mut transaction = env.write_txn()?;
            let value = work(&mut transaction, &databases)?;
            transaction.commit()?;
            Ok(value)
        })
        .await
        .map_err(|_| StorageError::LmdbTaskCancelled)?
    }

    /// Runs one read transaction on the blocking pool.
    pub(crate) async fn read<T, F>(&self, work: F) -> Result<T, StorageError>
    where
        T: Send + 'static,
        F: FnOnce(&RoTxn<'_>, &Databases) -> Result<T, StorageError> + Send + 'static,
    {
        let env = self.env.clone();
        let databases = self.databases;
        tokio::task::spawn_blocking(move || {
            let transaction = env.read_txn()?;
            work(&transaction, &databases)
        })
        .await
        .map_err(|_| StorageError::LmdbTaskCancelled)?
    }
}

/// The error a criteria delete stops with: the plain failure when no batch had committed, and
/// [`StorageError::Partial`] carrying the rows that did, so a run that got half-way through can
/// never be read as a run that changed nothing.
fn partial_delete(deleted: u64, cause: StorageError) -> StorageError {
    if deleted == 0 {
        return cause;
    }

    StorageError::Partial {
        deleted,
        cause: Box::new(cause),
    }
}

impl EventRepository for LmdbBackend {
    fn create<'a>(&'a self, record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let record = record.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                events::create(txn, databases, std::slice::from_ref(&record), now)
            })
            .await
        })
    }

    fn create_many<'a>(&'a self, records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let records = records.to_vec();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| events::create(txn, databases, &records, now))
                .await
        })
    }

    fn upsert<'a>(&'a self, record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let record = record.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| events::upsert(txn, databases, &record, now))
                .await
        })
    }

    fn upsert_many<'a>(&'a self, records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let records = records.to_vec();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| events::upsert_many(txn, databases, &records, now))
                .await
        })
    }

    fn find_by_filters<'a>(
        &'a self,
        filters: &'a [Filter],
    ) -> StorageFuture<'a, QueryStream<'a, StreamedEvent>> {
        Box::pin(async move {
            let filters = filters.to_vec();
            let gates = self.gates();
            let now = Utc::now().timestamp();
            let page = self
                .read(move |txn, databases| events::page(txn, databases, &filters, &gates, now))
                .await?;
            let stream: QueryStream<'_, StreamedEvent> = Box::pin(events::ValuesStream::new(
                self.env.clone(),
                self.databases,
                &page,
            ));
            Ok(stream)
        })
    }

    fn count_by_filters<'a>(&'a self, filters: &'a [Filter]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let filters = filters.to_vec();
            let gates = self.gates();
            let now = Utc::now().timestamp();
            self.read(move |txn, databases| events::count(txn, databases, &filters, &gates, now))
                .await
        })
    }

    /// LMDB answers a searched filter from `events_by_term` under the `simple` tokeniser
    /// (`search.rs`), which is Postgres' `ToTsvector { language: "simple" }` rule; with the gate
    /// off no terms resolve, no predicate is applied, and the relay's own matcher is what decides.
    fn search_rule(&self) -> SearchRule {
        if self.gates().nip50 {
            SearchRule::ToTsvector {
                language: search::SEARCH_LANGUAGE.to_owned(),
            }
        } else {
            SearchRule::SubstringTerms
        }
    }

    /// LMDB's tag index holds no empty value: `encoding::tag_entries` writes a key only when the
    /// value is non-empty (`encoding.rs:387`), so the criterion `""` — which `Filter::matches`
    /// accepts — selects nothing.
    fn empty_tag_rule(&self) -> EmptyTagRule {
        EmptyTagRule::IndexesNoEmptyValue
    }

    /// LMDB's matcher drops a row an actionable report names when the NIP-56 gate is on
    /// (`events.rs`'s `reported`), so the gate is the capability: with it on the stream may have
    /// withheld rows the relay's own matcher would accept.
    fn suppresses_rows(&self) -> bool {
        self.gates().nip56
    }

    fn find_reconciliation_items<'a>(
        &'a self,
        filter: &'a Filter,
    ) -> StorageFuture<'a, QueryStream<'a, ReconciliationItem>> {
        Box::pin(async move {
            let filter = filter.clone();
            let gates = self.gates();
            let now = Utc::now().timestamp();
            let stream: QueryStream<'_, ReconciliationItem> =
                Box::pin(events::ReconciliationStream::new(
                    self.env.clone(),
                    self.databases,
                    &filter,
                    gates,
                    now,
                )?);
            Ok(stream)
        })
    }

    fn find_stored<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<EventRecord>> {
        Box::pin(async move {
            let id = *id;
            self.read(move |txn, databases| events::find_stored(txn, databases, &id))
                .await
        })
    }

    fn find_stored_replaceable<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        kind: Kind,
    ) -> StorageFuture<'a, Option<ReconciliationItem>> {
        Box::pin(async move {
            let pubkey = *pubkey;
            self.read(move |txn, databases| {
                events::find_stored_replaceable(txn, databases, &pubkey, kind)
            })
            .await
        })
    }

    fn delete_by_pubkey_and_ids<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        ids: &'a [EventId],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let ids = ids.to_vec();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                events::delete_by_pubkey_and_ids(txn, databases, &pubkey, &ids, now)
            })
            .await
        })
    }

    fn delete_by_pubkey_except_kinds<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        excluded_kinds: &'a [Kind],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let kinds = excluded_kinds.to_vec();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                events::delete_by_pubkey_except_kinds(txn, databases, &pubkey, &kinds, now)
            })
            .await
        })
    }

    fn delete_by_addresses<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        addresses: &'a [(Kind, String)],
        not_after: i64,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let addresses = addresses.to_vec();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                events::delete_by_addresses(txn, databases, &pubkey, &addresses, not_after, now)
            })
            .await
        })
    }

    fn has_active_request_to_vanish<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            let pubkey = *pubkey;
            self.read(move |txn, databases| {
                events::has_active_request_to_vanish(txn, databases, &pubkey)
            })
            .await
        })
    }

    fn delete_expired_and_retained<'a>(
        &'a self,
        options: &'a EventRetentionOptions,
    ) -> StorageFuture<'a, EventPurgeCounts> {
        Box::pin(async move {
            let options = options.clone();
            let now = Utc::now().timestamp();
            self.write(move |txn, databases| {
                events::delete_expired_and_retained(txn, databases, &options, now)
            })
            .await
        })
    }

    fn scan_live<'a>(
        &'a self,
        after: Option<ScanCursor>,
        limit: u64,
    ) -> StorageFuture<'a, QueryStream<'a, EventRecord>> {
        Box::pin(async move {
            let now = Utc::now().timestamp();
            let records = self
                .read(move |txn, databases| events::scan_live(txn, databases, after, limit, now))
                .await?;
            let stream: QueryStream<'a, EventRecord> =
                Box::pin(futures_util::stream::iter(records.into_iter().map(Ok)));
            Ok(stream)
        })
    }

    fn count_by_criteria<'a>(&'a self, criteria: &'a EventCleanCriteria) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let criteria = criteria.clone();
            self.read(move |txn, databases| events::count_by_criteria(txn, databases, &criteria))
                .await
        })
    }

    fn delete_by_criteria<'a>(
        &'a self,
        criteria: &'a EventCleanCriteria,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let criteria = criteria.clone();
            let mut deleted = 0u64;
            let mut after: Option<Vec<u8>> = None;

            // A read transaction collects one batch's ids and a write transaction deletes them,
            // so the single writer is held for a batch rather than for the whole run — the shape
            // retention already uses, at `CLEAN_BATCH_ROWS` rows a batch. The trade is that the
            // delete is no longer one atomic statement: the batches already committed stay
            // deleted whatever happens next, which the capture's single `DELETE` cannot
            // produce. So a run that stops part-way answers `StorageError::Partial` with the
            // rows it committed, and an operator is never told "nothing happened" about rows
            // that are gone (`docs/rewrite/decisions/0015-cli-surface.md` D13).
            loop {
                let batch = {
                    let criteria = criteria.clone();
                    let after = after.clone();
                    self.read(move |txn, databases| {
                        events::collect_criteria_batch(txn, databases, &criteria, after.as_deref())
                    })
                    .await
                    .map_err(|error| partial_delete(deleted, error))?
                };

                let Some(batch) = batch else {
                    return Ok(deleted);
                };

                after = Some(batch.examined_to);

                if batch.ids.is_empty() {
                    continue;
                }

                let ids = batch.ids;
                deleted += self
                    .write(move |txn, databases| {
                        events::delete_criteria_batch(txn, databases, &ids)
                    })
                    .await
                    .map_err(|error| partial_delete(deleted, error))?;
            }
        })
    }

    fn delete_all_events(&self) -> StorageFuture<'_, ()> {
        Box::pin(async move { self.write(events::delete_all_events).await })
    }
}

impl InvoiceRepository for LmdbBackend {
    fn find_by_id<'a>(&'a self, id: &'a str) -> StorageFuture<'a, Option<Invoice>> {
        Box::pin(async move {
            let id = id.to_owned();
            self.read(move |txn, databases| invoices::find_by_id(txn, databases, &id))
                .await
        })
    }

    fn upsert<'a>(&'a self, invoice: &'a Invoice) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let invoice = invoice.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| invoices::upsert(txn, databases, &invoice, now))
                .await
        })
    }

    fn update_status<'a>(
        &'a self,
        id: &'a str,
        status: InvoiceStatus,
    ) -> StorageFuture<'a, Option<Invoice>> {
        Box::pin(async move {
            let id = id.to_owned();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                invoices::update_status(txn, databases, &id, status, now)
            })
            .await
        })
    }

    fn confirm_invoice<'a>(
        &'a self,
        invoice_id: &'a str,
        amount_received: i64,
        confirmed_at: chrono::DateTime<Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let invoice_id = invoice_id.to_owned();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                invoices::confirm_invoice(
                    txn,
                    databases,
                    &invoice_id,
                    amount_received,
                    confirmed_at,
                    now,
                )
            })
            .await
        })
    }

    fn find_pending_invoices<'a>(
        &'a self,
        offset: u64,
        limit: u64,
    ) -> StorageFuture<'a, Vec<Invoice>> {
        Box::pin(async move {
            self.read(move |txn, databases| {
                invoices::find_pending_invoices(txn, databases, offset, limit)
            })
            .await
        })
    }
}

impl PeeringPaymentRepository for LmdbBackend {
    fn find_by_peer<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<PeeringPayment>> {
        Box::pin(async move {
            let pubkey = *pubkey;
            self.read(move |txn, databases| peering_payments::find_by_peer(txn, databases, &pubkey))
                .await
        })
    }

    fn ensure_row<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                peering_payments::ensure_row(txn, databases, &pubkey, now)
            })
            .await
        })
    }

    /// LMDB has no transaction spanning calls (ADR 0011, D3), so a row cannot stay locked
    /// across a later `save`; callers that need lock-and-update use a `PostgresTransaction`.
    fn lock_by_peer<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
    ) -> StorageFuture<'a, Option<PeeringPayment>> {
        Box::pin(async move {
            Err(StorageError::NotImplemented {
                module: "lmdb::peering_payments::lock_by_peer",
            })
        })
    }

    fn save<'a>(&'a self, payment: &'a PeeringPayment) -> StorageFuture<'a, PeeringPayment> {
        Box::pin(async move {
            let payment = payment.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| peering_payments::save(txn, databases, &payment, now))
                .await
        })
    }

    fn list<'a>(&'a self) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move { self.read(peering_payments::list).await })
    }

    fn find_due_for_renewal<'a>(
        &'a self,
        before: chrono::DateTime<chrono::Utc>,
        limit: u64,
        after: Option<PeeringPaymentCursor>,
    ) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move {
            self.read(move |txn, databases| {
                peering_payments::find_due_for_renewal(txn, databases, before, limit, after)
            })
            .await
        })
    }

    fn find_period_ended<'a>(
        &'a self,
        now: chrono::DateTime<chrono::Utc>,
        limit: u64,
        after: Option<PeeringPaymentCursor>,
    ) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move {
            self.read(move |txn, databases| {
                peering_payments::find_period_ended(txn, databases, now, limit, after)
            })
            .await
        })
    }
}

impl UserRepository for LmdbBackend {
    fn find_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<User>> {
        Box::pin(async move {
            let pubkey = *pubkey;
            self.read(move |txn, databases| users::find_by_pubkey(txn, databases, &pubkey))
                .await
        })
    }

    fn find_admitted_pubkeys<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Pubkey>> {
        Box::pin(async move {
            self.read(move |txn, databases| users::find_admitted_pubkeys(txn, databases, limit))
                .await
        })
    }

    fn users_revision<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async move { self.read(users::revision).await })
    }

    fn upsert<'a>(&'a self, user: &'a UserPatch) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let user = user.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| users::upsert(txn, databases, &user, now))
                .await
        })
    }

    fn get_balance_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, i64> {
        Box::pin(async move {
            let pubkey = *pubkey;
            self.read(move |txn, databases| users::get_balance_by_pubkey(txn, databases, &pubkey))
                .await
        })
    }

    fn is_vanished<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let stored = self
                .read(move |txn, databases| users::find_by_pubkey(txn, databases, &pubkey))
                .await?;
            if let Some(user) = stored {
                return Ok(user.is_vanished);
            }
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| users::is_vanished(txn, databases, &pubkey, now))
                .await
        })
    }

    fn set_vanished<'a>(&'a self, pubkey: &'a Pubkey, vanished: bool) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                users::upsert_vanish_state(txn, databases, &pubkey, vanished, now)
            })
            .await
        })
    }

    fn admit_user<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        admitted_at: chrono::DateTime<Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                users::admit_user(txn, databases, &pubkey, admitted_at, now)
            })
            .await
        })
    }

    fn revoke_admission<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let pubkey = *pubkey;
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| users::revoke_admission(txn, databases, &pubkey, now))
                .await
        })
    }
}

impl Nip05VerificationRepository for LmdbBackend {
    fn find_by_pubkey<'a>(
        &'a self,
        pubkey: &'a Pubkey,
    ) -> StorageFuture<'a, Option<Nip05Verification>> {
        Box::pin(async move {
            let pubkey = *pubkey;
            self.read(move |txn, databases| metadata::nip05_find_by_pubkey(txn, databases, &pubkey))
                .await
        })
    }

    fn upsert<'a>(&'a self, verification: &'a Nip05Verification) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let verification = verification.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                metadata::nip05_upsert(txn, databases, &verification, now)
            })
            .await
        })
    }

    fn find_pending_verifications<'a>(
        &'a self,
        update_frequency_ms: i64,
        max_failures: i32,
        limit: u64,
    ) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async move {
            let now = encoding::micros(Utc::now());
            self.read(move |txn, databases| {
                metadata::nip05_find_pending(
                    txn,
                    databases,
                    update_frequency_ms,
                    max_failures,
                    limit,
                    now,
                )
            })
            .await
        })
    }

    fn list_verifications<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async move {
            self.read(move |txn, databases| metadata::nip05_list(txn, databases, limit))
                .await
        })
    }

    fn delete_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let pubkey = *pubkey;
            self.write(move |txn, databases| {
                metadata::nip05_delete_by_pubkey(txn, databases, &pubkey)
            })
            .await
        })
    }
}

impl InviteCodeRepository for LmdbBackend {
    fn create<'a>(
        &'a self,
        code: &'a str,
        options: &'a CreateInviteCodeOptions,
    ) -> StorageFuture<'a, InviteCode> {
        Box::pin(async move {
            let code = code.to_owned();
            let options = options.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                metadata::invite_create(txn, databases, &code, &options, now)
            })
            .await
        })
    }

    fn find_by_code<'a>(&'a self, code: &'a str) -> StorageFuture<'a, Option<InviteCode>> {
        Box::pin(async move {
            let code = code.to_owned();
            self.read(move |txn, databases| metadata::invite_find_by_code(txn, databases, &code))
                .await
        })
    }

    fn claim_code<'a>(&'a self, code: &'a str, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            let code = code.to_owned();
            let pubkey = *pubkey;
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                metadata::invite_claim_code(txn, databases, &code, &pubkey, now)
            })
            .await
        })
    }

    fn find_active_codes<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<InviteCode>> {
        Box::pin(async move {
            let now = encoding::micros(Utc::now());
            self.read(move |txn, databases| {
                metadata::invite_find_active_codes(txn, databases, limit, now)
            })
            .await
        })
    }

    fn delete_expired_codes<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| metadata::invite_delete_expired(txn, databases, now))
                .await
        })
    }
}

impl DvmJobRepository for LmdbBackend {
    fn create<'a>(
        &'a self,
        id: &'a EventId,
        requester: &'a Pubkey,
        kind: Kind,
    ) -> StorageFuture<'a, DvmJob> {
        Box::pin(async move {
            let id = *id;
            let requester = *requester;
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                metadata::dvm_create(txn, databases, &id, &requester, kind, now)
            })
            .await
        })
    }

    fn find_by_id<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async move {
            let id = *id;
            self.read(move |txn, databases| metadata::dvm_find_by_id(txn, databases, &id))
                .await
        })
    }

    fn assign_worker<'a>(&'a self, id: &'a EventId, worker_index: i32) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            let id = *id;
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                metadata::dvm_assign_worker(txn, databases, &id, worker_index, now)
            })
            .await
        })
    }

    fn update_status<'a>(&'a self, update: &'a DvmJobUpdate) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async move {
            let update = update.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                metadata::dvm_update_status(txn, databases, &update, now)
            })
            .await
        })
    }

    fn find_pending_jobs<'a>(
        &'a self,
        limit: u64,
        kinds: Option<&'a [Kind]>,
    ) -> StorageFuture<'a, Vec<DvmJob>> {
        Box::pin(async move {
            let kinds = kinds.map(<[Kind]>::to_vec);
            self.read(move |txn, databases| {
                metadata::dvm_find_pending_jobs(txn, databases, limit, kinds.as_deref())
            })
            .await
        })
    }
}

impl ReportRepository for LmdbBackend {
    fn create<'a>(&'a self, report: &'a NewReport) -> StorageFuture<'a, Report> {
        Box::pin(async move {
            let report = report.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| metadata::report_create(txn, databases, &report, now))
                .await
        })
    }

    fn create_many<'a>(&'a self, reports: &'a [NewReport]) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move {
            let reports = reports.to_vec();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                let mut created = Vec::with_capacity(reports.len());
                for report in &reports {
                    created.push(metadata::report_create(txn, databases, report, now)?);
                }
                Ok(created)
            })
            .await
        })
    }

    fn find_by_event_id<'a>(&'a self, event_id: &'a EventId) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move {
            let event_id = *event_id;
            self.read(move |txn, databases| {
                metadata::report_find_by_event_id(txn, databases, &event_id)
            })
            .await
        })
    }

    fn find_actionable<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move {
            self.read(move |txn, databases| metadata::report_find_actionable(txn, databases, limit))
                .await
        })
    }

    fn find_actionable_targets<'a>(&'a self) -> StorageFuture<'a, Vec<ActionableTarget>> {
        Box::pin(async move { self.read(metadata::report_find_actionable_targets).await })
    }

    fn set_actionable<'a>(
        &'a self,
        event_id: &'a EventId,
        actionable: bool,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let event_id = *event_id;
            self.write(move |txn, databases| {
                metadata::report_set_actionable(txn, databases, &event_id, actionable)
            })
            .await
        })
    }
}

impl NotificationDeliveryLogRepository for LmdbBackend {
    fn append<'a>(&'a self, entry: &'a NewDeliveryLogEntry) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let entry = entry.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| notifications::append(txn, databases, &entry, now))
                .await
        })
    }

    fn find_recent<'a>(
        &'a self,
        limit: u64,
        filters: &'a DeliveryLogFilters,
    ) -> StorageFuture<'a, Vec<DeliveryLogEntry>> {
        Box::pin(async move {
            let filters = filters.clone();
            self.read(move |txn, databases| {
                notifications::find_recent(txn, databases, limit, &filters)
            })
            .await
        })
    }

    fn find_successful_target_ids<'a>(
        &'a self,
        outbox_id: &'a str,
    ) -> StorageFuture<'a, Vec<String>> {
        Box::pin(async move {
            let outbox_id = outbox_id.to_owned();
            self.read(move |txn, databases| {
                notifications::find_successful_target_ids(txn, databases, &outbox_id)
            })
            .await
        })
    }

    fn delete_older_than<'a>(&'a self, cutoff: chrono::DateTime<Utc>) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.write(move |txn, databases| {
                notifications::delete_older_than(txn, databases, cutoff)
            })
            .await
        })
    }
}

impl NotificationOutboxRepository for LmdbBackend {
    fn enqueue<'a>(
        &'a self,
        event_type: &'a str,
        payload: &'a OutboxPayload,
    ) -> StorageFuture<'a, OutboxMessage> {
        Box::pin(async move {
            let event_type = event_type.to_owned();
            let payload = payload.clone();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                notifications::enqueue(txn, databases, &event_type, &payload, now)
            })
            .await
        })
    }

    fn claim_batch<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<OutboxMessage>> {
        Box::pin(async move {
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| notifications::claim_batch(txn, databases, limit, now))
                .await
        })
    }

    fn mark_delivered<'a>(&'a self, id: &'a str) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let id = id.to_owned();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                notifications::mark_delivered(txn, databases, &id, now)
            })
            .await
        })
    }

    fn mark_failed<'a>(
        &'a self,
        id: &'a str,
        error: &'a str,
        attempt_count: i32,
        max_attempts: i32,
        base_delay_ms: i64,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let id = id.to_owned();
            let error = error.to_owned();
            let now = encoding::micros(Utc::now());
            self.write(move |txn, databases| {
                notifications::mark_failed(
                    txn,
                    databases,
                    &id,
                    &error,
                    attempt_count,
                    max_attempts,
                    base_delay_ms,
                    now,
                )
            })
            .await
        })
    }

    fn delete_terminal_older_than<'a>(
        &'a self,
        cutoff: chrono::DateTime<Utc>,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.write(move |txn, databases| {
                notifications::delete_terminal_older_than(txn, databases, cutoff)
            })
            .await
        })
    }
}

/// A rendezvous the test that opens one store twice passes through between the environment and
/// the rebuild lock, so both callers are past `Env::open` before either reads the marker. Nothing
/// waits unless a test armed the store's path.
#[cfg(test)]
pub(crate) mod rendezvous {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Barrier, LazyLock, Mutex};

    struct Armed {
        barrier: Arc<Barrier>,
        /// The callers still to arrive; the path is disarmed when the last one does.
        waiting: usize,
    }

    static ARMED: LazyLock<Mutex<HashMap<PathBuf, Armed>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    /// Arms `path` so the next `arrivals` opens of it wait for each other before the rebuild lock.
    pub(crate) fn arm(path: &Path, arrivals: usize) {
        let mut armed = ARMED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        armed.insert(
            path.to_path_buf(),
            Armed {
                barrier: Arc::new(Barrier::new(arrivals)),
                waiting: arrivals,
            },
        );
    }

    /// Waits for the other armed opens of `path`. An unarmed path returns at once.
    pub(crate) fn await_partner(path: &Path) {
        let (barrier, last) = {
            let mut armed = ARMED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(entry) = armed.get_mut(path) else {
                return;
            };
            entry.waiting -= 1;
            (Arc::clone(&entry.barrier), entry.waiting == 0)
        };
        if last {
            ARMED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(path);
        }
        barrier.wait();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// #1206 puts a second process on one store (the relay and its `--mcp-stdio` sidecar), so the
    /// marker check and rebuild are serialised by a file lock as well as the in-process mutex. A
    /// second descriptor on the lock file contends exactly as another process does — `flock` is
    /// per open file description — so this one stands in for that process.
    #[tokio::test]
    async fn an_open_waits_while_another_holder_has_the_rebuild_lock() {
        let directory = tempfile::tempdir().expect("tempdir");
        drop(
            LmdbBackend::open(directory.path())
                .await
                .expect("the store opens"),
        );
        let lock_path = crate::backend::store_dir(directory.path()).join(REBUILD_LOCK_FILE);
        assert!(lock_path.is_file(), "the first open leaves the lock file");

        let held = std::fs::OpenOptions::new()
            .write(true)
            .open(&lock_path)
            .expect("the lock file opens");
        held.lock().expect("the stand-in process takes the lock");

        let root = directory.path().to_path_buf();
        let opening = tokio::spawn(async move { LmdbBackend::open(root).await });
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(
            !opening.is_finished(),
            "the open waits for the other holder instead of reading the marker beside it"
        );

        drop(held);
        tokio::time::timeout(std::time::Duration::from_secs(5), opening)
            .await
            .expect("the open finishes once the lock is released")
            .expect("the task ran")
            .expect("the store opens");
    }

    #[tokio::test]
    async fn the_backend_opens_and_creates_every_database() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let transaction = backend.env.read_txn().expect("a read transaction");
        for name in [
            "events",
            "events_by_created_at",
            "events_by_author",
            "events_deleted",
            "events_expiring",
            "replaceable",
            "tags",
            "users",
            "meta",
            "delivery_log_by_outbox",
        ] {
            let database = backend
                .env
                .open_database::<Bytes, Bytes>(&transaction, Some(name))
                .expect("the database opens");
            assert!(database.is_some(), "{name} exists");
        }
    }

    /// A report the migration carried across must not be allocated again: the batch raises the
    /// `reports.next_id` sequence past the largest id it wrote, so the next `create` continues
    /// from there instead of colliding with a migrated row.
    #[tokio::test]
    async fn a_migrated_report_raises_the_sequence_the_next_create_uses() {
        use crate::migration::{MigrationRow, MigrationTarget};
        use crate::repositories::{NewReport, Report, ReportRepository, ReportType};

        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let migrated = Report {
            id: 7,
            event_id: nostream_core::EventId::from_byte_array([21; 32]),
            reporter_pubkey: nostream_core::Pubkey::from_byte_array([22; 32]),
            reported_pubkey: None,
            reported_event_id: None,
            report_type: ReportType::Spam,
            weight: 1.0,
            actionable: true,
            created_at: chrono::Utc::now(),
        };
        MigrationTarget::write_batch(&backend, &[MigrationRow::Report(migrated)])
            .await
            .expect("the batch writes");

        let created = ReportRepository::create(
            &backend,
            &NewReport {
                event_id: nostream_core::EventId::from_byte_array([23; 32]),
                reporter_pubkey: nostream_core::Pubkey::from_byte_array([24; 32]),
                reported_pubkey: None,
                reported_event_id: None,
                report_type: ReportType::Spam,
                weight: 1.0,
                actionable: true,
            },
        )
        .await
        .expect("the report is created");

        assert_eq!(
            created.id, 8,
            "the sequence continues past the migrated report"
        );
    }

    /// The store directory holds the whole dataset, so it is the owner's alone: heed and the
    /// rebuild lock write every file 0600, and a directory the umask left group-writable would both
    /// widen the audience and be refused by the migration's own target check on the next run.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_store_directory_is_the_owners_alone() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("tempdir");
        let root = directory.path().join("store");
        LmdbBackend::open(&root).await.expect("the store opens");
        let store_path = crate::backend::store_dir(&root);
        let mode = std::fs::metadata(&store_path)
            .expect("the store directory exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "group and other have no access");

        let mut files = std::fs::read_dir(&store_path)
            .expect("the store directory reads")
            .map(|entry| entry.expect("dir entry"))
            .collect::<Vec<_>>();
        files.sort_by_key(std::fs::DirEntry::file_name);
        assert!(
            files
                .iter()
                .any(|entry| entry.file_name() == REBUILD_LOCK_FILE),
            "the store creates {REBUILD_LOCK_FILE}"
        );

        for entry in files {
            let file_mode = entry
                .metadata()
                .expect("store entry metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                file_mode,
                0o600,
                "{} must be owner-only (0600)",
                entry.path().display()
            );
        }
    }

    #[tokio::test]
    async fn the_store_reports_how_much_of_its_map_it_uses() {
        // The map never grows (LMDB_MAP_SIZE), so the approach to it is what an operator has to
        // see; before this the first signal was the first failed write.
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let usage = backend.map_usage().await.expect("the usage");
        assert_eq!(usage.map_size, LMDB_MAP_SIZE);
        assert!(usage.used_bytes > 0, "the 32 databases occupy pages");
        assert!(usage.used_bytes <= LMDB_MAP_SIZE as u64);
    }

    #[tokio::test]
    async fn absent_settings_leave_both_gates_off() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let gates = backend.gates();
        assert!(!gates.nip50);
        assert!(!gates.nip56);
        assert!(!backend.suppresses_rows());
    }

    #[tokio::test]
    async fn a_named_database_past_the_maximum_is_refused() {
        // The environment reserves LMDB_MAX_DBS handles; the 32 the backend opens leave the
        // rest free, and the 65th creation has to fail rather than silently succeed.
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let mut transaction = backend.env.write_txn().expect("a write transaction");
        let mut created = 0;
        for index in 0..LMDB_MAX_DBS {
            let name = format!("probe-{index}");
            if backend
                .env
                .create_database::<Bytes, Bytes>(&mut transaction, Some(&name))
                .is_err()
            {
                break;
            }
            created += 1;
        }
        assert!(created < LMDB_MAX_DBS, "the handle limit is enforced");
        transaction.abort();
    }

    #[tokio::test]
    async fn a_store_filled_past_its_map_size_reports_the_driver_error() {
        // A small map is the only way to reach the boundary the fixed LMDB_MAP_SIZE stands
        // in for: the environment never grows, so a full one is the driver's error (V27).
        let directory = tempfile::tempdir().expect("tempdir");
        let environment =
            LmdbEnv::open(directory.path().join("map"), 1 << 20).expect("a 1 MiB environment");
        let env = environment.env().clone();
        let mut transaction = env.write_txn().expect("a write transaction");
        let database = env
            .create_database::<Bytes, Bytes>(&mut transaction, Some("fill"))
            .expect("a database");

        let value = vec![0u8; 64 << 10];
        let mut written = 0u32;
        loop {
            match database.put(&mut transaction, &written.to_be_bytes(), &value) {
                Ok(()) => written += 1,
                Err(error) => {
                    let error = StorageError::from(error);
                    assert!(
                        matches!(error, StorageError::Lmdb(_)),
                        "a full map is the driver's error, got {error:?}"
                    );
                    break;
                }
            }
        }
        assert!(written > 0, "the map held rows before it filled");
        transaction.abort();
    }

    /// `total` unsigned kind-1 rows (distinct ids, one second apart), which is all the clean-up
    /// walk reads: kind, `created_at` and the id the key carries.
    fn clean_rows(total: usize) -> Vec<EventRecord> {
        use nostream_core::{Event, Signature};

        (0..total)
            .map(|step| {
                let mut id = [0u8; 32];
                id[..8].copy_from_slice(&(step as u64).to_be_bytes());
                EventRecord::from_event(&Event {
                    id: EventId::from_byte_array(id),
                    pubkey: Pubkey::from_byte_array([7; 32]),
                    created_at: 1_700_000_000 + step as i64,
                    kind: Kind(1),
                    tags: Vec::new(),
                    content: format!("row {step}"),
                    sig: Signature::from_byte_array([0; 64]),
                })
            })
            .collect()
    }

    /// Rewrites one row's stored value: its first `keep` bytes, then `tail`. What the read paths
    /// decode is the header at `1..1 + EVENT_HEADER_LEN` and the body after it, so `keep` alone
    /// decides which of the two fails.
    async fn rewrite_value(backend: &LmdbBackend, id: EventId, keep: usize, tail: &[u8]) {
        let tail = tail.to_vec();
        backend
            .write(move |txn, databases| {
                let value = databases
                    .events
                    .get(txn, id.as_bytes())?
                    .expect("the row is there")
                    .to_vec();
                let mut broken = value[..keep].to_vec();
                broken.extend_from_slice(&tail);
                databases.events.put(txn, id.as_bytes(), &broken)?;
                Ok(())
            })
            .await
            .expect("the row is rewritten");
    }

    /// Rows left in the `events` database, read without decoding a header — the count a test
    /// needs once a value is deliberately malformed (`count_by_criteria` cannot walk a truncated
    /// header, which is why the surviving-row assertions here do not use it).
    fn stored_rows(backend: &LmdbBackend) -> u64 {
        let transaction = backend.env.read_txn().expect("a read transaction");
        backend
            .databases
            .events
            .len(&transaction)
            .expect("the length")
    }

    /// A delete that stops part-way reports what it committed (round 2's finding 1). The loop
    /// commits one batch per write transaction, so the third of five batches failing must leave
    /// two batches deleted **and** answer [`StorageError::Partial`] with their row count: the
    /// `Err` path is the only place an operator learns that rows are gone.
    #[tokio::test]
    async fn a_delete_that_stops_part_way_reports_the_rows_it_committed() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");

        let batch = events::CLEAN_BATCH_ROWS;
        let total = 5 * batch;
        let records = clean_rows(total);
        EventRepository::create_many(&backend, &records)
            .await
            .expect("the rows are written");

        // The third batch's first row keeps its header — the walk still selects it — and loses
        // its body, so that batch's write transaction fails after the first two committed.
        rewrite_value(
            &backend,
            records[2 * batch].event.id,
            1 + encoding::EVENT_HEADER_LEN,
            b"{",
        )
        .await;

        let outcome = backend
            .delete_by_criteria(&EventCleanCriteria::default())
            .await;
        match outcome {
            Err(StorageError::Partial { deleted, .. }) => assert_eq!(
                deleted,
                (2 * batch) as u64,
                "two batches committed before the third failed"
            ),
            other => panic!("a stopped delete must report its committed rows: {other:?}"),
        }

        assert_eq!(
            stored_rows(&backend),
            (total - 2 * batch) as u64,
            "the rows the failed batch held are still there"
        );
    }

    /// The `Partial` contract's other half: the **zero** arm. A row the walk selected but the
    /// write cannot decode is a failure before any commit, so the delete answers the plain cause
    /// — `Partial { deleted: 0 }` would tell an operator that rows are gone when none are.
    #[tokio::test]
    async fn a_delete_that_fails_before_any_commit_answers_the_plain_cause() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");

        let batch = events::CLEAN_BATCH_ROWS;
        let total = 2 * batch + 1;
        let records = clean_rows(total);
        EventRepository::create_many(&backend, &records)
            .await
            .expect("the rows are written");

        // The first batch's first row: its header survives so the walk selects it, and its body
        // does not decode, so the first write transaction — the only one before any commit —
        // fails.
        rewrite_value(
            &backend,
            records[0].event.id,
            1 + encoding::EVENT_HEADER_LEN,
            b"{",
        )
        .await;

        let outcome = backend
            .delete_by_criteria(&EventCleanCriteria::default())
            .await;
        match &outcome {
            Err(StorageError::Partial { .. }) => {
                panic!("a failure before any commit must not claim deleted rows: {outcome:?}")
            }
            Err(StorageError::InvalidRow { .. }) => {}
            other => panic!("the plain cause is the answer: {other:?}"),
        }

        assert_eq!(stored_rows(&backend), total as u64, "nothing was deleted");
    }

    /// The **read** side's arm: a batch that cannot be collected after an earlier one committed
    /// reports the committed count too. The corrupt value loses its header, so the walk fails
    /// while reading the second batch, not while writing it.
    #[tokio::test]
    async fn a_delete_that_fails_while_reading_reports_the_rows_it_committed() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");

        let batch = events::CLEAN_BATCH_ROWS;
        let total = 3 * batch;
        let records = clean_rows(total);
        EventRepository::create_many(&backend, &records)
            .await
            .expect("the rows are written");

        // Only the version byte survives, so `event_header` refuses it when the second batch is
        // read — after the first batch's write transaction committed.
        rewrite_value(&backend, records[batch].event.id, 1, b"").await;

        let outcome = backend
            .delete_by_criteria(&EventCleanCriteria::default())
            .await;
        match &outcome {
            Err(StorageError::Partial { deleted, .. }) => assert_eq!(
                *deleted, batch as u64,
                "the first batch committed before the second could be read"
            ),
            other => panic!("a stopped read must report its committed rows: {other:?}"),
        }

        assert_eq!(
            stored_rows(&backend),
            (total - batch) as u64,
            "the rows the unreadable batch holds are still there"
        );
    }

    /// The unnamed database lists every index. Compare keys because replacing an index entry
    /// can leave the count unchanged. Separately seeded events have different `first_seen` values.
    fn database_keys(backend: &LmdbBackend) -> HashMap<String, Vec<Vec<u8>>> {
        let transaction = backend.env.read_txn().expect("a read transaction");
        let unnamed: Database<Bytes, Bytes> = backend
            .env
            .open_database(&transaction, None)
            .expect("the unnamed database opens")
            .expect("the unnamed database is there");
        let names: Vec<String> = unnamed
            .iter(&transaction)
            .expect("its keys are read")
            .map(|entry| {
                let (name, _) = entry.expect("a name");
                String::from_utf8(name.to_vec()).expect("a utf-8 name")
            })
            .collect();
        names
            .into_iter()
            .map(|name| {
                let database: Database<Bytes, Bytes> = backend
                    .env
                    .open_database(&transaction, Some(&name))
                    .expect("the database opens")
                    .expect("the database is there");
                let keys = database
                    .iter(&transaction)
                    .expect("the database is readable")
                    .map(|entry| entry.expect("a key").0.to_vec())
                    .collect();
                (name, keys)
            })
            .collect()
    }

    /// The rollback path (#1215). `write` commits only when its work answers `Ok`; an error
    /// drops the transaction, which aborts it. This batch fails on its third record, after the
    /// first two and their index entries were put inside that transaction, and none of it may
    /// be left in any database.
    #[tokio::test]
    async fn a_write_that_fails_part_way_leaves_nothing_behind() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let records = clean_rows(3);
        EventRepository::upsert_many(&backend, &records[..1])
            .await
            .expect("the first row is stored");
        let before = database_keys(&backend);
        assert_eq!(
            before["events_by_created_at"].len(),
            1,
            "the row is indexed"
        );

        // Two fresh rows, then the stored id again, which a regular kind refuses.
        let batch = [records[1].clone(), records[2].clone(), records[0].clone()];
        let error = EventRepository::upsert_many(&backend, &batch)
            .await
            .expect_err("the stored id is refused");
        assert!(matches!(error, StorageError::DuplicateEvent), "{error:?}");

        assert_eq!(
            database_keys(&backend),
            before,
            "no database kept anything the failed write put"
        );
        assert_eq!(
            EventRepository::upsert_many(&backend, &records[1..])
                .await
                .expect("the two fresh rows are free to write"),
            2,
            "the writer was released and neither id was left behind"
        );
    }

    /// Where the killed writer's store is, and the file it creates once it is mid-write.
    const KILLED_WRITER_ROOT: &str = "NOSTREAM_TEST_KILLED_WRITER_ROOT";
    const KILLED_WRITER_READY: &str = "NOSTREAM_TEST_KILLED_WRITER_READY";

    /// A child process a test started, killed and reaped when the test lets go of it, however
    /// the test ends.
    #[cfg(unix)]
    struct Killed(std::process::Child);

    #[cfg(unix)]
    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The child half of [`a_store_survives_its_writer_being_killed_mid_write`], which runs this
    /// test binary again with the two variables set; without them this does nothing. It commits
    /// one batch through the seam, stages a second and waits to be killed.
    #[tokio::test]
    #[ignore = "the child process of a_store_survives_its_writer_being_killed_mid_write"]
    async fn the_writer_a_kill_stops_mid_write() {
        let (Some(root), Some(ready)) = (
            std::env::var_os(KILLED_WRITER_ROOT),
            std::env::var_os(KILLED_WRITER_READY),
        ) else {
            return;
        };
        let backend = LmdbBackend::open(PathBuf::from(root))
            .await
            .expect("the store opens");
        let records = clean_rows(4);
        EventRepository::upsert_many(&backend, &records[..2])
            .await
            .expect("the committed batch");

        let staged = records[2..].to_vec();
        let returned: Result<(), StorageError> = backend
            .write(move |txn, databases| {
                assert_eq!(
                    events::upsert_many(txn, databases, &staged, encoding::micros(Utc::now()))?,
                    2,
                    "both rows are put inside the open transaction"
                );
                std::fs::write(&ready, b"").expect("the parent is told");
                // The parent holds the pipe open without writing. If it dies before it can
                // kill us, EOF releases the writer instead of leaving it parked forever.
                std::io::stdin()
                    .read_line(&mut String::new())
                    .expect("the parent pipe is readable");
                panic!("the parent exited before killing the writer");
            })
            .await;
        panic!("the write returned instead of waiting to be killed: {returned:?}");
    }

    /// Kills a process in the middle of a write and reopens its store (#1215).
    ///
    /// LMDB publishes the new pages when it commits the meta page. Kill the only writer
    /// before that commit, then reopen the store with no other process holding it. The first
    /// batch must survive intact, the staged keys must be absent and the next write must work.
    ///
    /// Not reached here: a kill inside the commit itself, which this test cannot time, and a
    /// power loss, where the question is what the disk kept.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_store_survives_its_writer_being_killed_mid_write() {
        use std::os::unix::process::ExitStatusExt;

        let directory = tempfile::tempdir().expect("tempdir");
        let ready = directory.path().join("mid-write");
        let mut child = Killed(
            std::process::Command::new(std::env::current_exe().expect("this test binary"))
                .args([
                    "--exact",
                    "lmdb::tests::the_writer_a_kill_stops_mid_write",
                    "--ignored",
                    "--nocapture",
                ])
                .env(KILLED_WRITER_ROOT, directory.path())
                .env(KILLED_WRITER_READY, &ready)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .expect("the child starts"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !ready.exists() {
            assert!(
                child.0.try_wait().expect("the child is polled").is_none(),
                "the child exited before it was mid-write"
            );
            assert!(
                std::time::Instant::now() < deadline,
                "the child never got mid-write"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // SIGKILL, with the write transaction open and its two rows put but not committed.
        child.0.kill().expect("the writer is killed");
        let status = child.0.wait().expect("the writer is reaped");
        assert_eq!(status.signal(), Some(9), "the writer died by SIGKILL");

        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store reopens after its writer died");
        let records = clean_rows(4);
        {
            let transaction = backend.env.read_txn().expect("a read transaction");
            for record in &records[..2] {
                let value = backend
                    .databases
                    .events
                    .get(&transaction, record.event.id.as_bytes())
                    .expect("the store")
                    .expect("a committed row");
                assert_eq!(
                    rows::decode_event(value).expect("the row").event,
                    record.event,
                    "a committed row reads back whole"
                );
            }
        }

        // A store that only ever held the committed batch.
        let reference_directory = tempfile::tempdir().expect("tempdir");
        let reference = LmdbBackend::open(reference_directory.path())
            .await
            .expect("the reference store opens");
        EventRepository::upsert_many(&reference, &records[..2])
            .await
            .expect("the committed batch");
        assert_eq!(
            database_keys(&backend),
            database_keys(&reference),
            "no database kept anything of the write the kill interrupted"
        );

        assert_eq!(
            EventRepository::upsert_many(&backend, &records[2..])
                .await
                .expect("the store takes the next write"),
            2,
            "the dead writer's lock is gone and its two rows were never stored"
        );
    }
}
