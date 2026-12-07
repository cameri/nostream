//! The process-wide relay counters, and the Prometheus text exposition they render.
//!
//! Mirrors `src/telemetry/event-metrics.ts` (per-kind receives and the accepted/rejected
//! verdicts) and the event counters `src/utils/admin-metrics.ts` reads, in the shape ADR 0021
//! fixes: plain in-process atomics behind narrow accessors, the mechanism `connection_cap.rs`
//! and `sink.rs` already use for this class of work.
//!
//! **Counted here:** accepted connections, the events received per kind, the event handler's
//! verdicts, the live subscriptions, and the time from a `REQ` to its `EOSE`. **Not counted
//! here:** database query latency (no instrument exists — nothing wraps the repository calls
//! to time them), process CPU and memory (no crate in the daemon reads them), and the admin
//! consult's SSE snapshot and OTLP export, which stay `nostream-admin`'s and `nostreamd`'s.
//!
//! The labels are two closed vocabularies: the event kind as a decimal string, capped at
//! [`MAX_KIND_LABELS`] distinct kinds with an `other` overflow, and the rejection reason's
//! prefix, published as [`REJECT_LABELS`]. A reader that is handed a label outside either
//! vocabulary traps rather than answering zero, because a misspelt label is a defect at the
//! call site and a silent zero would hide it for the life of the process.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

#[cfg(test)]
use std::sync::Arc;

/// The most distinct event kinds tracked by `events_received`. A kind that is new when the map
/// is full counts under `kind="other"`, so an unauthenticated sender cannot grow the map
/// without bound; a kind already tracked keeps counting past the cap.
pub const MAX_KIND_LABELS: usize = 1024;

/// The rejection reasons, in the order the exposition prints them.
///
/// The first ten are the prefixes the tree puts before the `:` of an OK frame's message; the
/// bare message `event is expired` is `expired`, and anything unrecognised is `other`.
/// `duplicate` and `info` are only ever sent on **accepted** frames today, so their rejection
/// series never print: they stay reserved, so a future `send_ok(false, "duplicate: …")` lands in
/// a named label instead of `other`.
pub const REJECT_LABELS: [&str; 12] = [
    "invalid",
    "blocked",
    "rejected",
    "rate-limited",
    "pow",
    "auth-required",
    "restricted",
    "duplicate",
    "error",
    "info",
    "expired",
    "other",
];

/// The EOSE histogram's boundaries, in integer milliseconds, with the label each prints.
pub const EOSE_BUCKET_MS: [(u64, &str); 6] = [
    (10, "0.01"),
    (50, "0.05"),
    (100, "0.1"),
    (500, "0.5"),
    (1000, "1"),
    (5000, "5"),
];

const CONNECTIONS_ACTIVE: &str = "nostream_connections_active";
const CONNECTIONS_ACTIVE_HELP: &str = "Current number of active WebSocket connections";
const CONNECTIONS_TOTAL: &str = "nostream_connections_total";
const CONNECTIONS_TOTAL_HELP: &str = "Total WebSocket connections since process start";
const EVENTS_RECEIVED_TOTAL: &str = "nostream_events_received_total";
const EVENTS_RECEIVED_TOTAL_HELP: &str = "Events received from clients";
const EVENTS_ACCEPTED_TOTAL: &str = "nostream_events_accepted_total";
const EVENTS_ACCEPTED_TOTAL_HELP: &str = "Events accepted by the event handler";
const EVENTS_REJECTED_TOTAL: &str = "nostream_events_rejected_total";
const EVENTS_REJECTED_TOTAL_HELP: &str = "Events rejected before storage";
const SUBSCRIPTIONS_ACTIVE: &str = "nostream_subscriptions_active";
const SUBSCRIPTIONS_ACTIVE_HELP: &str = "Current active REQ subscriptions";
const EOSE_DURATION_SECONDS: &str = "nostream_eose_duration_seconds";
const EOSE_DURATION_SECONDS_HELP: &str = "Time from REQ received to EOSE admitted";

/// The process's counters: one value on [`Relay`](crate::relay::Relay), handed to every
/// connection task and to the scrape endpoint.
#[derive(Debug)]
pub struct RelayMetrics {
    connections_total: AtomicU64,
    events_received: Mutex<BTreeMap<u64, u64>>,
    events_received_other: AtomicU64,
    events_accepted: AtomicU64,
    events_rejected: [AtomicU64; REJECT_LABELS.len()],
    subscriptions_active: AtomicI64,
    eose_buckets: [AtomicU64; EOSE_BUCKET_MS.len()],
    eose_count: AtomicU64,
    eose_sum_ms: AtomicU64,
    #[cfg(test)]
    eose_observe_hook: EoseObserveHook,
}

/// A test-only seam in [`RelayMetrics::observe_eose_millis`]: called with the index of the
/// bucket it has just incremented, so a case can render between two increments and pin what a
/// scrape interleaved with an in-flight sample prints.
#[cfg(test)]
#[derive(Default)]
struct EoseObserveHook(Mutex<Option<InstalledEoseObserveHook>>);

#[cfg(test)]
type InstalledEoseObserveHook = Arc<dyn Fn(usize) + Send + Sync>;

#[cfg(test)]
impl std::fmt::Debug for EoseObserveHook {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("EoseObserveHook")
    }
}

impl Default for RelayMetrics {
    fn default() -> Self {
        Self {
            connections_total: AtomicU64::new(0),
            events_received: Mutex::new(BTreeMap::new()),
            events_received_other: AtomicU64::new(0),
            events_accepted: AtomicU64::new(0),
            events_rejected: std::array::from_fn(|_| AtomicU64::new(0)),
            subscriptions_active: AtomicI64::new(0),
            eose_buckets: std::array::from_fn(|_| AtomicU64::new(0)),
            eose_count: AtomicU64::new(0),
            eose_sum_ms: AtomicU64::new(0),
            #[cfg(test)]
            eose_observe_hook: EoseObserveHook::default(),
        }
    }
}

impl RelayMetrics {
    /// How many clients were registered since the process started.
    pub fn connections_total(&self) -> u64 {
        self.connections_total.load(Ordering::SeqCst)
    }

    /// How many events of `kind` were received; `0` for a kind never observed.
    pub fn events_received(&self, kind: u64) -> u64 {
        self.events_received
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&kind)
            .copied()
            .unwrap_or(0)
    }

    /// How many events of a kind past [`MAX_KIND_LABELS`] were received.
    pub fn event_received_other(&self) -> u64 {
        self.events_received_other.load(Ordering::SeqCst)
    }

    /// How many events the event handler accepted.
    pub fn events_accepted(&self) -> u64 {
        self.events_accepted.load(Ordering::SeqCst)
    }

    /// How many events were rejected for `label`, one of [`REJECT_LABELS`].
    pub fn events_rejected(&self, label: &str) -> u64 {
        self.events_rejected[reject_index(label)].load(Ordering::SeqCst)
    }

    /// The live subscriptions, process-wide: the signed gauge.
    pub fn subscriptions_active(&self) -> i64 {
        self.subscriptions_active.load(Ordering::SeqCst)
    }

    /// How many EOSE samples were recorded.
    pub fn eose_count(&self) -> u64 {
        self.eose_count.load(Ordering::SeqCst)
    }

    /// The EOSE samples' sum, in seconds.
    pub fn eose_sum_seconds(&self) -> f64 {
        self.eose_sum_ms.load(Ordering::SeqCst) as f64 / 1000.0
    }

    /// The cumulative count of samples at or below one bucket boundary, or `_count` for
    /// `"+Inf"`. Any other `le` is a defect at the reader and traps.
    pub fn eose_bucket(&self, le: &str) -> u64 {
        if le == "+Inf" {
            return self.eose_count();
        }

        let index = EOSE_BUCKET_MS
            .iter()
            .position(|(_, label)| *label == le)
            .unwrap_or(EOSE_BUCKET_MS.len());

        assert!(
            index < EOSE_BUCKET_MS.len(),
            "`{le}` is not an EOSE bucket label"
        );

        self.eose_buckets[index].load(Ordering::SeqCst)
    }

    /// Counts one registered client: `Relay::run_connection`, after `Connection::accept`
    /// returned `Ok`, so a socket the cap, the attempt limiter or the upgrade refused never
    /// counts.
    pub fn connection_accepted(&self) {
        self.connections_total.fetch_add(1, Ordering::SeqCst);
    }

    /// Counts one received event against its kind, or the `other` overflow.
    pub fn event_received(&self, kind: u64) {
        let mut received = self
            .events_received
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(count) = received.get_mut(&kind) {
            *count += 1;
        } else if received.len() < MAX_KIND_LABELS {
            received.insert(kind, 1);
        } else {
            self.events_received_other.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Counts one event the event handler accepted.
    pub fn event_accepted(&self) {
        self.events_accepted.fetch_add(1, Ordering::SeqCst);
    }

    /// Counts one event the event handler rejected, against its message's reason.
    pub fn event_rejected(&self, message: &str) {
        self.events_rejected[reject_index(reject_reason(message))].fetch_add(1, Ordering::SeqCst);
    }

    /// Adds one to the live-subscription gauge: a `REQ` for an id that was not registered.
    pub fn subscription_added(&self) {
        self.subscriptions_active.fetch_add(1, Ordering::SeqCst);
    }

    /// Removes `count` from the live-subscription gauge: a `CLOSE`, or a socket close.
    pub fn subscriptions_removed(&self, count: i64) {
        self.subscriptions_active.fetch_sub(count, Ordering::SeqCst);
    }

    /// Records one EOSE sample: every bucket whose boundary is at or above `millis`, then the
    /// count and the sum.
    pub fn observe_eose_millis(&self, millis: u64) {
        for (index, (boundary, _)) in EOSE_BUCKET_MS.iter().enumerate() {
            if millis <= *boundary {
                self.eose_buckets[index].fetch_add(1, Ordering::SeqCst);

                #[cfg(test)]
                self.run_eose_observe_hook(index);
            }
        }

        self.eose_count.fetch_add(1, Ordering::SeqCst);
        self.eose_sum_ms.fetch_add(millis, Ordering::SeqCst);
    }

    /// Installs the test-only observation hook; see [`EoseObserveHook`].
    #[cfg(test)]
    fn set_eose_observe_hook(&self, hook: impl Fn(usize) + Send + Sync + 'static) {
        let mut installed = self
            .eose_observe_hook
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *installed = Some(Arc::new(hook));
    }

    #[cfg(test)]
    fn run_eose_observe_hook(&self, index: usize) {
        let hook = self
            .eose_observe_hook
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();

        if let Some(hook) = hook {
            hook(index);
        }
    }
}

/// The label an OK frame's rejection message belongs to: its text before the first `:` when
/// that prefix is one of [`REJECT_LABELS`], `expired` for the bare `event is expired`, and
/// `other` for anything unrecognised.
pub fn reject_reason(message: &str) -> &'static str {
    if message == "event is expired" {
        return "expired";
    }

    let prefix = message.split(':').next().unwrap_or_default();

    REJECT_LABELS
        .iter()
        .copied()
        .find(|label| *label == prefix)
        .unwrap_or("other")
}

/// A label value as a Prometheus exposition quotes it: `\` → `\\`, `"` → `\"`, newline →
/// `\n`.
pub fn escape_label_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());

    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            other => escaped.push(other),
        }
    }

    escaped
}

/// The exposition body, in Prometheus text format 0.0.4.
///
/// `connections_active` is `ConnectionCap::live_total()` read at scrape time; every other
/// number is the counters' own. The unlabeled families and the histogram always print, and a
/// labeled family prints only the values observed at least once — an absent series is
/// Prometheus's "no data", which is the honest rendering of "no rejection of this kind yet".
pub fn render(metrics: &RelayMetrics, connections_active: usize) -> String {
    let mut families: Vec<String> = Vec::with_capacity(7);

    let mut connections_active_family =
        family(CONNECTIONS_ACTIVE, CONNECTIONS_ACTIVE_HELP, "gauge");
    connections_active_family.push_str(&format!("{CONNECTIONS_ACTIVE} {connections_active}\n"));
    families.push(connections_active_family);

    let mut connections_total_family = family(CONNECTIONS_TOTAL, CONNECTIONS_TOTAL_HELP, "counter");
    connections_total_family.push_str(&format!(
        "{CONNECTIONS_TOTAL} {}\n",
        metrics.connections_total()
    ));
    families.push(connections_total_family);

    let mut received_family = family(EVENTS_RECEIVED_TOTAL, EVENTS_RECEIVED_TOTAL_HELP, "counter");
    {
        let received = metrics
            .events_received
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        for (kind, count) in received.iter() {
            received_family.push_str(&format!(
                "{EVENTS_RECEIVED_TOTAL}{{kind=\"{}\"}} {count}\n",
                escape_label_value(&kind.to_string())
            ));
        }
    }
    let received_other = metrics.event_received_other();
    if received_other > 0 {
        received_family.push_str(&format!(
            "{EVENTS_RECEIVED_TOTAL}{{kind=\"other\"}} {received_other}\n"
        ));
    }
    families.push(received_family);

    let mut accepted_family = family(EVENTS_ACCEPTED_TOTAL, EVENTS_ACCEPTED_TOTAL_HELP, "counter");
    accepted_family.push_str(&format!(
        "{EVENTS_ACCEPTED_TOTAL} {}\n",
        metrics.events_accepted()
    ));
    families.push(accepted_family);

    let mut rejected_family = family(EVENTS_REJECTED_TOTAL, EVENTS_REJECTED_TOTAL_HELP, "counter");
    for label in REJECT_LABELS {
        let count = metrics.events_rejected(label);

        if count > 0 {
            rejected_family.push_str(&format!(
                "{EVENTS_REJECTED_TOTAL}{{reason=\"{}\"}} {count}\n",
                escape_label_value(label)
            ));
        }
    }
    families.push(rejected_family);

    let mut subscriptions_active_family =
        family(SUBSCRIPTIONS_ACTIVE, SUBSCRIPTIONS_ACTIVE_HELP, "gauge");
    subscriptions_active_family.push_str(&format!(
        "{SUBSCRIPTIONS_ACTIVE} {}\n",
        metrics.subscriptions_active()
    ));
    families.push(subscriptions_active_family);

    // One snapshot for the whole block, so `+Inf` and `_count` are the same reading.
    let eose_count = metrics.eose_count();
    let eose_sum_seconds = metrics.eose_sum_seconds();

    // The buckets are read from the largest boundary down, each clamped to at least the
    // next-smaller one's value. `observe_eose_millis` moves the buckets, then the count and
    // the sum, one atomic at a time, so a render interleaved with an in-flight sample could
    // otherwise print a bucket above one that includes it — a cumulative series Prometheus
    // reads as a counter that fell.
    let mut eose_buckets = [0u64; EOSE_BUCKET_MS.len()];
    let mut floor = eose_count;
    for (index, (_, label)) in EOSE_BUCKET_MS.iter().enumerate().rev() {
        floor = metrics.eose_bucket(label).min(floor);
        eose_buckets[index] = floor;
    }

    let mut eose_family = family(
        EOSE_DURATION_SECONDS,
        EOSE_DURATION_SECONDS_HELP,
        "histogram",
    );
    for ((_, label), value) in EOSE_BUCKET_MS.iter().zip(eose_buckets) {
        eose_family.push_str(&format!(
            "{EOSE_DURATION_SECONDS}_bucket{{le=\"{}\"}} {value}\n",
            escape_label_value(label)
        ));
    }
    eose_family.push_str(&format!(
        "{EOSE_DURATION_SECONDS}_bucket{{le=\"+Inf\"}} {eose_count}\n"
    ));
    eose_family.push_str(&format!(
        "{EOSE_DURATION_SECONDS}_sum {:.3}\n",
        eose_sum_seconds
    ));
    eose_family.push_str(&format!("{EOSE_DURATION_SECONDS}_count {eose_count}\n"));
    families.push(eose_family);

    families.join("\n")
}

/// One family's `# HELP` and `# TYPE` lines, which every family carries whether or not it has
/// a sample to print.
fn family(name: &str, help: &str, kind: &str) -> String {
    format!("# HELP {name} {help}\n# TYPE {name} {kind}\n")
}

/// `label`'s index in [`REJECT_LABELS`], or a trap.
///
/// A label outside the constant is a defect at the reader, not a zero: answering `0` for
/// `"rate_limted"` would hide a misspelt series for the life of the process.
fn reject_index(label: &str) -> usize {
    let index = REJECT_LABELS
        .iter()
        .position(|candidate| *candidate == label)
        .unwrap_or(REJECT_LABELS.len());

    assert!(
        index < REJECT_LABELS.len(),
        "`{label}` is not one of REJECT_LABELS"
    );

    index
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// R5's zero-state body, byte for byte.
    const ZERO_STATE: &str = r#"# HELP nostream_connections_active Current number of active WebSocket connections
# TYPE nostream_connections_active gauge
nostream_connections_active 0

# HELP nostream_connections_total Total WebSocket connections since process start
# TYPE nostream_connections_total counter
nostream_connections_total 0

# HELP nostream_events_received_total Events received from clients
# TYPE nostream_events_received_total counter

# HELP nostream_events_accepted_total Events accepted by the event handler
# TYPE nostream_events_accepted_total counter
nostream_events_accepted_total 0

# HELP nostream_events_rejected_total Events rejected before storage
# TYPE nostream_events_rejected_total counter

# HELP nostream_subscriptions_active Current active REQ subscriptions
# TYPE nostream_subscriptions_active gauge
nostream_subscriptions_active 0

# HELP nostream_eose_duration_seconds Time from REQ received to EOSE admitted
# TYPE nostream_eose_duration_seconds histogram
nostream_eose_duration_seconds_bucket{le="0.01"} 0
nostream_eose_duration_seconds_bucket{le="0.05"} 0
nostream_eose_duration_seconds_bucket{le="0.1"} 0
nostream_eose_duration_seconds_bucket{le="0.5"} 0
nostream_eose_duration_seconds_bucket{le="1"} 0
nostream_eose_duration_seconds_bucket{le="5"} 0
nostream_eose_duration_seconds_bucket{le="+Inf"} 0
nostream_eose_duration_seconds_sum 0.000
nostream_eose_duration_seconds_count 0
"#;

    #[test]
    fn reject_reason_answers_the_closed_vocabulary() {
        assert_eq!(REJECT_LABELS.len(), 12);

        // One representative message per entry, in the constant's own order.
        let representatives = [
            ("invalid: event id does not match", "invalid"),
            ("blocked: pubkey not allowed", "blocked"),
            ("rejected: event already exists", "rejected"),
            ("rate-limited: slow down", "rate-limited"),
            ("pow: difficulty 1<2", "pow"),
            (
                "auth-required: authentication is required to publish events",
                "auth-required",
            ),
            ("restricted: pubkey not admitted", "restricted"),
            ("duplicate: event already exists", "duplicate"),
            ("error: unable to process event", "error"),
            ("info: welcome to the relay", "info"),
            ("event is expired", "expired"),
            ("something nobody named", "other"),
        ];

        let labels: Vec<&str> = representatives.iter().map(|(_, label)| *label).collect();
        assert_eq!(labels, REJECT_LABELS.to_vec());

        for (message, label) in representatives {
            assert_eq!(reject_reason(message), label, "{message}");
        }

        assert_eq!(reject_reason("invalid"), "invalid");
        assert_eq!(reject_reason(""), "other");
        assert_eq!(reject_reason("rate_limted: slow down"), "other");

        // A reader handed a label outside the constant traps rather than answering zero.
        let metrics = RelayMetrics::default();
        let trapped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            metrics.events_rejected("typo")
        }));
        assert!(trapped.is_err(), "a label outside REJECT_LABELS must panic");
    }

    #[test]
    fn escape_label_value_escapes_backslash_quote_and_newline() {
        assert_eq!(escape_label_value("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        assert_eq!(escape_label_value("plain"), "plain");
    }

    #[test]
    fn kinds_past_the_cap_count_under_other() {
        let metrics = RelayMetrics::default();

        for kind in 0..=MAX_KIND_LABELS as u64 {
            metrics.event_received(kind);
        }

        assert_eq!(metrics.events_received(0), 1);
        assert_eq!(metrics.events_received(MAX_KIND_LABELS as u64 - 1), 1);
        assert_eq!(metrics.events_received(MAX_KIND_LABELS as u64), 0);
        assert_eq!(metrics.event_received_other(), 1);

        // An already-tracked kind keeps counting past the cap.
        metrics.event_received(0);
        assert_eq!(metrics.events_received(0), 2);
        assert_eq!(metrics.event_received_other(), 1);

        // 1024 numeric series plus the overflow, in ascending order.
        let body = render(&metrics, 0);
        let series: Vec<&str> = body
            .lines()
            .filter(|line| line.starts_with("nostream_events_received_total{kind=\""))
            .collect();
        assert_eq!(series.len(), MAX_KIND_LABELS + 1);
        assert_eq!(
            series[MAX_KIND_LABELS],
            "nostream_events_received_total{kind=\"other\"} 1"
        );
        assert_eq!(series[0], "nostream_events_received_total{kind=\"0\"} 2");
    }

    #[test]
    fn the_zero_state_exposition_is_the_pinned_body() {
        assert_eq!(render(&RelayMetrics::default(), 0), ZERO_STATE);
    }

    /// A scrape can render between two bucket increments of one observation. The printed
    /// cumulative series must still rise with `le`, and must not invent a count: a 5 ms
    /// sample lands in `le="0.01"` and moves all six buckets, then `_count` and `_sum`.
    #[test]
    fn an_eose_scrape_torn_by_a_concurrent_observation_stays_monotone() {
        let metrics = std::sync::Arc::new(RelayMetrics::default());
        let torn = std::sync::Arc::new(std::sync::Mutex::new(None));

        // The hook renders after the first bucket moved and before the other five, which is
        // the interleaving that printed `le="0.01" 1` above `le="0.05" 0`.
        let observed = std::sync::Arc::downgrade(&metrics);
        let rendered = std::sync::Arc::clone(&torn);
        metrics.set_eose_observe_hook(move |index| {
            if index == 0 {
                let metrics = observed.upgrade().expect("the case holds the metrics");
                *rendered.lock().unwrap() = Some(render(&metrics, 0));
            }
        });

        metrics.observe_eose_millis(5);

        let body = torn
            .lock()
            .unwrap()
            .take()
            .expect("the hook rendered between two bucket increments");

        let buckets: Vec<u64> = body
            .lines()
            .filter_map(|line| line.strip_prefix("nostream_eose_duration_seconds_bucket{le=\""))
            .map(|rest| {
                rest.split_once("\"} ")
                    .expect("a bucket line ends in its value")
                    .1
                    .parse()
                    .expect("a bucket line's value is a number")
            })
            .collect();
        assert_eq!(buckets.len(), EOSE_BUCKET_MS.len() + 1);

        let (infinite, finite) = buckets.split_last().expect("the +Inf bucket prints");
        for pair in finite.windows(2) {
            assert!(
                pair[0] <= pair[1],
                "a cumulative bucket fell as `le` grew: {pair:?} in\n{body}"
            );
        }

        // `+Inf` is the snapshot's count, so no finite bucket may exceed it and `_count` must
        // agree with it.
        for value in finite {
            assert!(*value <= *infinite, "a bucket above +Inf in\n{body}");
        }
        let count: u64 = body
            .lines()
            .find_map(|line| line.strip_prefix("nostream_eose_duration_seconds_count "))
            .expect("the block prints _count")
            .parse()
            .expect("_count is a number");
        assert!(
            count >= *infinite,
            "_count {count} below +Inf {infinite} in\n{body}"
        );

        // The in-flight sample is not visible anywhere yet, so the torn snapshot is exactly
        // the zero-state block: nothing half-counted shows through and no count is invented.
        assert_eq!(body, ZERO_STATE, "a torn snapshot printed a half sample");

        // The interleaved render must not lose the sample: once the observation finishes, the
        // whole of it is counted.
        let completed = render(&metrics, 0);
        for (_, label) in EOSE_BUCKET_MS {
            let line = format!("nostream_eose_duration_seconds_bucket{{le=\"{label}\"}} 1");
            assert!(
                completed.lines().any(|candidate| candidate == line),
                "{line}"
            );
        }
        assert!(
            completed
                .lines()
                .any(|line| line == "nostream_eose_duration_seconds_bucket{le=\"+Inf\"} 1")
        );
        assert!(
            completed
                .lines()
                .any(|line| line == "nostream_eose_duration_seconds_sum 0.005")
        );
        assert!(
            completed
                .lines()
                .any(|line| line == "nostream_eose_duration_seconds_count 1")
        );
    }
}
