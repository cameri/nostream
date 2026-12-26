//! Per-connection NIP-77 session state (`src/utils/negentropy-sessions.ts`).
//!
//! NIP-77 ids live in their own namespace, not the REQ subscription table. A new session on
//! an open id replaces the old one; an event read holds a reservation (counted against the
//! per-connection cap) until it calls [`NegentropySessions::end_read`]; a live session has an
//! idle timer that removes it and emits `NEG-ERR closed: negentropy session timed out`.
//!
//! Every ownership check and every reply publication run under the same state lock, so a
//! stale worker, timer or handler cannot enqueue a frame for an id that a replacement, close
//! or timeout has since claimed.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use nostream_core::filter::Filter;
use nostream_core::messages::{NegErrMessage, RelayMessage};
use nostream_core::negentropy::{Negentropy, NegentropyStorageVector};
use tokio::task::AbortHandle;

use crate::sink::FrameSink;

/// One open NIP-77 session: the server's negentropy state and the filter it was opened with.
#[derive(Debug)]
pub struct NegentropySession {
    pub negentropy: Negentropy<'static, NegentropyStorageVector>,
    pub filter: Filter,
}

/// Opaque identity of one reservation/session id claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NegentropySessionToken(u64);

#[derive(Debug)]
struct Entry {
    token: NegentropySessionToken,
    session: Option<Arc<Mutex<NegentropySession>>>,
    idle_timeout_ms: u64,
    /// Incremented on every activation/touch so a stale timer never closes a newer activity.
    activity: u64,
    timer: Option<AbortHandle>,
}

#[derive(Debug, Default)]
struct State {
    entries: HashMap<String, Entry>,
    pending_reads: HashSet<NegentropySessionToken>,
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
        let mut state = lock(&self.state);

        if let Some(entry) = state.entries.remove(subscription_id)
            && let Some(timer) = entry.timer
        {
            timer.abort();
        }

        let max_limit = usize::try_from(max_limit).unwrap_or(usize::MAX);
        if state.entries.len() >= max_limit || state.pending_reads.len() >= max_limit {
            return None;
        }

        let token = NegentropySessionToken(self.next_token.fetch_add(1, Ordering::SeqCst));
        state.entries.insert(
            subscription_id.to_owned(),
            Entry {
                token,
                session: None,
                idle_timeout_ms: 0,
                activity: 0,
                timer: None,
            },
        );
        state.pending_reads.insert(token);

        Some(token)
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
    /// Returns `false` without sending when a replacement or close took the id first.
    pub fn activate_and_publish(
        self: &Arc<Self>,
        subscription_id: &str,
        token: NegentropySessionToken,
        session: NegentropySession,
        idle_timeout_ms: u64,
        sink: &FrameSink,
        reply: &RelayMessage,
    ) -> bool {
        let mut state = lock(&self.state);
        let current = state
            .entries
            .get(subscription_id)
            .is_some_and(|entry| entry.token == token);
        if !current {
            return false;
        }

        state.pending_reads.remove(&token);

        let Some(entry) = state.entries.get_mut(subscription_id) else {
            return false;
        };
        if let Some(timer) = entry.timer.take() {
            timer.abort();
        }
        entry.session = Some(Arc::new(Mutex::new(session)));
        entry.idle_timeout_ms = idle_timeout_ms;
        entry.activity = entry.activity.wrapping_add(1);
        let activity = entry.activity;
        entry.timer = self.start_timer(subscription_id, token, activity, idle_timeout_ms);

        sink.send(reply);
        true
    }

    /// Publishes `reply` only if `token` still owns a live session for `subscription_id`.
    pub fn publish_if_current(
        &self,
        subscription_id: &str,
        token: NegentropySessionToken,
        sink: &FrameSink,
        reply: &RelayMessage,
    ) -> bool {
        let state = lock(&self.state);
        let current = state
            .entries
            .get(subscription_id)
            .is_some_and(|entry| entry.token == token && entry.session.is_some());
        if !current {
            return false;
        }

        sink.send(reply);
        true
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

        let Some(entry) = state.entries.remove(subscription_id) else {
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
        if let Some(entry) = state.entries.remove(subscription_id)
            && let Some(timer) = entry.timer
        {
            timer.abort();
        }

        sink.send(reply);
    }

    /// The live session for `subscription_id`, restarting its idle timer.
    ///
    /// A pending reservation has no live session: `NEG-MSG` closes that reservation and
    /// returns `None`, so the in-flight `NEG-OPEN` read cannot activate it afterwards.
    pub fn touch(
        self: &Arc<Self>,
        subscription_id: &str,
    ) -> Option<(Arc<Mutex<NegentropySession>>, NegentropySessionToken)> {
        let (session, token, activity, timeout) = {
            let mut state = lock(&self.state);
            let pending = state
                .entries
                .get(subscription_id)
                .is_some_and(|entry| entry.session.is_none());
            if pending {
                if let Some(entry) = state.entries.remove(subscription_id)
                    && let Some(timer) = entry.timer
                {
                    timer.abort();
                }
                return None;
            }

            let session = Arc::clone(
                state
                    .entries
                    .get(subscription_id)
                    .and_then(|entry| entry.session.as_ref())?,
            );
            let entry = state.entries.get_mut(subscription_id)?;
            let token = entry.token;
            entry.activity = entry.activity.wrapping_add(1);
            let activity = entry.activity;
            let timeout = entry.idle_timeout_ms;
            if let Some(timer) = entry.timer.take() {
                timer.abort();
            }
            (session, token, activity, timeout)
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

        Some((session, token))
    }

    /// The live session for `subscription_id`, without restarting its timer.
    pub fn peek(&self, subscription_id: &str) -> Option<Arc<Mutex<NegentropySession>>> {
        lock(&self.state)
            .entries
            .get(subscription_id)
            .and_then(|entry| entry.session.clone())
    }

    /// Closes `subscription_id`, if present.
    pub fn close(&self, subscription_id: &str) -> bool {
        let Some(entry) = lock(&self.state).entries.remove(subscription_id) else {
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
        let entries: Vec<Entry> = {
            let mut state = lock(&self.state);
            state.entries.drain().map(|(_, entry)| entry).collect()
        };
        for entry in entries {
            if let Some(timer) = entry.timer {
                timer.abort();
            }
        }
    }

    /// The ids of live sessions, in stable order.
    pub fn get_session_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = lock(&self.state)
            .entries
            .iter()
            .filter(|(_, entry)| entry.session.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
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
            drop(state.entries.remove(&id));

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

    use nostream_core::negentropy::storage_from_items;

    use super::*;

    fn session() -> NegentropySession {
        let storage = storage_from_items([]).expect("empty storage");
        let negentropy = Negentropy::owned(storage, 0).expect("valid frame limit");

        NegentropySession {
            negentropy,
            filter: Filter::default(),
        }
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

        assert!(!sessions.activate_and_publish("sync1", first, session(), 60_000, &sink, &stale,));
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

        assert!(sessions.touch("sync1").is_none());
        assert!(!sessions.is_current("sync1", token));
        assert!(!sessions.activate_and_publish(
            "sync1",
            token,
            session(),
            60_000,
            &sink,
            &neg_err("closed: old"),
        ));
        assert!(
            frames.try_recv().is_err(),
            "the pending read published nothing"
        );
    }
}
