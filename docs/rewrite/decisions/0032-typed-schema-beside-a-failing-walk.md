# ADR 0032: The typed-schema finding is not dropped when the document walk fails

- **Status:** accepted (job 075, issue #994)
- **Deciders:** the rewrite team, on this job's spec; the issue named the two doors and the
  spec chose the composition's home and its admission rule
- **Date:** 2026-12-10

## Context

`nostream_config::validate_document` (`crates/nostream-config/src/validate.rs:47`) is one walk
over the merged settings document. `nostream_config::load::fit`
(`crates/nostream-config/src/load.rs:243`) is a second stage: it parses the merged document into
`Settings` and, when the parse fails, names the first numeric leaf the shape walk cannot see, or
falls back to a class-level `$` finding.

Both read-only doors ran the second stage only when the first returned nothing: `load` returned
the walk's findings before calling `fit` (`crates/nostream-config/src/load.rs:443-453`), and the
CLI's `validate_documents` did the same (`crates/nostream-cli/src/config.rs:106-110`). So a
document with a walk fault and a typed-only fault printed the walk's line and dropped the typed
one — `network.maxPayloadSize: -1` beside `admin.notifications.deliveryLogRetentionDays: 0`
reported one issue at exit 2, while `network.maxPayloadSize: -1` alone reported it. Nothing on
either stream said the typed check had been skipped. The issue's original bound-report premise
was withdrawn after job 022 (#998); this is the suppression that survived it (job 075's recon).

The `$` fallback is not dead: a `u32` overflow — `admin.notifications.retry.maxAttempts:
4294967296` (`crates/nostream-config/src/notifications.rs:88`) or `workers.count: 4294967296`
(`crates/nostream-config/src/settings.rs:380`) — walks clean, because the typed projection
serializes a `u32` as a `u64` and `find_misfit` compares numbers, so `$` is the only report it
has.

## Decisions

| id | record | what |
|---|---|---|
| D36 | this ADR | both stages run on every merged document; the list is the walk's in its capture order, then the typed stage's finding |
| D37 | this ADR | the typed finding is admitted unless a walk finding's path is *equal* to it (exact string equality, not a prefix); `$` is admitted like any other path; `fit` still reports only its first misfit |
| D38 | this ADR | one composition, `validate_document_and_fit`, drives the daemon's paths and the CLI's two call sites; verdicts, streams, exit codes and `used_defaults` are unchanged, and the admin API's five direct call sites keep the walk alone |
| D39 | this ADR | an empty, an absent and a clean-checkout config stay `settings valid: 0 issues` at exit 0 |

### D36 — Both stages run, and the walk's order is the list's order

`nostream_config::load::validate_document_and_fit` runs `validate_document` first and appends
`fit`'s finding when the document does not fit the typed schema. The walk's findings keep their
capture order — the semantic rules, then the shape walk, then the admin-notification rules
(`crates/nostream-config/src/validate.rs:324-325`) — and the typed finding follows them. The
cost is one extra `serde_yaml` parse of the merged document per start or check, on the path
that already parsed it whenever the walk was clean.

### D37 — An exact path, never a prefix, and `$` is a path like any other

The typed finding is admitted unless a walk finding's `path` is byte-equal to its own; both are
rendered by `format_path_tokens`. Equality is the whole rule:

- `$` is admitted like any other path even though both stages can report it: a scalar or
  sequence user document survives `merge_deep_right` as the right-hand value
  (`crates/nostream-config/src/value.rs:132-147`), so the walk renders `$` for a non-mapping
  root (`crates/nostream-config/src/validate.rs:533-540`). The two `$` findings carry
  different messages — the walk's `Expected object, got …`, `fit`'s `settings do not fit the
  typed schema` — and equality keeps one line rather than two, which is the dedup this rule
  exists for;
- a `$` finding is otherwise the only report a `u32` overflow has, so excluding `$` would keep
  exactly the suppression this record removes;
- a prefix rule is refused because the array-element parent line
  `limits.event.rateLimits[0]: Array element does not match expected schema shape` would swallow
  the typed child `limits.event.rateLimits[0].rate: must not be negative`, the line that names
  the actionable key;
- rendered paths are not injective: a key spelled `a.b` and the nesting `a: {b:}` both render
  `a.b` (`format_path_tokens`, `crates/nostream-config/src/path.rs:36-54`), so equality can
  treat two locations as one. It can suppress a second finding and lower a count on a document
  that already fails; it cannot flip a verdict, because the walk's finding at the colliding
  render still reports the document as invalid.

A consequence, deliberate and not an oversight: a shape fault that also defeats the typed parse
now carries the class-level `$: settings do not fit the typed schema` line after the shape line
(`network.maxPayloadSize: abc`). The operator's next action is unchanged, and the alternative
silently loses real faults.

`fit` itself is unchanged: it still reports only the first misfit, so a document with two numeric
faults the walk cannot see reports one typed finding. That ceiling stays where it is.

### D38 — One composition, and the admin API keeps the walk alone

`validate_document_and_fit` is the only composition. `load` calls `fit` once and builds
`LoadOutcome.issues` with the same private admission helper on both failing arms, so the daemon's
`--check` and the serve path's issue list share the rule; `nostream-cli`'s `validate_documents`
was deleted and its two call sites — `config validate` and `config set --validate` — call the
composition directly. `used_defaults` stays true exactly when `issues` is non-empty; the
verdict strings, streams, exit codes and the `settings invalid: {n} issues` count (n = the
list's length) are untouched.

The admin API is not converted. Five call sites use `validate_document` alone:
`crates/nostream-admin/src/controllers/post_settings_validate.rs:21`
(`POST /admin/settings/validate`), `crates/nostream-admin/src/state.rs:1136` (re-targeted by
the lines #1473 adds above it),
`crates/nostream-admin/src/controllers/patch_settings.rs:154`,
`crates/nostream-admin/src/controllers/patch_notifications.rs:58` and
`crates/nostream-admin/src/utils/moderation.rs:412`. Three of them are **write paths** that
gate `save_user_settings` on `validate_document` alone — `patch_settings.rs:154` (save at
`:162`), `patch_notifications.rs:58` (save at `:63`) and `moderation.rs:412` (called from
`post_moderation_actions.rs:48`, save at `:53`) — so a typed-only fault is persisted by the
admin API and discarded by the daemon on the next load. That gap is a follow-up issue, not a
claim of this record.

**Superseded by ADR 0035 D51.** Every call site named above — and `store.rs:311`, which gates
`POST /admin/settings/restore` — composes the document with the typed schema, and the two
log-only sites and the `#[cfg(test)]` caller with them. The clause "the admin API is not
converted" no longer holds; the composition and its admission rule are unchanged.

### D39 — Absence and emptiness are still clean

An existing empty directory, a nonexistent directory and a checkout with no `settings.yaml`
all report `settings valid: 0 issues` at exit 0 on both doors, as they did before this change.
The shipped defaults are parsed into `Settings` before any walk
(`crates/nostream-config/src/load.rs:446-447`), and an absent user document returns before the
walk (`:464-470`), so the composition never runs on either path.

## Consequences

- A document with a walk fault and a typed-only fault now reports both, in that order, and the
  verdict counts both: the pair prints two issue lines and `settings invalid: 2 issues` at
  exit 2 on both doors, and the serve path's "continuing on the shipped defaults" line counts
  two.
- The serve path's refusal decision cannot flip: the only refusal predicate is
  `discarded_store_selection` (`crates/nostreamd/src/settings_gate.rs:49-67`), whose target is
  `eventStore.backend` or a path below `eventStore`, and no typed finding can carry one —
  `EventStoreSettings` has one field, an enum (`crates/nostream-config/src/settings.rs:385-389`)
  — while `$` matches neither the backend comparison nor the subtree lookup.
- A typed fault at a path the walk already reported is reported once, by the walk.
- The worked surface is declared as a unit (`crates/nostream-config/spec/
  settings-bound-report.unit.toml`, 27 stories across four targets) with empty capability
  lists, and the declaration's `--source` is `crates/nostream-config/src` — the whole crate,
  not the walk — so a storage, egress or settings import anywhere in that tree fails
  `unit-check`.
- The `unit-check` job filters each `--list` capture to the declaration's names rather than
  supplying the raw list: a raw list fails the check on the first test no story claims
  (`crates/nostream-unit/src/lib.rs:405-419`), and each of the four targets holds tests outside
  this surface, so the enumeration is deliberate (spec R8) and the declaration, not the tree,
  is the index of what the surface covers. The cost is that a newly added test in one of those
  four targets is not reported as unclaimed by this job.
