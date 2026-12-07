//! A log line the filter enables reaches the writer, whatever was asked before it (#1426).
//!
//! | case | Rust test |
//! |---|---|
//! | the installed subscriber keeps INFO as its max level, for `tracing` and for `log` | `a_line_after_a_disabled_log_check_is_delivered` |
//! | a `log` check on a target the filter refuses answers `false` | `a_line_after_a_disabled_log_check_is_delivered` |
//! | an INFO line right after a filter-disabled `log` check is delivered, on 16 threads at once | `a_line_after_a_disabled_log_check_is_delivered` |
//!
//! The daemon lost `the acceptor is listening` on Postgres: sqlx asks
//! `log::log_enabled!(target: "sqlx::query", Debug)` after every statement, `try_init`'s
//! `LogTracer` turns that into a `Subscriber::enabled` call the filter answers `false`, and a
//! per-layer filter records that answer in a thread-local that only the next dispatched event
//! clears. The next INFO line on the same thread, whose callsite interest is cached as
//! `always`, skips `enabled` and read the stale answer, so it was dropped.
//!
//! The test installs the global subscriber, so it is the only test in this binary.
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write;
use std::sync::{Arc, Barrier, Mutex};

use nostreamd::telemetry;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::util::SubscriberInitExt as _;

/// The captured log: a `MakeWriter` that appends into a shared buffer.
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

const THREADS: usize = 16;
const ROUNDS: usize = 50;

#[test]
fn a_line_after_a_disabled_log_check_is_delivered() {
    let buffer = Buffer::default();
    // `sqlx=warn` makes the filter refuse a level the `log` facade lets through, so the
    // disabled answer reaches the subscriber whatever its max-level hint says.
    telemetry::subscriber(EnvFilter::new("info,sqlx=warn"), buffer.clone())
        .try_init()
        .expect("the only subscriber this process installs");

    assert_eq!(
        LevelFilter::current(),
        LevelFilter::INFO,
        "the rmcp cap keeps the resolved level as the max-level hint"
    );
    assert_eq!(
        log::max_level(),
        log::LevelFilter::Info,
        "LogTracer forwards no `log` record the filter would refuse by level"
    );
    assert!(
        !log::log_enabled!(target: "sqlx::query", log::Level::Info),
        "a `log` check answers what the filter says for its target"
    );

    // Every worker rendezvous before each round, so the INFO callsite below is registered for the
    // first time while the others are at the same point: without that, one worker could run all
    // `ROUNDS` before another started and the registration would never be concurrent.
    let start = Arc::new(Barrier::new(THREADS));
    let threads: Vec<_> = (0..THREADS)
        .map(|thread| {
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                for round in 0..ROUNDS {
                    start.wait();
                    // sqlx's `QueryLogger::finish`, after every statement.
                    let _ = log::log_enabled!(target: "sqlx::query", log::Level::Debug);
                    let _ = log::log_enabled!(target: "sqlx::query", log::Level::Info);
                    tracing::info!(thread, round, "a line after a disabled check");
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("the logging thread finished");
    }

    let log = String::from_utf8(
        buffer
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone(),
    )
    .expect("utf-8");
    let delivered = log.matches("a line after a disabled check").count();
    assert_eq!(
        delivered,
        THREADS * ROUNDS,
        "every INFO line is delivered: {delivered} of {}",
        THREADS * ROUNDS
    );
}
