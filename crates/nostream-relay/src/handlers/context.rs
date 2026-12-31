//! The one-socket handler context. The live fan-out hub is private to this module, so a
//! handler reaches the fan-out only through [`HandlerContext::publish`] (#1513 architecture F6).

use std::sync::{Arc, Mutex};

use tokio::sync::broadcast;

use nostream_config::settings::Settings;
use nostream_core::Event;
use nostream_core::PublishedEvent;
use nostream_core::adaptive_pow::AdaptivePowState;
use nostream_core::clock::Clock;
use nostream_core::random::RandomSource;
use nostream_core::relay_key::RelayKeySource;
use nostream_core::wot::WotGraph;
use nostream_storage::nip43_membership::MembershipCache;

use crate::author_locks::AuthorLocks;
use crate::connection::Connection;
use crate::hidden_content::HiddenContentCache;
use crate::limits::RateLimits;
use crate::metrics::RelayMetrics;
use crate::reconciliation_budget::ReconciliationBudget;
use crate::sink::FrameSink;

use super::Stores;

/// The context one socket shares across handlers (`src/@types/message-handlers.ts`).
///
/// `settings` is the loaded document, read through on every check (R27); `pow` is this
/// process's adaptive-difficulty sample, which the capture keeps as module state.
#[derive(Clone)]
pub struct HandlerContext {
    pub settings: Arc<Settings>,
    pub clock: Arc<dyn Clock>,
    /// The server's randomness: the challenge and an invite code (R29's fixture seam).
    pub random: Arc<dyn RandomSource>,
    pub sink: FrameSink,
    pub connection: Arc<Connection>,
    pub stores: Arc<Stores>,
    /// The trust graph `contact_list` and `report` reach for, best-effort. A service the relay
    /// owns rather than a store (`nostream_core::wot`), held here beside `limits`.
    pub wot: Arc<dyn WotGraph>,
    pub limits: Arc<RateLimits>,
    pub hidden: Arc<HiddenContentCache>,
    /// The relay-wide budget for NIP-77 PostgreSQL reconciliation reads (#1689).
    pub reconciliation_budget: Arc<ReconciliationBudget>,
    pub keys: Arc<RelayKeySource>,
    pub(crate) author_locks: AuthorLocks,
    pub(crate) membership_cache: MembershipCache,
    /// The live fan-out hub. Private to this module so a handler sends through
    /// [`publish`](Self::publish), the one place a handler's event is admitted to the fan-out
    /// (#1513 architecture F6).
    broadcast: broadcast::Sender<Arc<PublishedEvent>>,
    pub pow: Arc<Mutex<AdaptivePowState>>,
    /// The process-wide counters this socket's handlers move.
    pub metrics: Arc<RelayMetrics>,
}

impl HandlerContext {
    /// Builds the context one socket's handlers run in. `broadcast` is private to this module,
    /// so the relay and the testing fixture construct a context here and handlers cannot reach
    /// the hub except through [`publish`](Self::publish).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        settings: Arc<Settings>,
        clock: Arc<dyn Clock>,
        random: Arc<dyn RandomSource>,
        sink: FrameSink,
        connection: Arc<Connection>,
        stores: Arc<Stores>,
        wot: Arc<dyn WotGraph>,
        limits: Arc<RateLimits>,
        hidden: Arc<HiddenContentCache>,
        reconciliation_budget: Arc<ReconciliationBudget>,
        keys: Arc<RelayKeySource>,
        author_locks: AuthorLocks,
        membership_cache: MembershipCache,
        broadcast: broadcast::Sender<Arc<PublishedEvent>>,
        pow: Arc<Mutex<AdaptivePowState>>,
        metrics: Arc<RelayMetrics>,
    ) -> Self {
        connection.set_negentropy_sink(sink.clone());

        Self {
            settings,
            clock,
            random,
            sink,
            connection,
            stores,
            wot,
            limits,
            hidden,
            reconciliation_budget,
            keys,
            author_locks,
            membership_cache,
            broadcast,
            pow,
            metrics,
        }
    }

    /// Hands the handler's shared event to the live fan-out — the one place a handler sends on
    /// the hub. The hub carries [`PublishedEvent`], so a publish costs one reference count, not
    /// a clone of the event, and the body is encoded once per publish by the receiver
    /// (ADR 0034). A closed hub means no connection is listening; the event is still stored.
    pub fn publish(&self, event: &Arc<Event>) {
        let published = Arc::new(PublishedEvent::new(Arc::clone(event)));
        let _ = self.broadcast.send(published);
    }

    /// The live fan-out sender, for the relay's own publisher that outlives one socket
    /// ([`MembershipListPublisher`](nostream_storage::nip43_membership::MembershipListPublisher)).
    /// It is not a handler's admission path; a handler calls [`publish`](Self::publish).
    pub(crate) fn broadcast_sender(&self) -> broadcast::Sender<Arc<PublishedEvent>> {
        self.broadcast.clone()
    }
}
