//! Test support: the relay's fixture and trust-graph recorder, and the re-exported shared
//! doubles and settings documents.
//!
//! The in-memory repository doubles live in `nostream_storage::testing` and the settings
//! fixtures in `nostream_config::testing`; this module re-exports them under the names the
//! relay's tests and consumers already use (ADR 0034, D45; ADR 0037, D59).
//!
//! This module is compiled under `#[cfg(any(test, feature = "testing"))]`: with `cfg(test)`
//! for this crate's own unit tests, and with the `testing` feature for the integration tests
//! and `nostreamd`'s tests, which link the crate as a dependency and enable the feature from
//! their `[dev-dependencies]`. A default-feature build carries neither the module nor its code.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nostream_config::settings::Settings;
use nostream_core::PublishedEvent;
use nostream_core::clock::Clock;
use nostream_core::relay_key::RelayKeySource;
use nostream_core::wot::{WotFuture, WotGraph};
use nostream_core::{CoreError, Event, EventId, Filter, Pubkey};
use nostream_storage::nip43_membership::MembershipCache;
use nostream_storage::repositories::{EventRecord, EventRepository};

use crate::author_locks::AuthorLocks;
use crate::connection::{Connection, Subscription};
use crate::error::RelayError;
use crate::handlers::{HandlerContext, Stores};
use crate::hidden_content::HiddenContentCache;
use crate::limits::RateLimits;
use crate::metrics::RelayMetrics;

/// How many event bodies this process has encoded; the live fan-out's oracle (ADR 0034, D50).
///
/// The counter itself lives in `nostream-core` and is compiled there only with the `testing`
/// seam, which this crate's `testing` feature forwards; the re-export is gated on the same
/// feature for that reason.
#[cfg(feature = "testing")]
pub use nostream_core::messages::encoded_event_bodies;

pub use nostream_config::testing::{
    nip42_settings, nip43_settings, nip45_settings, nip50_settings, nip56_settings, settings,
    settings_with_ewma,
};
pub use nostream_storage::testing::{
    InMemoryDvmJobRepository, InMemoryEventRepository, InMemoryInviteCodeRepository,
    InMemoryNip05Repository, InMemoryReportRepository, InMemoryUserRepository, Trace,
    UpsertFailure,
};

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
                return Err(CoreError::WotGraph(
                    "in-memory double: the wot graph update failed".to_owned(),
                ));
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
                return Err(CoreError::WotGraph(
                    "in-memory double: the wot graph query failed".to_owned(),
                ));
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
    author_locks: AuthorLocks,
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
            author_locks: AuthorLocks::new(),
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
            self.author_locks.clone(),
            self.membership_cache.clone(),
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

    /// How many authors this fixture's contexts currently hold or wait on.
    #[cfg(any(test, feature = "testing"))]
    pub fn author_lock_entries(&self) -> usize {
        self.author_locks.entry_count()
    }

    /// How many handlers are waiting on `pubkey`'s author lock in this fixture's contexts.
    #[cfg(any(test, feature = "testing"))]
    pub fn author_lock_waiters(&self, pubkey: &Pubkey) -> usize {
        self.author_locks.waiters(pubkey)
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

    use std::sync::Arc;
    use std::time::Duration;

    use nostream_core::Pubkey;
    use nostream_core::clock::TestClock;
    use nostream_core::relay_key::RelayKeySource;
    use tokio::sync::oneshot;

    use super::{Fixture, settings};

    #[tokio::test]
    async fn fixture_contexts_share_one_author_lock_registry() {
        let fixture = Fixture::new(settings());
        let clock: Arc<dyn nostream_core::clock::Clock> = Arc::new(TestClock::new(0));
        let first =
            fixture.anonymous_context(clock.clone(), RelayKeySource::from_values(None, None));
        let second = fixture.anonymous_context(clock, RelayKeySource::from_values(None, None));
        let pubkey = Pubkey::from_byte_array([4; 32]);

        let guard = first.author_locks.acquire(pubkey).await;
        assert_eq!(fixture.author_lock_entries(), 1);

        let (acquired_tx, mut acquired_rx) = oneshot::channel();
        let waiter = {
            let locks = second.author_locks.clone();
            tokio::spawn(async move {
                let _guard = locks.acquire(pubkey).await;
                let _ = acquired_tx.send(());
            })
        };

        tokio::time::timeout(
            Duration::from_secs(1),
            second.author_locks.wait_for_waiter(&pubkey),
        )
        .await
        .expect("the second context waits on the shared entry");
        assert_eq!(fixture.author_lock_waiters(&pubkey), 1);
        assert!(
            matches!(
                acquired_rx.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ),
            "the second context does not acquire before the first releases"
        );

        drop(guard);
        tokio::time::timeout(Duration::from_secs(1), &mut acquired_rx)
            .await
            .expect("the second context acquires after release")
            .expect("acquire signal");
        waiter.await.unwrap();
        assert_eq!(fixture.author_lock_entries(), 0);
    }
}
