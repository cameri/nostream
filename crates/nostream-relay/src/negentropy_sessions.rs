//! Per-connection NIP-77 session state (`src/utils/negentropy-sessions.ts`).
//!
//! NIP-77 ids live in their own namespace, not the REQ subscription table. A new session on
//! an open id replaces the old one; an event read holds a reservation (counted against the
//! per-connection cap) until it calls [`NegentropySessions::end_read`]; a live session has an
//! idle timer that removes it and emits `NEG-ERR closed: negentropy session timed out`.
//!
//! Every ownership check and every reply publication run under the same state lock, so a
//! stale worker, timer or handler cannot enqueue a frame for an id that a replacement, close
//! or timeout has since claimed. A reply also re-evaluates live authorization under that
//! lock, and the session drops snapshot items whose NIP-40 expiry deadline has passed before
//! running another reconciliation round.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use nostream_core::EventId;
use nostream_core::filter::Filter;
use nostream_core::messages::{NegErrMessage, RelayMessage};
use nostream_core::negentropy::{Negentropy, NegentropyStorageVector, storage_from_items};
use nostream_storage::repositories::ReconciliationItem;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::error::RelayError;
use crate::sink::FrameSink;

/// One open NIP-77 session: its filter, live snapshot items and reconciler.
#[derive(Debug)]
pub struct NegentropySession {
    pub filter: Filter,
    items: Vec<ReconciliationItem>,
    negentropy: Negentropy<'static, NegentropyStorageVector>,
    frame_size_limit: u64,
}

impl NegentropySession {
    /// Builds a sealed reconciler over `items`, retaining their expiry deadlines for later
    /// rounds.
    pub fn new(
        filter: Filter,
        items: Vec<ReconciliationItem>,
        frame_size_limit: u64,
    ) -> Result<Self, RelayError> {
        let negentropy = build_negentropy(&items, frame_size_limit)?;

        Ok(Self {
            filter,
            items,
            negentropy,
            frame_size_limit,
        })
    }

    /// Whether the sealed snapshot has no candidate event ids.
    pub(crate) fn snapshot_is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The candidate event ids in the sealed snapshot, for a visibility revalidation read.
    pub(crate) fn snapshot_ids(&self) -> Vec<EventId> {
        self.items.iter().map(|item| item.event_id).collect()
    }

    /// Keeps only snapshot items whose ids the store still reports as visible, rebuilding the
    /// sealed set when deletion or moderation removed any (#1690).
    pub(crate) fn retain_current_visibility(
        &mut self,
        live_ids: &HashSet<EventId>,
    ) -> Result<(), RelayError> {
        let before = self.items.len();
        self.items.retain(|item| live_ids.contains(&item.event_id));
        if self.items.len() != before {
            self.negentropy = build_negentropy(&self.items, self.frame_size_limit)?;
        }

        Ok(())
    }

    /// Runs one reconciliation round, first dropping snapshot items whose expiry deadline is
    /// at or before `now` and rebuilding the sealed set when anything expired.
    pub fn reconcile(&mut self, message: &[u8], now: i64) -> Result<Vec<u8>, RelayError> {
        let has_expired = self
            .items
            .iter()
            .any(|item| item.expires_at.is_some_and(|expires_at| expires_at <= now));
        if has_expired {
            let live: Vec<ReconciliationItem> = self
                .items
                .iter()
                .filter(|item| item.expires_at.is_none_or(|expires_at| expires_at > now))
                .cloned()
                .collect();
            let negentropy = build_negentropy(&live, self.frame_size_limit)?;
            self.items = live;
            self.negentropy = negentropy;
        }

        self.negentropy
            .reconcile(message)
            .map_err(|error| RelayError::Negentropy(error.to_string()))
    }
}

fn build_negentropy(
    items: &[ReconciliationItem],
    frame_size_limit: u64,
) -> Result<Negentropy<'static, NegentropyStorageVector>, RelayError> {
    let storage = storage_from_items(items.iter().map(|item| (item.created_at, item.event_id)))?;
    Negentropy::owned(storage, frame_size_limit)
        .map_err(|error| RelayError::Negentropy(error.to_string()))
}

/// Opaque identity of one reservation/session id claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NegentropySessionToken(u64);

/// A pending `NEG-OPEN` claim returned by [`NegentropySessions::reserve_with_cancellation`].
///
/// Every close, replacement, timeout or drain that removes the entry signals
/// [`cancelled`](Self::cancelled), so the opening worker can drop its repository stream and
/// release the shared read budget before the database read finishes on its own.
#[derive(Debug)]
pub struct NegentropyReservation {
    token: NegentropySessionToken,
    cancellation: watch::Receiver<bool>,
}

impl NegentropyReservation {
    /// The ownership token to pass to `is_current` / `activate_and_publish` / `fail_if_current`.
    pub fn token(&self) -> NegentropySessionToken {
        self.token
    }

    /// The raw cancellation receiver for a shared bounded repository read.
    pub(crate) fn cancellation(&mut self) -> &mut watch::Receiver<bool> {
        &mut self.cancellation
    }

    /// Resolves once a replacement, close, timeout or drain has cancelled this reservation.
    pub async fn cancelled(&mut self) {
        let _ = self.cancellation.wait_for(|cancelled| *cancelled).await;
    }
}

/// The result of attempting to publish a session reply under the ownership lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishOutcome {
    /// The reply was queued.
    Published,
    /// A newer reservation or close no longer owns the id; nothing was sent.
    NotCurrent,
    /// The callback refused the reply (for example, NIP-42 authority expired); nothing was sent.
    Unauthorized,
    /// The sink rejected the reply (a closed or refusing socket); nothing was queued.
    Refused,
}

#[derive(Debug)]
struct Entry {
    token: NegentropySessionToken,
    session: Option<Arc<Mutex<NegentropySession>>>,
    idle_timeout_ms: u64,
    /// Incremented on every activation/touch so a stale timer never closes a newer activity.
    activity: u64,
    timer: Option<AbortHandle>,
    /// Signals an opening read or in-flight round that its session was closed, replaced or
    /// drained.
    cancel: Option<watch::Sender<bool>>,
    /// At most one `NEG-MSG` visibility refresh/reconciliation continuation may run per live
    /// session at once (#1690 review).
    round_active: bool,
}

/// Admission for one `NEG-MSG` round; dropping it releases the session's single round slot
/// unless publication already released and disarmed it.
#[derive(Debug)]
pub struct NegentropyRound {
    sessions: Arc<NegentropySessions>,
    subscription_id: String,
    token: NegentropySessionToken,
    session: Arc<Mutex<NegentropySession>>,
    cancellation: watch::Receiver<bool>,
    /// Set while this guard still owns the session's `round_active` slot. Publication clears
    /// the slot under the state lock and disarms the guard so a later drop cannot clear a newer
    /// round's slot.
    armed: bool,
}

impl NegentropyRound {
    /// Ownership token of this session.
    pub fn token(&self) -> NegentropySessionToken {
        self.token
    }

    /// The live session to reconcile against.
    pub fn session(&self) -> Arc<Mutex<NegentropySession>> {
        Arc::clone(&self.session)
    }

    /// The cancellation receiver signalled when the session is closed, replaced or drained.
    pub fn cancellation(&mut self) -> &mut watch::Receiver<bool> {
        &mut self.cancellation
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for NegentropyRound {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }

        let mut state = lock(&self.sessions.state);
        if let Some(entry) = state.entries.get_mut(&self.subscription_id)
            && entry.token == self.token
            && entry.session.is_some()
        {
            entry.round_active = false;
        }
    }
}

/// Result of asking to start one `NEG-MSG` round on a session.
#[derive(Debug)]
pub enum RoundAdmission {
    /// The caller owns the session's single in-flight round slot for this continuation.
    Ready(NegentropyRound),
    /// Another round is still refreshing/reconciling on this session.
    Busy(NegentropySessionToken),
    /// No live session exists for the id (or a pending reservation was closed).
    Missing,
}

#[derive(Debug, Default)]
struct State {
    entries: HashMap<String, Entry>,
    /// Insertion order of `entries`, matching the capture's `Map` iteration order for both
    /// session enumeration and drain notifications. Deleting a session removes it here;
    /// re-reserving an id removes and pushes it at the end, as `Map.delete` + `Map.set` does.
    order: Vec<String>,
    pending_reads: HashSet<NegentropySessionToken>,
}

fn remove_entry(state: &mut State, subscription_id: &str) -> Option<Entry> {
    if let Some(position) = state.order.iter().position(|id| id == subscription_id) {
        state.order.remove(position);
    }

    let entry = state.entries.remove(subscription_id)?;
    if let Some(cancel) = &entry.cancel {
        let _ = cancel.send(true);
    }
    Some(entry)
}

/// The NIP-77 sessions of one connection.
#[derive(Debug)]
pub struct NegentropySessions {
    state: Mutex<State>,
    next_token: AtomicU64,
    sink: Mutex<Option<FrameSink>>,
}

impl Default for NegentropySessions {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl NegentropySessions {
    /// An empty session table.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            next_token: AtomicU64::new(0),
            sink: Mutex::new(None),
        }
    }

    /// The socket sink used for idle-timeout `NEG-ERR` replies.
    pub fn set_sink(&self, sink: FrameSink) {
        *lock(&self.sink) = Some(sink);
    }

    /// Claims `subscription_id` for a new NEG-OPEN read.
    ///
    /// Opening an id that is already open closes the old session first. Returns `None` when
    /// the connection already holds `max_limit` entries or `max_limit` event reads in flight.
    pub fn reserve(&self, subscription_id: &str, max_limit: u64) -> Option<NegentropySessionToken> {
        self.claim(subscription_id, max_limit)
            .map(|(token, _)| token)
    }

    /// Claims `subscription_id` and returns the handle an opening read awaits for cancellation.
    pub fn reserve_with_cancellation(
        &self,
        subscription_id: &str,
        max_limit: u64,
    ) -> Option<NegentropyReservation> {
        self.claim(subscription_id, max_limit)
            .map(|(token, cancellation)| NegentropyReservation {
                token,
                cancellation,
            })
    }

    fn claim(
        &self,
        subscription_id: &str,
        max_limit: u64,
    ) -> Option<(NegentropySessionToken, watch::Receiver<bool>)> {
        let mut state = lock(&self.state);

        if let Some(entry) = remove_entry(&mut state, subscription_id)
            && let Some(timer) = entry.timer
        {
            timer.abort();
        }

        let max_limit = usize::try_from(max_limit).unwrap_or(usize::MAX);
        if state.entries.len() >= max_limit || state.pending_reads.len() >= max_limit {
            return None;
        }

        let token = NegentropySessionToken(self.next_token.fetch_add(1, Ordering::SeqCst));
        let (cancel, cancellation) = watch::channel(false);
        state.entries.insert(
            subscription_id.to_owned(),
            Entry {
                token,
                session: None,
                idle_timeout_ms: 0,
                activity: 0,
                timer: None,
                cancel: Some(cancel),
                round_active: false,
            },
        );
        state.order.push(subscription_id.to_owned());
        state.pending_reads.insert(token);

        Some((token, cancellation))
    }

    /// Marks an event read as finished, freeing its reservation slot.
    pub fn end_read(&self, token: NegentropySessionToken) {
        lock(&self.state).pending_reads.remove(&token);
    }

    /// Whether `token` still owns `subscription_id`.
    pub fn is_current(&self, subscription_id: &str, token: NegentropySessionToken) -> bool {
        lock(&self.state)
            .entries
            .get(subscription_id)
            .is_some_and(|entry| entry.token == token)
    }

    /// Turns a reservation into a live session and publishes its first `NEG-MSG` reply while
    /// still holding the state lock.
    ///
    /// `authorized` is evaluated under that lock immediately before publication, so live
    /// authorization cannot lapse between the decision and the frame. A replacement or close
    /// yields [`PublishOutcome::NotCurrent`] without sending.
    #[allow(clippy::too_many_arguments)]
    pub fn activate_and_publish(
        self: &Arc<Self>,
        subscription_id: &str,
        token: NegentropySessionToken,
        session: NegentropySession,
        idle_timeout_ms: u64,
        sink: &FrameSink,
        reply: &RelayMessage,
        authorized: impl FnOnce() -> bool,
    ) -> PublishOutcome {
        let mut state = lock(&self.state);
        let current = state
            .entries
            .get(subscription_id)
            .is_some_and(|entry| entry.token == token);
        if !current {
            return PublishOutcome::NotCurrent;
        }
        if !authorized() {
            return PublishOutcome::Unauthorized;
        }

        state.pending_reads.remove(&token);

        let Some(entry) = state.entries.get_mut(subscription_id) else {
            return PublishOutcome::NotCurrent;
        };
        if let Some(timer) = entry.timer.take() {
            timer.abort();
        }
        entry.session = Some(Arc::new(Mutex::new(session)));
        entry.idle_timeout_ms = idle_timeout_ms;
        entry.activity = entry.activity.wrapping_add(1);
        let activity = entry.activity;
        entry.timer = self.start_timer(subscription_id, token, activity, idle_timeout_ms);

        if sink.send(reply) {
            PublishOutcome::Published
        } else {
            PublishOutcome::Refused
        }
    }

    /// Publishes `reply` only if `token` still owns a live session for `subscription_id` and
    /// the callback authorizes it under the same lock.
    pub fn publish_if_current(
        &self,
        subscription_id: &str,
        token: NegentropySessionToken,
        sink: &FrameSink,
        reply: &RelayMessage,
        authorized: impl FnOnce() -> bool,
    ) -> PublishOutcome {
        let state = lock(&self.state);
        let current = state
            .entries
            .get(subscription_id)
            .is_some_and(|entry| entry.token == token && entry.session.is_some());
        if !current {
            return PublishOutcome::NotCurrent;
        }
        if !authorized() {
            return PublishOutcome::Unauthorized;
        }

        if sink.send(reply) {
            PublishOutcome::Published
        } else {
            PublishOutcome::Refused
        }
    }

    /// Publishes a `NEG-MSG` reply and clears this round's admission slot atomically under the
    /// session-state lock, before the reply can be observed by the connection loop. The round
    /// guard is disarmed so its later drop cannot clear a newer round's slot.
    pub fn publish_round_if_current(
        &self,
        round: &mut NegentropyRound,
        sink: &FrameSink,
        reply: &RelayMessage,
        authorized: impl FnOnce() -> bool,
    ) -> PublishOutcome {
        let mut state = lock(&self.state);
        let current = state
            .entries
            .get(&round.subscription_id)
            .is_some_and(|entry| entry.token == round.token && entry.session.is_some());
        if !current {
            return PublishOutcome::NotCurrent;
        }
        if !authorized() {
            return PublishOutcome::Unauthorized;
        }
        if let Some(entry) = state.entries.get_mut(&round.subscription_id)
            && entry.token == round.token
            && entry.session.is_some()
        {
            entry.round_active = false;
        }
        round.disarm();

        if sink.send(reply) {
            PublishOutcome::Published
        } else {
            PublishOutcome::Refused
        }
    }

    /// Closes `subscription_id` and publishes a terminal `NEG-ERR` atomically, but only if
    /// `token` still owns it. Returns `false` without sending when a newer owner took over.
    pub fn fail_if_current(
        &self,
        subscription_id: &str,
        token: NegentropySessionToken,
        sink: &FrameSink,
        reply: &RelayMessage,
    ) -> bool {
        let mut state = lock(&self.state);
        if !state
            .entries
            .get(subscription_id)
            .is_some_and(|entry| entry.token == token)
        {
            return false;
        }

        let Some(entry) = remove_entry(&mut state, subscription_id) else {
            return false;
        };
        if let Some(timer) = entry.timer {
            timer.abort();
        }

        sink.send(reply);
        true
    }

    /// Closes whatever holds `subscription_id` and publishes a rejection reply under the same
    /// lock.
    pub fn close_and_publish(&self, subscription_id: &str, sink: &FrameSink, reply: &RelayMessage) {
        let mut state = lock(&self.state);
        if let Some(entry) = remove_entry(&mut state, subscription_id)
            && let Some(timer) = entry.timer
        {
            timer.abort();
        }

        sink.send(reply);
    }

    /// Admits at most one `NEG-MSG` round per live session and restarts the idle timer.
    ///
    /// A pending reservation has no live session: `NEG-MSG` closes that reservation and
    /// returns [`RoundAdmission::Missing`], so the in-flight `NEG-OPEN` read cannot activate it
    /// afterwards. A live session with an in-flight round returns [`RoundAdmission::Busy`].
    pub fn begin_round(self: &Arc<Self>, subscription_id: &str) -> RoundAdmission {
        let (session, token, cancellation, activity, timeout) = {
            let mut state = lock(&self.state);
            let pending = state
                .entries
                .get(subscription_id)
                .is_some_and(|entry| entry.session.is_none());
            if pending {
                if let Some(entry) = remove_entry(&mut state, subscription_id)
                    && let Some(timer) = entry.timer
                {
                    timer.abort();
                }
                return RoundAdmission::Missing;
            }

            let Some(entry) = state.entries.get(subscription_id) else {
                return RoundAdmission::Missing;
            };
            let token = entry.token;
            if entry.round_active {
                return RoundAdmission::Busy(token);
            }
            let session = match entry.session.as_ref() {
                Some(session) => Arc::clone(session),
                None => return RoundAdmission::Missing,
            };
            let cancellation = match entry.cancel.as_ref() {
                Some(cancel) => cancel.subscribe(),
                None => return RoundAdmission::Missing,
            };
            let Some(entry) = state.entries.get_mut(subscription_id) else {
                return RoundAdmission::Missing;
            };
            entry.round_active = true;
            entry.activity = entry.activity.wrapping_add(1);
            let activity = entry.activity;
            let timeout = entry.idle_timeout_ms;
            if let Some(timer) = entry.timer.take() {
                timer.abort();
            }
            (session, token, cancellation, activity, timeout)
        };

        if let Some(timer) = self.start_timer(subscription_id, token, activity, timeout) {
            let mut state = lock(&self.state);
            match state.entries.get_mut(subscription_id) {
                Some(entry)
                    if entry.token == token
                        && entry.activity == activity
                        && entry.session.is_some() =>
                {
                    if let Some(old) = entry.timer.replace(timer) {
                        old.abort();
                    }
                }
                _ => timer.abort(),
            }
        }

        RoundAdmission::Ready(NegentropyRound {
            sessions: Arc::clone(self),
            subscription_id: subscription_id.to_owned(),
            token,
            session,
            cancellation,
            armed: true,
        })
    }

    /// Closes `subscription_id`, if present.
    pub fn close(&self, subscription_id: &str) -> bool {
        let entry = remove_entry(&mut lock(&self.state), subscription_id);
        let Some(entry) = entry else {
            return false;
        };
        if let Some(timer) = entry.timer {
            timer.abort();
        }
        true
    }

    /// Closes every session on this connection. Reservations and their pending reads stay
    /// counted until their handlers end them.
    pub fn close_all(&self) {
        let _ = self.clear_entries();
    }

    /// Stops every NIP-77 producer for this connection and returns the live session ids in
    /// open order for the drain's direct `NEG-ERR` writes.
    ///
    /// Removing the entries under the state lock makes idle timers, late `NEG-OPEN`
    /// activations and `NEG-MSG` publications observe a missing owner and stay silent instead
    /// of queueing into a sink the draining connection loop no longer reads. Pending
    /// reservations stay counted until their workers end their reads.
    pub fn begin_drain(&self) -> Vec<String> {
        self.clear_entries()
    }

    fn clear_entries(&self) -> Vec<String> {
        let (live_ids, entries) = {
            let mut state = lock(&self.state);
            let live_ids = state
                .order
                .iter()
                .filter(|id| {
                    state
                        .entries
                        .get(*id)
                        .is_some_and(|entry| entry.session.is_some())
                })
                .cloned()
                .collect();
            state.order.clear();
            let entries: Vec<Entry> = state.entries.drain().map(|(_, entry)| entry).collect();
            (live_ids, entries)
        };

        for entry in entries {
            if let Some(cancel) = entry.cancel {
                let _ = cancel.send(true);
            }
            if let Some(timer) = entry.timer {
                timer.abort();
            }
        }

        live_ids
    }

    /// The ids of live sessions, in map insertion (open) order.
    pub fn get_session_ids(&self) -> Vec<String> {
        let state = lock(&self.state);
        state
            .order
            .iter()
            .filter(|id| {
                state
                    .entries
                    .get(*id)
                    .is_some_and(|entry| entry.session.is_some())
            })
            .cloned()
            .collect()
    }

    fn start_timer(
        self: &Arc<Self>,
        subscription_id: &str,
        token: NegentropySessionToken,
        activity: u64,
        idle_timeout_ms: u64,
    ) -> Option<AbortHandle> {
        if idle_timeout_ms == 0 {
            return None;
        }
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let weak = Arc::downgrade(self);
        let id = subscription_id.to_owned();

        let handle = runtime.spawn(async move {
            tokio::time::sleep(Duration::from_millis(idle_timeout_ms)).await;

            let Some(sessions) = weak.upgrade() else {
                return;
            };

            let sink = lock(&sessions.sink).clone();
            let mut state = lock(&sessions.state);
            let current = state.entries.get(&id).is_some_and(|entry| {
                entry.token == token && entry.activity == activity && entry.session.is_some()
            });
            if !current {
                return;
            }

            // Drop the entry without aborting this timer task itself, and publish the timeout
            // while the lock still excludes a replacement or close.
            drop(remove_entry(&mut state, &id));

            if let Some(sink) = sink {
                sink.send(&RelayMessage::NegErr(NegErrMessage {
                    subscription_id: id,
                    message: "closed: negentropy session timed out".to_owned(),
                    max_records: None,
                }));
            }
        });

        Some(handle.abort_handle())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use nostream_core::EventId;
    use nostream_core::negentropy::storage_from_items;

    use super::*;

    fn session() -> NegentropySession {
        NegentropySession::new(Filter::default(), Vec::new(), 0).expect("empty session")
    }

    fn neg_err(message: &str) -> RelayMessage {
        RelayMessage::NegErr(NegErrMessage {
            subscription_id: "sync1".to_owned(),
            message: message.to_owned(),
            max_records: None,
        })
    }

    #[test]
    fn replies_for_a_replaced_session_are_not_published() {
        let sessions = Arc::new(NegentropySessions::new());
        let (sink, mut frames) = FrameSink::channel(4096, None);
        let first = sessions.reserve("sync1", 3).expect("first reservation");
        let second = sessions
            .reserve("sync1", 3)
            .expect("replacement reservation");
        let stale = neg_err("closed: old");

        assert_eq!(
            sessions
                .activate_and_publish("sync1", first, session(), 60_000, &sink, &stale, || true,),
            PublishOutcome::NotCurrent
        );
        assert!(!sessions.fail_if_current("sync1", first, &sink, &stale));
        assert!(sessions.is_current("sync1", second));
        assert!(frames.try_recv().is_err(), "no stale reply was queued");

        assert!(sessions.fail_if_current("sync1", second, &sink, &stale));
        assert!(
            frames.try_recv().is_ok(),
            "the current owner's error is sent"
        );
    }

    #[test]
    fn a_neg_msg_before_the_open_read_finishes_closes_the_pending_reservation() {
        let sessions = Arc::new(NegentropySessions::new());
        let (sink, mut frames) = FrameSink::channel(4096, None);
        let token = sessions.reserve("sync1", 3).expect("reservation");

        assert!(matches!(
            sessions.begin_round("sync1"),
            RoundAdmission::Missing
        ));
        assert!(!sessions.is_current("sync1", token));
        assert_eq!(
            sessions.activate_and_publish(
                "sync1",
                token,
                session(),
                60_000,
                &sink,
                &neg_err("closed: old"),
                || true,
            ),
            PublishOutcome::NotCurrent
        );
        assert!(
            frames.try_recv().is_err(),
            "the pending read published nothing"
        );
    }

    #[test]
    fn publishing_a_round_releases_its_slot_before_the_old_guard_drops() {
        let sessions = Arc::new(NegentropySessions::new());
        let (sink, mut frames) = FrameSink::channel(4096, None);
        let token = sessions.reserve("sync1", 3).expect("reservation");
        assert_eq!(
            sessions.activate_and_publish(
                "sync1",
                token,
                session(),
                60_000,
                &sink,
                &neg_err("opened"),
                || true,
            ),
            PublishOutcome::Published
        );
        assert!(frames.try_recv().is_ok(), "the opening reply was queued");

        let RoundAdmission::Ready(mut first) = sessions.begin_round("sync1") else {
            unreachable!("the idle session admits a round");
        };
        assert_eq!(
            sessions.publish_round_if_current(&mut first, &sink, &neg_err("round"), || true),
            PublishOutcome::Published
        );
        let RoundAdmission::Ready(second) = sessions.begin_round("sync1") else {
            unreachable!("the published round freed its slot");
        };
        drop(first);
        assert!(matches!(
            sessions.begin_round("sync1"),
            RoundAdmission::Busy(_)
        ));
        drop(second);
    }

    #[tokio::test]
    async fn beginning_drain_blocks_timer_and_pending_activation_publication() {
        let sessions = Arc::new(NegentropySessions::new());
        let (sink, mut frames) = FrameSink::channel(4096, None);
        sessions.set_sink(sink.clone());

        let live = sessions.reserve("live", 3).expect("live reservation");
        assert_eq!(
            sessions.activate_and_publish(
                "live",
                live,
                session(),
                20,
                &sink,
                &neg_err("opened"),
                || true,
            ),
            PublishOutcome::Published
        );
        assert!(frames.try_recv().is_ok(), "the opening reply was queued");

        let pending = sessions.reserve("pending", 3).expect("pending reservation");
        assert_eq!(sessions.begin_drain(), vec!["live"]);
        assert_eq!(
            sessions.activate_and_publish(
                "pending",
                pending,
                session(),
                60_000,
                &sink,
                &neg_err("late opening"),
                || true,
            ),
            PublishOutcome::NotCurrent
        );

        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            frames.try_recv().is_err(),
            "no timer or late activation reply may enter the draining sink"
        );
    }

    #[test]
    fn an_unauthorized_publication_callback_sends_nothing() {
        let sessions = Arc::new(NegentropySessions::new());
        let (sink, mut frames) = FrameSink::channel(4096, None);
        let token = sessions.reserve("sync1", 3).expect("reservation");
        let reply = neg_err("auth-required: expired");

        assert_eq!(
            sessions
                .activate_and_publish("sync1", token, session(), 60_000, &sink, &reply, || false,),
            PublishOutcome::Unauthorized
        );
        assert!(matches!(
            sessions.begin_round("sync1"),
            RoundAdmission::Missing
        ));
        assert!(
            frames.try_recv().is_err(),
            "the refused reply was not queued"
        );
    }

    #[test]
    fn a_sink_refusal_is_not_reported_as_published() {
        let sessions = Arc::new(NegentropySessions::new());
        let token = sessions.reserve("sync1", 3).expect("reservation");
        let reply = neg_err("closed: sink refused");

        assert_eq!(
            sessions.activate_and_publish(
                "sync1",
                token,
                session(),
                60_000,
                &FrameSink::closed(),
                &reply,
                || true,
            ),
            PublishOutcome::Refused
        );
        assert_eq!(
            sessions.publish_if_current("sync1", token, &FrameSink::closed(), &reply, || true,),
            PublishOutcome::Refused
        );
    }

    #[test]
    fn session_ids_follow_open_order_and_replacement_moves_to_the_end() {
        let sessions = Arc::new(NegentropySessions::new());
        let (sink, _frames) = FrameSink::channel(4096, None);
        for id in ["z", "a", "m"] {
            let token = sessions.reserve(id, 5).expect("reservation");
            assert_eq!(
                sessions.activate_and_publish(
                    id,
                    token,
                    session(),
                    60_000,
                    &sink,
                    &neg_err("first"),
                    || true,
                ),
                PublishOutcome::Published
            );
        }

        assert_eq!(sessions.get_session_ids(), vec!["z", "a", "m"]);

        let replacement = sessions.reserve("z", 5).expect("replacement reservation");
        // The old live entry for z was replaced; the new pending entry is not in
        // get_session_ids while its activation is not published.
        assert_eq!(sessions.get_session_ids(), vec!["a", "m"]);

        let b = sessions.reserve("b", 5).expect("reservation");
        assert_eq!(
            sessions.activate_and_publish(
                "b",
                b,
                session(),
                60_000,
                &sink,
                &neg_err("first"),
                || true,
            ),
            PublishOutcome::Published
        );
        assert_eq!(sessions.get_session_ids(), vec!["a", "m", "b"]);

        assert_eq!(
            sessions.activate_and_publish(
                "z",
                replacement,
                session(),
                60_000,
                &sink,
                &neg_err("first"),
                || true,
            ),
            PublishOutcome::Published
        );
        assert_eq!(sessions.get_session_ids(), vec!["a", "m", "z", "b"]);
    }

    #[tokio::test]
    async fn closing_or_replacing_a_pending_reservation_cancels_its_worker() {
        let sessions = Arc::new(NegentropySessions::new());
        let mut replaced = sessions
            .reserve_with_cancellation("sync1", 3)
            .expect("first reservation");
        let _replacement = sessions
            .reserve_with_cancellation("sync1", 3)
            .expect("replacement reservation");
        tokio::time::timeout(Duration::from_millis(50), replaced.cancelled())
            .await
            .expect("replacement cancels the old worker");

        let mut closed = sessions
            .reserve_with_cancellation("sync2", 3)
            .expect("second reservation");
        assert!(sessions.close("sync2"));
        tokio::time::timeout(Duration::from_millis(50), closed.cancelled())
            .await
            .expect("close cancels the pending worker");
    }

    #[test]
    fn a_session_drops_items_that_expire_before_a_later_round() {
        let expiring_id = EventId::from_byte_array([7; 32]);
        let live_id = EventId::from_byte_array([8; 32]);
        let items = vec![
            ReconciliationItem {
                created_at: 10,
                event_id: expiring_id,
                expires_at: Some(5),
            },
            ReconciliationItem {
                created_at: 20,
                event_id: live_id,
                expires_at: Some(100),
            },
        ];

        let mut session =
            NegentropySession::new(Filter::default(), items.clone(), 0).expect("session");
        let storage = storage_from_items([]).expect("empty storage");
        let mut client = Negentropy::owned(storage, 0).expect("valid client frame limit");
        let query = client.initiate().expect("client initiates");

        let mut rebuilt = NegentropySession::new(Filter::default(), vec![items[1].clone()], 0)
            .expect("rebuilt session");
        let after = session.reconcile(&query, 10).expect("round after expiry");
        let expected = rebuilt
            .reconcile(&query, 10)
            .expect("round without expired item");

        assert_eq!(after, expected);
        assert!(
            !after
                .windows(expiring_id.as_bytes().len())
                .any(|window| window == expiring_id.as_bytes()),
            "the expired event id was not disclosed"
        );
    }
}
