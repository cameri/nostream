//! Telemetry: a tracing subscriber, plus an OTLP span exporter behind the `otlp` feature (the
//! Phase-5 OTEL exporter; the tracing-otlp crate named in the old spec does not exist — the
//! deviation is recorded in `docs/rewrite/decisions/0001-runtime-and-telemetry.md`).
//!
//! The subscriber's writer is the caller's to choose, because one of the daemon's two modes
//! carries a protocol on stdout: the relay path logs there as it always has, and
//! `--mcp-stdio` logs to stderr so no log line can corrupt the JSON-RPC stream (R18). The
//! choice is made at initialisation, not bolted on afterwards — the subscriber is installed with
//! `try_init`, so a second one is a silent no-op that reports `Err`.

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
    match writer {
        LogWriter::Stdout => subscriber(filter, std::io::stdout).try_init(),
        LogWriter::Stderr => subscriber(filter, std::io::stderr).try_init(),
    }
    .map_err(|error| DaemonError::Setup(format!("telemetry: {error}")))
}

/// The subscriber `init` installs, writing to `writer`: the fmt layer over `filter` with the
/// rmcp cap chained on, both global. Public so a test can install exactly what the daemon
/// installs.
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
