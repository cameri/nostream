//! Test support: in-memory repository doubles and a context factory.
//!
//! The LMDB environment is still a stub (`crates/nostream-storage/src/lib.rs:17-19`), so no
//! test in this job may use a database. These doubles implement the few behaviours the
//! handlers call — insert-returning-a-row-count, stream-by-filter, count, actionable targets,
//! admission, NIP-05, invite codes — with the semantics the capture's Postgres path has.
//!
//! This module is compiled under `#[cfg(any(test, feature = "testing"))]`: with `cfg(test)`
//! for this crate's own unit tests, and with the `testing` feature for the integration tests
//! and `nostreamd`'s tests, which link the crate as a dependency and enable the feature from
//! their `[dev-dependencies]` (ADR 0034, D45). A default-feature build carries neither the
//! module nor its code.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use futures_util::stream;
use nostream_config::settings::{
    Info, Network, Nip42Settings, Nip43Settings, Nip45Settings, Nip50Settings, Nip56Settings,
    RateLimiterSettings, Settings,
};
use nostream_core::clock::Clock;
use nostream_core::filter::{has_empty_tag_criterion, is_generic_tag_query};
use nostream_core::{Event, EventId, Filter, Kind, Pubkey};
use nostream_storage::MAX_PAGE_ROWS;
use nostream_storage::StorageError;
use nostream_storage::repositories::{
    ActionableTarget, CreateInviteCodeOptions, DvmJob, DvmJobRepository, DvmJobStatus,
    DvmJobUpdate, EmptyTagRule, EventCleanCriteria, EventPurgeCounts, EventRecord, EventRepository,
    EventRetentionOptions, FieldUpdate, InviteCode, InviteCodeRepository, NewReport,
    Nip05Verification, Nip05VerificationRepository, QueryStream, ReconciliationItem, Report,
    ReportRepository, ScanCursor, SearchRule, StorageFuture, StreamedEvent, User, UserPatch,
    UserRepository,
};
use tokio::sync::Notify;

use crate::connection::{Connection, Subscription};
use crate::error::RelayError;
use crate::handlers::{HandlerContext, Stores};
use crate::hidden_content::HiddenContentCache;
use crate::limits::RateLimits;
use crate::metrics::RelayMetrics;
use crate::nip43_membership::MembershipCache;
use crate::relay::PublishedEvent;
use crate::relay_key::RelayKeySource;
use crate::wot::{WotFuture, WotGraph};

/// How many event bodies this process has encoded; the live fan-out's oracle (ADR 0034, D50).
///
/// The counter itself lives in `nostream-core` and is compiled there only with the `testing`
/// seam, which this crate's `testing` feature forwards; the re-export is gated on the same
/// feature for that reason.
#[cfg(feature = "testing")]
pub use nostream_core::messages::encoded_event_bodies;

/// A settings document with the fields the relay reads, and nothing else.
///
/// The values that decide behaviour are the shipped defaults where they matter: no limits,
/// NIP-42/43/45/50/56 off, and `relay_url` on loopback.
pub fn settings() -> Settings {
    Settings {
        info: Info {
            relay_url: "wss://relay.example.com".to_owned(),
            name: "nostream-test".to_owned(),
            description: String::new(),
            banner: None,
            icon: None,
            pubkey: String::new(),
            self_: None,
            contact: String::new(),
            terms_of_service: None,
        },
        admin: None,
        payments: None,
        payments_processors: None,
        network: Network::default(),
        workers: None,
        event_store: None,
        limits: None,
        mirroring: None,
        dvm: None,
        nip05: None,
        nip42: None,
        nip43: None,
        nip45: None,
        nip50: None,
        nip56: None,
        nip66: None,
        nip77: None,
        peering: None,
        wot: None,
    }
}

/// Settings with the EWMA limiter selected explicitly, which is the shipped default.
pub fn settings_with_ewma() -> Settings {
    let mut settings = settings();

    settings.limits = Some(nostream_config::settings::Limits {
        rate_limiter: Some(RateLimiterSettings {
            strategy: nostream_config::settings::RateLimiterStrategy::Ewma,
        }),
        ..Default::default()
    });

    settings
}

/// NIP-42 on, with a zero session TTL (the shipped default) and restricted reads enabled
/// with the default kinds.
pub fn nip42_settings() -> Nip42Settings {
    Nip42Settings {
        auth_required: None,
        session_expiry_seconds: Some(0),
        restricted_reads: Some(nostream_config::settings::Nip42RestrictedReads {
            enabled: true,
            kinds: None,
        }),
    }
}

/// NIP-43 on, invite requests allowed, no whitelist.
pub fn nip43_settings() -> Nip43Settings {
    Nip43Settings {
        enabled: true,
        invite_code_expiry_seconds: None,
        default_max_uses: None,
        allow_invite_requests: Some(true),
        invite_request_whitelist: None,
        publish_membership_list: None,
    }
}

/// NIP-45 on.
pub fn nip45_settings() -> Nip45Settings {
    Nip45Settings {
        enabled: Some(true),
    }
}

/// NIP-50 off, which is the shipped default.
pub fn nip50_settings() -> Nip50Settings {
    Nip50Settings::default()
}

/// NIP-56 on, hiding actionable reports.
pub fn nip56_settings() -> Nip56Settings {
    Nip56Settings {
        enabled: true,
        trusted_moderators: Vec::new(),
        hide_actionable_reports: true,
    }
}

/// A call trace several doubles append to, so one test can assert an order that crosses
/// them (the capture's `createInvoice` sequence, for one).
#[derive(Debug, Default, Clone)]
pub struct Trace {
    entries: Arc<Mutex<Vec<String>>>,
}

impl Trace {
    /// An empty trace.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one entry.
    pub fn push(&self, entry: impl Into<String>) {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(entry.into());
    }

    /// Every entry, in order.
    pub fn entries(&self) -> Vec<String> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// What [`InMemoryEventRepository::fail_upsert`] makes `upsert` answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertFailure {
    /// A store that cannot be reached.
    Unavailable,
    /// The event id already exists (`StorageError::DuplicateEvent`).
    DuplicateEvent,
}

/// An event repository holding its rows in memory.
#[derive(Debug, Default)]
pub struct InMemoryEventRepository {
    records: Mutex<Vec<EventRecord>>,
    creates: Mutex<Vec<EventRecord>>,
    create_many_calls: Mutex<Vec<Vec<EventRecord>>>,
    upsert_many_calls: Mutex<Vec<Vec<EventRecord>>>,
    fail_count: AtomicBool,
    fail_queries: AtomicBool,
    fail_delete: AtomicBool,
    fail_find_stored: AtomicBool,
    missing_stored: AtomicBool,
    fail_reads: AtomicBool,
    page_bound: std::sync::atomic::AtomicU64,
    search_rule: Mutex<Option<SearchRule>>,
    /// When set, the double models a backend whose tag index holds no entry for an empty value:
    /// the criterion `""` selects nothing, a family left with no other criterion selects nothing,
    /// and the family's remaining criteria still answer — the filter is matched with its empty
    /// criteria dropped, as both backends answer it. `empty_tag_rule` declares it; LMDB and
    /// Postgres are both that backend.
    empty_tag_index: AtomicBool,
    /// Rows this double yields for **any** filter: what a backend whose `search` predicate is not
    /// `Filter::matches` looks like from the handler's side, which is the case no honest filter
    /// can produce.
    unmatched: Mutex<Vec<EventId>>,
    /// Rows this double yields as [`StreamedEvent::Vanished`] instead of as a record: a page slot
    /// the backend selected and then could not read, which is what a concurrent replacement
    /// leaves behind in LMDB.
    vanishing: Mutex<Vec<EventId>>,
    upsert_failure: Mutex<Option<UpsertFailure>>,
    /// When set, `upsert` answers 0 without writing, so a caller's no-broadcast branch can be
    /// reached against a store that never wrote.
    upsert_answers_zero: AtomicBool,
    upserts: Mutex<Vec<Vec<serde_json::Value>>>,
    deletes: Mutex<Vec<(Pubkey, Vec<EventId>)>>,
    address_deletes: Mutex<Vec<(Pubkey, Kind, String, i64)>>,
    delete_except_kinds_calls: Mutex<Vec<(Pubkey, Vec<Kind>)>>,
    /// When set, `find_by_filters` holds its stream until a permit is released, which is how
    /// a test gets a read in flight long enough to `CLOSE` it.
    read_gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    gate_per_item: std::sync::atomic::AtomicBool,
    reads: Mutex<u64>,
    purge_calls: Mutex<Vec<EventRetentionOptions>>,
    purge_answer: Mutex<EventPurgeCounts>,
}

impl InMemoryEventRepository {
    /// An empty store.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Seeds `records` with the given events, as stored rows.
    pub fn with_events(events: impl IntoIterator<Item = Event>) -> Arc<Self> {
        let store = Self::default();
        let mut records = store
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        for event in events {
            records.push(EventRecord {
                row_id: None,
                event,
                first_seen: None,
                deleted_at: None,
                expires_at: None,
                event_deduplication: None,
                remote_address: None,
            });
        }

        drop(records);

        Arc::new(store)
    }

    /// Makes every `create` fail, to exercise the handler's error path.
    pub fn fail_create(&self, fail: bool) {
        self.fail_count.store(fail, Ordering::SeqCst);
    }

    /// Makes every `count_by_filters` fail.
    pub fn fail_count(&self) {
        self.fail_queries.store(true, Ordering::SeqCst);
    }

    /// Makes a read yield one error and end, so a handler's error path can be reached. The
    /// stream carries no rows first, which is the case a `finish` hint would misreport.
    pub fn fail_reads(&self, fail: bool) {
        self.fail_reads.store(fail, Ordering::SeqCst);
    }

    /// Seeds a row this double yields whatever the filter says — a backend that selected it by a
    /// predicate the relay's matcher does not share (NIP-50's text search is the one that ships).
    pub fn seed_unmatched(&self, event: Event) {
        let record = EventRecord::from_event(&event);

        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(record);
        self.unmatched
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(event.id);
    }

    /// Makes the read yield [`StreamedEvent::Vanished`] in place of this row's slot, after the
    /// row has counted towards the page: the case a replacement removes a selected key before
    /// its batch is read.
    pub fn vanish(&self, id: EventId) {
        self.vanishing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(id);
    }

    /// Declares the matching rule this double answers a `search` filter with, the way a backend
    /// whose predicate is its own would.
    pub fn declare_search_rule(&self, rule: SearchRule) {
        *self
            .search_rule
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(rule);
    }

    /// Declares a smaller page than `MAX_PAGE_ROWS`, the way a backend that clamps lower would,
    /// so a test can see the relay honour it instead of its own assumption. Zero restores the
    /// default.
    pub fn declare_page_bound(&self, bound: u64) {
        self.page_bound.store(bound, Ordering::SeqCst);
    }

    /// Declares the tag index this double answers from, the way LMDB and Postgres do: no entry
    /// for an empty value, so the criterion `""` selects nothing even from a row that holds one,
    /// and a filter is matched with its empty criteria dropped — a family left with no other
    /// criterion selects nothing, and the rest of that family still answers.
    pub fn declare_no_empty_tag_values(&self) {
        self.empty_tag_index.store(true, Ordering::SeqCst);
    }

    /// Makes every read wait for a permit. Grant one with `Semaphore::add_permits` to let a
    /// read through.
    pub fn gate_reads(&self) -> Arc<tokio::sync::Semaphore> {
        self.install_gate(false)
    }

    /// Makes a read wait for one permit **per record**, so a test can let one record through,
    /// change the connection's state, and let the next one through — the only way to observe
    /// a decision taken per event rather than once per read.
    pub fn gate_reads_per_item(&self) -> Arc<tokio::sync::Semaphore> {
        self.install_gate(true)
    }

    fn install_gate(&self, per_item: bool) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));

        *self
            .read_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::clone(&gate));
        self.gate_per_item
            .store(per_item, std::sync::atomic::Ordering::SeqCst);

        gate
    }

    /// The stored events, in insertion order.
    pub fn events(&self) -> Vec<Event> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|record| record.event.clone())
            .collect()
    }

    /// The events a read still returns, in insertion order: the rows no soft delete touched.
    pub fn live_events(&self) -> Vec<Event> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|record| record.deleted_at.is_none())
            .map(|record| record.event.clone())
            .collect()
    }

    /// Every `create` call's record.
    pub fn creates(&self) -> Vec<EventRecord> {
        self.creates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Every `create_many` batch.
    pub fn create_many_calls(&self) -> Vec<Vec<EventRecord>> {
        self.create_many_calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Every `upsert_many` batch.
    pub fn upsert_many_calls(&self) -> Vec<Vec<EventRecord>> {
        self.upsert_many_calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// How many `find_by_filters` calls were made.
    pub fn reads(&self) -> u64 {
        *self
            .reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Every retention call.
    pub fn purge_calls(&self) -> Vec<EventRetentionOptions> {
        self.purge_calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Makes the next retention calls answer `counts`. Defaults to
    /// [`EventPurgeCounts::default`], so a case that does not ask reads zeros.
    pub fn answers_purge_counts(&self, counts: EventPurgeCounts) {
        *self
            .purge_answer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = counts;
    }

    /// The deduplication key each `upsert` was asked to write, in call order.
    pub fn upserts(&self) -> Vec<Vec<serde_json::Value>> {
        self.upserts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The `(pubkey, ids)` each `delete_by_pubkey_and_ids` was called with.
    pub fn deletes(&self) -> Vec<(Pubkey, Vec<EventId>)> {
        self.deletes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The `(pubkey, kind, d, not_after)` each `delete_by_addresses` entry was called with.
    pub fn address_deletes(&self) -> Vec<(Pubkey, Kind, String, i64)> {
        self.address_deletes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The `(pubkey, excluded kinds)` each `delete_by_pubkey_except_kinds` was called with.
    pub fn delete_except_kinds_calls(&self) -> Vec<(Pubkey, Vec<Kind>)> {
        self.delete_except_kinds_calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Makes every `upsert` answer `failure` before it looks at a row.
    pub fn fail_upsert(&self, failure: UpsertFailure) {
        *self
            .upsert_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(failure);
    }

    /// Makes every `upsert` answer 0 without writing a row.
    pub fn upsert_answers_zero(&self, zero: bool) {
        self.upsert_answers_zero.store(zero, Ordering::SeqCst);
    }

    /// Makes both soft deletes fail.
    pub fn fail_delete(&self) {
        self.fail_delete.store(true, Ordering::SeqCst);
    }

    /// Makes `find_stored` answer an error before it looks at a row.
    pub fn fail_find_stored(&self) {
        self.fail_find_stored.store(true, Ordering::SeqCst);
    }

    /// Simulates a row disappearing between the slot lookup and the body read.
    pub fn missing_stored(&self) {
        self.missing_stored.store(true, Ordering::SeqCst);
    }

    /// Soft-deletes every live row matching `predicate`, returning how many it touched.
    fn soft_delete(&self, predicate: impl Fn(&EventRecord) -> bool) -> u64 {
        let now = chrono::Utc::now();
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut deleted = 0;

        for record in records.iter_mut() {
            if record.deleted_at.is_none() && predicate(record) {
                record.deleted_at = Some(now);
                deleted += 1;
            }
        }

        deleted
    }
}

/// Whether one row is in a clean-up predicate's selection: `created_at < before` when set, and a
/// kind in `kinds` when set. A soft-deleted row is selected, because the capture's `DELETE` is
/// unfiltered on `deleted_at`.
fn selects(record: &EventRecord, criteria: &EventCleanCriteria) -> bool {
    criteria
        .before
        .is_none_or(|before| record.event.created_at < before)
        && criteria
            .kinds
            .as_ref()
            .is_none_or(|kinds| kinds.contains(&record.event.kind))
}

/// The filter a tag index built from non-empty values answers: the empty criteria removed from
/// every generic tag family, or `None` when a family is left with no criterion — the one shape
/// that selects nothing.
fn without_empty_tag_criteria(filter: &Filter) -> Option<Filter> {
    let mut stripped = filter.clone();

    for (key, criteria) in &mut stripped.tags {
        if !is_generic_tag_query(key) {
            continue;
        }

        criteria.retain(|criterion| !criterion.is_empty());

        if criteria.is_empty() {
            return None;
        }
    }

    Some(stripped)
}

impl EventRepository for InMemoryEventRepository {
    fn create<'a>(&'a self, record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            if self.fail_count.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: create failed",
                });
            }

            let mut records = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if records
                .iter()
                .any(|stored| stored.event.id == record.event.id)
            {
                return Ok(0);
            }

            records.push(record.clone());
            self.creates
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(record.clone());

            Ok(1)
        })
    }

    fn create_many<'a>(&'a self, records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.create_many_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(records.to_vec());

            let mut stored = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut inserted = 0u64;

            for record in records {
                if stored.iter().any(|row| row.event.id == record.event.id) {
                    continue;
                }

                stored.push(record.clone());
                inserted += 1;
            }

            Ok(inserted)
        })
    }

    /// The capture's `INSERT … ON CONFLICT (event_pubkey, event_kind, event_deduplication)`:
    /// the conflict target applies to replaceable kinds only, the incoming row wins when it
    /// supersedes the stored one, and the answer is whether a row was written.
    fn upsert<'a>(&'a self, record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let deduplication = record.deduplication();

            self.upserts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(deduplication.clone());

            if let Some(failure) = *self
                .upsert_failure
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
            {
                return Err(match failure {
                    UpsertFailure::Unavailable => StorageError::InvalidArgument {
                        message: "connection lost",
                    },
                    UpsertFailure::DuplicateEvent => StorageError::DuplicateEvent,
                });
            }

            if self.upsert_answers_zero.load(Ordering::SeqCst) {
                return Ok(0);
            }

            let mut records = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if record.event.kind.is_replaceable()
                || record.event.kind.is_parameterized_replaceable()
            {
                let stored = records.iter_mut().find(|stored| {
                    stored.event.pubkey == record.event.pubkey
                        && stored.event.kind == record.event.kind
                        && stored.deduplication() == deduplication
                });

                if let Some(stored) = stored {
                    if !nostream_core::replaceable::supersedes(
                        &record.event,
                        stored.event.created_at,
                        &stored.event.id,
                    ) {
                        return Ok(0);
                    }

                    *stored = record.clone();

                    return Ok(1);
                }
            }

            records.push(record.clone());

            Ok(1)
        })
    }

    fn upsert_many<'a>(&'a self, records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.upsert_many_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(records.to_vec());
            let kept = nostream_storage::records::distinct_replacements(records);
            let mut stored = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut written = 0u64;

            for record in &kept {
                let deduplication = record.deduplication();

                if record.event.kind.is_replaceable()
                    || record.event.kind.is_parameterized_replaceable()
                {
                    let existing = stored.iter_mut().find(|row| {
                        row.event.pubkey == record.event.pubkey
                            && row.event.kind == record.event.kind
                            && row.deduplication() == deduplication
                    });

                    if let Some(row) = existing {
                        if !nostream_core::replaceable::supersedes(
                            &record.event,
                            row.event.created_at,
                            &row.event.id,
                        ) {
                            continue;
                        }

                        *row = (*record).clone();
                        written += 1;

                        continue;
                    }
                }

                stored.push((*record).clone());
                written += 1;
            }

            Ok(written)
        })
    }

    /// The page this double serves, which a test may lower with
    /// [`InMemoryEventRepository::declare_page_bound`]; zero means "not declared".
    fn page_bound(&self) -> u64 {
        match self.page_bound.load(Ordering::SeqCst) {
            0 => MAX_PAGE_ROWS,
            bound => bound,
        }
    }

    fn search_rule(&self) -> SearchRule {
        self.search_rule
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .unwrap_or(SearchRule::SubstringTerms)
    }

    /// The double's filter path *is* `Filter::matches`, so it answers the empty criterion; a test
    /// that models an indexed backend declares the other rule with
    /// [`InMemoryEventRepository::declare_no_empty_tag_values`].
    fn empty_tag_rule(&self) -> EmptyTagRule {
        match self.empty_tag_index.load(Ordering::SeqCst) {
            true => EmptyTagRule::IndexesNoEmptyValue,
            false => EmptyTagRule::AnswersEmptyCriterion,
        }
    }

    fn find_by_filters<'a>(
        &'a self,
        filters: &'a [Filter],
    ) -> StorageFuture<'a, QueryStream<'a, StreamedEvent>> {
        let gate = self
            .read_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let per_item = self.gate_per_item.load(std::sync::atomic::Ordering::SeqCst);
        let failing = self.fail_reads.load(Ordering::SeqCst);
        let empty_tag_index = self.empty_tag_index.load(Ordering::SeqCst);

        Box::pin(async move {
            if failing {
                let failed: Vec<Result<StreamedEvent, StorageError>> =
                    vec![Err(StorageError::InvalidArgument {
                        message: "in-memory double: the read failed",
                    })];

                return Ok(Box::pin(stream::iter(failed)) as QueryStream<'a, StreamedEvent>);
            }

            *self
                .reads
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) += 1;

            let records = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();

            // A page, as the real backends answer one: each filter takes its own `limit` in
            // insertion order, never more than the backend bound, and the union is deduplicated
            // afterwards — so a row another filter already returned still spends a slot of this
            // filter's limit, exactly as it does in both backends. The double used to answer
            // every match, and then to not charge an overlap against the limit, which is how a
            // handler test stops meaning anything.
            let mut matched: Vec<EventRecord> = Vec::new();
            let mut seen: Vec<EventId> = Vec::new();

            let page_bound = self.page_bound();
            let unmatched = self
                .unmatched
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();

            for filter in filters {
                // An index built from non-empty values cannot answer the criterion `""`, but both
                // shipped backends still answer the rest of that filter: LMDB skips an empty tag
                // value and compares the remaining criteria
                // (`crates/nostream-storage/src/lmdb/events.rs:1621-1626`), and Postgres binds
                // every criterion left into one `tag_value = ANY(…)`
                // (`crates/nostream-storage/src/postgres/sql.rs:338-354`). So the double matches
                // the stripped filter — and a family the strip leaves with no criterion selects
                // nothing, which is also what both answer for `{"#d": [""]}`. Dropping the whole
                // filter, as this did, answered none of the rows both answer for
                // `{"#d": ["", "post-1"]}`.
                let stripped = if empty_tag_index && has_empty_tag_criterion(filter) {
                    match without_empty_tag_criteria(filter) {
                        Some(stripped) => Some(stripped),
                        None => continue,
                    }
                } else {
                    None
                };
                let filter = stripped.as_ref().unwrap_or(filter);

                let bound = filter.limit.unwrap_or(u64::MAX).min(page_bound);
                let mut candidates: Vec<&EventRecord> = records
                    .iter()
                    .filter(|record| {
                        filter.matches(&record.event) || unmatched.contains(&record.event.id)
                    })
                    .collect();

                // A limited query reads newest first and an unlimited one oldest first, the
                // order both shipped backends give; equal timestamps keep insertion order.
                if filter.limit.is_some() {
                    candidates.sort_by_key(|record| std::cmp::Reverse(record.event.created_at));
                } else {
                    candidates.sort_by_key(|record| record.event.created_at);
                }

                for record in candidates
                    .into_iter()
                    .take(usize::try_from(bound).unwrap_or(usize::MAX))
                {
                    if seen.contains(&record.event.id) {
                        continue;
                    }

                    seen.push(record.event.id);
                    matched.push(record.clone());
                }
            }

            // A row the test marked as vanished is a slot this double selected and cannot read:
            // it keeps its place in the page and yields the marker instead of the record, which
            // is what LMDB does when a replacement removes a selected key before its batch.
            let vanishing = self
                .vanishing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            let items: Vec<Result<StreamedEvent, StorageError>> = matched
                .into_iter()
                .map(|record| {
                    Ok(if vanishing.contains(&record.event.id) {
                        StreamedEvent::Vanished
                    } else {
                        StreamedEvent::Record(record)
                    })
                })
                .collect();

            let Some(gate) = gate else {
                return Ok(Box::pin(stream::iter(items)) as QueryStream<'a, StreamedEvent>);
            };

            if per_item {
                // One permit per record, and the permits are held rather than returned, so
                // one release lets exactly one record through.
                let held = Arc::new(Mutex::new(Vec::new()));
                let gated = stream::iter(items).then(move |item| {
                    let gate = Arc::clone(&gate);
                    let held = Arc::clone(&held);

                    async move {
                        match gate.acquire_owned().await {
                            Ok(permit) => {
                                held.lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .push(permit);

                                item
                            }
                            Err(_) => Err(StorageError::InvalidArgument {
                                message: "in-memory double: the read gate was closed",
                            }),
                        }
                    }
                });

                return Ok(Box::pin(gated) as QueryStream<'a, StreamedEvent>);
            }

            let permit = gate
                .acquire_owned()
                .await
                .map_err(|_| StorageError::InvalidArgument {
                    message: "in-memory double: the read gate was closed",
                })?;

            // The permit is held by the stream, so the read stays gated until it completes or
            // the handler drops it.
            let gated = stream::iter(items).map(move |item| {
                let _held = &permit;

                item
            });

            Ok(Box::pin(gated) as QueryStream<'a, StreamedEvent>)
        })
    }

    fn count_by_filters<'a>(&'a self, filters: &'a [Filter]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            if self.fail_queries.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: count failed",
                });
            }

            let records = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            Ok(records
                .iter()
                .filter(|record| filters.iter().any(|filter| filter.matches(&record.event)))
                .count() as u64)
        })
    }

    fn find_reconciliation_items<'a>(
        &'a self,
        _filter: &'a Filter,
    ) -> StorageFuture<'a, QueryStream<'a, ReconciliationItem>> {
        Box::pin(
            async move { Ok(Box::pin(stream::empty()) as QueryStream<'a, ReconciliationItem>) },
        )
    }

    /// The recorded rows, by exact id, ungated: this double applies no NIP-56 rule at all.
    fn find_stored<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<EventRecord>> {
        Box::pin(async move {
            if self.missing_stored.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if self.fail_find_stored.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: find_stored failed",
                });
            }

            Ok(self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .find(|stored| stored.event.id == *id)
                .cloned())
        })
    }

    /// The slot read: the newest row of `(pubkey, kind)`, smallest id on a tie, deleted or not.
    fn find_stored_replaceable<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        kind: Kind,
    ) -> StorageFuture<'a, Option<ReconciliationItem>> {
        Box::pin(async move {
            Ok(self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .filter(|record| record.event.pubkey == *pubkey && record.event.kind == kind)
                .max_by(|left, right| {
                    left.event
                        .created_at
                        .cmp(&right.event.created_at)
                        .then_with(|| right.event.id.cmp(&left.event.id))
                })
                .map(|record| ReconciliationItem {
                    created_at: record.event.created_at,
                    event_id: record.event.id,
                }))
        })
    }

    /// `UPDATE … SET deleted_at = now()` for the given ids of one author, skipping kind 62.
    fn delete_by_pubkey_and_ids<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        ids: &'a [EventId],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.deletes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((*pubkey, ids.to_vec()));

            if self.fail_delete.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the delete failed",
                });
            }

            Ok(self.soft_delete(|record| {
                record.event.pubkey == *pubkey
                    && ids.contains(&record.event.id)
                    && record.event.kind != Kind::REQUEST_TO_VANISH
            }))
        })
    }

    /// The row at each address, soft-deleted when it is no newer than `not_after` — one
    /// operation for the batch, and one recorded entry per address so a test can count the work.
    fn delete_by_addresses<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        addresses: &'a [(Kind, String)],
        not_after: i64,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            {
                let mut recorded = self
                    .address_deletes
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());

                for (kind, identifier) in addresses {
                    recorded.push((*pubkey, *kind, identifier.clone(), not_after));
                }
            }

            if self.fail_delete.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the delete failed",
                });
            }

            Ok(self.soft_delete(|record| {
                record.event.pubkey == *pubkey
                    && record.event.created_at <= not_after
                    && record.event.kind != Kind::REQUEST_TO_VANISH
                    && addresses.iter().any(|(kind, identifier)| {
                        record.event.kind == *kind && record.event.d_tag_value() == identifier
                    })
            }))
        })
    }

    /// The same soft delete over every live row of one author but the excluded kinds.
    fn delete_by_pubkey_except_kinds<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        excluded_kinds: &'a [Kind],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.delete_except_kinds_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((*pubkey, excluded_kinds.to_vec()));

            if self.fail_delete.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the delete failed",
                });
            }

            Ok(self.soft_delete(|record| {
                record.event.pubkey == *pubkey && !excluded_kinds.contains(&record.event.kind)
            }))
        })
    }

    fn has_active_request_to_vanish<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move { Ok(false) })
    }

    fn delete_expired_and_retained<'a>(
        &'a self,
        options: &'a EventRetentionOptions,
    ) -> StorageFuture<'a, EventPurgeCounts> {
        Box::pin(async move {
            self.purge_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(options.clone());

            Ok(*self
                .purge_answer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()))
        })
    }

    /// The double's live rows, oldest first: `deleted_at` hides a row and so does an
    /// `expires_at` that has passed, which is the predicate both shipped backends answer with.
    fn scan_live<'a>(
        &'a self,
        after: Option<ScanCursor>,
        limit: u64,
    ) -> StorageFuture<'a, QueryStream<'a, EventRecord>> {
        Box::pin(async move {
            let now = chrono::Utc::now().timestamp();
            let mut live: Vec<EventRecord> = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .filter(|record| {
                    record.deleted_at.is_none()
                        && record.expires_at.is_none_or(|expires_at| expires_at > now)
                        && after.is_none_or(|cursor| {
                            (record.event.created_at, record.event.id)
                                > (cursor.created_at, cursor.event_id)
                        })
                })
                .cloned()
                .collect();
            live.sort_by_key(|record| (record.event.created_at, record.event.id));
            live.truncate(usize::try_from(limit.min(MAX_PAGE_ROWS)).unwrap_or(0));

            let items: Vec<Result<EventRecord, StorageError>> = live.into_iter().map(Ok).collect();
            Ok(Box::pin(stream::iter(items)) as QueryStream<'a, EventRecord>)
        })
    }

    fn count_by_criteria<'a>(&'a self, criteria: &'a EventCleanCriteria) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            Ok(self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .filter(|record| selects(record, criteria))
                .count() as u64)
        })
    }

    fn delete_by_criteria<'a>(
        &'a self,
        criteria: &'a EventCleanCriteria,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let mut records = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let before = records.len();
            records.retain(|record| !selects(record, criteria));
            Ok((before - records.len()) as u64)
        })
    }

    fn delete_all_events(&self) -> StorageFuture<'_, ()> {
        Box::pin(async move {
            self.records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
            Ok(())
        })
    }
}

/// A user repository holding its rows in memory.
#[derive(Debug, Default)]
pub struct InMemoryUserRepository {
    users: Mutex<BTreeMap<Pubkey, User>>,
    vanish_calls: Mutex<Vec<(Pubkey, bool)>>,
    admitted_queries: Mutex<Vec<u64>>,
    fail_reads: AtomicBool,
    upserts: Mutex<Vec<UserPatch>>,
    admitted: Mutex<Vec<(Pubkey, chrono::DateTime<chrono::Utc>)>>,
    trace: Mutex<Option<Trace>>,
    revision: AtomicU64,
}

impl InMemoryUserRepository {
    /// An empty store.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Makes every read fail, as an unavailable database would.
    pub fn fail_reads(&self) {
        self.fail_reads.store(true, Ordering::SeqCst);
    }

    /// Adds or replaces one user row.
    pub fn insert(&self, user: User) {
        self.users
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(user.pubkey, user);
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// The `(pubkey, vanished)` each `set_vanished` was called with.
    pub fn vanish_calls(&self) -> Vec<(Pubkey, bool)> {
        self.vanish_calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The `limit` each `find_admitted_pubkeys` was asked for, in call order.
    pub fn admitted_queries(&self) -> Vec<u64> {
        self.admitted_queries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Resets the scan log after warming the membership list.
    pub fn clear_admitted_queries(&self) {
        self.admitted_queries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Every `upsert` call.
    pub fn upserts(&self) -> Vec<UserPatch> {
        self.upserts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Every `admit_user` call.
    pub fn admitted(&self) -> Vec<(Pubkey, chrono::DateTime<chrono::Utc>)> {
        self.admitted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Appends this store's calls to `trace`.
    pub fn set_trace(&self, trace: Trace) {
        *self
            .trace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(trace);
    }
}

impl UserRepository for InMemoryUserRepository {
    fn find_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<User>> {
        if self.fail_reads.load(Ordering::SeqCst) {
            return Box::pin(async move {
                Err(StorageError::InvalidArgument {
                    message: "in-memory double: the user read failed",
                })
            });
        }

        Box::pin(async move {
            Ok(self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(pubkey)
                .cloned())
        })
    }

    fn find_admitted_pubkeys<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Pubkey>> {
        Box::pin(async move {
            self.admitted_queries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(limit);

            Ok(self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .values()
                .filter(|user| user.is_admitted && !user.is_vanished)
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .map(|user| user.pubkey)
                .collect())
        })
    }

    fn upsert<'a>(&'a self, patch: &'a UserPatch) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            if let Some(trace) = self
                .trace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
            {
                trace.push("user.upsert");
            }

            self.upserts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(patch.clone());

            let now = chrono::Utc::now();
            let mut users = self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let user = users.entry(patch.pubkey).or_insert(User {
                pubkey: patch.pubkey,
                is_admitted: false,
                is_vanished: false,
                balance: 0,
                created_at: now,
                updated_at: now,
            });

            // An absent flag leaves the stored one alone, as the Postgres merge does.
            if let FieldUpdate::Set(is_admitted) = patch.is_admitted {
                user.is_admitted = is_admitted;
            }

            if let FieldUpdate::Set(is_vanished) = patch.is_vanished {
                user.is_vanished = is_vanished;
            }

            user.updated_at = now;
            self.revision.fetch_add(1, Ordering::SeqCst);

            Ok(1)
        })
    }

    fn get_balance_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, i64> {
        Box::pin(async move {
            Ok(self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(pubkey)
                .map_or(0, |user| user.balance))
        })
    }

    fn is_vanished<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            Ok(self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(pubkey)
                .is_some_and(|user| user.is_vanished))
        })
    }

    /// The capture's insert-on-conflict-merge (`src/repositories/user-repository.ts:75-92`):
    /// an absent row is created, so the flag lands for a pubkey this relay has never seen.
    fn set_vanished<'a>(&'a self, pubkey: &'a Pubkey, vanished: bool) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.vanish_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((*pubkey, vanished));

            let now = chrono::Utc::now();
            let mut users = self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if users
                .get(pubkey)
                .is_some_and(|user| user.is_vanished == vanished)
            {
                return Ok(1);
            }
            let user = users.entry(*pubkey).or_insert_with(|| User {
                pubkey: *pubkey,
                is_admitted: false,
                is_vanished: false,
                balance: 0,
                created_at: now,
                updated_at: now,
            });

            user.is_vanished = vanished;
            user.updated_at = now;
            self.revision.fetch_add(1, Ordering::SeqCst);

            Ok(1)
        })
    }

    /// The capture's `admit_user` function: an upsert, so a pubkey with no row gets one.
    fn admit_user<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        admitted_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            if let Some(trace) = self
                .trace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
            {
                trace.push("user.admit");
            }

            self.admitted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((*pubkey, admitted_at));

            let now = chrono::Utc::now();
            let mut users = self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let user = users.entry(*pubkey).or_insert_with(|| User {
                pubkey: *pubkey,
                is_admitted: false,
                is_vanished: false,
                balance: 0,
                created_at: now,
                updated_at: now,
            });

            user.is_admitted = true;
            user.updated_at = now;
            self.revision.fetch_add(1, Ordering::SeqCst);

            Ok(())
        })
    }

    fn revoke_admission<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            if let Some(user) = self
                .users
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_mut(pubkey)
            {
                user.is_admitted = false;
                self.revision.fetch_add(1, Ordering::SeqCst);
                return Ok(1);
            }

            Ok(0)
        })
    }

    fn users_revision<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async move { Ok(self.revision.load(Ordering::SeqCst)) })
    }
}

/// A NIP-05 verification repository holding its rows in memory.
#[derive(Debug, Default)]
pub struct InMemoryNip05Repository {
    rows: Mutex<BTreeMap<Pubkey, Nip05Verification>>,
    pending: Mutex<Vec<Nip05Verification>>,
    pending_calls: Mutex<Vec<(i64, i32, u64)>>,
    upserts: Mutex<Vec<Nip05Verification>>,
    fail_reads: AtomicBool,
}

impl InMemoryNip05Repository {
    /// An empty store.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Makes every read fail, as an unavailable database would.
    pub fn fail_reads(&self) {
        self.fail_reads.store(true, Ordering::SeqCst);
    }

    /// Adds or replaces one verification row.
    pub fn insert(&self, verification: Nip05Verification) {
        self.rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(verification.pubkey, verification);
    }

    /// Seeds the due list.
    pub fn set_pending(&self, verifications: Vec<Nip05Verification>) {
        *self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = verifications;
    }

    /// The arguments of every `find_pending_verifications`.
    pub fn pending_calls(&self) -> Vec<(i64, i32, u64)> {
        self.pending_calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Every `upsert`.
    pub fn upserts(&self) -> Vec<Nip05Verification> {
        self.upserts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Nip05VerificationRepository for InMemoryNip05Repository {
    fn find_by_pubkey<'a>(
        &'a self,
        pubkey: &'a Pubkey,
    ) -> StorageFuture<'a, Option<Nip05Verification>> {
        if self.fail_reads.load(Ordering::SeqCst) {
            return Box::pin(async move {
                Err(StorageError::InvalidArgument {
                    message: "in-memory double: the nip05 read failed",
                })
            });
        }

        Box::pin(async move {
            Ok(self
                .rows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(pubkey)
                .cloned())
        })
    }

    fn upsert<'a>(&'a self, verification: &'a Nip05Verification) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            self.upserts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(verification.clone());
            self.rows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(verification.pubkey, verification.clone());

            Ok(1)
        })
    }

    fn find_pending_verifications<'a>(
        &'a self,
        update_frequency_ms: i64,
        max_failures: i32,
        limit: u64,
    ) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async move {
            self.pending_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((update_frequency_ms, max_failures, limit));

            Ok(self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .take(limit as usize)
                .cloned()
                .collect())
        })
    }

    fn list_verifications<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async move {
            let rows = self
                .rows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut verifications: Vec<Nip05Verification> = rows.values().cloned().collect();
            verifications
                .sort_by_key(|verification| std::cmp::Reverse(verification.last_checked_at));
            verifications.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
            Ok(verifications)
        })
    }

    fn delete_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            Ok(self
                .rows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(pubkey)
                .map_or(0, |_| 1))
        })
    }
}

/// One invite code as the double holds it: the mint options, plus the claim state a claim
/// mutates.
#[derive(Debug, Clone)]
struct InviteCodeRow {
    options: CreateInviteCodeOptions,
    claimed_by: Option<Pubkey>,
    /// `None` is no limit at all, which is the capture's `Clear`.
    remaining_uses: Option<i32>,
}

impl InviteCodeRow {
    fn code(&self, code: &str) -> InviteCode {
        let now = chrono::Utc::now();

        InviteCode {
            code: code.to_owned(),
            created_by: self.options.created_by,
            claimed_by: self.claimed_by,
            expires_at: self.options.expires_at,
            remaining_uses: self.remaining_uses,
            created_at: now,
            updated_at: now,
        }
    }
}

/// An invite-code repository that records the codes it mints and claims.
#[derive(Debug, Default)]
pub struct InMemoryInviteCodeRepository {
    codes: Mutex<BTreeMap<String, InviteCodeRow>>,
    claims: Mutex<Vec<(String, Pubkey)>>,
    fail_claims: AtomicBool,
    /// When set, `create` holds until a permit is released, which is how a test keeps the
    /// invite mint's one `await` open long enough for a `CLOSE` to land in it.
    create_gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    creates: AtomicU64,
    create_signal: Notify,
}

impl InMemoryInviteCodeRepository {
    /// An empty store.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Makes every `create` wait for a permit. Grant one with `Semaphore::add_permits` to
    /// let the mint through.
    ///
    /// A gate rather than a sleeping double: `RateLimits::invite_limited` is synchronous and
    /// a sleep in it would block the runtime a single-threaded `#[tokio::test]` runs on.
    pub fn gate_creates(&self) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));

        *self
            .create_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::clone(&gate));

        gate
    }

    /// Resolves when a `create` call has started, including one a gate is holding.
    pub fn create_started(&self) -> impl Future<Output = ()> + '_ {
        self.create_signal.notified()
    }

    /// How many `create` calls have started, including one a gate is holding.
    pub fn creates_started(&self) -> u64 {
        self.creates.load(Ordering::SeqCst)
    }

    /// The codes minted, in code order, with the options each was minted with.
    pub fn minted(&self) -> Vec<(String, CreateInviteCodeOptions)> {
        self.codes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(code, row)| (code.clone(), row.options.clone()))
            .collect()
    }

    /// The `(code, pubkey)` each `claim_code` was called with, in call order.
    pub fn claims(&self) -> Vec<(String, Pubkey)> {
        self.claims
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Makes every `claim_code` fail as an unavailable store would.
    pub fn fail_claims(&self) {
        self.fail_claims.store(true, Ordering::SeqCst);
    }
}

impl InviteCodeRepository for InMemoryInviteCodeRepository {
    fn create<'a>(
        &'a self,
        code: &'a str,
        options: &'a CreateInviteCodeOptions,
    ) -> StorageFuture<'a, InviteCode> {
        Box::pin(async move {
            self.creates.fetch_add(1, Ordering::SeqCst);
            self.create_signal.notify_one();

            let gate = self
                .create_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();

            if let Some(gate) = gate {
                let _ = gate.acquire().await;
            }

            let row = InviteCodeRow {
                options: options.clone(),
                claimed_by: None,
                remaining_uses: match options.remaining_uses {
                    // The capture's `options.remainingUses === undefined ? 1 : remainingUses`
                    // (`src/repositories/invite-code-repository.ts:42`): absent is one use,
                    // `Clear` (the capture's `null`) is unlimited.
                    FieldUpdate::Absent => Some(1),
                    FieldUpdate::Clear => None,
                    FieldUpdate::Set(uses) => Some(uses),
                },
            };
            let invite = row.code(code);

            if self
                .codes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(code.to_owned(), row)
                .is_some()
            {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: duplicate invite code",
                });
            }

            Ok(invite)
        })
    }

    fn find_by_code<'a>(&'a self, code: &'a str) -> StorageFuture<'a, Option<InviteCode>> {
        Box::pin(async move {
            Ok(self
                .codes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(code)
                .map(|row| row.code(code)))
        })
    }

    /// One use of the code, refused only when it is absent, expired or out of uses: the
    /// capture's single conditional update (`claimCode`,
    /// `src/repositories/invite-code-repository.ts:74-95`, and `invite_claim_code`,
    /// `crates/nostream-storage/src/postgres/metadata.rs:212-236`). A code shared between
    /// pubkeys keeps admitting them until its uses run out, and `claimed_by` records the first
    /// claimant alone (`COALESCE(claimed_by, …)`).
    fn claim_code<'a>(&'a self, code: &'a str, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            self.claims
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((code.to_owned(), *pubkey));

            if self.fail_claims.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the claim failed",
                });
            }

            let mut codes = self
                .codes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(row) = codes.get_mut(code) else {
                return Ok(false);
            };

            if row
                .options
                .expires_at
                .is_some_and(|expires_at| expires_at <= chrono::Utc::now())
            {
                return Ok(false);
            }

            if let Some(remaining) = row.remaining_uses {
                if remaining <= 0 {
                    return Ok(false);
                }

                row.remaining_uses = Some(remaining - 1);
            }

            row.claimed_by = row.claimed_by.or(Some(*pubkey));

            Ok(true)
        })
    }

    fn find_active_codes<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<InviteCode>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn delete_expired_codes<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async move { Ok(0) })
    }
}

/// A DVM job repository holding its rows in memory.
#[derive(Debug, Default)]
pub struct InMemoryDvmJobRepository {
    jobs: Mutex<Vec<DvmJob>>,
    pending_calls: Mutex<Vec<(u64, Option<Vec<Kind>>)>>,
    assigned: Mutex<Vec<(EventId, i32)>>,
    updates: Mutex<Vec<DvmJobUpdate>>,
    fail_writes: AtomicBool,
}

impl InMemoryDvmJobRepository {
    /// An empty queue.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The jobs recorded, in creation order.
    pub fn jobs(&self) -> Vec<DvmJob> {
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Seeds the queue.
    pub fn set_jobs(&self, jobs: Vec<DvmJob>) {
        *self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = jobs;
    }

    /// Makes every write fail, as an unavailable database would.
    pub fn fail_writes(&self) {
        self.fail_writes.store(true, Ordering::SeqCst);
    }

    /// The `(limit, kinds)` of every `find_pending_jobs`.
    pub fn pending_calls(&self) -> Vec<(u64, Option<Vec<Kind>>)> {
        self.pending_calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Every successful `assign_worker`.
    pub fn assigned(&self) -> Vec<(EventId, i32)> {
        self.assigned
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Every `update_status`.
    pub fn updates(&self) -> Vec<DvmJobUpdate> {
        self.updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl DvmJobRepository for InMemoryDvmJobRepository {
    fn create<'a>(
        &'a self,
        id: &'a EventId,
        requester: &'a Pubkey,
        kind: Kind,
    ) -> StorageFuture<'a, DvmJob> {
        Box::pin(async move {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the dvm job write failed",
                });
            }

            let now = chrono::Utc::now();
            let job = DvmJob {
                id: *id,
                requester_pubkey: *requester,
                kind,
                worker_index: None,
                status: DvmJobStatus::Submitted,
                result_event_id: None,
                error: None,
                picked_up_at: None,
                completed_at: None,
                created_at: now,
                updated_at: now,
            };

            self.jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(job.clone());

            Ok(job)
        })
    }

    fn find_by_id<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async move {
            Ok(self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .find(|job| job.id == *id)
                .cloned())
        })
    }

    fn assign_worker<'a>(&'a self, id: &'a EventId, worker_index: i32) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the dvm job write failed",
                });
            }

            let mut jobs = self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(job) = jobs.iter_mut().find(|job| job.id == *id) else {
                return Ok(false);
            };

            if job.status != DvmJobStatus::Submitted {
                return Ok(false);
            }

            job.status = DvmJobStatus::PickedUp;
            job.worker_index = Some(worker_index);
            self.assigned
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((*id, worker_index));

            Ok(true)
        })
    }

    fn update_status<'a>(&'a self, update: &'a DvmJobUpdate) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async move {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the dvm job write failed",
                });
            }

            self.updates
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(update.clone());

            let mut jobs = self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(job) = jobs.iter_mut().find(|job| job.id == update.id) else {
                return Ok::<Option<DvmJob>, StorageError>(None);
            };

            job.status = update.status;
            if let FieldUpdate::Set(result) = &update.result_event_id {
                job.result_event_id = Some(*result);
            }
            if let FieldUpdate::Set(error) = &update.error {
                job.error = Some(error.clone());
            }
            job.updated_at = chrono::Utc::now();

            Ok(Some(job.clone()))
        })
    }

    fn find_pending_jobs<'a>(
        &'a self,
        limit: u64,
        kinds: Option<&'a [Kind]>,
    ) -> StorageFuture<'a, Vec<DvmJob>> {
        Box::pin(async move {
            self.pending_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((limit, kinds.map(<[Kind]>::to_vec)));

            let jobs = self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            Ok(jobs
                .iter()
                .filter(|job| {
                    matches!(job.status, DvmJobStatus::Submitted | DvmJobStatus::PickedUp)
                })
                .filter(|job| kinds.is_none_or(|kinds| kinds.contains(&job.kind)))
                .take(limit as usize)
                .cloned()
                .collect())
        })
    }
}

/// A report repository with one settable actionable-target snapshot, which also records the
/// rows it is asked to write.
#[derive(Debug, Default)]
pub struct InMemoryReportRepository {
    targets: Mutex<Vec<ActionableTarget>>,
    queries: AtomicU64,
    fail_queries: AtomicBool,
    writes: Mutex<Vec<Vec<NewReport>>>,
    fail_writes: AtomicBool,
}

impl InMemoryReportRepository {
    /// An empty store.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Replaces the actionable-target snapshot.
    pub fn set_targets(&self, targets: Vec<ActionableTarget>) {
        *self
            .targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = targets;
    }

    /// How many `find_actionable_targets` calls have run.
    pub fn queries(&self) -> u64 {
        self.queries.load(Ordering::SeqCst)
    }

    /// Makes every `find_actionable_targets` call fail, as an unavailable database would.
    pub fn fail_queries(&self) {
        self.fail_queries.store(true, Ordering::SeqCst);
    }

    /// The report rows each write was asked for, one entry per call.
    pub fn report_writes(&self) -> Vec<Vec<NewReport>> {
        self.writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Every report row written, in call order.
    pub fn reports(&self) -> Vec<NewReport> {
        self.report_writes().into_iter().flatten().collect()
    }

    /// Makes every report write fail, as an unavailable database would.
    pub fn fail_writes(&self) {
        self.fail_writes.store(true, Ordering::SeqCst);
    }
}

impl ReportRepository for InMemoryReportRepository {
    fn create<'a>(&'a self, report: &'a NewReport) -> StorageFuture<'a, Report> {
        Box::pin(async move {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the report write failed",
                });
            }

            let mut writes = self
                .writes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            writes.push(vec![report.clone()]);

            Ok(stored_report(written_rows(&writes), report))
        })
    }

    /// One insert of the whole batch, in input order — one row per input.
    fn create_many<'a>(&'a self, batch: &'a [NewReport]) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(StorageError::InvalidArgument {
                    message: "in-memory double: the report write failed",
                });
            }

            let mut writes = self
                .writes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            writes.push(batch.to_vec());

            let first = written_rows(&writes) - batch.len() as i32;
            let rows = batch
                .iter()
                .enumerate()
                .map(|(index, report)| stored_report(first + index as i32 + 1, report))
                .collect();

            Ok(rows)
        })
    }

    fn find_by_event_id<'a>(&'a self, _event_id: &'a EventId) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn find_actionable<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn find_actionable_targets<'a>(&'a self) -> StorageFuture<'a, Vec<ActionableTarget>> {
        self.queries.fetch_add(1, Ordering::SeqCst);

        if self.fail_queries.load(Ordering::SeqCst) {
            return Box::pin(async move {
                Err(StorageError::InvalidArgument {
                    message: "in-memory double: the report query failed",
                })
            });
        }

        Box::pin(async move {
            Ok(self
                .targets
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone())
        })
    }

    /// A double that does not model the setter: no relay case reaches it, and a double that did
    /// would have to model the three actionable indexes too — a second implementation of the
    /// thing under test. The type's doc calls it a settable-snapshot double, which stays true.
    fn set_actionable<'a>(
        &'a self,
        _event_id: &'a EventId,
        _actionable: bool,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move { Ok(0) })
    }
}

/// How many report rows the recorded writes hold.
fn written_rows(writes: &[Vec<NewReport>]) -> i32 {
    writes.iter().map(|write| write.len() as i32).sum()
}

/// The row a report write answers with: the input's fields, a synthesised id.
fn stored_report(id: i32, report: &NewReport) -> Report {
    Report {
        id,
        event_id: report.event_id,
        reporter_pubkey: report.reporter_pubkey,
        reported_pubkey: report.reported_pubkey,
        reported_event_id: report.reported_event_id,
        report_type: report.report_type,
        weight: report.weight,
        actionable: report.actionable,
        created_at: chrono::Utc::now(),
    }
}

/// A trust graph that records every call, so a test can assert which strategy reached it and
/// with what.
#[derive(Debug, Default)]
pub struct RecordingWotGraph {
    follow_updates: Mutex<Vec<(Pubkey, Vec<String>)>>,
    distance_queries: Mutex<Vec<Pubkey>>,
    distance: Mutex<Option<u32>>,
    fail_updates: AtomicBool,
    fail_distances: AtomicBool,
}

impl RecordingWotGraph {
    /// An empty graph: every pubkey is outside it.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The hop distance every query answers; `None` means "outside the graph".
    pub fn set_distance(&self, distance: Option<u32>) {
        *self
            .distance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = distance;
    }

    /// The `(pubkey, follows)` each `update_follow_list` was called with.
    pub fn follow_updates(&self) -> Vec<(Pubkey, Vec<String>)> {
        self.follow_updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The pubkey each `get_distance` was called with.
    pub fn distance_queries(&self) -> Vec<Pubkey> {
        self.distance_queries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Makes every `update_follow_list` fail.
    pub fn fail_updates(&self) {
        self.fail_updates.store(true, Ordering::SeqCst);
    }

    /// Makes every `get_distance` fail.
    pub fn fail_distances(&self) {
        self.fail_distances.store(true, Ordering::SeqCst);
    }
}

impl WotGraph for RecordingWotGraph {
    fn update_follow_list<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        follows: &'a [String],
    ) -> WotFuture<'a, ()> {
        Box::pin(async move {
            self.follow_updates
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((*pubkey, follows.to_vec()));

            if self.fail_updates.load(Ordering::SeqCst) {
                return Err(RelayError::Storage(StorageError::InvalidArgument {
                    message: "in-memory double: the wot graph update failed",
                }));
            }

            Ok(())
        })
    }

    fn get_distance<'a>(&'a self, pubkey: &'a Pubkey) -> WotFuture<'a, Option<u32>> {
        Box::pin(async move {
            self.distance_queries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(*pubkey);

            if self.fail_distances.load(Ordering::SeqCst) {
                return Err(RelayError::Storage(StorageError::InvalidArgument {
                    message: "in-memory double: the wot graph query failed",
                }));
            }

            Ok(*self
                .distance
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()))
        })
    }
}

/// A limiter whose store always fails, for the fail-closed paths.
#[derive(Debug, Default, Clone, Copy)]
pub struct FailingLimiter;

impl crate::limits::Limiter for FailingLimiter {
    fn hit(
        &self,
        _key: &str,
        _step: u64,
        _config: &crate::limits::RateLimitConfig,
    ) -> Result<bool, RelayError> {
        Err(RelayError::RateLimiter(
            "in-memory double: the store failed".to_owned(),
        ))
    }

    fn strategy(&self) -> nostream_config::settings::RateLimiterStrategy {
        nostream_config::settings::RateLimiterStrategy::Ewma
    }
}

/// The six doubles as one [`Stores`] value.
pub fn stores(
    events: Arc<InMemoryEventRepository>,
    users: Arc<InMemoryUserRepository>,
    nip05: Arc<InMemoryNip05Repository>,
    invites: Arc<InMemoryInviteCodeRepository>,
    reports: Arc<InMemoryReportRepository>,
    dvm: Arc<InMemoryDvmJobRepository>,
) -> Arc<Stores> {
    Arc::new(Stores {
        events,
        users,
        nip05,
        invites,
        dvm_jobs: dvm,
        reports,
    })
}

/// The parts of a [`HandlerContext`] a test builds before adding its own socket.
pub struct Fixture {
    pub settings: Arc<Settings>,
    pub stores: Arc<Stores>,
    pub events: Arc<InMemoryEventRepository>,
    pub users: Arc<InMemoryUserRepository>,
    pub nip05: Arc<InMemoryNip05Repository>,
    pub invites: Arc<InMemoryInviteCodeRepository>,
    pub reports: Arc<InMemoryReportRepository>,
    pub dvm: Arc<InMemoryDvmJobRepository>,
    pub wot: Arc<RecordingWotGraph>,
    pub hidden: Arc<HiddenContentCache>,
    membership_cache: MembershipCache,
    pub hub: tokio::sync::broadcast::Sender<std::sync::Arc<PublishedEvent>>,
    /// The counters this fixture's contexts move, for a unit test to read back.
    pub metrics: Arc<RelayMetrics>,
}

impl Fixture {
    /// A fixture over fresh, empty doubles.
    pub fn new(settings: Settings) -> Self {
        let events = InMemoryEventRepository::new();
        let users = InMemoryUserRepository::new();
        let nip05 = InMemoryNip05Repository::new();
        let invites = InMemoryInviteCodeRepository::new();
        let reports = InMemoryReportRepository::new();
        let dvm = InMemoryDvmJobRepository::new();
        let wot = RecordingWotGraph::new();
        let (hub, _receiver) = tokio::sync::broadcast::channel(64);

        Self {
            settings: Arc::new(settings),
            stores: stores(
                Arc::clone(&events),
                Arc::clone(&users),
                Arc::clone(&nip05),
                Arc::clone(&invites),
                Arc::clone(&reports),
                Arc::clone(&dvm),
            ),
            events,
            users,
            nip05,
            invites,
            reports,
            dvm,
            wot,
            hidden: HiddenContentCache::new(),
            membership_cache: MembershipCache::default(),
            hub,
            metrics: Arc::new(RelayMetrics::default()),
        }
    }

    /// This fixture's trust-graph recorder, as a [`HandlerContext`] holds it.
    ///
    /// The coercion from the recorder to the trait object lives here, so every caller that
    /// builds a context or a [`Relay`](crate::relay::Relay) passes the same handle.
    pub fn wot_graph(&self) -> Arc<dyn WotGraph> {
        let recorder: Arc<RecordingWotGraph> = Arc::clone(&self.wot);

        recorder
    }

    /// Stores one event as a live row, for a test that reads it back.
    pub async fn seed_event(&self, event: Event) {
        let record = EventRecord {
            row_id: None,
            event,
            first_seen: None,
            deleted_at: None,
            expires_at: None,
            event_deduplication: None,
            remote_address: None,
        };

        let _ = EventRepository::create(self.events.as_ref(), &record).await;
    }

    /// A handler context for one socket, with the given clock and key source.
    pub fn context(
        &self,
        clock: Arc<dyn Clock>,
        keys: RelayKeySource,
        connection: Arc<Connection>,
        sink: crate::sink::FrameSink,
    ) -> HandlerContext {
        let limits = Arc::new(RateLimits::new(&self.settings, Arc::clone(&clock)));

        self.context_with_limits(clock, keys, connection, sink, limits)
    }

    /// A handler context over explicit rate limits, which is how a failing store is wired.
    pub fn context_with_limits(
        &self,
        clock: Arc<dyn Clock>,
        keys: RelayKeySource,
        connection: Arc<Connection>,
        sink: crate::sink::FrameSink,
        limits: Arc<RateLimits>,
    ) -> HandlerContext {
        let wot = self.wot_graph();

        HandlerContext::new(
            Arc::clone(&self.settings),
            Arc::clone(&clock),
            Arc::new(nostream_core::random::SeededRandom::new(0)),
            sink,
            connection,
            Arc::clone(&self.stores),
            wot,
            limits,
            Arc::clone(&self.hidden),
            Arc::new(keys),
            Arc::clone(&self.membership_cache),
            self.hub.clone(),
            Arc::new(Mutex::new(
                nostream_core::adaptive_pow::AdaptivePowState::default(),
            )),
            Arc::clone(&self.metrics),
        )
    }

    /// A context whose sink drops everything and whose socket has authenticated as `pubkey`.
    pub fn anonymous_context(&self, clock: Arc<dyn Clock>, keys: RelayKeySource) -> HandlerContext {
        let connection = Arc::new(Connection::new(
            "127.0.0.1".to_owned(),
            nostream_core::nip42::Nip42Session::with_challenge("challenge", 0),
            Arc::clone(&self.metrics),
        ));

        self.context(clock, keys, connection, crate::sink::FrameSink::closed())
    }

    /// A context connected as `pubkey`, with a sink that drops everything.
    pub fn authenticated_context(
        &self,
        clock: Arc<dyn Clock>,
        keys: RelayKeySource,
        pubkey: Pubkey,
    ) -> HandlerContext {
        let context = self.anonymous_context(clock, keys);

        context.connection.authenticate(
            pubkey,
            EventId::from_byte_array([9; 32]),
            context.now_secs(),
        );

        context
    }

    /// Registers one subscription on the context's socket.
    pub fn subscribe(&self, context: &HandlerContext, id: &str, filters: Vec<Filter>) {
        context.connection.subscribe(Subscription {
            id: id.to_owned(),
            filters,
        });
    }
}

/// A broadcast receiver over the fixture's hub.
pub fn hub_receiver(
    hub: &tokio::sync::broadcast::Sender<std::sync::Arc<PublishedEvent>>,
) -> tokio::sync::broadcast::Receiver<std::sync::Arc<PublishedEvent>> {
    hub.subscribe()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use nostream_core::Signature;

    fn claimant(byte: u8) -> Pubkey {
        Pubkey::from_byte_array([byte; 32])
    }

    fn options(remaining_uses: FieldUpdate<i32>) -> CreateInviteCodeOptions {
        CreateInviteCodeOptions {
            expires_at: None,
            remaining_uses,
            created_by: None,
        }
    }

    #[tokio::test]
    async fn a_row_another_filter_returned_still_spends_this_filters_limit() {
        // Both backends take each filter's page first and deduplicate the union afterwards, so a
        // row the first filter already returned is still one of the second filter's `limit`
        // rows. The double used to skip it without charging the slot, which handed a handler
        // more rows than either backend would (`double=["old","new"]` against `lmdb=["new"]`
        // for two overlapping filters each capped at one).
        let events = InMemoryEventRepository::new();
        let author = Pubkey::from_byte_array([7; 32]);

        for (index, content) in ["old", "new"].into_iter().enumerate() {
            let event = Event {
                id: EventId::from_byte_array([index as u8; 32]),
                pubkey: author,
                created_at: index as i64 + 1,
                kind: Kind(1),
                tags: Vec::new(),
                content: content.to_owned(),
                sig: Signature::from_byte_array([0; 64]),
            };
            events
                .create(&EventRecord::from_event(&event))
                .await
                .unwrap();
        }

        let filters = [
            Filter {
                kinds: Some(vec![Kind(1)]),
                limit: Some(1),
                ..Filter::default()
            },
            Filter {
                authors: Some(vec![author.to_string()]),
                limit: Some(1),
                ..Filter::default()
            },
        ];

        let stream = events.find_by_filters(&filters).await.unwrap();
        let rows = nostream_storage::repositories::collect_records(stream)
            .await
            .unwrap();

        assert_eq!(
            rows.len(),
            1,
            "one row, because the second filter's first match was the first filter's row"
        );
    }

    #[tokio::test]
    async fn an_index_without_an_empty_value_answers_the_rest_of_the_filter() {
        // Both backends keep the non-empty criteria of the family and compare those: LMDB skips
        // the empty tag value and matches the others (`lmdb/events.rs:1621-1626`), and Postgres
        // binds everything left into one `tag_value = ANY(…)` (`postgres/sql.rs:338-354`). So
        // `{"#d": ["", "post-1"]}` answers the `post-1` row, and `{"#d": [""]}` answers nothing.
        // The double used to drop the whole filter, which for the mixed one answered none of the
        // rows both backends answer.
        let events = InMemoryEventRepository::new();
        events.declare_no_empty_tag_values();

        for (index, d) in ["", "post-1"].into_iter().enumerate() {
            let event = Event {
                id: EventId::from_byte_array([index as u8 + 1; 32]),
                pubkey: Pubkey::from_byte_array([7; 32]),
                created_at: index as i64 + 1,
                kind: Kind(30_023),
                tags: vec![vec!["d".to_owned(), d.to_owned()]],
                content: d.to_owned(),
                sig: Signature::from_byte_array([0; 64]),
            };
            events
                .create(&EventRecord::from_event(&event))
                .await
                .unwrap();
        }

        let family = |criteria: &[&str]| Filter {
            tags: BTreeMap::from([(
                "#d".to_owned(),
                criteria
                    .iter()
                    .map(|criterion| (*criterion).to_owned())
                    .collect(),
            )]),
            ..Filter::default()
        };

        let mixed = [family(&["", "post-1"])];
        let rows = nostream_storage::repositories::collect_records(
            events.find_by_filters(&mixed).await.unwrap(),
        )
        .await
        .unwrap();

        assert_eq!(rows.len(), 1, "the `post-1` criterion is still answered");
        assert_eq!(rows[0].event.content, "post-1");

        let empty = [family(&[""])];
        let rows = nostream_storage::repositories::collect_records(
            events.find_by_filters(&empty).await.unwrap(),
        )
        .await
        .unwrap();

        assert!(rows.is_empty(), "no index entry holds `\"\"`: {rows:?}");

        // A non-generic family is not a criterion a tag index answers at all: the matcher skips
        // the key (`filter.rs:110-113`) and both backends skip it (`lmdb/events.rs:1646-1648`,
        // `postgres/sql.rs:327-329`), so a strip that emptied it instead would answer nothing for
        // a filter all three answer. `validate_filter` refuses the key (`filter.rs:281-285`), so
        // only a hand-built filter reaches this shape.
        let non_generic = [Filter {
            tags: BTreeMap::from([
                ("#expiration".to_owned(), vec![String::new()]),
                ("#d".to_owned(), vec!["post-1".to_owned()]),
            ]),
            ..Filter::default()
        }];
        let rows = nostream_storage::repositories::collect_records(
            events.find_by_filters(&non_generic).await.unwrap(),
        )
        .await
        .unwrap();

        assert_eq!(
            rows.len(),
            1,
            "a non-generic family is skipped, not emptied: {rows:?}"
        );
        assert_eq!(rows[0].event.content, "post-1");

        // The strip runs only when the filter carries an empty criterion in a *generic* family,
        // so that family is what makes the guard observable: without it the non-generic one
        // strips to an empty list, `without_empty_tag_criteria` answers `None`, and the whole
        // filter selects nothing where every real predicate answers the `post-1` row.
        let straddling = [Filter {
            tags: BTreeMap::from([
                ("#expiration".to_owned(), vec![String::new()]),
                ("#d".to_owned(), vec![String::new(), "post-1".to_owned()]),
            ]),
            ..Filter::default()
        }];
        let rows = nostream_storage::repositories::collect_records(
            events.find_by_filters(&straddling).await.unwrap(),
        )
        .await
        .unwrap();

        assert_eq!(
            rows.len(),
            1,
            "the generic family's `post-1` criterion still answers: {rows:?}"
        );
        assert_eq!(rows[0].event.content, "post-1");
    }

    #[tokio::test]
    async fn a_shared_invite_code_admits_a_second_pubkey_until_its_uses_run_out() {
        // The capture's `claimCode` conditions on `code`, the remaining uses and the expiry
        // only (`src/repositories/invite-code-repository.ts:74-95`), so a code with uses left
        // admits every claimant and only the count runs out. The double used to refuse the
        // second pubkey — behaviour the relay does not have.
        let invites = InMemoryInviteCodeRepository::new();
        invites
            .create("shared", &options(FieldUpdate::Set(2)))
            .await
            .unwrap();

        assert!(invites.claim_code("shared", &claimant(1)).await.unwrap());
        assert!(invites.claim_code("shared", &claimant(2)).await.unwrap());
        assert!(!invites.claim_code("shared", &claimant(3)).await.unwrap());

        let row = invites.find_by_code("shared").await.unwrap().unwrap();

        assert_eq!(row.claimed_by, Some(claimant(1)));
        assert_eq!(row.remaining_uses, Some(0));
    }

    #[tokio::test]
    async fn an_unlimited_invite_code_never_runs_out_and_keeps_the_first_claimant() {
        // `remaining_uses IS NULL` is the capture's `null` ("unlimited uses"), and the SQL's
        // `remaining_uses - 1` leaves it null.
        let invites = InMemoryInviteCodeRepository::new();
        invites
            .create("unlimited", &options(FieldUpdate::Clear))
            .await
            .unwrap();

        for byte in 1..=3 {
            assert!(
                invites
                    .claim_code("unlimited", &claimant(byte))
                    .await
                    .unwrap()
            );
        }

        let row = invites.find_by_code("unlimited").await.unwrap().unwrap();

        assert_eq!(row.claimed_by, Some(claimant(1)));
        assert_eq!(row.remaining_uses, None);
    }

    #[tokio::test]
    async fn a_code_created_without_a_use_count_is_single_use() {
        // The capture's `remainingUses === undefined ? 1 : remainingUses` (`:42`): an absent
        // count is one use, not unlimited.
        let invites = InMemoryInviteCodeRepository::new();
        invites
            .create("default", &options(FieldUpdate::Absent))
            .await
            .unwrap();

        assert!(invites.claim_code("default", &claimant(1)).await.unwrap());
        assert!(!invites.claim_code("default", &claimant(2)).await.unwrap());

        let row = invites.find_by_code("default").await.unwrap().unwrap();

        assert_eq!(row.claimed_by, Some(claimant(1)));
        assert_eq!(row.remaining_uses, Some(0));
    }
}
