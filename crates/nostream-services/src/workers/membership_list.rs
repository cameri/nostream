//! The membership-list reconciler: republishes the relay-signed kind-13534 list once per
//! interval, so a membership write made by a process that holds no key is still signed.
//!
//! The `--mcp-stdio` sidecar writes admission rows to the store the relay shares but holds no
//! relay key and no broadcast channel (`crates/nostreamd/src/mcp_stdio.rs`), so it cannot
//! publish the list itself. This loop reads the same store, derives the member set, and signs
//! and stores the list when its tags differ from the stored ones — the guard
//! (`crates/nostream-storage/src/nip43_membership.rs`, ADR 0031 D33/D34) decides whether a tick
//! writes. The publisher reuses the derived set while the users revision holds, so an
//! unchanged revision costs no scan, while a moved revision rescans once before the guard runs.
//!
//! The first tick is one interval after start: a restart publishes nothing by itself, matching
//! the capture's absence of a boot publish.

use std::sync::Arc;
use std::time::Duration;

use nostream_core::lifecycle::ShutdownState;
use nostream_storage::nip43_membership::MembershipListPublisher;

use crate::context::ServiceContext;
use crate::error::ServicesError;
use crate::scheduler::WorkerSpec;

/// The reconcile interval, the same figure the maintenance pass runs at.
pub const MEMBERSHIP_LIST_RECONCILE_INTERVAL_MS: u64 = 60_000;

/// The reconcile loop.
pub struct MembershipListWorker {
    publisher: MembershipListPublisher,
    interval: Duration,
}

impl MembershipListWorker {
    /// Builds the loop over one publisher.
    pub fn new(publisher: MembershipListPublisher, interval: Duration) -> Self {
        Self {
            publisher,
            interval,
        }
    }

    /// Publishes once per interval, and returns when the drain begins.
    ///
    /// A tick awaits its publish, so two ticks cannot overlap; a tick with the publish gate off
    /// is the publisher's two settings reads and no scan.
    pub async fn run(self: Arc<Self>, shutdown: ShutdownState) -> Result<(), ServicesError> {
        let mut ticker =
            tokio::time::interval_at(tokio::time::Instant::now() + self.interval, self.interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                _ = shutdown.wait_for_drain() => return Ok(()),
                _ = ticker.tick() => self.publisher.publish().await,
            }
        }
    }
}

/// Builds the reconcile worker over one context: the publisher takes the context's settings,
/// clock, event and user stores, relay key and hub.
pub fn membership_list_worker(context: &ServiceContext) -> WorkerSpec {
    let publisher = MembershipListPublisher::new(
        Arc::clone(&context.settings),
        Arc::clone(&context.clock),
        Arc::clone(&context.stores.events),
        Arc::clone(&context.stores.users),
        Arc::clone(&context.keys),
        context.hub.clone(),
    );
    let worker = Arc::new(MembershipListWorker::new(
        publisher,
        Duration::from_millis(MEMBERSHIP_LIST_RECONCILE_INTERVAL_MS),
    ));

    WorkerSpec::new(
        "membership-list",
        Box::new(move |shutdown| Box::pin(Arc::clone(&worker).run(shutdown))),
    )
}
