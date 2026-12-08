//! The daemon's settings gate: the capture's fallback rule, applied once.
//!
//! A user configuration that cannot be read or does not validate never aborts the process:
//! `nostream_config::load` substitutes the shipped defaults and reports the findings. The
//! serve path logs every finding and continues on the defaults, with one exception: when the
//! rejected document selected an event store the substitution would override, the gate
//! refuses to start (exit 2, ADR 0022) before any store is opened. `--check` reports the
//! findings as fatal (exit 2) whether or not a selection was discarded, because its whole job
//! is to report them.
//!
//! This module is also the workspace's one library-position writer to stdout/stderr *outside
//! the `tracing` subscriber*: every other write a library crate makes goes through `tracing`
//! and `telemetry::init`'s `tracing_subscriber::fmt()` layer (whose writer the mode chooses —
//! stdout for the relay path, stderr for `--mcp-stdio` — and whose output the `EnvFilter`
//! governs). These writes bypass that filter, so the rule that
//! keeps them honest is worth stating: output belongs to a process's entry point, and a
//! library that writes to a stream the caller does not drain can block it — a per-record
//! write stalls a whole subscription behind a full pipe. These writes are the operator report
//! of a single settings check, reached once from `run` before the relay exists, every one of
//! them newline-terminated (so each flushes per write). Nothing added here may run per
//! request, per message or per streamed record.

use nostream_config::{DiscardedStoreSelection, LoadOutcome};
use nostream_core::EventStoreBackend;
use nostream_storage::error::EscapedStr;
use nostream_storage::event_store::configured_backend;

use crate::error::DaemonError;

/// Applies the gate to one load outcome: report the findings, decide whether they are fatal.
pub fn apply_settings_gate(outcome: &LoadOutcome, check: bool) -> Result<(), DaemonError> {
    if outcome.issues.is_empty() {
        if check {
            println!("settings valid: 0 issues");
        }
        return Ok(());
    }

    for issue in &outcome.issues {
        // An unknown key reaches `Issue`'s path verbatim, so the whole rendering is escaped:
        // a newline in a key name must not forge a line here.
        eprintln!("{}", EscapedStr(&issue.to_string()));
    }
    if check {
        return Err(DaemonError::InvalidSettings {
            count: outcome.issues.len(),
        });
    }
    if let Some(selection) = &outcome.discarded_store_selection {
        let backend = configured_backend(&outcome.settings);
        if !keeps_backend(selection, backend) {
            // The path and value are operator-controlled: escaped, the refusal is one line.
            match &selection.value {
                Some(value) => eprintln!(
                    "nostreamd: refusing to start: the rejected settings document sets {}={}; the shipped defaults would serve {backend}",
                    EscapedStr(&selection.path),
                    EscapedStr(value)
                ),
                None => eprintln!(
                    "nostreamd: refusing to start: the rejected settings document sets {}; the shipped defaults would serve {backend}",
                    EscapedStr(&selection.path)
                ),
            }
            return Err(DaemonError::InvalidSettings {
                count: outcome.issues.len(),
            });
        }
    }
    eprintln!(
        "nostreamd: continuing on the shipped defaults ({} issue(s) in the user settings)",
        outcome.issues.len()
    );
    Ok(())
}

/// Whether the substitution keeps the store backend the discarded document selected.
///
/// Only an explicit `eventStore.backend` naming the backend that will serve can continue; a
/// refused subtree, a value outside the accepted spellings and a different backend all refuse.
fn keeps_backend(selection: &DiscardedStoreSelection, backend: EventStoreBackend) -> bool {
    selection.path == "eventStore.backend"
        && selection
            .value
            .as_deref()
            .and_then(EventStoreBackend::parse)
            == Some(backend)
}
