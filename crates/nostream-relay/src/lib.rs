//! `nostream-relay` owns the Nostr wire: the transport and per-connection state machine, the
//! positional frame codec's use, the wire message handlers, the event strategies and their
//! ordered registry, the NIP-42 session and read guards, NIP-77 server sessions, configured
//! peering peer recognition, and the rate limiters.
//!
//! It owns these TypeScript paths from the capture commit
//! (`242a3001d77149e4d70151ec03060c4ef44a1547`):
//!
//! - `src/handlers/{auth,count,event,subscribe,unsubscribe}-message-handler.ts`
//! - `src/handlers/neg-{open,msg,close}-message-handler.ts`, `src/utils/{nip77,negentropy-sessions,peering-auth}.ts`
//!   (from the porting oracle `041fe34e`)
//! - `src/handlers/event-strategies/*-event-strategy.ts` (15 strategies)
//! - `src/adapters/web-socket-adapter.ts`, `src/adapters/web-socket-server-adapter.ts`
//! - `src/controllers/admission/get-admission-check-controller.ts`,
//!   `src/routes/admissions/index.ts`
//! - `src/utils/{sliding-window-rate-limiter,ewma-rate-limiter,hidden-content-cache}.ts`
//! - `src/@types/{message-handlers,subscription,clients}.ts`
//! - `src/factories/{event-strategy-factory,message-handler-factory,
//!   websocket-adapter-factory,rate-limiter-factory}.ts`
//! - `src/telemetry/event-metrics.ts` and the event counters `src/utils/admin-metrics.ts`
//!   reads (`metrics.rs`: the process-wide counters and their Prometheus text exposition)
//!
//! **Implemented here:** the transport (`transport.rs`: `tokio-tungstenite` 0.30, the
//! settings-derived message limit, the close codes, the drain timeout), the per-socket state
//! machine (`connection.rs`, `relay.rs`: subscriptions, liveness, drain, live dispatch), the
//! wire handlers (including NIP-77's `NEG-OPEN`/`NEG-MSG`/`NEG-CLOSE` session handlers and the
//! configured-peer recognition tied to the NIP-42 session), the strategy trait with its
//! ordered registry and all fifteen strategies, the web-of-trust seam from `nostream-core`,
//! the NIP-42 session and read guards' wiring, the two rate limiters over an in-process
//! store, and the NIP-56 hidden-content mirror. `Relay::hub` exposes the live broadcast sender, so a
//! service-published event reaches subscriptions exactly as a handler's own broadcast does.
//! The relay-signed membership-list publisher (`src/utils/nip43-membership.ts`) lives in
//! `nostream_storage::nip43_membership`; this crate keeps the handler-facing publish helper.
//! The positional codec, `validation::validate_event`
//! and `nip42::{authenticate, generate_challenge}` are `nostream-core`'s.
//!
//! Cross-worker Redis broadcast fan-out (`src/relay-broadcast/redis-relay-broadcast-fanout.ts`
//! and `src/utils/relay-broadcast-{deduplicator,message,state}.ts`) was removed (#1313): the
//! in-process fan-out this crate needs is the relay's own broadcast channel ([`Relay::hub`]).
//!
//! Phase 2+ areas this crate does not own: the HTTP surface (`nostream-admin`) and the probe
//! family and NIP-66 monitor (`nostream-services`). The NIP-11 document's builder is this
//! crate's ([`nip11`]); nothing serves it yet (D1). Nor does [`metrics`] own the admin consult's
//! SSE snapshot (`nostream-admin`) or the OTLP export (`nostreamd`): it keeps the counters and
//! renders them as text, and those two read or ship them elsewhere.
//!
//! The event acceptance gate this crate owns is the *policy*: the kind-specific tag rules,
//! which `created_at` deltas the settings supply, and where the check runs. The pure
//! predicate it calls — `nostream_core::time::check_created_at` — is core's, along with the
//! rest of the reference-time arithmetic; do not re-implement it here.

mod author_locks;
pub mod connection;
pub mod connection_cap;
pub mod dispatch;
pub mod error;
pub mod handlers;
pub mod hidden_content;
pub mod limits;
pub mod metrics;
pub mod negentropy_sessions;
pub mod nip11;
pub mod nip43_membership;
pub mod nip77;
pub mod peering_auth;
pub mod reconciliation_budget;
pub mod relay;
pub mod sink;
pub mod strategies;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod transport;
pub mod unavailable;

pub use error::RelayError;
pub use relay::{Relay, RelayConfig};

// Keep this test at the crate root: spec criterion 2 runs the exact filter
// `fixture_contexts_share_one_author_lock_registry`, and a module prefix would change the path
// Cargo matches.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[tokio::test]
async fn fixture_contexts_share_one_author_lock_registry() {
    use std::sync::Arc;
    use std::time::Duration;

    use nostream_core::Pubkey;
    use nostream_core::clock::TestClock;
    use nostream_core::relay_key::RelayKeySource;
    use tokio::sync::oneshot;

    use crate::testing::{Fixture, settings};

    let fixture = Fixture::new(settings());
    let clock: Arc<dyn nostream_core::clock::Clock> = Arc::new(TestClock::new(0));
    let first = fixture.anonymous_context(clock.clone(), RelayKeySource::from_values(None, None));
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
