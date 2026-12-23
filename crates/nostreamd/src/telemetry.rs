//! Telemetry: a tracing subscriber, plus an OTLP span exporter behind the `otlp` feature (the
//! Phase-5 OTEL exporter; the tracing-otlp crate named in the old spec does not exist — the
//! deviation is recorded in `docs/rewrite/decisions/0001-runtime-and-telemetry.md`).
//!
//! The subscriber's writer is the caller's to choose, because one of the daemon's two modes
//! carries a protocol on stdout: the relay path logs there as it always has, and
//! `--mcp-stdio` logs to stderr so no log line can corrupt the JSON-RPC stream (R18). The
//! choice is made at initialisation, not bolted on afterwards — the subscriber is installed with
//! `try_init`, so a second one is a silent no-op that reports `Err`.
//!
//! Delivery is bounded and non-blocking: each event is buffered as one complete record through
//! its per-event writer and handed to a dedicated writer thread through a queue of at most
//! `LOG_QUEUE_CAPACITY` records, so a relay thread never waits on `stdout`/`stderr`. Records are
//! dropped when the queue is full or the destination blocks or errors; a write error drops that
//! record and later records are still attempted. Normal exit performs one bounded drain wait of
//! at most `LOG_FLUSH_TIMEOUT` ([`flush`]) so a drained destination receives the records queued
//! before the process exits.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use nostream_config::Settings;
use tracing::Level;
use tracing::Subscriber;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Registry;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::Layer;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::error::DaemonError;

/// Where the installed subscriber writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogWriter {
    /// The relay path's destination, where the daemon has always logged.
    Stdout,
    /// The stdio MCP mode's: stdout carries the protocol.
    Stderr,
}

/// The most formatted log records that may wait for the writer thread.
const LOG_QUEUE_CAPACITY: usize = 1024;

/// The longest normal process exit waits for queued records to reach the destination.
const LOG_FLUSH_TIMEOUT: Duration = Duration::from_millis(500);

/// The queue one bounded writer shares between emitters and its writer thread.
struct QueueState {
    records: VecDeque<Vec<u8>>,
    in_flight: bool,
    closed: bool,
    worker_done: bool,
}

impl QueueState {
    /// Records queued plus the one the writer thread is currently writing.
    fn pending(&self) -> usize {
        self.records.len() + usize::from(self.in_flight)
    }
}

struct Queue {
    state: Mutex<QueueState>,
    available: Condvar,
    drained: Condvar,
}

impl Queue {
    fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                records: VecDeque::new(),
                in_flight: false,
                closed: false,
                worker_done: false,
            }),
            available: Condvar::new(),
            drained: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Enqueues one complete record unless the queue is closed or already at capacity.
    fn push(&self, record: Vec<u8>) {
        let mut state = self.lock();
        if !state.closed && state.pending() < LOG_QUEUE_CAPACITY {
            state.records.push_back(record);
            self.available.notify_one();
        }
    }

    /// Writes queued records in order until the queue is closed and empty. Destination errors
    /// drop that record and leave the thread running for the next one.
    fn run<W: Write>(&self, destination: &mut W) {
        loop {
            let record = {
                let mut state = self.lock();
                loop {
                    if let Some(record) = state.records.pop_front() {
                        state.in_flight = true;
                        break record;
                    }
                    if state.closed {
                        state.worker_done = true;
                        self.drained.notify_all();
                        return;
                    }
                    state = self
                        .available
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            };
            let _ = destination.write_all(&record);
            let _ = destination.flush();
            let mut state = self.lock();
            state.in_flight = false;
        }
    }
}

/// The writer `init` installs: each event's writer enqueues one complete record, and one thread
/// owns the destination.
#[derive(Clone)]
struct BoundedWriter {
    queue: Arc<Queue>,
}

impl BoundedWriter {
    fn new() -> Self {
        Self {
            queue: Arc::new(Queue::new()),
        }
    }

    fn start<W>(&self, mut destination: W) -> io::Result<()>
    where
        W: Write + Send + 'static,
    {
        let worker = Arc::clone(&self.queue);
        thread::Builder::new()
            .name("telemetry-writer".to_owned())
            .spawn(move || worker.run(&mut destination))?;
        Ok(())
    }

    #[cfg(test)]
    fn spawn<W>(destination: W) -> io::Result<Self>
    where
        W: Write + Send + 'static,
    {
        let writer = Self::new();
        writer.start(destination)?;
        Ok(writer)
    }

    /// Closes the queue and waits for the writer thread to drain it, for at most `timeout`.
    fn flush_bounded(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut state = self.queue.lock();
        state.closed = true;
        self.queue.available.notify_all();
        while !state.worker_done {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, outcome) = self
                .queue
                .drained
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
            if outcome.timed_out() {
                break;
            }
        }
    }
}

/// One event's formatted bytes; the formatter writes it in fragments and it enters the queue
/// as one complete record when the per-event writer is dropped.
struct PendingRecord {
    queue: Arc<Queue>,
    bytes: Vec<u8>,
}

impl PendingRecord {
    fn new(queue: Arc<Queue>) -> Self {
        Self {
            queue,
            bytes: Vec::new(),
        }
    }
}

impl Write for PendingRecord {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for PendingRecord {
    fn drop(&mut self) {
        if !self.bytes.is_empty() {
            self.queue.push(std::mem::take(&mut self.bytes));
        }
    }
}

impl<'a> MakeWriter<'a> for BoundedWriter {
    type Writer = PendingRecord;

    fn make_writer(&'a self) -> Self::Writer {
        PendingRecord::new(Arc::clone(&self.queue))
    }
}

/// The writer installed by `init`, so `flush` can drain it before the process exits.
static ACTIVE_WRITER: OnceLock<BoundedWriter> = OnceLock::new();

/// Resolves the log filter: `--log-level` first, then `LOG_LEVEL`, then `RUST_LOG`, else
/// INFO. `EnvFilter::from_default_env` alone would read only `RUST_LOG` and default to
/// ERROR, which silences the daemon's own startup lines.
///
/// The rmcp cap is deliberately not baked in here: the operator's level keeps resolving
/// exactly as the flag, `LOG_LEVEL` and `RUST_LOG` say, and `init` chains `cap_rmcp` over
/// the result.
pub fn resolve_filter(cli_level: Option<&str>) -> EnvFilter {
    if let Some(level) = cli_level {
        return EnvFilter::try_new(level).unwrap_or_else(|_| EnvFilter::new("info"));
    }
    if let Some(filter) = std::env::var_os("LOG_LEVEL")
        .and_then(|value| value.into_string().ok())
        .and_then(|level| EnvFilter::try_new(level).ok())
    {
        return filter;
    }
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"))
}

/// The cap's answer for one event (ADR 0025, D20): enabled, unless the event is targeted at
/// `rmcp` and sits at DEBUG or TRACE — the two levels `rmcp` 3.11.0's serve loop logs the
/// whole request on (`tracing::debug!(%id, ?request, "received request")`,
/// `rmcp-3.11.0/src/service.rs:1628`), whose one Debug field carries a `settings_set` bot
/// token a filter cannot look inside. The whole event is dropped; nothing is rewritten.
fn cap_rmcp_event(target: &str, level: Level) -> bool {
    !(target.starts_with("rmcp") && matches!(level, Level::DEBUG | Level::TRACE))
}

/// Chains the rmcp cap onto `filter` (ADR 0025, D20): the returned filter enables an event
/// only when `filter` does **and** the event is not a capped `rmcp` DEBUG/TRACE line.
///
/// Both are global filters, layered under every emitting layer, never a per-layer
/// `.with_filter(..)` (#1426). A per-layer filter records each `enabled` answer in a
/// thread-local that only the next dispatched event clears, so a refused check that is never
/// followed by an event — sqlx's `log::log_enabled!(target: "sqlx::query", Debug)` after every
/// statement, through `try_init`'s `LogTracer` — left a stale `false` that dropped the next
/// INFO line on the thread, whose callsite interest was cached and skipped `enabled`. The
/// per-layer `And` also lost `filter`'s max-level hint, the `FilterFn` having none, which
/// raised `log`'s max level to TRACE and let those checks reach the subscriber at all; the cap
/// now carries `filter`'s hint.
///
/// The cap is a predicate, not an `rmcp=info` directive, and that is the decision, not a
/// style: `EnvFilter` resolves directives by longest-prefix specificity, so an operator's
/// `RUST_LOG=rmcp::service=debug` outranks `rmcp=info` and re-enables the leaking module.
/// A predicate keys on the event's own target and level, which no directive specificity
/// can outrank. It is unconditional — whatever the resolved level — and never changes any
/// other target's level: events below INFO keep their resolved enablement everywhere but
/// `rmcp`, where DEBUG and TRACE are gone.
pub fn cap_rmcp<S>(filter: EnvFilter) -> impl Layer<S> + Send + Sync
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    // The cap only ever narrows `filter`, so `filter`'s hint is the composition's: a hintless
    // `FilterFn` would make it `None`, which `try_init` reads as TRACE for `log` too.
    let hint = Layer::<S>::max_level_hint(&filter).unwrap_or(LevelFilter::TRACE);
    let cap = filter_fn(|metadata| cap_rmcp_event(metadata.target(), *metadata.level()))
        .with_max_level_hint(hint);
    filter.and_then(cap)
}

/// Installs the global subscriber from the settings, writing where `writer` says.
///
/// Both `LogWriter` arms pass the process's std handle through [`BoundedWriter`], so emitting
/// threads only enqueue complete formatted records: a full queue or a blocked or erroring
/// destination drops lines instead of stalling the relay. [`flush`] performs the bounded
/// normal-exit drain.
/// The resolved `filter` is capped at INFO for the `rmcp` target here — after
/// `resolve_filter` has picked flag/`LOG_LEVEL`/`RUST_LOG`/default — so the SDK's
/// request-argument DEBUG lines never reach the writer whatever raised the level.
/// The OTLP endpoint comes from `OTEL_EXPORTER_OTLP_ENDPOINT` (the OTEL SDK convention), not
/// from a settings field: the capture's settings carry no telemetry section.
pub fn init(settings: &Settings, filter: EnvFilter, writer: LogWriter) -> Result<(), DaemonError> {
    let _ = settings;
    #[cfg(feature = "otlp")]
    {
        if std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").is_ok() {
            // The exporter wiring lands with Phase 5; the feature gate and the env convention
            // are what Phase 1 pins.
            return init_otlp();
        }
    }
    let bounded = BoundedWriter::new();
    subscriber(filter, bounded.clone())
        .try_init()
        .map_err(|error| DaemonError::Setup(format!("telemetry: {error}")))?;
    match writer {
        LogWriter::Stdout => bounded.start(std::io::stdout()),
        LogWriter::Stderr => bounded.start(std::io::stderr()),
    }
    .map_err(|error| DaemonError::Setup(format!("telemetry writer: {error}")))?;
    let _ = ACTIVE_WRITER.set(bounded);
    Ok(())
}

/// Drains queued records for at most `LOG_FLUSH_TIMEOUT` before the process exits.
///
/// It closes the active queue to later records first, so it belongs at normal process exit.
/// It is a no-op when `init` never installed a writer (`--check` and startup refusals), and
/// returns within the bound even when the destination blocks.
pub fn flush() {
    if let Some(writer) = ACTIVE_WRITER.get() {
        writer.flush_bounded(LOG_FLUSH_TIMEOUT);
    }
}

/// The subscriber `init` installs, writing to `writer`: the fmt layer over `filter` with the
/// rmcp cap chained on, both global. Public so a test can install the same layer composition
/// over its own `MakeWriter`.
pub fn subscriber<W>(filter: EnvFilter, writer: W) -> impl Subscriber + Send + Sync + 'static
where
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    Registry::default().with(cap_rmcp(filter)).with(
        tracing_subscriber::fmt::layer()
            .with_target(false)
            .with_writer(writer),
    )
}

#[cfg(feature = "otlp")]
fn init_otlp() -> Result<(), DaemonError> {
    Err(DaemonError::NotImplemented {
        module: "nostreamd::telemetry::init_otlp",
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter;
    use tracing_subscriber::prelude::*;
    use tracing_subscriber::{EnvFilter, Registry};

    use super::cap_rmcp;
    use super::cap_rmcp_event;

    /// The captured log, the same sink `services_wiring.rs` composes: a `MakeWriter` that
    /// appends into a shared buffer, so the filter's decisions show up as lines present or
    /// absent rather than as type-level answers.
    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Buffer {
        type Writer = Buffer;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    fn captured(buffer: &Buffer) -> String {
        String::from_utf8(
            buffer
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        )
        .unwrap_or_default()
    }

    /// The predicate itself: `rmcp` at DEBUG and TRACE is capped, `rmcp` at INFO is not,
    /// and no other target is touched at any level (ADR 0025, D20). `true` means enabled.
    #[test]
    fn the_cap_drops_rmcp_debug_and_trace_and_nothing_else() {
        assert!(
            !cap_rmcp_event("rmcp::service", tracing::Level::DEBUG),
            "rmcp DEBUG is capped"
        );
        assert!(
            !cap_rmcp_event("rmcp", tracing::Level::TRACE),
            "rmcp TRACE is capped"
        );
        assert!(
            cap_rmcp_event("rmcp::service", tracing::Level::INFO),
            "rmcp INFO still renders"
        );
        assert!(
            cap_rmcp_event("nostream_relay::connection", tracing::Level::DEBUG),
            "the relay's own DEBUG is untouched"
        );
        assert!(
            cap_rmcp_event("nostream_relay::connection", tracing::Level::TRACE),
            "the relay's own TRACE is untouched"
        );
    }

    /// The cap pins the leak's own surface: whatever raised `rmcp` to DEBUG — a global
    /// `debug`, an explicit `rmcp=debug`, or a more specific `rmcp::service=debug` that
    /// directive specificity would rank above an `rmcp=info` directive — the event is
    /// dropped, and only there: the relay's DEBUG still renders, and `rmcp` INFO still
    /// renders (ADR 0025, D20).
    #[test]
    fn cap_rmcp_drops_rmcp_debug_while_other_targets_keep_their_level() {
        for directive in ["debug", "rmcp=debug", "rmcp::service=debug"] {
            let buffer = Buffer::default();
            let subscriber = Registry::default()
                .with(cap_rmcp(EnvFilter::new(directive)))
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_writer(buffer.clone())
                        .with_ansi(false),
                );
            let _guard = tracing::subscriber::set_default(subscriber);

            tracing::debug!(target: "nostream_relay::connection", "relay debug line");
            tracing::debug!(target: "rmcp::service", "rmcp debug line");
            tracing::info!(target: "rmcp::service", "rmcp info line");

            let log = captured(&buffer);
            assert!(
                !log.contains("rmcp debug line"),
                "RUST_LOG={directive}: rmcp DEBUG is dropped: {log}"
            );
            assert!(
                log.contains("rmcp info line"),
                "RUST_LOG={directive}: rmcp INFO still renders: {log}"
            );
            if directive == "debug" {
                assert!(
                    log.contains("relay debug line"),
                    "RUST_LOG={directive}: the relay's own DEBUG is untouched: {log}"
                );
            }
        }
    }
}

#[cfg(test)]
mod bounded_writer {
    use std::io::{self, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use tracing_subscriber::fmt::MakeWriter;

    use super::{BoundedWriter, LOG_FLUSH_TIMEOUT, LOG_QUEUE_CAPACITY};

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit(writer: &BoundedWriter, bytes: &[u8]) -> io::Result<()> {
        let mut event = writer.make_writer();
        event.write_all(bytes)
    }

    #[derive(Default)]
    struct GateState {
        entered: bool,
        open: bool,
    }

    #[derive(Default)]
    struct Gate {
        state: Mutex<GateState>,
        changed: Condvar,
    }

    impl Gate {
        fn enter_and_wait(&self) {
            let mut state = lock(&self.state);
            state.entered = true;
            self.changed.notify_all();
            while !state.open {
                state = self
                    .changed
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }

        fn wait_until_entered(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            let mut state = lock(&self.state);
            while !state.entered {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let (next, outcome) = self
                    .changed
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state = next;
                if outcome.timed_out() {
                    return state.entered;
                }
            }
            true
        }

        fn open(&self) {
            lock(&self.state).open = true;
            self.changed.notify_all();
        }
    }

    struct GatedSink {
        gate: Arc<Gate>,
        written: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    impl Write for GatedSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.gate.enter_and_wait();
            lock(&self.written).push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct FailingOnceSink {
        attempts: Arc<AtomicUsize>,
        written: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for FailingOnceSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"));
            }
            lock(&self.written).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct RecordingSink {
        written: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for RecordingSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            lock(&self.written).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn blocked_sink_does_not_block_emission_and_drops_excess() -> io::Result<()> {
        let gate = Arc::new(Gate::default());
        let written = Arc::new(Mutex::new(Vec::new()));
        let writer = BoundedWriter::spawn(GatedSink {
            gate: Arc::clone(&gate),
            written: Arc::clone(&written),
        })?;

        let emitted = LOG_QUEUE_CAPACITY + 512;
        let start = Instant::now();
        for index in 0..emitted {
            emit(&writer, format!("line {index}\n").as_bytes())?;
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "emission blocked for {elapsed:?} against an undrained sink"
        );

        gate.open();
        writer.flush_bounded(Duration::from_secs(2));
        let received = lock(&written).len();
        assert!(received > 0, "the writer thread reached the sink");
        assert!(received <= LOG_QUEUE_CAPACITY, "{received} records arrived");
        assert!(
            received < emitted,
            "excess records were dropped: {received} of {emitted}"
        );
        Ok(())
    }

    #[test]
    fn broken_pipe_once_is_ignored_and_later_records_are_attempted() -> io::Result<()> {
        let attempts = Arc::new(AtomicUsize::new(0));
        let written = Arc::new(Mutex::new(Vec::new()));
        let writer = BoundedWriter::spawn(FailingOnceSink {
            attempts: Arc::clone(&attempts),
            written: Arc::clone(&written),
        })?;

        emit(&writer, b"first\n")?;
        emit(&writer, b"second\n")?;
        writer.flush_bounded(Duration::from_secs(2));

        assert_eq!(
            attempts.load(Ordering::SeqCst),
            2,
            "both records were attempted"
        );
        let text = String::from_utf8_lossy(&lock(&written)).into_owned();
        assert_eq!(text, "second\n", "the record after the error was written");
        Ok(())
    }

    #[test]
    fn drained_sink_receives_records_in_order_after_flush() -> io::Result<()> {
        let written = Arc::new(Mutex::new(Vec::new()));
        let writer = BoundedWriter::spawn(RecordingSink {
            written: Arc::clone(&written),
        })?;

        for index in 0..32 {
            emit(&writer, format!("line {index}\n").as_bytes())?;
        }
        writer.flush_bounded(Duration::from_secs(2));

        let text = String::from_utf8_lossy(&lock(&written)).into_owned();
        let expected: String = (0..32).map(|index| format!("line {index}\n")).collect();
        assert_eq!(text, expected, "records arrived in emission order");
        Ok(())
    }

    #[test]
    fn flush_returns_within_the_bound_against_a_blocked_sink() -> io::Result<()> {
        let gate = Arc::new(Gate::default());
        let written = Arc::new(Mutex::new(Vec::new()));
        let writer = BoundedWriter::spawn(GatedSink {
            gate: Arc::clone(&gate),
            written: Arc::clone(&written),
        })?;

        emit(&writer, b"blocked\n")?;
        assert!(
            gate.wait_until_entered(Duration::from_secs(2)),
            "the writer thread reached the blocked sink"
        );
        let start = Instant::now();
        writer.flush_bounded(LOG_FLUSH_TIMEOUT);
        let elapsed = start.elapsed();
        assert!(
            elapsed >= LOG_FLUSH_TIMEOUT && elapsed < Duration::from_secs(2),
            "flush returned after {elapsed:?}"
        );
        gate.open();
        Ok(())
    }

    #[test]
    fn one_event_is_enqueued_as_one_record_however_many_fragments_the_formatter_writes()
    -> io::Result<()> {
        let gate = Arc::new(Gate::default());
        gate.open();
        let written = Arc::new(Mutex::new(Vec::new()));
        let writer = BoundedWriter::spawn(GatedSink {
            gate: Arc::clone(&gate),
            written: Arc::clone(&written),
        })?;

        let mut event = writer.make_writer();
        event.write_all(b"2026-12-23T")?;
        event.write_all(b" INFO ")?;
        event.write_all(b"relay line")?;
        event.write_all(b"\n")?;
        drop(event);
        writer.flush_bounded(Duration::from_secs(2));

        let records = lock(&written);
        assert_eq!(records.len(), 1, "one event is one record");
        assert_eq!(
            String::from_utf8_lossy(&records[0]),
            "2026-12-23T INFO relay line\n"
        );
        Ok(())
    }

    #[test]
    fn fragmented_events_fill_whole_queue_slots_and_drop_whole_lines() -> io::Result<()> {
        let gate = Arc::new(Gate::default());
        let written = Arc::new(Mutex::new(Vec::new()));
        let writer = BoundedWriter::spawn(GatedSink {
            gate: Arc::clone(&gate),
            written: Arc::clone(&written),
        })?;

        let emitted = LOG_QUEUE_CAPACITY + 3;
        for index in 0..emitted {
            let mut event = writer.make_writer();
            event.write_all(format!("line {index} ").as_bytes())?;
            event.write_all(b"tail\n")?;
        }
        gate.open();
        writer.flush_bounded(Duration::from_secs(2));

        let records = lock(&written);
        assert_eq!(
            records.len(),
            LOG_QUEUE_CAPACITY,
            "fragments must not consume queue slots"
        );
        assert!(records.len() < emitted, "excess whole records were dropped");
        assert!(
            records.iter().all(|record| {
                let text = String::from_utf8_lossy(record);
                text.starts_with("line ") && text.ends_with(" tail\n")
            }),
            "every queued record is a whole line"
        );
        Ok(())
    }
}
