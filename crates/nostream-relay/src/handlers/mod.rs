//! The wire message handlers. Mirrors `src/handlers/*-message-handler.ts` at the capture
//! commit plus the NIP-77 `neg-*` handlers from the porting oracle (`041fe34e`).
//!
//! Handlers never touch the transport: they receive a [`HandlerContext`], which carries the
//! write-point sink, the read-through settings, the clock, the connection state and the
//! repository seams.

//! [`begin`] runs a message's **ordering-sensitive prefix** on the caller's task — the
//! connection loop — before the loop reads the next frame, and returns the rest of the
//! handler as a future to spawn. The rule for which handler takes a prefix: it is the
//! per-connection state a later frame's handler reads and expects to be there. `subscribe`
//! registers its subscription and its read, `unsubscribe` clears them, `auth` records the
//! session a restricted `REQ` is judged against, `neg_open` reserves a NIP-77 session id while
//! its event read runs, and `neg_msg` touches its session and checks authorization before its
//! snapshot refresh, so those five are prefixes. For `auth` this is stronger than the
//! capture, whose handler awaits two checks before recording the session, so a `REQ` pipelined
//! behind an `AUTH` may be refused there and is served here; ADR 0005 records the deviation.
//! `neg_msg` takes its session touch and authorization prefix on the loop and returns a
//! continuation for the snapshot-visibility read; `neg_close` has no `await` and runs on the
//! loop, preserving order with the session table. `event` and `count` keep their whole body as
//! one future:
//! neither establishes per-connection state that a later frame looks up, and the one shared
//! table they touch is relay-wide — the event limiter, keyed on the event's author and window
//! (`RateLimits::event_backoff`). So two pipelined `EVENT`s from one author record their hits in
//! whichever order their tasks are polled, and which of the two is refused is not fixed by
//! arrival order. The capture races the same way:
//! the socket fires each `'message'` listener without awaiting it (`web-socket-adapter.ts:79`,
//! `:198`), and the handler is awaited inside that listener (`:229`), so two pipelined `EVENT`s
//! run as two interleaved chains there too.

pub mod auth;
pub mod count;
pub mod event;
pub mod neg_close;
pub mod neg_msg;
pub mod neg_open;
mod reconciliation_read;
pub mod subscribe;
pub mod unsubscribe;

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use nostream_config::settings::Nip42Settings;
use nostream_core::messages::{
    ClosedMessage, CommandResult, NegErrMessage, NoticeMessage, RelayMessage,
};
use nostream_core::nip42;
use nostream_core::{Event, KindSelector, Pubkey};
use nostream_storage::repositories::{
    DvmJobRepository, EventRepository, InviteCodeRepository, Nip05VerificationRepository,
    ReportRepository, UserRepository,
};

/// The repository seams a handler may call. Every one is a trait object, so a test supplies
/// in-memory doubles and no handler knows which backend it has. Storage only: a service the
/// relay owns lives on the context beside `limits`.
pub struct Stores {
    pub events: Arc<dyn EventRepository>,
    pub users: Arc<dyn UserRepository>,
    pub nip05: Arc<dyn Nip05VerificationRepository>,
    pub invites: Arc<dyn InviteCodeRepository>,
    pub dvm_jobs: Arc<dyn DvmJobRepository>,
    pub reports: Arc<dyn ReportRepository>,
}

impl From<&nostream_storage::Repositories> for Stores {
    /// The six of an opened backend's nine repositories the handlers call.
    fn from(repositories: &nostream_storage::Repositories) -> Self {
        Self {
            events: Arc::clone(&repositories.events),
            users: Arc::clone(&repositories.users),
            nip05: Arc::clone(&repositories.nip05),
            invites: Arc::clone(&repositories.invites),
            dvm_jobs: Arc::clone(&repositories.dvm_jobs),
            reports: Arc::clone(&repositories.reports),
        }
    }
}

mod context;

pub use context::HandlerContext;

impl HandlerContext {
    /// `Math.floor(Date.now() / 1000)`.
    pub fn now_secs(&self) -> i64 {
        self.clock.now_secs()
    }

    /// `Date.now()`.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// `settings.info.relay_url`.
    pub fn relay_url(&self) -> &str {
        &self.settings.info.relay_url
    }

    /// The relay's own pubkey, when it has a signing key (`getRelayPublicKey`, which throws
    /// in the capture when there is none; every caller here treats `None` as "no key").
    pub fn relay_public_key(&self) -> Option<Pubkey> {
        self.keys.try_public_key(self.relay_url())
    }

    /// The live authenticated pubkeys for this socket.
    pub fn authenticated_pubkeys(&self) -> HashSet<Pubkey> {
        self.connection.authenticated_pubkeys(self.now_secs())
    }

    /// The configured peering peer proven by a live NIP-42 AUTH on this socket.
    pub fn peer_pubkey(&self) -> Option<Pubkey> {
        self.connection.peer_pubkey(&self.settings, self.now_secs())
    }

    /// Whether this socket carries a live configured-peer identity.
    pub fn is_peer(&self) -> bool {
        self.peer_pubkey().is_some()
    }

    /// The restricted-read kinds this relay honours (`getRestrictedReadKinds`).
    pub fn restricted_read_kinds(&self) -> Vec<KindSelector> {
        restricted_read_kinds(self.settings.nip42.as_ref())
    }

    /// `createReadAuthorizationGuard` for this socket. Build it once per delivery (a stored
    /// read builds one per REQ, the live fan-out one per dispatch): it holds only the
    /// restricted kinds, and reads the authenticated set when it is asked about an event of a
    /// restricted kind, so an AUTH that lands mid-read still applies to the rest of the stream.
    pub fn read_authorization_guard(&self) -> ReadGuard<'_> {
        ReadGuard {
            context: self,
            restricted: self.restricted_read_kinds(),
        }
    }

    /// `["OK", <id>, <accepted>, <message>]` with the optional backoff slot, counting the
    /// event handler's verdict before the frame is queued.
    ///
    /// This is the EVENT path's one OK choke point, which is where the capture counts
    /// (`src/telemetry/event-metrics.ts:6-15`). AUTH's replies do not come through here: they
    /// are [`HandlerContext::send_auth_ok`]'s, and an `AUTH` is not an event.
    pub fn send_ok(
        &self,
        event_id: nostream_core::EventId,
        accepted: bool,
        message: &str,
        params: Option<String>,
    ) {
        if accepted {
            self.metrics.event_accepted();
        } else {
            self.metrics.event_rejected(message);
        }

        self.queue_ok(event_id, accepted, message, params);
    }

    /// The AUTH handler's `["OK", <id>, <accepted>, <message>]`: the identical frame
    /// [`HandlerContext::send_ok`] queues, touching no counter.
    ///
    /// AUTH's three replies — its `true` and its two `invalid: …` refusals — are counted in
    /// neither the accepted nor the rejected family (ADR 0021, decision 4).
    pub fn send_auth_ok(
        &self,
        event_id: nostream_core::EventId,
        accepted: bool,
        message: &str,
        params: Option<String>,
    ) {
        self.queue_ok(event_id, accepted, message, params);
    }

    /// Queues the OK frame both verdict paths send; whether it counts is the caller's.
    fn queue_ok(
        &self,
        event_id: nostream_core::EventId,
        accepted: bool,
        message: &str,
        params: Option<String>,
    ) {
        self.sink.send(&RelayMessage::Ok(CommandResult {
            event_id,
            accepted,
            message: message.to_owned(),
            params,
        }));
    }

    /// `["CLOSED", <id>, <message>]` with the optional backoff slot.
    pub fn send_closed(&self, subscription_id: &str, message: &str, params: Option<String>) {
        self.sink.send(&RelayMessage::Closed(ClosedMessage {
            subscription_id: subscription_id.to_owned(),
            message: message.to_owned(),
            params,
        }));
    }

    /// `["NOTICE", <message>]`.
    pub fn send_notice(&self, message: &str) {
        self.sink.send(&RelayMessage::Notice(NoticeMessage {
            message: message.to_owned(),
        }));
    }

    /// `["NEG-ERR", <id>, <message>, <maxRecords>?]`.
    pub(crate) fn send_neg_err(
        &self,
        subscription_id: &str,
        message: &str,
        max_records: Option<u64>,
    ) {
        self.sink
            .send(&neg_err_message(subscription_id, message, max_records));
    }
}

/// `["NEG-ERR", <id>, <message>, <maxRecords>?]` as one outgoing message.
pub(crate) fn neg_err_message(
    subscription_id: &str,
    message: &str,
    max_records: Option<u64>,
) -> RelayMessage {
    RelayMessage::NegErr(NegErrMessage {
        subscription_id: subscription_id.to_owned(),
        message: message.to_owned(),
        max_records,
    })
}

/// One socket's read-authorisation decision (`createReadAuthorizationGuard`).
///
/// With restricted reads off (the default) `restricted` is empty and nothing is allocated;
/// the authenticated set is snapshotted only for an event of a restricted kind, never per
/// row of a read that has none (#1308).
pub struct ReadGuard<'a> {
    context: &'a HandlerContext,
    restricted: Vec<KindSelector>,
}

impl ReadGuard<'_> {
    /// Whether this socket may read `event`.
    pub fn allows(&self, event: &Event) -> bool {
        nip42::is_read_authorized_with(event, &self.restricted, || {
            self.context.authenticated_pubkeys()
        })
    }
}

/// `getRestrictedReadKinds` (`src/utils/nip42.ts:17-24`): the configured kinds when
/// restricted reads are enabled, the NIP-42 defaults when no list is given, none when off.
pub fn restricted_read_kinds(settings: Option<&Nip42Settings>) -> Vec<KindSelector> {
    let Some(settings) = settings else {
        return Vec::new();
    };

    let enabled = settings
        .restricted_reads
        .as_ref()
        .is_some_and(|reads| reads.enabled);

    let configured: Vec<KindSelector> = settings
        .restricted_reads
        .as_ref()
        .and_then(|reads| reads.kinds.clone())
        .unwrap_or_default();

    nip42::restricted_read_kinds(enabled, &configured)
}

/// One handler's future, boxed so a connection task can spawn it without naming its type.
pub type HandlerFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Runs one decoded client message's ordering-sensitive prefix on the caller's task, as the
/// capture's `messageHandlerFactory` switch does, and returns the rest of its handler.
///
/// Nothing here can enforce when it is called: the guarantee holds because the connection loop
/// is the only caller in `src`, and it calls this before reading the next frame. For a message
/// with a prefix, every statement the prefix executes has run by the time this returns. `None`
/// means the prefix handled the message and nothing is left to run — it writes whatever frames
/// its handler writes, and `CLOSE` writes none; `Some(future)` is the rest of the handler, which
/// is spawned into the socket's handler set and runs unordered with its neighbours.
///
/// The postcondition is therefore about the prefix, not the handler: the `Event` and `Count`
/// arms box the whole handler, so none of their body is ordered.
pub fn begin(
    message: nostream_core::messages::ClientMessage,
    context: &Arc<HandlerContext>,
) -> Option<HandlerFuture> {
    use nostream_core::messages::ClientMessage;

    match message {
        ClientMessage::Event(event) => {
            let context = Arc::clone(context);

            // Whole body by rule: `event` needs no prefix (see the module doc).
            Some(Box::pin(
                async move { event::handle(event, &context).await },
            ))
        }
        ClientMessage::Count(message) => {
            let context = Arc::clone(context);

            // Whole body by rule: `count` needs no prefix (see the module doc).
            Some(Box::pin(
                async move { count::handle(message, &context).await },
            ))
        }
        ClientMessage::Subscribe(message) => subscribe::begin(message, context),
        ClientMessage::Unsubscribe(message) => {
            unsubscribe::handle(message, context);

            None
        }
        ClientMessage::Auth(message) => {
            auth::handle(message, context);

            None
        }
        ClientMessage::NegOpen(message) => neg_open::begin(message, context),
        ClientMessage::NegMsg(message) => neg_msg::begin(message, context),
        ClientMessage::NegClose(message) => {
            neg_close::handle(message, context);

            None
        }
    }
}
