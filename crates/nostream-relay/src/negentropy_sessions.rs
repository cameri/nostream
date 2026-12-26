//! Per-connection NIP-77 session state (`src/utils/negentropy-sessions.ts`).
//!
//! NIP-77 ids live in their own namespace, not the REQ subscription table. A new session on
//! an open id replaces the old one; an event read holds a reservation (counted against the
//! per-connection cap) until it calls [`NegentropySessions::end_read`]; a live session has an
//! idle timer that removes it and emits `NEG-ERR closed: negentropy session timed out`.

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

    /// Turns a reservation into a live session with an idle timer.
    pub fn activate(
        self: &Arc<Self>,
        subscription_id: &str,
        token: NegentropySessionToken,
        session: NegentropySession,
        idle_timeout_ms: u64,
    ) -> bool {
        let activity = {
            let mut state = lock(&self.state);
            if !state
                .entries
                .get(subscription_id)
                .is_some_and(|entry| entry.token == token)
            {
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
            entry.activity
        };

        let timer = self.start_timer(subscription_id, token, activity, idle_timeout_ms);
        if let Some(timer) = timer {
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

        true
    }

    /// The live session for `subscription_id`, restarting its idle timer.
    pub fn touch(self: &Arc<Self>, subscription_id: &str) -> Option<Arc<Mutex<NegentropySession>>> {
        let (session, token, activity, timeout) = {
            let mut state = lock(&self.state);
            let entry = state.entries.get_mut(subscription_id)?;
            let session = entry.session.as_ref()?.clone();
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

        Some(session)
    }

    /// The live session for `subscription_id`, without restarting its timer.
    pub fn peek(&self, subscription_id: &str) -> Option<Arc<Mutex<NegentropySession>>> {
        lock(&self.state)
            .entries
            .get(subscription_id)
            .and_then(|entry| entry.session.clone())
    }

    /// Drops a reservation that never became a session; a no-op if it was replaced.
    pub fn release(&self, subscription_id: &str, token: NegentropySessionToken) {
        let mut state = lock(&self.state);
        if state
            .entries
            .get(subscription_id)
            .is_some_and(|entry| entry.token == token)
            && let Some(entry) = state.entries.remove(subscription_id)
            && let Some(timer) = entry.timer
        {
            timer.abort();
        }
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

            let sink = {
                let mut state = lock(&sessions.state);
                let current = state.entries.get(&id).is_some_and(|entry| {
                    entry.token == token && entry.activity == activity && entry.session.is_some()
                });
                if !current {
                    return;
                }
                // Drop the entry without aborting this timer task itself.
                drop(state.entries.remove(&id));
                lock(&sessions.sink).clone()
            };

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
