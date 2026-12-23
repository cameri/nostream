//! Process lifecycle: the shared drain flag. Mirrors `src/utils/shutdown-state.ts`.
//!
//! One `ShutdownState` is created by the composition root and cloned into the acceptor and
//! any future connection handler. `begin_draining` is idempotent; `wait_for_drain` resolves
//! as soon as the flag is set and never misses a drain that starts while it waits.

use std::time::Duration;

use tokio::sync::watch;

/// The drain timeout when `WS_DRAIN_TIMEOUT_MS` is unusable
/// (`DEFAULT_WS_DRAIN_TIMEOUT_MS`, `src/utils/shutdown-state.ts:1`).
pub const DEFAULT_WS_DRAIN_TIMEOUT_MS: u64 = 30_000;

/// `getWsDrainTimeoutMs` (`src/utils/shutdown-state.ts:17-29`): unset, empty, non-numeric or
/// negative resolves to 30000; otherwise the parsed value in milliseconds. The parse is the
/// JavaScript one, so `"10.5"` is 10.5 ms and truncates to 10, where an integer parse would
/// have fallen back to the default.
pub fn resolve_drain_timeout(raw: Option<&str>) -> u64 {
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return DEFAULT_WS_DRAIN_TIMEOUT_MS;
    };

    match raw.trim().parse::<f64>() {
        Ok(millis) if millis.is_finite() && millis >= 0.0 => {
            // `setTimeout` truncates a fractional delay to whole milliseconds.
            if millis >= u64::MAX as f64 {
                DEFAULT_WS_DRAIN_TIMEOUT_MS
            } else {
                millis.trunc() as u64
            }
        }
        _ => DEFAULT_WS_DRAIN_TIMEOUT_MS,
    }
}

/// The drain timeout as a duration: `WS_DRAIN_TIMEOUT_MS` through
/// [`resolve_drain_timeout`]. The composition root calls this; the library's defaults do not,
/// so a `RelayConfig::default()` never reads the environment.
pub fn drain_timeout() -> Duration {
    Duration::from_millis(resolve_drain_timeout(
        std::env::var("WS_DRAIN_TIMEOUT_MS").ok().as_deref(),
    ))
}

/// The shared graceful-drain flag (`src/utils/shutdown-state.ts` `beginDraining`/`isDraining`).
#[derive(Debug, Clone)]
pub struct ShutdownState {
    sender: watch::Sender<bool>,
}

impl Default for ShutdownState {
    fn default() -> Self {
        Self::new()
    }
}

impl ShutdownState {
    /// Creates a state that is not draining.
    pub fn new() -> Self {
        let (sender, _receiver) = watch::channel(false);
        Self { sender }
    }

    /// Marks the process as draining. Safe to call more than once.
    ///
    /// `send_replace` rather than `send`: the value must be stored even when no receiver is
    /// subscribed yet (`Sender::send` short-circuits and drops the value at
    /// `receiver_count() == 0`), or a drain that starts before the first subscriber would
    /// be lost and a later `wait_for_drain` would hang.
    pub fn begin_draining(&self) {
        self.sender.send_replace(true);
    }

    /// Whether draining has begun.
    pub fn is_draining(&self) -> bool {
        *self.sender.borrow()
    }

    /// A receiver for the drain flag, for tasks that select on it.
    ///
    /// A receiver created after `begin_draining` has already seen `true` and its `changed()`
    /// never resolves, so a task that selects on `changed()` MUST read
    /// `borrow_and_update()` once before the first `select!` (`wait_for_drain` does).
    pub fn watch(&self) -> watch::Receiver<bool> {
        self.sender.subscribe()
    }

    /// Resolves once `begin_draining` has been called (immediately if it already has).
    pub async fn wait_for_drain(&self) {
        let mut receiver = self.sender.subscribe();
        while !*receiver.borrow_and_update() {
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_timeout_resolution_matches_the_capture() {
        assert_eq!(resolve_drain_timeout(None), 30_000);
        assert_eq!(resolve_drain_timeout(Some("")), 30_000);
        assert_eq!(resolve_drain_timeout(Some("abc")), 30_000);
        assert_eq!(resolve_drain_timeout(Some("-1")), 30_000);
        assert_eq!(resolve_drain_timeout(Some("10")), 10);
        assert_eq!(resolve_drain_timeout(Some("0")), 0);
        // `Number("10.5")` is a number, so the capture arms a 10.5 ms timer and `setTimeout`
        // truncates it; an integer parse would have rejected the value.
        assert_eq!(resolve_drain_timeout(Some("10.5")), 10);
        assert_eq!(resolve_drain_timeout(Some(" 25 ")), 25);
    }
}
