# ADR 0037: One set of in-memory doubles behind the `testing` feature

- **Status:** accepted (job 090, issue #1512)
- **Deciders:** the rewrite team, on issue #1512 and this job's spec; the issue measured the
  sixteen divergent behaviours and left the contract choice to the ADR
- **Date:** 2026-12-15

## Context

ADR 0034 D46 gated the two testing modules but deliberately left their doubles split. The
relay's `InMemoryEventRepository` and the services' `InMemoryEventRepository` had drifted apart
on fifteen of sixteen measured behaviours, and the same split existed for
`InMemoryUserRepository`, `InMemoryDvmJobRepository` and `InMemoryNip05Repository`. Tests on
each side therefore exercised a different fake store, and a change made to one double never
reached the other.

This record closes #1210's unification half and supersedes D46's deferral of the merge; the
`testing` feature gate from D45 is untouched.

## Decisions

| id | record | what |
|---|---|---|
| D59 | this ADR | the unified event, user, DVM-job and NIP-05 doubles live in `nostream_relay::testing`; `nostream_services::testing` re-exports them, and no service-side copy remains |
| D60 | this ADR | the unified `InMemoryEventRepository` takes the relay contract for matching, counting, deletes, upserts, fail hooks, page bound and recorders, and the services contract for `upsert_many` persistence, `create` recording and scripted purge counts; ordering is backend-shaped (limited reads newest-first, unlimited reads oldest-first, insertion order on a timestamp tie) |
| D61 | this ADR | the user, DVM-job and NIP-05 doubles are unified as stateful supersets: stored rows back reads, the services recorders and `Trace` are kept, and the relay fail/seed hooks remain |
| D62 | this ADR | the contract is pinned by `crates/nostream-relay/tests/inmemory_double.rs`, one test per divergence row plus the three smaller doubles |

### D59 — One implementation in relay testing, re-exported by services

`nostream-services` already depends on `nostream-relay` and its `testing` feature forwards
`nostream-relay/testing` (ADR 0034, D45). The four unified doubles therefore live in
`crates/nostream-relay/src/testing.rs`, and `crates/nostream-services/src/testing.rs` only
re-exports them (`InMemoryEventRepository`, `InMemoryUserRepository`,
`InMemoryDvmJobRepository`, `InMemoryNip05Repository`, `Trace`, `UpsertFailure`). Every
`nostream_services::testing::…` path in the services, CLI and `nostreamd` tests keeps working
without an import change, and the feature gate stays exactly where D45 put it.

`Trace` moved with them because the unified user double records the `user.upsert` and
`user.admit` entries that ADR 0036 D57 reads through the services doubles.

### D60 — The unified `InMemoryEventRepository` contract

The issue's sixteen rows resolve as follows. Where the two doubles disagreed, the chosen
contract is the one the trait docs or the two shipped backends already state, and the other
side's test was migrated if it relied on the loser.

| row | unified contract |
|---|---|
| `events()` | the stored records in insertion order |
| `create` on a duplicate | returns `0` and stores no second row (`EventRepository::create` doc: `0 on a duplicate event_id`) |
| recording of `create` | `creates()` records each accepted write; a duplicate rejected with `0` is not recorded |
| `upsert` replacement | replaceable and parameterized-replaceable rows replace their slot when they supersede the stored row (newer `created_at`, then smaller id); an older candidate returns `0`; non-replaceable rows append |
| `upsert_many` | records the call and persists `distinct_replacements(records)`, replacing an existing replaceable slot under the same `supersedes` rule, and returns the rows written |
| `find_by_filters` matcher | `Filter::matches` (ids, kinds, authors, since/until, tags, search) plus the seeded-unmatched and vanished test seams |
| `find_by_filters` ordering | each filter applies its own `limit` before the union is deduplicated; a filter with a `limit` orders newest-first by `created_at`, one without orders oldest-first, and timestamp ties keep insertion order — the direction both backends give |
| `count_by_filters` | counts every stored row matching any filter with `Filter::matches`; honours the filters instead of answering zero |
| `delete` | `delete_by_pubkey_and_ids` soft-deletes matching live rows, skips kinds 5 and 62, and returns the count |
| `delete_by_addresses` | soft-deletes the author's matching addressable rows at or before `not_after`, skips kind 62, and returns the count; the recorder stores one `(pubkey, kind, d, not_after)` entry per address |
| `delete_by_pubkey_except_kinds` | soft-deletes every live row of the author whose kind is not excluded and returns the count; the call is recorded |
| `delete_by_until` | the current seam is `delete_by_criteria` with `EventCleanCriteria::before` as the cutoff: `count_by_criteria` and `delete_by_criteria` both report the selected count, and the delete removes those rows |
| `purge` answer shape | `delete_expired_and_retained` records the options in `purge_calls()` and answers the `EventPurgeCounts` set by `answers_purge_counts`, defaulting to zeros |
| failure injection | the relay hooks are kept: `fail_create`, `fail_count`, `fail_reads`, `fail_upsert` (`UpsertFailure`), `upsert_answers_zero`, `fail_delete`, `fail_find_stored` |
| recorders | `events()`/`live_events()`/`creates()`/`upserts()`/`deletes()`/`address_deletes()`/`delete_except_kinds_calls()`/`create_many_calls()`/`upsert_many_calls()`/`reads()`/`purge_calls()` all record on the one type |
| page bound | `declare_page_bound` caps each filter page and `page_bound()` reports it; zero restores `MAX_PAGE_ROWS` |

The services tests that relied on the old per-call `address_deletes` tuple were migrated to
the per-address entry shape; `wot_graph.rs`'s newest-first expectation now passes because a
limited filter orders newest-first, and no relay test relied on `upsert_many` writing nothing
once the recorder and persistence both live on the unified type.

### D61 — The smaller doubles are unified as stateful supersets

All three move rather than staying split. Their contracts were recording-only on the
services side and stateful on the relay side, so the unified types keep the state and the
recorders:

- **Users**: `insert`, `upsert`, `admit_user`, `revoke_admission`, `set_vanished` and
  `find_admitted_pubkeys` read and write the stored `User` rows; `upserts()`, `admitted()`,
  `vanish_calls()`, `admitted_queries()` and `set_trace` record the calls; `fail_reads` stays.
- **DVM jobs**: the services implementation is the base (create, find, assign, update and
  find-pending all mutate rows and record `pending_calls`, `assigned` and `updates`), with the
  relay's `jobs()` view and `fail_writes` hook.
- **NIP-05**: stored verifications back `find_by_pubkey`, `list_verifications` and
  `delete_by_pubkey`; `set_pending` seeds `find_pending_verifications`; `upsert` stores and
  records in `upserts()`; `fail_reads` stays.

### D62 — The contract is pinned test by test

`crates/nostream-relay/tests/inmemory_double.rs` holds one test for each of the sixteen rows
above and three tests for the user, DVM-job and NIP-05 doubles. Each test states the unified
behaviour in its name and assertion, so a future divergence shows up as a failing contract
test rather than as drift between two copies.

## Consequences

- There is one `InMemoryEventRepository`, one `InMemoryUserRepository`, one
  `InMemoryDvmJobRepository` and one `InMemoryNip05Repository` behind the `testing` feature.
- Services tests can use every relay hook and relay tests can use every services recorder;
  the feature gate and the default-feature shipping build are unchanged.
- `find_by_filters` matches the backends' limit-direction ordering but keeps insertion order
  for equal timestamps, which keeps deterministic pages for tests that seed same-second rows.
- `#1210`'s drift is closed; the remaining split is only between the relay and services
  modules' non-double test seams.

**Amended by #1207**: D59's unified doubles moved to `nostream_storage::testing`, with
`nostream_relay::testing` and `nostream_services::testing` re-exporting them.
