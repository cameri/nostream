# ADR 0035: The admin doors run the composition, and the gate sees a call as well as an import

- **Status:** accepted (job 080, issue #1487)
- **Deciders:** the rewrite team, on this job's spec; the issue named the five call sites and
  the spec chose the sixth door, the log-only sites, the `#[cfg(test)]` caller and the deny
  rule's shape
- **Date:** 2026-12-12

## Context

ADR 0032 D38 made `validate_document_and_fit` the only composition and left the admin API on
the document walk alone, recording that gap as a follow-up issue. This is that issue.

Five call sites graded the merged document with `nostream_config::validate_document` alone, and
three of them are write paths that gate `save_user_settings` on that verdict:
`patch_settings.rs:178` (save at `:189`), `patch_notifications.rs:83` (save at `:88`) and
`utils/moderation.rs:412`, shared by both moderation routes (save at `post_moderation_actions.rs:54`).
A sixth door, `POST /admin/settings/restore`, was gated by `crates/nostream-config/src/store.rs:311`
and then wrote the backup's document at `:319`. A document whose only fault is in the typed
schema was therefore accepted by every one of them, persisted, and discarded by the daemon on
its next load, which then ran the shipped defaults. Two log-only sites
(`crates/nostream-admin/src/state.rs:1114`, reached by `log_validation` and by `settings()`)
reported the walk alone, and one `#[cfg(test)]` caller (`controllers/request_context.rs:169`)
did the same.

The gate that was supposed to keep this honest could not see it. `unit-check`'s capability
check reads `use` statements only, and four of the six doors call the function fully qualified
with no import line at all; the one import, at `utils/moderation.rs:15`, is the only thing a
declaration could ever see. Rewriting the doors to import the composition would not help
either: a regression that restores a fully-qualified call stays invisible.

## Decisions

| id  | record   | what                                                                                                                                                                                                               |
| --- | -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| D51 | this ADR | the six doors and the two log sites run `nostream_config::validate_document_and_fit`, superseding ADR 0032 D38's "the admin API is not converted" clause                                                           |
| D52 | this ADR | `nostream-unit` gains a `[[deny]]` rule that fails on a path expression as well as on an expanded `use` path, naming `file:line` and the declared message                                                          |
| D53 | this ADR | `crates/nostream-admin/spec/admin-settings-validate.unit.toml` enumerates the crate's real imports — eleven `nostream_config` and four `nostream_storage` — and carries two deny entries; its preview is generated |
| D54 | this ADR | the two log-only sites and the `#[cfg(test)]` caller are in scope with no per-file exemption, because the scan is crate-wide and cfg-blind                                                                         |

### D51 — The composition at every door, and no door left on the walk

`post_settings_validate.rs:21` composes the merged document with the defaults; the response
stays `200 {"valid","issues"}`. `state.rs`'s `validate_merged` composes and `log_validation`
logs its findings, so the request-context log site grades the document the way the doors answer
it. `settings()` logs the walk's findings and leaves the operator's typed finding to
`log_fit_issue`'s once-per-rendering line (upstream #1473's `admin_issue_logging` test); both
keep their signatures, and the composition is the only walk entry the crate may call (D52).
`patch_settings.rs:178` composes the merged document with the defaults before
the save at `:189`; that document is now _derived_ from the one the save writes
(`next_merged = merge(defaults, &next_user)`, `:70-74`) rather than the old merged document with
each change poked into it, because the poke form drops the defaults' keys a container write
restores and so refuses a document the save would make valid — `write_path`'s container-write
test caught that, and no door is graded more loosely than before (`apply_changes:52-77`).
`patch_notifications.rs:83` composes `merged_next` before the save at `:88`.
`utils/moderation.rs:412` composes `merged` with `defaults`, unqualified behind an import that
now names the composition, and both moderation routes reach it through
`persist`. `store.rs:311` composes the merged backup with the defaults, so a restore whose
backup does not fit is refused with `ConfigError::BackupInvalid { paths }` and writes nothing.

The behaviour change is intended and one-directional: a document the walk approves but the
typed schema cannot represent (a fractional `limits.event.pow.periodMs`, a `u32` overflow) is
no longer written by the admin API. A document written before this change stays readable — the
daemon already discarded it — while a _write_ to it now fails. `POST /admin/settings/validate`
still never refuses and still answers `200`; the gate 404s that route while such a document is
stored, and that is unchanged (a product decision, out of scope here).

### D52 — A deny rule over path expressions, too

`Unit` gains `#[serde(default)] pub deny: Vec<Deny>`; `Deny` is `#[serde(deny_unknown_fields)]`
with exactly `path` and `message`, both non-empty after `trim`, `path` without whitespace and
not declared twice. An absent `[[deny]]` table is legal, so every existing declaration loads
unchanged and no entry is required to match — a deny is a prohibition, not a demand.

A forbidden path fails the check when it is a prefix of an expanded `use` path (compared
segment by segment, so `use nostream_config::{merge, validate_document};` fails while
`…::validate_document_and_fit` does not), or when it occurs as a path expression anywhere in
the same blanked source the import scan uses. Every expanded path takes part in the first
comparison, including one rooted at `crate`, `self`, `super`, `std`, `core` or `alloc`: the
capability comparison drops those roots because a capability names a crate the surface
consumes, while a denial is over a path expression wherever it is rooted, so
`use std::{fs::write};` fails an entry for `std::fs::write`. A `use` whose keyword is separated
from its tree by any whitespace — a newline or tab included, behind a visibility such as
`pub(in path) use`, whose own parts may be separated the same way, or in statement position
after another statement on the same line — is one statement: the reader finds the keyword
anywhere in the blanked source, walks back over the visibility to the statement's first
character however many lines it spans, and reads forward to the `;`, so `use` then
`nostream_config::{validate_document};` imports the path the joined form does, and the
reported statement text is the slice from its first character to its terminator rather than
the whole line. The keyword itself is not the tail of a raw identifier — `r#use` is an
identifier, not the `use` keyword, even when followed by a `*` that starts a use-like tree.
A keyword with no tree after it — `noop! { use }` — starts no statement: the scan requires
an identifier, `::`, `{` or `*` after the keyword, and advances one character otherwise, so
the import that follows is still read. The scan reads a use-tree-shaped `use`
inside a `macro_rules!` body as a statement, and over-acceptance there is preferred to a
missed import; a bare `use` token inside macro input is not allowed to claim a later
statement's `;`. `check` reads and blanks every file under `--source` once
(`load_sources`) and hands that text to the import scan and to every entry, so the tree is
traversed once and each file is read and blanked once per check — a new `[[deny]]` entry adds
one in-memory scan per file, no I/O and no second blanking. The deny and capability arms share
one `scan_paths` pass over the blanked text (job 087, #1527): every maximal
`::`-joined path expression outside `use` statements, with whitespace — a newline included —
allowed around each `::`, raw identifiers normalised by stripping `r#` before comparison,
and the same identifier class (`char::is_alphanumeric` or `_`) bounding every segment. Each
`use` statement's character span is skipped by the expression scan because its expanded item
paths are already classified by the import scan: `use nostream_config::settings::{Worker};`
is covered by the item entry `nostream_config::settings::Worker` rather than failing as the
bare group prefix `nostream_config::settings`, while an undeclared grouped item still fails
the import scan. A `use` token is only a statement when the span from its tree to the `;` is
use-tree-shaped — identifiers, `::`, balanced `{}`, `,`, `*`, `$` for macro metavariables
and whitespace, no expression tokens or unmatched brace — so a macro input like
`ignore! { use harmless }` cannot read through to a later call's `;` and hide
`std::fs::write` or an undeclared capability from the expression scan, while a fixed path
inside a macro definition such as `use std::fs::{write as $name};` still expands and reaches
the deny rule — the parser consumes the whole `$name` alias, so `use nostream_config::{merge as $name};`
exports only `nostream_config::merge` and not a second `nostream_config::name` item. Deny
keeps every root and resolves a crate-root
`extern crate nostream_config as nc;` binding so `nc::validate_document` is the denied path:
only crate-root `extern crate` items join the extern prelude, so a nested module's alias
cannot erase an outer direct match or leak into its children; capability keeps only layer
roots and pairs the expression scan with the expanded-import scan, so a fully-qualified
`nostream_storage::…` call with no `use` line is classified like an import. Line text is
looked up only when a failure or match is reported, never per identifier, so the crate-wide
scan stays linear in each file's size. The rule is the path, not the call: `let walk =
nostream_config::validate_document;` is an occurrence, a turbofish after it does not end
the match, and a longer identifier (`validate_documents`, `validate_document_and_fit`) is
not a match. Comments and string literals are blanked, so a mention there neither fails nor
satisfies anything. One entry covers one path, by segment prefix, so the walk's
module-qualified spelling is a second entry rather than a wider first one (D53).

The failure is `Failure::Check` (exit 1) carrying the forbidden path, `file:line`, the trimmed
source line and the declared message; the first occurrence wins, ordered by file path then
line, so one tree always reports the same one. The deny check runs after capability ↔ code and
before capability ↔ preview, so a tree that both calls a forbidden path and carries a stale
preview reports the deny. `Report` gains `denials`, and `ok_line` prints
`{c} capabilities; {d} forbidden path{s}; {preview} matches`.

Residual gaps, stated rather than closed: code reached only through `include!` from outside
`--source`, and a macro defined in another crate that expands to the forbidden path — neither
is text under `--source`, so no scan of that tree can see it. A nested-module
`extern crate name as alias;` is not resolved (only crate-root aliases join the extern
prelude), so a denied path spelled through a nested alias inside its own module is not
matched; a nested alias can never rewrite or erase an outer direct path. The identifier
class remains a stated ceiling from job 080: `char::is_alphanumeric` or `_` rather than the
XID_Start/XID_Continue
tables, because the workspace adds no crate for them. Every letter and digit in every script
counts, so `crate::foo::targeté` is not `crate::foo::target`; a combining mark or a letterlike
symbol that is XID_Continue but not alphanumeric is read as a boundary, which can report a
distinct identifier as the denied path, and the import scan can stop at the same character.
The four bypasses job 087 measured are closed: a `use` in statement position or after another
statement on its line, an `extern crate` alias, raw-identifier spellings, and a grouped import
under a filtered root are all read by the shared scan. Those four bypass measurements were
taken at base `30865f15` (the earlier recorded measurement commit in #1513 was `6f30277f`,
an ancestor of that base).

For #1538, the same scan already catches a grouped import inside a one-line block and
`use std::fs::r#write;`. A glob imports the immediate children of its module, so denying
`std::fs::write` now rejects `use std::fs::*;` at the import, even without a call.
`use std::*;` alone does not import `write`. With `use std::fs;` or `use std::fs as disk;`,
the check reports the line naming `fs::write` or `disk::write` and permits `fs::read`.
Bindings apply throughout their block. A closer import, local type or module hides an
outer import. Type parameters apply throughout the item, including its signature and
`where` clause. An associated type such as `Self::Disk` leaves a bare `Disk` in scope.
A const block in an impl header has its own local names.
Unqualified lookup stops at the enclosing module. A leading `self`, `super`
or `crate` selects a module before lookup, so `use self::fs::*;` also imports the denied
item when the module imports `std::fs`. A leading `::` bypasses local bindings.
When several imports bind the same name in one scope, the scan follows each candidate.
It does not evaluate `cfg` predicates, so an inactive configuration can trigger a denial.
The scan checks paths inside macro arguments and keeps bindings inside their delimiters.
It resolves aliases before recognising standard-library root macros such as `core::write`
that import no type or module. Renaming that macro to `disk` leaves `disk::write`
visible, while `use std as core;` makes `core::env` refer to the module. Other imports
are assumed to bind a name in the type namespace unless known otherwise. An unrelated
macro or function imported under the same name can therefore hide a module from the
scan. Each file is its own root. The scan does not resolve re-exports across files. For #1581, an
ancestor glob in scope (such as `use std::*;` or an aliased `use g::*;`) also resolves
qualified paths and nested imports such as `fs::write(p, b)` and `use fs::*;` against a
denied prefix while leaving the bare glob and sibling paths (`use std::*;`, `fs::read(p)`)
permitted; explicit bindings, local items, and type parameters shadow globs in the same or
outer scopes up to the enclosing module boundary, while inner-scope globs remain candidates
against outer bindings and chained globs expand up to the denied prefix length. External
crate exports are still unknown to the text scan, so an unrelated inner glob without a local
binding does not shadow an outer alias, and single-segment calls are caught through a parent
glob import (`use std::fs::*;`) rather than an ancestor glob.
Capability checks still compare the expanded import itself, so an
enumerated declaration can reject a bare crate import before the deny check runs.

### D53 — An enumerated declaration, twenty-two capabilities wide and two deny entries deep

`crates/nostream-admin/spec/admin-settings-validate.unit.toml` declares `--source` the crate's
whole `src/` and enumerates its real imports and path expressions at item granularity:
`[capabilities].config` as the sixteen `nostream_config` prefixes the crate uses
(`ConfigError`, `Issue`, `Settings`, `SettingsPaths`, `fit`, `guided`, `load_defaults`,
`load_user_settings`, `merge`, `notifications`, `path`, `redaction`,
`settings::Nip05Mode`, `settings::Worker`, `store`, `validate_document_and_fit`), and
`[capabilities].db` as the six `nostream_storage` items it uses (`StorageError`,
`error::EscapedStr`, `repositories::DeliveryLogFilters`,
`repositories::EventPurgeCounts`, `repositories::Nip05Verification`,
`repositories::NotificationDeliveryStatus`). `db = []` cannot pass: `unit-check` classifies
`nostream_storage` as the db layer, so every one of those `use` lines and path expressions
fails capability ↔ code — measured at `error.rs:11`, `capability "db" is used but not
declared, exit 1`. The item granularity is the same choice `config` makes; a bare
`nostream_storage` would cover everything the layer can reach. Job 087's expression scan added
the path-only entries (`guided`, `path`, `settings::Nip05Mode`, `settings::Worker`, `store`,
`DeliveryLogFilters`, `NotificationDeliveryStatus`). The ok line therefore reports **22
capabilities**; the spec's quoted `11` counts the original `config` items alone.

Two `[[deny]]` entries, because one entry covers one path by segment prefix: `nostream_config::validate_document`
(the function, named directly or imported) and `nostream_config::validate` (the module the walk
is defined in). The second closes a bypass the first cannot see — `nostream_config::validate::validate_document`
differs at the segment after the crate — and was measured passing the check before it existed
(exit 0 on a planted module-qualified call) and failing after (exit 1, naming `state.rs` and
the module path). No bare `nostream_config` entry: it would cover everything and remove the
enumeration's teeth. Six stories bind the six behavioural tests across the two targets
(`settings_routes`, `typed_schema_doors`), and the preview is generated, never written.

`.github/workflows/unit-check.yml` runs the unit: the declaration, its preview, the crate's
`src/`, the two test files and the workflow itself are `paths:` entries, two `--list` steps
produce the two targets' lists (the settings-route one filtered to the two claimed names, as
the settings-bound unit's are), and one `check` step runs with both lists. The restore gate
needs no path entry of its own: the existing `crates/nostream-config/src/**` entry watches it.

### D54 — No per-file exemption

The scan is crate-wide and `#[cfg(test)]`-blind, so the `#[cfg(test)]` caller at
`controllers/request_context.rs:169` composes (`use nostream_config::{load_defaults, merge};`
plus a fully-qualified call) and its assertion — the shipped defaults report no issue — stays.
The two log-only sites are in scope the same way and neither calls the walk: `log_validation`
logs the composition, and `settings()` logs the walk's findings from the composition with the
typed finding dropped, because `log_fit_issue` names the operator's finding once per rendering
(D51). A per-file `--source` was rejected: the stories and the lists are unit-global, so a second
source would need a second declaration and leave the rest of the crate unwatched.

## Consequences

- Every admin write path refuses a document whose only fault is typed, before the save; the
  six behavioural tests assert the file's bytes (and, for four of them, that the outbox queued
  nothing) so a refusal computed after the save cannot pass.
- `settings()` pays one extra typed parse per admin request: it composes to log, then fits
  again to return the value. The document is small and in page cache, the path is authenticated
  admin traffic, and the alternative — a second public composition returning
  `Result<Settings, Vec<Issue>>` — is new API nobody asked for.
- A deleted door, or a new one written with the walk alone, fails `unit-check` on the same
  commit, in a `#[cfg(test)]` module too.
- The gate's own tests pin the rule from both sides: a call, a bare reference, a split call, a
  plain import and a grouped import all fail; a comment, a string, the composition and a longer
  identifier stay green; a denied call reports before a stale preview; and a call through the
  walk's own module fails only when the module entry is declared, which is why both entries ship.
