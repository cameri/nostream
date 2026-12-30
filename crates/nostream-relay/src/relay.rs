//! The relay: the listening loop, one task per socket, live dispatch, liveness and drain.
//! Mirrors `src/adapters/web-socket-server-adapter.ts`, the message half of
//! `src/adapters/web-socket-adapter.ts`, and `src/factories/message-handler-factory.ts`.
//!
//! Each connection task owns its socket and the state machine R26 lists: `alive`, the
//! subscription table, the NIP-42 session, the in-flight handler set and the sink. Outbound
//! frames travel through [`FrameSink`]; inbound text is rate-limited, decoded, and given to
//! the handler `messageHandlerFactory` would pick — the handler's ordering-sensitive prefix
//! runs here, on the loop, before the next frame is read, and the rest of it is spawned into
//! the per-socket handler set. Accepted events fan out to this process's connections through
//! one broadcast channel (cross-worker fan-out stays a stub).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use nostream_config::settings::Settings;
#[cfg(any(test, feature = "testing"))]
use nostream_core::Pubkey;
use nostream_core::PublishedEvent;
use nostream_core::adaptive_pow::AdaptivePowState;
use nostream_core::clock::Clock;
use nostream_core::lifecycle::ShutdownState;
use nostream_core::messages;
use nostream_core::messages::RelayMessage;
use nostream_core::relay_key::RelayKeySource;
use nostream_core::wot::WotGraph;
use nostream_storage::nip43_membership::MembershipCache;

use crate::author_locks::AuthorLocks;
use crate::connection::{AcceptedTransport, Connection, ConnectionContext};
use crate::connection_cap::ConnectionCap;
use crate::dispatch::{HttpFallback, Protocol, classify_socket};
use crate::handlers::{self, HandlerContext, Stores};
use crate::hidden_content::{DEFAULT_REFRESH_INTERVAL, HiddenContentCache};
use crate::limits::{MessageClass, RateLimits};
use crate::metrics::RelayMetrics;
use crate::reconciliation_budget::{
    DEFAULT_MAX_CONCURRENT_READS, DEFAULT_MAX_READ_DURATION, ReconciliationBudget,
    effective_max_concurrent_reads,
};
use crate::sink::{FrameBudget, FrameSink, Refusal};
use crate::transport;

/// The knobs a [`Relay`] is built with. Most are not settings: a constant the capture fixes in
/// code (`liveness`, the NIP-56 refresh) or a policy the port adds with no counterpart there
/// (`frame_queue_bytes`, `write_timeout`; ADR 0005). The two bounds are settings an operator
/// writes — `network.frameMemoryBudgetBytes` and `limits.connection.maxConnectionsPerIp` — and
/// [`RelayConfig::from_settings`] is what reads them; [`RelayConfig::default`] is the value a
/// relay runs with when the key is absent. Tests set the cadences they need and the bounds a
/// case asks for. A new value the capture's settings document carries belongs in [`Settings`].
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// `WSS_CLIENT_HEALTH_PROBE_INTERVAL` (`web-socket-server-adapter.ts:18`).
    pub liveness_interval: Duration,
    /// `DEFAULT_REFRESH_INTERVAL_MS` (`hidden-content-cache.ts:7`).
    pub hidden_refresh_interval: Duration,
    /// `WS_DRAIN_TIMEOUT_MS`, resolved by `getWsDrainTimeoutMs`.
    pub drain_timeout: Duration,
    /// The byte bound on one socket's outbound frame queue. The capture has no counterpart:
    /// it queues every frame without a limit (`web-socket-adapter.ts:150-155`), so the bound
    /// is the port's own policy (ADR 0005).
    pub frame_queue_bytes: usize,
    /// How long one socket write may take before the connection ends. The capture has no
    /// counterpart either: its liveness probe is a process-wide `setInterval` a blocked write
    /// cannot starve (`web-socket-server-adapter.ts:18,46`), while this loop performs the
    /// write itself.
    pub write_timeout: Duration,
    /// The queued outbound payload bytes every socket of this relay shares, divided into one
    /// share per source address (`FRAME_BUDGET_ADDRESS_SHARES`). The capture has no
    /// counterpart: it bounds neither one socket's queue nor their sum (ADRs 0008 and 0038).
    pub frame_memory_budget_bytes: usize,
    /// The live sockets one source address may hold at once. The capture has no counterpart
    /// either: its connection limits are rates, not counts (`src/@types/settings.ts:163-167`;
    /// ADR 0008).
    pub max_connections_per_ip: usize,
    /// The relay-wide concurrent NIP-77 reconciliation reads (#1689). Defaults to 2, leaving
    /// one of PostgreSQL's default three primary connections for writes; the relay clamps it
    /// below the primary pool size so an override cannot consume every write connection.
    pub nip77_max_concurrent_reads: usize,
    /// The lifetime bound of one opening NIP-77 read, including waiting for a read permit
    /// (#1689). Defaults to 30 seconds.
    pub nip77_max_read_duration: Duration,
}

impl Default for RelayConfig {
    /// The capture's own constants, and no environment read: `WS_DRAIN_TIMEOUT_MS` is
    /// resolved by `nostream_core::lifecycle::drain_timeout`, which the composition root calls
    /// (ADR 0004); the queue bound and the write timeout are the port's additions (ADR 0005).
    /// The two bounds are the shipped default an operator's setting overrides, not the only
    /// value.
    fn default() -> Self {
        Self {
            liveness_interval: Duration::from_millis(120_000),
            hidden_refresh_interval: DEFAULT_REFRESH_INTERVAL,
            drain_timeout: Duration::from_millis(
                nostream_core::lifecycle::DEFAULT_WS_DRAIN_TIMEOUT_MS,
            ),
            // 8 MiB: above any single outbound frame, and a few hundred times below the
            // 405 MiB an unbounded queue reached in the measurement that motivated it. The
            // value is `nostream-config`'s one definition — the cap ceiling derives from it
            // there — so this default reads it rather than repeating it (ADR 0024).
            frame_queue_bytes: nostream_config::validate::FRAME_QUEUE_BYTES as usize,
            // Shorter than the 120 s liveness interval, so a client that stops reading is
            // closed by the write path before a missed pong could close it.
            write_timeout: Duration::from_secs(30),
            // 256 MiB: 32 sockets at the `frame_queue_bytes` ceiling can be fully buffered
            // before the budget binds, which is below the 48 a single address gets through
            // the shipped attempt limits alone (ADR 0008). The 32 address shares are 8 MiB
            // each, one full socket queue, so one address cannot exhaust the budget.
            frame_memory_budget_bytes: 256 * 1024 * 1024,
            // 64: four times the concurrent total one well-behaved client needs. The cap is per
            // address while the budget is process-wide, so what the pair really bounds is
            // `min(budget, addresses × cap × frame_queue_bytes)` — the cap alone cannot be
            // read as the memory ceiling (ADR 0008).
            max_connections_per_ip: 64,
            nip77_max_concurrent_reads: DEFAULT_MAX_CONCURRENT_READS,
            nip77_max_read_duration: DEFAULT_MAX_READ_DURATION,
        }
    }
}

impl RelayConfig {
    /// The configuration a relay built from `settings` runs with: [`RelayConfig::default`] for
    /// every knob the capture fixes in code, with the two bounds an operator sets read from
    /// their leaves — `network.frameMemoryBudgetBytes` and
    /// `limits.connection.maxConnectionsPerIp` — when present.
    ///
    /// This is the one place either setting is interpreted, so `nostreamd` and the tests cannot
    /// disagree about it. `drain_timeout` stays the composition root's to resolve: it is an
    /// environment read (ADR 0004), not a setting.
    ///
    /// The constructor has no range rule of its own. An absent leaf keeps the compiled default,
    /// and every present one is taken as written, because the settings validator has already
    /// refused a zero and anything above its ceiling by name
    /// (`crates/nostream-config/src/validate.rs`; ADRs 0008 and 0009).
    pub fn from_settings(settings: &Settings) -> Self {
        let mut config = Self::default();

        if let Some(bytes) = settings.network.frame_memory_budget_bytes {
            config.frame_memory_budget_bytes = bytes as usize;
        }

        if let Some(cap) = settings
            .limits
            .as_ref()
            .and_then(|limits| limits.connection.as_ref())
            .and_then(|connection| connection.max_connections_per_ip)
        {
            config.max_connections_per_ip = cap as usize;
        }

        config
    }
}

/// The relay's shared state: one value handed to every connection task.
pub struct Relay {
    settings: Arc<Settings>,
    stores: Arc<Stores>,
    wot: Arc<dyn WotGraph>,
    clock: Arc<dyn Clock>,
    keys: Arc<RelayKeySource>,
    limits: Arc<RateLimits>,
    random: Arc<dyn nostream_core::random::RandomSource>,
    hidden: Arc<HiddenContentCache>,
    author_locks: AuthorLocks,
    membership_cache: MembershipCache,
    hub: broadcast::Sender<Arc<PublishedEvent>>,
    pow: Arc<Mutex<AdaptivePowState>>,
    frame_budget: Arc<FrameBudget>,
    reconciliation_budget: Arc<ReconciliationBudget>,
    connection_cap: Arc<ConnectionCap>,
    connections: Mutex<HashMap<usize, Arc<Connection>>>,
    metrics: Arc<RelayMetrics>,
    config: RelayConfig,
}

/// Removes a connection from [`Relay::connections`] when its socket task ends, however it
/// ends — normal close, drain, or an aborted task.
struct ConnectionRegistration {
    relay: Arc<Relay>,
    key: usize,
}

impl ConnectionRegistration {
    /// Publishes `connection` and returns the guard that unpublishes it on drop.
    fn publish(relay: Arc<Relay>, connection: &Arc<Connection>) -> Self {
        let key = Arc::as_ptr(connection) as usize;
        relay
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, Arc::clone(connection));

        Self { relay, key }
    }
}

impl Drop for ConnectionRegistration {
    fn drop(&mut self) {
        self.relay
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.key);
    }
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Relay")
            .field("relay_url", &self.settings.info.relay_url)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Relay {
    /// Builds the relay from its collaborators: the settings, the stores, the trust graph, the
    /// clock, the key source, the randomness and the intervals.
    ///
    /// Everything the relay runs with is an argument, so a relay that mints from
    /// `SystemRandom` or resolves `WS_DRAIN_TIMEOUT_MS` from the environment is one whose
    /// composition root asked for it: `RelayConfig::default()` is the port's own defaults — the
    /// capture's constants plus the policies ADR 0005 and ADR 0008 add — and the environment
    /// read is `nostream_core::lifecycle::drain_timeout` at the call site.
    pub fn new(
        settings: Settings,
        stores: Arc<Stores>,
        wot: Arc<dyn WotGraph>,
        clock: Arc<dyn Clock>,
        keys: RelayKeySource,
        random: Arc<dyn nostream_core::random::RandomSource>,
        config: RelayConfig,
    ) -> Arc<Self> {
        let settings = Arc::new(settings);
        let (hub, _receiver) = broadcast::channel(1024);
        let frame_budget = Arc::new(FrameBudget::new(config.frame_memory_budget_bytes));
        let connection_cap = Arc::new(ConnectionCap::new(config.max_connections_per_ip));
        let mut config = config;
        let read_cap = effective_max_concurrent_reads(
            config.nip77_max_concurrent_reads,
            stores.events.primary_pool_capacity(),
        );
        if read_cap != config.nip77_max_concurrent_reads {
            tracing::warn!(
                configured = config.nip77_max_concurrent_reads,
                effective = read_cap,
                "clamping NIP-77 concurrent reconciliation reads to leave a primary connection for writes"
            );
            config.nip77_max_concurrent_reads = read_cap;
        }
        let reconciliation_budget = Arc::new(ReconciliationBudget::new(
            config.nip77_max_concurrent_reads,
            config.nip77_max_read_duration,
        ));

        Arc::new(Self {
            limits: Arc::new(RateLimits::new(&settings, Arc::clone(&clock))),
            random,
            settings,
            stores,
            wot,
            clock,
            keys: Arc::new(keys),
            hidden: HiddenContentCache::new(),
            author_locks: AuthorLocks::new(),
            membership_cache: MembershipCache::default(),
            hub,
            pow: Arc::new(Mutex::new(AdaptivePowState::default())),
            frame_budget,
            reconciliation_budget,
            connection_cap,
            connections: Mutex::new(HashMap::new()),
            metrics: Arc::new(RelayMetrics::default()),
            config,
        })
    }

    /// The process-wide event fan-out. A service that publishes an event (an invoice
    /// notification, a DVM result) sends it here so live subscriptions receive it exactly as
    /// they receive a handler's own broadcast.
    pub fn hub(&self) -> broadcast::Sender<Arc<PublishedEvent>> {
        self.hub.clone()
    }

    /// The hidden-content mirror. The parity harness reads it to wait for the boot refresh
    /// that seeds it; nothing else in the workspace calls this.
    pub fn hidden_content(&self) -> &Arc<HiddenContentCache> {
        &self.hidden
    }

    /// The process-wide bound on queued outbound payload bytes, its per-address shares, and
    /// the accounted and refusal counters it carries. The transport tests read it; the
    /// scrape endpoint (ADR 0021) renders none of it — the frame-budget families are outside
    /// its seven — and the warn line on a refusal is what an operator has today (ADRs 0008
    /// and 0038).
    pub fn frame_budget(&self) -> &Arc<FrameBudget> {
        &self.frame_budget
    }

    /// The live-connection cap per source address, and its refusal counter.
    pub fn connection_cap(&self) -> &Arc<ConnectionCap> {
        &self.connection_cap
    }

    /// The process-wide NIP-77 reconciliation read budget (#1689).
    pub fn reconciliation_budget(&self) -> &Arc<ReconciliationBudget> {
        &self.reconciliation_budget
    }

    /// The per-socket state of every live connection. The socket tests read it to observe a
    /// connection from outside its task, like [`Relay::hidden_content`] and
    /// [`Relay::frame_budget`]; nothing else in the workspace calls this.
    pub fn connections(&self) -> Vec<Arc<Connection>> {
        self.connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// The process-wide counters the scrape endpoint renders.
    pub fn metrics(&self) -> &Arc<RelayMetrics> {
        &self.metrics
    }

    /// Test-only: how many authors this relay's handlers currently hold or wait on.
    #[cfg(any(test, feature = "testing"))]
    pub fn author_lock_entries(&self) -> usize {
        self.author_locks.entry_count()
    }

    /// Test-only: how many handlers are waiting on `pubkey`'s author lock.
    #[cfg(any(test, feature = "testing"))]
    pub fn author_lock_waiters(&self, pubkey: &Pubkey) -> usize {
        self.author_locks.waiters(pubkey)
    }

    /// Test-only: resolves once a handler waits on `pubkey`'s author lock.
    #[cfg(any(test, feature = "testing"))]
    pub async fn wait_for_author_lock_waiter(&self, pubkey: &Pubkey) {
        self.author_locks.wait_for_waiter(pubkey).await;
    }

    /// The context one socket's handlers run in.
    fn handler_context(&self, connection: Arc<Connection>, sink: FrameSink) -> HandlerContext {
        HandlerContext::new(
            Arc::clone(&self.settings),
            Arc::clone(&self.clock),
            Arc::clone(&self.random),
            sink,
            connection,
            Arc::clone(&self.stores),
            Arc::clone(&self.wot),
            Arc::clone(&self.limits),
            Arc::clone(&self.hidden),
            Arc::clone(&self.reconciliation_budget),
            Arc::clone(&self.keys),
            self.author_locks.clone(),
            self.membership_cache.clone(),
            self.hub.clone(),
            Arc::clone(&self.pow),
            Arc::clone(&self.metrics),
        )
    }

    /// Accepts sockets until `shutdown` fires, then drains.
    ///
    /// Returns nothing because serving cannot fail: an accept error is logged and the loop
    /// continues, and the drain is bounded by `config.drain_timeout`. A caller that wants to
    /// know the task finished awaits the future; a caller that wants to know *why* there is
    /// a `ShutdownState` to watch.
    ///
    /// The hidden-content refresh starts with the relay and stops with it; the drain waits
    /// `config.drain_timeout` for the connections to finish and then aborts the rest
    /// (`drainClients`, `web-socket-server-adapter.ts:67-95`).
    pub async fn serve(self: &Arc<Self>, listener: TcpListener, shutdown: ShutdownState) {
        self.serve_with(listener, shutdown, None).await;
    }

    /// Serves the listener, handing every socket whose first bytes are not a WebSocket upgrade
    /// to `http`.
    ///
    /// The head is peeked, not consumed (D1): the relay's upgrade path reads the same bytes it
    /// would have read without a fallback. The accept loop, the drain deadline and the
    /// hidden-content refresh are the ones [`Relay::serve`] owns — this is the same loop with
    /// one branch added.
    pub async fn serve_with(
        self: &Arc<Self>,
        listener: TcpListener,
        shutdown: ShutdownState,
        http: Option<Arc<dyn HttpFallback>>,
    ) {
        let hidden_task = self.hidden.start(
            Arc::clone(&self.stores.reports),
            Arc::clone(&self.settings),
            self.config.hidden_refresh_interval,
            Arc::clone(&self.clock),
        );

        let mut connections: JoinSet<()> = JoinSet::new();

        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, peer)) => {
                            let relay = Arc::clone(self);
                            let shutdown = shutdown.clone();
                            let http = http.clone();

                            connections.spawn(async move {
                                match http {
                                    None => relay.handle_socket(stream, peer, shutdown).await,
                                    Some(http) => match classify_socket(&stream).await {
                                        Protocol::Http => http.serve(stream, peer).await,
                                        // The upgrade itself reads the peeked bytes, and a
                                        // head that never completed is the relay's case too.
                                        Protocol::WebSocket | Protocol::Unknown => {
                                            relay.handle_socket(stream, peer, shutdown).await;
                                        }
                                    },
                                }
                            });
                        }
                        Err(error) => {
                            tracing::warn!(error = %error, "accept failed");
                        }
                    }
                }
                _ = shutdown.wait_for_drain() => break,
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
            }
        }

        tracing::debug!(
            connections = connections.len(),
            timeout_ms = self.config.drain_timeout.as_millis(),
            "draining"
        );

        let deadline = tokio::time::sleep(self.config.drain_timeout);
        tokio::pin!(deadline);

        while !connections.is_empty() {
            tokio::select! {
                _ = connections.join_next() => {}
                _ = &mut deadline => {
                    tracing::warn!(
                        remaining = connections.len(),
                        "terminating connections after the drain timeout"
                    );
                    connections.abort_all();
                    break;
                }
            }
        }

        hidden_task.abort();
    }

    /// Serves one accepted socket: the upgrade, the per-socket state machine, and the close.
    pub async fn handle_socket(
        self: Arc<Self>,
        stream: TcpStream,
        peer: std::net::SocketAddr,
        shutdown: ShutdownState,
    ) {
        let max_payload = transport::max_payload_size(&self.settings);

        let mut transport = match transport::upgrade(stream, max_payload).await {
            Ok(transport) => transport,
            Err(error) => {
                tracing::debug!(%peer, error = %error, "websocket handshake failed");
                return;
            }
        };

        if self.is_connection_rate_limited(&peer).await {
            tracing::debug!(%peer, "client terminated: rate-limited");
            return;
        }

        // After the attempt limiter, so a rate-limited socket is still dropped silently as it
        // always was and takes no slot; before `run_connection`, because registering the
        // `Connection` sends the NIP-42 challenge as a text frame and a refused client must
        // receive no text frame (ADR 0008). The slot is held until this function returns,
        // which covers the registration failure inside `run_connection` as well as its
        // normal exit.
        let ip = peer.ip().to_string();
        let Some(_slot) = self.connection_cap.acquire(&ip) else {
            tracing::debug!(
                %peer,
                max_connections_per_ip = self.connection_cap.max_per_ip(),
                live = self.connection_cap.live(&ip),
                "client terminated: connection cap"
            );
            self.close_frame(
                &mut transport,
                CloseCode::Again,
                transport::CONNECTION_CAP_REASON,
            )
            .await;

            return;
        };

        self.run_connection(transport, peer, ip, shutdown).await;
    }

    /// `isRateLimited` at the connection level (`rate-limiter-middleware.ts`): a tripped
    /// window terminates the upgrade.
    ///
    /// Keyed on the accept loop's peer rather than on `Connection::remote_address`: the
    /// decision is taken after the upgrade but before the connection is registered, as the
    /// capture checks it after the handshake, so there is no `Connection` yet; both derive
    /// from the same socket address (ADR 0004).
    async fn is_connection_rate_limited(&self, peer: &std::net::SocketAddr) -> bool {
        match self.limits.connection_limited(&peer.ip().to_string()) {
            Ok(limited) => limited,
            Err(error) => {
                // Fail closed: an unavailable store must not admit an unlimited client.
                tracing::warn!(error = %error, "connection rate limiter unavailable; refusing");
                true
            }
        }
    }

    /// The per-socket loop (R26): read, live-dispatch, liveness and drain in one task.
    async fn run_connection(
        self: Arc<Self>,
        mut transport: AcceptedTransport,
        peer: std::net::SocketAddr,
        ip: String,
        shutdown: ShutdownState,
    ) {
        let (sink, mut frames) = FrameSink::channel(
            self.config.frame_queue_bytes,
            Some(self.frame_budget.member(&ip)),
        );

        let connection_context = ConnectionContext {
            settings: Arc::clone(&self.settings),
            random: Arc::clone(&self.random),
            sink: sink.clone(),
            metrics: Arc::clone(&self.metrics),
        };

        let connection = match Connection::accept(&transport, &connection_context) {
            Ok(connection) => Arc::new(connection),
            Err(error) => {
                tracing::warn!(%peer, error = %error, "unable to register the connection");
                return;
            }
        };

        // Published after the accept succeeds and before the loop can write the queued NIP-42
        // challenge; the guard removes it on every exit from here on, including task abort.
        let _registration = ConnectionRegistration::publish(Arc::clone(&self), &connection);

        // The one counter that moves after the frame it answers: the NIP-42 challenge is
        // queued inside `Connection::accept`, and a socket the cap, the attempt limiter or the
        // upgrade refused returns above without becoming a client (ADR 0021, decision 4).
        self.metrics.connection_accepted();

        let context = Arc::new(self.handler_context(Arc::clone(&connection), sink.clone()));

        let mut hub = self.hub.subscribe();
        let mut drained = shutdown.watch();
        // `watch()`'s receiver has already seen a drain that began before it existed, and its
        // `changed()` would never fire, so the flag is read once before the loop as well as
        // in the select arm: a socket accepted while the relay is draining gets its CLOSED
        // frames and its 1001 instead of being aborted by the deadline (R4).
        let mut drain_seen = *drained.borrow_and_update();
        // `tokio::time::interval`'s first tick is immediate and the capture's `setInterval`
        // first fires one interval after the socket opens, so the interval is re-armed.
        let mut liveness = tokio::time::interval(self.config.liveness_interval);
        liveness.reset();
        let mut alive = true;
        let mut handlers: JoinSet<()> = JoinSet::new();

        // The task keeps a sender alive so the frame queue is never closed underneath it.
        let _task_sink = sink.clone();

        loop {
            if drain_seen {
                self.drain_connection(&context, &mut transport).await;
                break;
            }

            // Read at the top of every iteration, so a flag the producers set while the loop
            // was parked on a write is acted on as soon as that write returns. No `await`
            // sits between a write completing and this check.
            match sink.refusal() {
                Refusal::None => {}
                refusal @ (Refusal::QueueFull | Refusal::BudgetExhausted) => {
                    self.close_refused(&mut transport, peer, refusal).await;
                    break;
                }
            }

            tokio::select! {
                frame = frames.recv() => {
                    let Some(text) = frame else { break };

                    let bytes = text.len();
                    let written = tokio::time::timeout(
                        self.config.write_timeout,
                        transport::send_text(&mut transport, text),
                    )
                    .await;

                    sink.release(bytes);

                    if !matches!(written, Ok(Ok(()))) {
                        break;
                    }
                }
                message = transport.next() => {
                    let Some(message) = message else { break };

                    match message {
                        Ok(message) => match transport::classify(message) {
                            transport::Inbound::Text(text) => {
                                alive = true;
                                self.on_client_message(&text, &context, &mut handlers);
                            }
                            transport::Inbound::Ping(payload) => {
                                // A client Ping is answered in place and marks the socket
                                // alive (`web-socket-adapter.ts:342-346`).
                                alive = true;

                                let pong = tokio::time::timeout(
                                    self.config.write_timeout,
                                    transport::send_pong(&mut transport, payload),
                                )
                                .await;

                                if !matches!(pong, Ok(Ok(()))) {
                                    break;
                                }
                            }
                            transport::Inbound::Binary => alive = true,
                            transport::Inbound::Pong => {
                                alive = true;
                                #[cfg(any(test, feature = "testing"))]
                                connection.pong_received.notify_one();
                            }
                            transport::Inbound::Close | transport::Inbound::Other => break,
                        },
                        Err(error) => {
                            self.close_on_error(&mut transport, &error).await;
                            break;
                        }
                    }
                }
                event = hub.recv() => {
                    match event {
                        Ok(event) => self.dispatch_live(&context, &event),
                        // The ring holds 1,024 events: a connection that falls further behind
                        // misses some, and the miss is logged rather than swallowed. One
                        // subscription needs one `find_by_filters` to catch up, which is the
                        // client's job, not this loop's.
                        Err(broadcast::error::RecvError::Lagged(missed)) => {
                            tracing::warn!(%peer, missed, "live events missed; the client must re-read");
                        }
                        // The relay holds a sender for its whole life, so this is
                        // unreachable; leaving beats spinning on a closed channel.
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = liveness.tick() => {
                    if !alive {
                        // No pong and no message since the previous tick: close with no code
                        // (`web-socket-adapter.ts:157-167`).
                        tracing::debug!(%peer, "pong timeout");
                        break;
                    }

                    alive = false;

                    let ping = tokio::time::timeout(
                        self.config.write_timeout,
                        transport.send(Message::Ping(Vec::new().into())),
                    )
                    .await;

                    if !matches!(ping, Ok(Ok(()))) {
                        break;
                    }
                }
                _ = drained.changed() => drain_seen = *drained.borrow_and_update(),
                // A refusal can arrive with nothing else to wake this loop: the budget is
                // shared, so the frame that did not fit may have left this socket's own queue
                // empty, the socket idle, and its read stopped and parked with nothing to run it.
                // The producer signals when it records the refusal, and the next iteration's
                // check closes the client — immediate, not one liveness tick away (ADR 0008).
                _ = sink.refused() => {}
                Some(_) = handlers.join_next(), if !handlers.is_empty() => {}
            }
        }

        handlers.abort_all();
        connection.close();
    }

    /// Closes a client whose frame was refused, with the close its bound implies: 1013 and the
    /// reason for that bound, then the loop's cleanup (`handlers.abort_all()` and
    /// `connection.close()`).
    ///
    /// The policy is a disconnect, not a silent break, for both bounds: a client cut mid-`REQ`
    /// with no frame cannot tell a slow link from a relay that forgot it (ADR 0005), and a
    /// refusal that looked like a network fault is exactly what the two reason strings and
    /// their counters exist to keep out of the logs (ADR 0008).
    async fn close_refused(
        &self,
        transport: &mut AcceptedTransport,
        peer: std::net::SocketAddr,
        refusal: Refusal,
    ) {
        match refusal {
            // This socket was never refused, nothing to close.
            Refusal::None => {}
            Refusal::QueueFull => {
                tracing::debug!(%peer, "closing a client that cannot keep up with its frame queue");

                self.close_frame(transport, CloseCode::Again, transport::SLOW_CONSUMER_REASON)
                    .await;
            }
            Refusal::BudgetExhausted => {
                tracing::debug!(%peer, "closing a client that exhausted the frame memory budget");

                self.close_frame(transport, CloseCode::Again, transport::FRAME_BUDGET_REASON)
                    .await;
            }
        }
    }

    /// Writes one close frame straight to the transport, bounded by the write timeout so a
    /// client that stopped reading cannot hold the task open.
    async fn close_frame(
        &self,
        transport: &mut AcceptedTransport,
        code: CloseCode,
        reason: &'static str,
    ) {
        let _ = tokio::time::timeout(
            self.config.write_timeout,
            transport.close(Some(transport::close_frame(code, reason))),
        )
        .await;
    }

    /// The close frame an inbound error implies: 1009 for a message over the limit, 1002 for
    /// a protocol violation (an RSV bit with no negotiated extension), nothing otherwise.
    async fn close_on_error(
        &self,
        transport: &mut AcceptedTransport,
        error: &tokio_tungstenite::tungstenite::Error,
    ) {
        if transport::is_message_too_long(error) {
            tracing::debug!("client sent a payload too large");

            let _ = tokio::time::timeout(
                self.config.write_timeout,
                transport.close(Some(transport::too_big_frame())),
            )
            .await;
        } else if transport::is_protocol_error(error) {
            tracing::debug!(error = %error, "websocket protocol error");

            let _ = tokio::time::timeout(
                self.config.write_timeout,
                transport.close(Some(transport::protocol_error_frame())),
            )
            .await;
        } else {
            tracing::debug!(error = %error, "websocket closed");
        }
    }

    /// One inbound text frame: the message limiter first, then the decoder, then the handler
    /// (`web-socket-adapter.ts:198-240`).
    ///
    /// The handler's prefix runs here, before the loop reads the next frame; its continuation
    /// joins the socket's handler set.
    fn on_client_message(
        &self,
        text: &str,
        context: &Arc<HandlerContext>,
        handlers: &mut JoinSet<()>,
    ) {
        match self.limits.message_backoff(
            &context.connection.remote_address,
            MessageClass::from_frame(text),
        ) {
            Ok(Some(backoff)) => {
                let frame = rate_limited_frame(text, backoff, &context.connection);

                context.sink.send(&frame);
                return;
            }
            Ok(None) => {}
            Err(error) => {
                // The capture's adapter logs the throw and drops the message without a frame.
                tracing::error!(error = %error, "message rate limiter unavailable");
                return;
            }
        }

        match messages::decode(text) {
            Ok(message) => {
                if let Some(handler) = handlers::begin(message, context) {
                    handlers.spawn(handler);
                }
            }
            Err(error) => context.send_notice(&error.notice()),
        }
    }

    /// Live dispatch (`onSendEvent`): the read guard, the NIP-56 mirror, then every matching
    /// subscription on this socket — one frame each, from one encoded body (ADR 0034, D49).
    fn dispatch_live(&self, context: &HandlerContext, published: &Arc<PublishedEvent>) {
        let event = published.event();

        if !context.read_authorization_guard().allows(event) {
            return;
        }

        let hiding = self
            .settings
            .nip56
            .as_ref()
            .is_some_and(|nipp56| nipp56.enabled && nipp56.hide_actionable_reports);

        if hiding && self.hidden.is_hidden(event) {
            return;
        }

        let subscription_ids = context.connection.matching_subscription_ids(event);

        // A publish nobody matches costs no encode: the body is built only once at least one
        // subscription matches; whether a frame then reaches the queue is the admission's
        // decision (ADR 0008).
        if subscription_ids.is_empty() {
            return;
        }

        let body = published.body();

        for subscription_id in subscription_ids {
            context.sink.send_event(body, &subscription_id);
        }
    }

    /// `drainAndClose`: one `CLOSED` per subscription and one `NEG-ERR` per open NIP-77
    /// session, then 1001 with the drain reason.
    async fn drain_connection(&self, context: &HandlerContext, transport: &mut AcceptedTransport) {
        // Stop NIP-77 producers before the first direct write: timers, pending openings and
        // in-flight rounds must not transition into the sink the loop is leaving. The live ids
        // captured here receive their terminal NEG-ERR below in open order (#1691).
        let sessions = context.connection.negentropy_sessions();
        let session_ids = sessions.begin_drain();

        // The frames go straight to the socket: the loop that drains the sink is the one
        // being left, so a queued frame would be dropped with it.
        for subscription in context.connection.subscriptions() {
            let frame = RelayMessage::Closed(messages::ClosedMessage {
                subscription_id: subscription.id,
                message: format!("error: {}", transport::DRAIN_REASON),
                params: None,
            });

            let written = tokio::time::timeout(
                self.config.write_timeout,
                transport::send_text(transport, frame.to_text()),
            )
            .await;

            if !matches!(written, Ok(Ok(()))) {
                return;
            }
        }

        for subscription_id in session_ids {
            let frame = RelayMessage::NegErr(messages::NegErrMessage {
                subscription_id,
                message: format!("closed: {}", transport::DRAIN_REASON),
                max_records: None,
            });

            let written = tokio::time::timeout(
                self.config.write_timeout,
                transport::send_text(transport, frame.to_text()),
            )
            .await;

            if !matches!(written, Ok(Ok(()))) {
                return;
            }
        }

        let _ = tokio::time::timeout(
            self.config.write_timeout,
            transport.close(Some(transport::close_frame(
                CloseCode::Away,
                transport::DRAIN_REASON,
            ))),
        )
        .await;
    }
}

/// `createRateLimitedMessage` (`web-socket-adapter.ts:284-307`): a `REQ`/`COUNT` frame with
/// an id is closed with the backoff, and a limited `REQ` also ends its subscription.
fn rate_limited_frame(text: &str, backoff_ms: u64, connection: &Connection) -> RelayMessage {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => return RelayMessage::rate_limited(None, None, backoff_ms),
    };

    let serde_json::Value::Array(items) = value else {
        return RelayMessage::rate_limited(None, None, backoff_ms);
    };

    let verb = items.first().and_then(serde_json::Value::as_str);
    let subscription_id = items.get(1).and_then(serde_json::Value::as_str);

    match (verb, subscription_id) {
        (Some("REQ"), Some(subscription_id)) => {
            connection.abort_read(subscription_id);
            connection.unsubscribe(subscription_id);

            RelayMessage::rate_limited(
                Some(messages::MessageType::Req),
                Some(subscription_id),
                backoff_ms,
            )
        }
        (Some("COUNT"), Some(subscription_id)) => RelayMessage::rate_limited(
            Some(messages::MessageType::Count),
            Some(subscription_id),
            backoff_ms,
        ),
        _ => RelayMessage::rate_limited(None, None, backoff_ms),
    }
}
