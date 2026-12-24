//! Repository seams that report every storage call as `NotImplemented`.
//!
//! The daemon no longer serves over these: since #1206 it opens the backend the settings name
//! and builds `Stores` from it (`nostreamd::stores`). They remain the doubles for a caller with
//! no backend at all — a test that needs the wire without a store, or a composition that must
//! say "not wired" rather than invent rows — and every call answers
//! `StorageError::NotImplemented`, the workspace's convention for an unwired backend
//! (`CLAUDE.md:148-151`).

use nostream_core::{EventId, Filter, Kind, Pubkey};
use nostream_storage::StorageError;
use nostream_storage::repositories::{
    ActionableTarget, CreateInviteCodeOptions, DvmJob, DvmJobUpdate, EventCleanCriteria,
    EventPurgeCounts, EventRecord, EventRepository, EventRetentionOptions, InviteCode,
    InviteCodeRepository, Nip05Verification, Nip05VerificationRepository, QueryStream,
    ReconciliationItem, Report, ReportRepository, ScanCursor, StorageFuture, StreamedEvent, User,
    UserPatch, UserRepository,
};

use nostream_core::wot::{WotFuture, WotGraph};

use crate::handlers::Stores;

/// The six stores, every call reporting `NotImplemented`.
pub fn stores() -> Stores {
    Stores {
        events: std::sync::Arc::new(UnavailableEventRepository),
        users: std::sync::Arc::new(UnavailableUserRepository),
        nip05: std::sync::Arc::new(UnavailableNip05Repository),
        invites: std::sync::Arc::new(UnavailableInviteCodeRepository),
        dvm_jobs: std::sync::Arc::new(UnavailableDvmJobRepository),
        reports: std::sync::Arc::new(UnavailableReportRepository),
    }
}

fn unavailable() -> StorageError {
    StorageError::NotImplemented {
        module: "storage::backend::wiring",
    }
}

/// The trust graph, for a daemon with no `nostream-services` wiring: the composition root hands
/// it to `Relay::new` where it picks the clock and the key source. "Unavailable" is the
/// capture's *disabled* graph, not a failure: a follow-list update touches nothing and no
/// distance is known, so a report is still stored — unweighted, which is what the capture
/// stores when WoT is off. A genuine failure (a rebuild that could not complete) belongs to the
/// wrapped service, and both callers log it and carry on.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableWotGraph;

impl WotGraph for UnavailableWotGraph {
    fn update_follow_list<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
        _follows: &'a [String],
    ) -> WotFuture<'a, ()> {
        // `updateFollowList` returns without touching anything when WoT is disabled
        // (`src/services/wot-graph-service.ts:74-76`).
        Box::pin(async { Ok(()) })
    }

    fn get_distance<'a>(&'a self, _pubkey: &'a Pubkey) -> WotFuture<'a, Option<u32>> {
        // `getDistance` answers `undefined` when WoT is disabled or has no seed pubkey
        // (`src/services/wot-graph-service.ts:55-57`), which the report arm stores as an
        // unweighted row rather than aborting the write.
        Box::pin(async { Ok(None) })
    }
}

/// The event store.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableEventRepository;

impl EventRepository for UnavailableEventRepository {
    fn create<'a>(&'a self, _record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn create_many<'a>(&'a self, _records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn upsert<'a>(&'a self, _record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn upsert_many<'a>(&'a self, _records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_by_filters<'a>(
        &'a self,
        _filters: &'a [Filter],
    ) -> StorageFuture<'a, QueryStream<'a, StreamedEvent>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn count_by_filters<'a>(&'a self, _filters: &'a [Filter]) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_reconciliation_items<'a>(
        &'a self,
        _filter: &'a Filter,
    ) -> StorageFuture<'a, QueryStream<'a, ReconciliationItem>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_stored<'a>(&'a self, _id: &'a EventId) -> StorageFuture<'a, Option<EventRecord>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_stored_replaceable<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
        _kind: Kind,
    ) -> StorageFuture<'a, Option<ReconciliationItem>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_by_pubkey_and_ids<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
        _ids: &'a [EventId],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_by_addresses<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
        _addresses: &'a [(Kind, String)],
        _not_after: i64,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_by_pubkey_except_kinds<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
        _excluded_kinds: &'a [Kind],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn has_active_request_to_vanish<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_expired_and_retained<'a>(
        &'a self,
        _options: &'a EventRetentionOptions,
    ) -> StorageFuture<'a, EventPurgeCounts> {
        Box::pin(async { Err(unavailable()) })
    }

    fn scan_live<'a>(
        &'a self,
        _after: Option<ScanCursor>,
        _limit: u64,
    ) -> StorageFuture<'a, QueryStream<'a, EventRecord>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn count_by_criteria<'a>(
        &'a self,
        _criteria: &'a EventCleanCriteria,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_by_criteria<'a>(
        &'a self,
        _criteria: &'a EventCleanCriteria,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_all_events(&self) -> StorageFuture<'_, ()> {
        Box::pin(async { Err(unavailable()) })
    }
}

/// The user store.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableUserRepository;

impl UserRepository for UnavailableUserRepository {
    fn find_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, Option<User>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn upsert<'a>(&'a self, _user: &'a UserPatch) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn get_balance_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, i64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn is_vanished<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async { Err(unavailable()) })
    }

    fn set_vanished<'a>(&'a self, _pubkey: &'a Pubkey, _vanished: bool) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn admit_user<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
        _admitted_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async { Err(unavailable()) })
    }

    fn revoke_admission<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_admitted_pubkeys<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Pubkey>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn users_revision<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }
}

/// The NIP-05 store.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableNip05Repository;

impl Nip05VerificationRepository for UnavailableNip05Repository {
    fn find_by_pubkey<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
    ) -> StorageFuture<'a, Option<Nip05Verification>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn upsert<'a>(&'a self, _verification: &'a Nip05Verification) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_pending_verifications<'a>(
        &'a self,
        _update_frequency_ms: i64,
        _max_failures: i32,
        _limit: u64,
    ) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn list_verifications<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }
}

/// The invite-code store.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableInviteCodeRepository;

impl InviteCodeRepository for UnavailableInviteCodeRepository {
    fn create<'a>(
        &'a self,
        _code: &'a str,
        _options: &'a CreateInviteCodeOptions,
    ) -> StorageFuture<'a, InviteCode> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_by_code<'a>(&'a self, _code: &'a str) -> StorageFuture<'a, Option<InviteCode>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn claim_code<'a>(&'a self, _code: &'a str, _pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_active_codes<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<InviteCode>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn delete_expired_codes<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }
}

/// The DVM job store.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableDvmJobRepository;

impl nostream_storage::repositories::DvmJobRepository for UnavailableDvmJobRepository {
    fn create<'a>(
        &'a self,
        _id: &'a EventId,
        _requester: &'a Pubkey,
        _kind: Kind,
    ) -> StorageFuture<'a, DvmJob> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_by_id<'a>(&'a self, _id: &'a EventId) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn assign_worker<'a>(
        &'a self,
        _id: &'a EventId,
        _worker_index: i32,
    ) -> StorageFuture<'a, bool> {
        Box::pin(async { Err(unavailable()) })
    }

    fn update_status<'a>(&'a self, _update: &'a DvmJobUpdate) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn update_status_if_pending<'a>(
        &'a self,
        _update: &'a DvmJobUpdate,
    ) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_pending_jobs<'a>(
        &'a self,
        _limit: u64,
        _kinds: Option<&'a [Kind]>,
    ) -> StorageFuture<'a, Vec<DvmJob>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_claimable_jobs<'a>(
        &'a self,
        _limit: u64,
        _kinds: Option<&'a [Kind]>,
    ) -> StorageFuture<'a, Vec<DvmJob>> {
        Box::pin(async { Err(unavailable()) })
    }
}

/// The report store.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableReportRepository;

impl ReportRepository for UnavailableReportRepository {
    fn create<'a>(
        &'a self,
        _report: &'a nostream_storage::repositories::NewReport,
    ) -> StorageFuture<'a, Report> {
        Box::pin(async { Err(unavailable()) })
    }

    fn create_many<'a>(
        &'a self,
        _reports: &'a [nostream_storage::repositories::NewReport],
    ) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_by_event_id<'a>(&'a self, _event_id: &'a EventId) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_actionable<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn find_actionable_targets<'a>(&'a self) -> StorageFuture<'a, Vec<ActionableTarget>> {
        Box::pin(async { Err(unavailable()) })
    }

    fn set_actionable<'a>(
        &'a self,
        _event_id: &'a EventId,
        _actionable: bool,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async { Err(unavailable()) })
    }
}
