# ADR 0024: `FRAME_QUEUE_BYTES` is one definition, in `nostream-config`

- **Status:** accepted (job 057, issue #1049)
- **Deciders:** the rewrite team, on the issue's scope and this job's spec
- **Date:** 2026-12-06

## Context

`MAX_CONNECTIONS_PER_IP` (ADR 0009) is derived by division:
`MAX_FRAME_MEMORY_BUDGET_BYTES / FRAME_QUEUE_BYTES` — the sockets whose full per-socket
queues exactly exhaust the budget. The divisor, 8 MiB, is also the relay's
`RelayConfig::frame_queue_bytes` default (`crates/nostream-relay/src/relay.rs`). Until this
record, it existed twice: a private `const` in `nostream-config`
(`crates/nostream-config/src/validate.rs:27`) and a `usize` literal in the relay's
`Default` impl. The dependency edge runs relay → config, so the config crate cannot name
the relay's value, and the copy was the price of the derivation. ADR 0009's "What this does
not decide" (docs/rewrite/decisions/0009-settings-ceiling.md:211-214) left the fork open:
no test asserted 8 388 608 anywhere, so nothing caught the two drifting.

The fork this record closes: move the constant down (one definition, the relay reads it),
or parameterise (a `frameQueueBytes` settings key, the ceiling a function of the configured
size).

## Decisions

### D1 — One definition, in `nostream-config`

`pub const FRAME_QUEUE_BYTES: u64 = 8 * 1024 * 1024;` in
`crates/nostream-config/src/validate.rs`. The home is the crate that divides by it: the cap
ceiling derivation `MAX_CONNECTIONS_PER_IP = MAX_FRAME_MEMORY_BUDGET_BYTES /
FRAME_QUEUE_BYTES` stays a compile-time constant beside its inputs, and `nostream-relay` —
which already depends on `nostream-config` (`crates/nostream-relay/Cargo.toml`) — reads it
across the existing edge. No new crate, no new edge, no cycle: the rejected alternative of
a home in `nostream-core` is a second convention, since `nostream-core` owns domain
vocabulary, not transport policy.

### D2 — The relay default reads it

`RelayConfig::default().frame_queue_bytes` is
`nostream_config::validate::FRAME_QUEUE_BYTES as usize`, replacing the private literal.
No settings key, no `Settings` field, no `default-settings.yaml` entry: the default stays
compile-time, exactly as before. A single-definition test
(`crates/nostream-relay/tests/config_defaults.rs::the_frame_queue_bytes_default_reads_the_shared_constant`)
asserts the two agree, so a copy that diverges from the constant — drift, one side edited
without the other — fails the suite. An equal literal passes: no assertion can distinguish
it from the read, which is why D1 (one definition) rather than the test is the guard
against re-duplication.

### D3 — Parameterisation is rejected

A `frameQueueBytes` settings key would need a `Settings` field, a
`resources/default-settings.yaml` entry, and — for the cap ceiling to move with the
configured size — a validator that reads the candidate document's own `frameQueueBytes`
leaf while validating the same document's `maxConnectionsPerIp`. That is a self-reference
no rule in `validate_document` performs today (each rule reads only its own leaf), and the
shape walk's unknown-key rejection would otherwise refuse the key. The whole-document
discard rule would also turn a bad frame size into a silent defaults substitution rather
than a named issue. One constant, not a knob.

### D4 — What breaks when a second frame size appears

Editing the one const moves both ceilings together: the cap is a division, so
`MAX_CONNECTIONS_PER_IP` tracks the new frame size, and the whole-issue-vector tests
(`crates/nostream-config/tests/validator.rs`) refuse the drift because they pin the
message literals to the derived values. A genuinely second frame size — one socket class
at 8 MiB and another at a different bound — is not a value edit; it needs its own settings
key, its own validator reading both leaves, and its own ADR superseding this one.

## Consequences

- The doc comment on the const names the shared home rather than justifying a copy; the
  `shortcut:` marker ADR 0009 recorded for the repetition is resolved by this record.
- ADR 0009's fork bullet now points here.
- The relay's comment at the default cites this record for the read-across.
