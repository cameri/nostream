# ADR 0022: A rejected settings document must not swap the event store

- **Status:** accepted (job 048, Phase 6)
- **Deciders:** the rewrite team, on the security finding F16 in
  `docs/rewrite/reviews/2026-11-30-relay-storage.md` and this job's spec
- **Date:** 2026-12-04

## Context

`nostream_config::load` applies the capture's fallback rule: a user document that cannot be read
or does not validate never aborts the process. It reports the findings as `Issue` values and
returns the shipped defaults with `used_defaults: true`
(`crates/nostream-config/src/load.rs`). The daemon's gate then logs each finding and, on the
serve path, continues on those defaults (`crates/nostreamd/src/settings_gate.rs`).

That rule costs the operator's whole document, which ADR 0008 and ADR 0009 already state. It
also, until this record, cost something neither anticipated: the document's **store selection**.
`eventStore.backend` is the only settings field that decides which event store the daemon opens
(`crates/nostream-config/src/settings.rs`; `crates/nostream-storage/src/event_store.rs`
`configured_backend`), the shipped value is `postgres`
(`resources/default-settings.yaml`), and a rejected document is replaced by the shipped defaults.
So one bad field anywhere in `settings.yaml` made an LMDB deployment resolve Postgres and serve
and accept writes into the old Postgres store, while the data directory it was pointed at sat
unused. `used_defaults` recorded that the substitution happened; nothing read it.

The gate is the one place both doors pass (`crates/nostreamd/src/main.rs:122`, and
`crates/nostreamd/src/mcp_stdio.rs:80` for `--mcp-stdio`), and it runs before the `--check` early
return and before either door resolves a backend. `load` still has the user document in scope at
its rejection arms, so it can report what the document selected even though it must not decide
fatality itself.

The values that place a store are otherwise outside settings, and that is why the selection is
the only unsafe field: the LMDB root is the `--data-dir` flag
(`crates/nostreamd/src/main.rs:29-33`), Postgres comes from `DB_URI`/`DB_*`
(`crates/nostreamd/src/stores.rs`), and the LMDB map size is the fixed `LMDB_MAP_SIZE`
(`crates/nostream-storage/src/lmdb/mod.rs:51`).

## Decisions

### D1 — A rejected document's store selection is never replaced silently

`LoadOutcome` carries `discarded_store_selection: Option<DiscardedStoreSelection>`, set by
`load` on the two rejection arms that read a document — the shape walk's and the typed fit's. It
records the value at `eventStore.backend` when the document states that key, otherwise the first
refused path at `eventStore` or below it, with the scalar there rendered as YAML text (`None`
when the value is not a scalar). It is `None` on a clean load, on a document that names no
`eventStore` key, and on the unreadable/unparseable arm, which has no document to read; it never
alters `settings`, `issues` or `used_defaults`.

On the serve path the gate continues exactly as before when the selection is absent, or when it
is `eventStore.backend` and its value parses to the backend `configured_backend` would serve: an
explicit `postgres` in a rejected document is a no-op substitution, not a refusal. Every other
selection — a different backend, a refused subtree, a value outside `{postgres, lmdb}`, a
non-scalar — refuses to start. `load` itself still never refuses.

### D2 — Which fields are safe to default, and why

Every settings field but `eventStore.backend` and the `eventStore` subtree is safe to replace
with the shipped default, because nothing else in settings can move where rows are written.
`--data-dir` fixes the LMDB root and is a flag, not a setting; `DB_URI`/`DB_*` fix the Postgres
target from the environment; `LMDB_MAP_SIZE` is a constant
(`crates/nostream-storage/src/lmdb/mod.rs:51`). `mirroring` is parsed and has no consumer outside
`nostream-config`. `EVENT_STORE_BACKEND` overrides the settings value only for a worker
(`is_worker = true`, `crates/nostream-storage/src/event_store.rs:29-46`), and both daemon doors
pass `false`, so the variable cannot select a backend in this process. The `eventStore` subtree
is unsafe as a whole: an unknown key such as `backnd`, a wrong-typed `eventStore`, or a `backend`
outside the accepted spellings discards the selection exactly as a bad sibling field does.

### D3 — The operator contract

A refusal prints one line, after the per-issue lines and before the error return:

```
nostreamd: refusing to start: the rejected settings document sets {path}={value}; the shipped defaults would serve {backend}
```

and, when the value there is not a scalar, the same line without `={value}`. It reuses
`DaemonError::InvalidSettings`, so `main` prints `settings invalid: {count} issues` and exits
**2**; no new error variant is added. Nothing is served and no store is opened: the gate is
reached before telemetry, before `Acceptor::bind`, before either backend is resolved and before
the MCP branch, so a refused start prints no `event store backend resolved` line, opens no LMDB
store and dials no Postgres.

### D4 — The check path is unchanged, and why the refusal is not in `load`

`--check` returns `InvalidSettings` before the refusal branch, so its exit code and its
`settings invalid: {count} issues` line are unchanged, and it never prints the refusal line.

Its finding lines are not `Display`'s bytes, though. `Issue::Display` writes `{path}: {message}`
verbatim, and seven writers put a finding on a human-facing stream through
`nostream_storage::error::EscapedStr`: the gate's own report
(`crates/nostreamd/src/settings_gate.rs:42`), the CLI's `config validate` and
`effective_settings`'s failure (`crates/nostream-cli/src/config.rs`), `config set --validate`'s
rejection list (the same file), the admin's two `tracing` events — the validation warning
(`crates/nostream-admin/src/state.rs:1140`) and the fallback's fit warning (`fn log_fit_issue` in
the same file) — and the admin's backup-restore refusal
(`crates/nostream-admin/src/controllers/post_settings_restore.rs`). Control, line-separator and
bidi characters are therefore escaped and a literal backslash is doubled, so a finding renders
exactly as `Display` would only when the text carries no control, line-separator or bidi
character **and no backslash** — and an operator-controlled key cannot forge a line. A path is a
different thing: the MCP credential path escapes the file name it names, not a finding
(`EscapedPath`, `crates/nostream-mcp/src/credential.rs:227`), so it is not one of these seven.
#1473 closed this record's last three: `effective_settings` renders through the CLI's
`fit_failure`, `config set --validate` escapes each rejection line at its writer, and the
backup-restore refusal escapes at its one consumer, the admin controller.
`crates/nostream-config/src/store.rs` still joins the paths below `nostream-storage`, which is
why the escaping type was not moved and `nostream-config` re-implements no predicate. The admin's
own error renderers are outside this set and are not closed here: `AdminError` renders verbatim,
so `with_admin_controller_request_handler.rs:36`, `request_context.rs:42`/`:62` and state's
empty-path-prefix warning log raw, and `Io`'s path and the transparent `Config` variant go with
them. Escaping that class needs a per-variant decision and is a follow-up. That class renders
one escaped payload and leaves one unreachable: `AdminState::settings`'s defaults finding (the
`match fit` arm in `settings`) is escaped at its construction and those writers do render it
raw, while the moderation join (`crates/nostream-admin/src/utils/moderation.rs:105`) has no
caller — both moderation controllers answer through `moderation_error_response`, whose
`Validation` arm is the JSON writer `validation_failed_body`
(`crates/nostream-admin/src/controllers/admin_json_body_middleware.rs:461`), so it puts nothing
on a stream and is not one of the seven. The follow-up replaces the first and decides whether
the join's dead `From<ModerationError>` impl goes too; it must replace that escape before any
controller converts a `ModerationError` into an `AdminError` again, or `:36` doubles it. The
JSON writers are the other layer and are unchanged:
`validation_failed_body` and `post_settings_validate` keep `path` and `message` as separate
strings, whose control characters are `serde_json`'s business.

A refusal in `load` was rejected: `run` maps a
`load` error to `DaemonError::Setup` (`crates/nostreamd/src/main.rs:120-121`), and every other
error exits **1** (`crates/nostreamd/src/main.rs:106-109`), so `--check` would lose its exit-2
contract. Detection belongs where the document is, the decision where the one gate is.

### D5 — The deliberate limitation

A document that cannot be parsed has no readable selection, so it keeps continue-on-defaults:
refusing every broken YAML would change behaviour for deployments that never opted into a
non-default store. The residual risk is stated rather than hidden: a broken `settings.yaml` on an
LMDB deployment still serves the shipped Postgres. Refusing on `--data-dir` was considered and
rejected: the gate does not receive the flag, and the rule would then depend on a deployment
flag rather than on what the operator's document said.

### D6 — The amendments, and what stays out

`docs/rewrite/decisions/0009-settings-ceiling.md`'s "What this does not decide" and
`docs/rewrite/decisions/0008-frame-memory-budget.md`'s "What a rejected document leaves to
report" gain a live sentence pointing at this record and its exception. Out of scope: the admin's
per-request re-read fallback (`crates/nostream-admin/src/state.rs:407-416`), which is not the
start path, and the CLI, whose `config validate` already refuses a rejected document at exit 2.

## Consequences

The daemon refuses to start rather than silently serve a store the operator did not select. The
refusal is loud, names the field and the discarded value, and exits with the code settings
problems already use, so a script that treats exit 2 as "settings invalid" keeps working. A
document that selects the backend that would serve — including the shipped `postgres`, and
including every document that names no store — behaves exactly as before.

The cost: an operator who writes `eventStore.backend: lmdb`, breaks an unrelated field, and
expects the relay to limp along on the defaults now gets a refusal and must fix the field or the
backend. That is the intended trade — a relay that serves the wrong store is worse than one that
does not start. The limitation in D5 remains: a YAML file that does not parse leaves no selection
to read, so that arm still continues on the defaults, and the residual risk of serving Postgres
on an LMDB deployment is recorded here rather than closed.

The admin's per-request fallback and the CLI keep their own rules; this record covers the
daemon's start path only.
