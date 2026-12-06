# ADR 0025: MCP debug log redaction drops `rmcp` DEBUG events

- **Status:** accepted (job 058, issue #1194)
- **Deciders:** the operator (Cameri), on the drop-vs-redact fork; the rewrite team, on this
  job's spec
- **Date:** 2026-12-06

## Context

`rmcp` 3.11.0 logs every inbound request verbatim at DEBUG:
`rmcp-3.11.0/src/service.rs:1628` — `tracing::debug!(%id, ?request, "received request")`. For a
`tools/call` of `settings_set`, the `request` field's Debug value renders
`CallToolRequestParams.arguments`, which carries the notification target's `botToken` in the
clear. In `--mcp-stdio` mode the log goes to stderr (`telemetry.rs`, `LogWriter::Stderr`), and
stderr is exactly where the operator reads the log — so `--log-level debug` puts a bot token
into the operator's own log stream. The same is reachable without the flag: a user-set
`RUST_LOG=rmcp=debug` or `RUST_LOG=rmcp::service=debug` reaches the event through
`resolve_filter`'s `try_from_default_env` arm. The default level is INFO and no MCP caller can
raise it, so the leak is reachable only through the operator's own flag or environment — which
is why it is a leak and not an attack surface. Found by job 033's security lens at `7a1cde0e`.

The settings-redaction vocabulary (`nostream-config`'s `redaction.rs`) fixes settings *values*
— responses and the settings file — and is deliberately not reused here: it never saw log
events.

## Decisions

### D20 — The fix drops the event, it does not redact the field

The operator chose **drop**, on this rationale:

> a redacting Layer must rewrite the Debug formatting of an upstream Request value whose
> shape we do not own, so it fails open the day rmcp renames a field — and the leak is the
> thing this issue is about — while a filter that drops the event fails closed

A `tracing_subscriber::filter::FilterFn` receives only `&Metadata` — target, level, field
*names* (`id`, `request`) — never field values, so it cannot look inside the `request` field's
Debug string; the only thing it can do is drop the whole event, which is exactly the chosen
shape. A `Layer`/formatter that string-surgeries the Debug value could keep the line, but it
would couple this fix to `rmcp`'s internal field shape (fail-open on a rename), and a dropped
line carries nothing.

### D20 (continued) — The cap is a predicate, not a directive

`telemetry::init` passes the resolved filter through one named helper,
`telemetry::cap_rmcp(filter: EnvFilter)`, which chains a `FilterFn` returning `false` for any
event whose target starts with `rmcp` at DEBUG or TRACE, and feeds the result to
`.with_filter(...)`. `resolve_filter` keeps resolving the operator's level untouched — the cap
is applied after the level is resolved, not baked into it.

An `rmcp=info` directive alone would be insufficient: `tracing_subscriber` resolves directives
by longest-prefix specificity, so a user's `RUST_LOG=rmcp::service=debug` outranks `rmcp=info`
and re-enables the leaking module — the same fail-open the operator rejected. A predicate keys
on the event's own target and level, which no directive specificity can outrank. The cap is
therefore unconditional: whatever the resolved level (flag, `LOG_LEVEL` or `RUST_LOG`), `rmcp`
DEBUG/TRACE never reaches the writer, and no other target's level changes —
`nostream_relay::connection` at DEBUG is untouched, and `rmcp` INFO still renders.

## Consequences

- With `--log-level debug`, `RUST_LOG=rmcp=debug`, or `RUST_LOG=rmcp::service=debug`, a
  `settings_set` carrying a `botToken` writes no token to stderr — the `received request` DEBUG
  line is dropped before the writer. The `mcp server on stdio` INFO banner and every non-rmcp
  DEBUG line render unchanged.
- **Known loss:** `rmcp` protocol diagnostics at DEBUG are gone — the operator debugging the
  MCP session itself sees nothing from the SDK below INFO. The relay's own DEBUG remains.
- In relay mode the cap is a no-op (rmcp never runs there), so one filter path serves both
  modes.
- A future `rmcp` bump that changes `service.rs:1628`'s shape is visible in the lockfile diff,
  and the spawn test (`nostreamd/tests/mcp_stdio.rs`,
  `a_debug_log_never_leaks_a_settings_token`) re-proves the invariant over the real binary.
- **Every emitting layer must carry the cap.** `telemetry::init` applies `cap_rmcp` per layer —
  `.with(layer.with_filter(cap_rmcp(filter)))` — so the predicate protects the fmt layer only.
  `init` returns early into `init_otlp()` when the `otlp` feature is on and
  `OTEL_EXPORTER_OTLP_ENDPOINT` is set, and `init_otlp` is `NotImplemented` today, so nothing
  leaks now — but the day Phase 5 wires it, a layer added beside the fmt one without the same
  `.with_filter(cap_rmcp(..))` re-arms the leak to a remote collector.
