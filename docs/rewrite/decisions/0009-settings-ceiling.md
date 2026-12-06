# ADR 0009: The validator owns both ends of the two bounds (job 022)

- **Status:** accepted (job 022, Phase 2)
- **Deciders:** the rewrite team, on the operator's decisions on #998 and the evidence in job 022's recon and spec
- **Date:** 2026-11-03

## Context

#996 put the floor of both runtime bounds in the settings validator; the ceiling stayed in
`nostream-relay`, where `MAX_SETTING_BOUND`, `in_range`, `BoundRefusal`, `refused_bounds`,
`bound_refusal`, `refusal_message` and a start-up `warn!` all lived. The asymmetry was measurable at
the two doors, and job 022's recon measured it:

```
nostreamd --check, both keys 1099511627776   → exit 0, stdout "settings valid: 0 issues", stderr empty
nostreamd --check, both keys 1099511627777   → exit 0, stdout "settings valid: 0 issues",
                                               stderr the two "above the 1099511627776 a bound accepts" lines
nostream-cli config validate, both 1099511627777
    → exit 0, one line "settings valid: 0 issues; network.frameMemoryBudgetBytes: above the …;
      limits.connection.maxConnectionsPerIp: above the …"
```

**The refusal was not silent. The verdict was wrong.** Both doors printed the value they would
ignore, and neither counted it, changed its exit code or changed its verdict. So the defect this
job fixes is three things at once — the count, the exit code and the door — and a change that only
made the sentence louder would have fixed the part that already worked.

**What the two documents mean differs by 4096×, not 4000×.** 1 TiB is 1 099 511 627 776 bytes and
the compiled default is 268 435 456, so the documents `--check` blessed with one verdict differ by
2^40 / 2^28 = 4096. For the cap the ratio is 17 179 869 184 (2^40 / 64), and the two prose surfaces
that described that ceiling got its magnitude wrong in both directions — one counted sockets in
millions, the other in multiples of a deployment. 1 099 511 627 776 is 1.09 **trillion**, in either
unit.

**Why one bad number takes the whole file.** `load` validates the merged document and, on any issue
at all, substitutes the shipped defaults for the whole document and sets `used_defaults`:
"    if !issues.is_empty() {"
(`crates/nostream-config/src/load.rs:419`) returns the substitution at
`crates/nostream-config/src/load.rs:419-425`. An `Issue` therefore does not drop one key; it
discards the operator's file. That is the cost every rule in this validator already pays, and it is
the reason each message has to be self-sufficient.

## What "not used" means at both ends

**A value the relay does not use is a value the operator must be told about.** Applied to these two
keys, that gives four refusals and no fifth: zero at each end, and the ceiling at each end. Both are
the same word — *not used* — and both are an `Issue`, because after this job the validator is the
only reporter that exists.

The four lines, verbatim from this branch's tree, each quoted above its citation as
`docs/rewrite/decisions/0008-frame-memory-budget.md:396-403` quotes the two zero rules:

"            \"frameMemoryBudgetBytes must be greater than 0\","
(`crates/nostream-config/src/validate.rs:131`)

"                \"the file states {number}; frameMemoryBudgetBytes must be at most 1099511627776\""
(`crates/nostream-config/src/validate.rs:144`)

"            \"maxConnectionsPerIp must be greater than 0\","
(`crates/nostream-config/src/validate.rs:155`)

"            format!(\"the file states {number}; maxConnectionsPerIp must be at most 131072\"),"
(`crates/nostream-config/src/validate.rs:166`)

**The ceiling message carries three facts, because the substitution leaves nothing else.** `Issue`
renders as `{path}: {message}` (`crates/nostream-config/src/issue.rs:27-30`), so the path is the
prefix, and the message states the value the file carries beside the ceiling it crossed. The
operator reads

```
network.frameMemoryBudgetBytes: the file states 1099511627777; frameMemoryBudgetBytes must be at most 1099511627776
```

and knows which key, which number, and what the largest accepted number is — without opening a
document whose other keys were just discarded. A generic line would be indistinguishable from the
file being unreadable, and the two faults have different fixes. The ceiling is a literal in the
source so this record can quote it and an operator reading the code sees the number; the stated
value is interpolated because it is the operator's, and the whole-issue-vector tests in
`crates/nostream-config/tests/validator.rs` keep the literal and the constant in step.

**Only a JSON number takes either rule**, so a wrong type stays the shape walk's single finding —
"    if let Some(budget @ Value::Number(number)) =" (`crates/nostream-config/src/validate.rs:137`)
and the same guard over the cap (`crates/nostream-config/src/validate.rs:160`) — which is the
guarantee #996 wrote for the floor. The rules run in the validator's fixed order: budget zero,
budget ceiling, cap zero, cap ceiling, then the adaptive-pow rules.

## Why the two ceilings are two numbers

**The budget's ceiling is 1 TiB, and its reason is not the arithmetic.** `FrameBudget::admit`
bounds its own counter at whatever the limit is: the guard —
"            if bytes > self.limit_bytes.saturating_sub(accounted) {"
(`crates/nostream-relay/src/sink.rs:158`) — refuses the frame before the add that follows it —
"                accounted + bytes," (`crates/nostream-relay/src/sink.rs:164`) — runs, so the
stored total never exceeds the limit and the add has room at every limit, `usize::MAX` included.
What a limit near `usize::MAX` costs is the bound itself: no frame is ever refused, the outbound
queue grows without a refusing point, and the process dies of memory exhaustion instead of closing
a socket. **A budget so large it can never refuse is not a budget, it is an absence of one.** The
ceiling exists so a typo cannot produce that absence:
"pub const MAX_FRAME_MEMORY_BUDGET_BYTES: u64 = 1024 * 1024 * 1024 * 1024;"
(`crates/nostream-config/src/validate.rs:34`).

**1 TiB is an absolute maximum, and the number behind it is scale, not arithmetic.** It is exactly
2^40 bytes and 4096× the compiled default of 268 435 456 (256 MiB), so every figure a deployment
could want is accepted with room to spare, while a value that would silently disable the bound —
`10^15`, an exponent typed by mistake, a repeated digit — is refused at both doors. What the
ceiling claims is that a document states a budget the relay can act on. What it does not claim is a
memory figure a host should carry, and it is not read off the width of `usize`: it is a published
valve, and this record says so rather than deriving it from the platform.

**The cap's ceiling is computed, not chosen.** 131 072 = 1 099 511 627 776 ÷ 8 388 608, and in
exponents **2^40 / 2^23 = 2^17 = 131 072 exactly**: the sockets whose full per-socket queues exhaust
the budget's own ceiling. The derivation is worth exactly what the budget's ceiling is worth —
given 1 TiB as a bound the relay acts on, this is the socket count that exhausts it — and it is an
absolute maximum the budget's ceiling implies, not a preference someone argued for, so the constant
is that division rather than the product:
"pub const MAX_CONNECTIONS_PER_IP: u64 = MAX_FRAME_MEMORY_BUDGET_BYTES / FRAME_QUEUE_BYTES;"
(`crates/nostream-config/src/validate.rs:42`), with the divisor repeated beside it
(`crates/nostream-config/src/validate.rs:27`) because `nostream-config` cannot depend on
`nostream-relay`, where the same 8 MiB is a default:
"            frame_queue_bytes: 8 * 1024 * 1024," (`crates/nostream-relay/src/relay.rs:85`).

**The cap is reachable, and it bounds queued bytes rather than resident memory.** The shipped
attempt windows admit 12 connections a second and 48 a minute from one address
(`resources/default-settings.yaml:300-304`), and `connection_limited` counts every window and
refuses on any trip (`crates/nostream-relay/src/limits.rs:485-504`), so the minute window is the
binding one: 48 ÷ 60 s = 0.8 sockets a second, and 131 072 ÷ 0.8 = 163 840 s ≈ 45.5 hours of a
single address's full allowance — unusual, and not impossible. The 12-a-second window alone would
admit them in 131 072 ÷ 12 ≈ 10 923 s ≈ 3 hours, and it never binds. What the ceiling bounds is the
queued payload one address may hold at the budget's ceiling, 131 072 × 8 MiB = 1 TiB. It is not a
resident-memory figure: the accounting it lands in is outbound payload, not RSS
(`docs/rewrite/decisions/0008-frame-memory-budget.md:58-70`).

## Where the arithmetic runs out

No per-socket cost and no descriptor limit exists in this tree —
`grep -rn "rlimit\|NOFILE\|file descriptor" crates` prints nothing — so the cap's
ceiling cannot be argued from a host's descriptor table, and this record does not pretend it was.
The number is what the relay's own units produce: the sockets whose queues exhaust the budget's
ceiling. A host whose `RLIMIT_NOFILE` is below 131 072 will bind first; that is a deployment fact
the relay neither reads nor reports, and measuring it is not this job's.

## What the operator sees

Each of these was measured on this branch after the change:

- A document with an over-ceiling value is **discarded whole** by `load`
  (`crates/nostream-config/src/load.rs:419-425`); the relay serves the shipped defaults, including
  the operator's other keys. **Two things are now worse.** Any value above either key's new
  ceiling discards the whole document, where base defaulted that key alone and kept every other key
  the operator wrote at exit 0 — the budget above `2^40` and the cap above `2^40` included, where base
  kept the document and defaulted only that key. And a cap in `131 073..=2^40` additionally loses a
  value base ran as written, because it was inside the shipped `MAX_SETTING_BOUND`. Both are the
  accepted cost of a ceiling that refuses rather than defaults; the second is additionally the cost of
  giving the cap its own ceiling.
- At start-up stderr carries one `{path}: {message}` line per issue
  (`crates/nostreamd/src/settings_gate.rs:38`) and then
  `nostreamd: continuing on the shipped defaults (N issue(s) in the user settings)`
  (`crates/nostreamd/src/settings_gate.rs:64`) — unless the document selected a store the
  substitution would override, which refuses to start (ADR 0022).
- `nostreamd --check` exits 2, prints no `settings valid` line, and ends stderr with
  `settings invalid: N issues` (`crates/nostreamd/src/main.rs:43`).
- `nostream-cli config validate` exits 2 with the issue lines then the same verdict
  (`crates/nostream-cli/src/config.rs:78`).
- A value **at** the ceiling is accepted by both doors, logged by neither, and is the value the
  relay runs with.

The valid verdict lost its suffix with the report and is exactly `settings valid: 0 issues`
(`crates/nostream-cli/src/config.rs:72`).

## What `from_settings` no longer does

The constructor keeps no range rule: `None` means the compiled default, and every present value is
taken as written —
"    pub fn from_settings(settings: &Settings) -> Self {"
(`crates/nostream-relay/src/relay.rs:116`) reading the budget leaf from
"        if let Some(bytes) = settings.network.frame_memory_budget_bytes {"
(`crates/nostream-relay/src/relay.rs:119`) and the cap through the two optional levels the typed
schema forces (`crates/nostream-relay/src/relay.rs:123-129`).

**There is no defensive copy of the ceiling**: no `assert!`, no `debug_assert!`, no silent branch.
A panic whose only trigger is a caller that built `Settings` without the validator is a second gate
with no test that can reach it, and this repository's rule is that a finding is an `Issue`, not an
error (`CLAUDE.md:129-132`). The precondition is documented on the constructor instead, and
`load` is the single production caller.

**What went with it.** `MAX_SETTING_BOUND`, `in_range`, `BoundRefusal`, `refused_bounds`,
`bound_refusal`, `refusal_message` and `warn_refused_bound`, and with them the
`nostream-cli` → `nostream-relay` edge that existed only to reach the last two. `cargo tree -p
nostream-cli --edges normal | grep -c nostream-relay` prints `0`; it printed `1` before this job.

## The guided catalogue

Both entries carry the validator's own ceiling instead of the capture's maximum safe integer, as
one new variant — "    SafeNonNegativeIntegerAtMost(u64),"
(`crates/nostream-config/src/guided.rs:29`) — used with the constants rather than a number repeated
beside them: `SafeNonNegativeIntegerAtMost(MAX_FRAME_MEMORY_BUDGET_BYTES)`
(`crates/nostream-config/src/guided.rs:238`) and `SafeNonNegativeIntegerAtMost(MAX_CONNECTIONS_PER_IP)`
(`crates/nostream-config/src/guided.rs:301`). Its message is formatted from the payload —
"        Ok(_) | Err(_) => Some(format!(\"Value must be at most {ceiling}\")),"
(`crates/nostream-config/src/guided.rs:104`) — because one variant serves both ceilings, which is
also why `validate` returns `Option<String>` (`crates/nostream-config/src/guided.rs:34`). The two
entries serialize as `{"safe_non_negative_integer_at_most": <ceiling>}`; the other fourteen keep the
plain string. **The `0` gap stays open**: the editor still accepts a `0` the document validator
refuses, which is the gap `docs/rewrite/decisions/0008-frame-memory-budget.md:609-630` records, and this job adds the
ceiling only.

## What this does not decide

- **What a socket costs.** No measurement and no descriptor limit exists in the tree, so the cap's
  reachability rests on the attempt limiter rather than on a host's capacity.
- **The 8 MiB divisor.** `FRAME_QUEUE_BYTES` is repeated in `nostream-config`
  (`crates/nostream-config/src/validate.rs:27`) rather than shared, because the alternative is a
  relay default with a second home or a dependency edge this job deletes. No test asserts 8 388 608
  as a default, so nothing catches the two drifting; the constant's doc says where it comes from.
  Decided in ADR 0024: the constant is now the one shared definition in `nostream-config`, which
  the relay's default reads (`docs/rewrite/decisions/0024-frame-queue-bytes.md`).
- **The TypeScript application.** `src/` knows neither key, so no parity case can encode either
  ceiling and this record is their only specification.
- **The whole-document substitution.** That `load` discards the file for one issue is `load`'s rule
  and predates this job; this record states the cost rather than changing it. ADR 0022 narrows it
  for one field: a rejected document that selected an event store the substitution would override
  is refused at the daemon's gate rather than served on the defaults.
- **A per-key fallback, or a report that is not an issue.** Both were deleted here and neither
  returns under another name.

## The answer

The two bounds now have both ends in one place: `validate_document` refuses a stated zero and a
stated value above the key's own ceiling, by name, with the value and the ceiling in the sentence.
The relay runs whatever the validator accepted, both doors report the same issues with the same exit
code, and the two ceilings are two numbers because the two keys mean two things — 1 TiB as the
largest budget the relay can act on, and 2^40 / 2^23 = 2^17 = 131 072 sockets as the count that
exhausts it.
