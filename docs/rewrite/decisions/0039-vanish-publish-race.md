# ADR 0039: A publish that races a kind-62 vanish is refused under a per-author relay lock

- **Status:** accepted (issue #975, decision recorded 2026-12-22)
- **Deciders:** the rewrite team, on issue #975; the issue opened the race and its 2026-12-22
  decision chose the refusal, the per-author relay lock and the deviation from the capture
- **Date:** 2026-12-22

## Context

`handlers::event::handle` (`crates/nostream-relay/src/handlers/event.rs:58`) checks whether an
author has vanished once per inbound event, in `is_blocked_by_request_to_vanish` (`:471`, called
at `:123`), before the strategy runs. Each `EVENT` frame's handler is a future spawned into the
socket's `JoinSet` (`crates/nostream-relay/src/relay.rs:507`, `:738`), so an author's publish and
its kind-62 request run as two interleaved tasks. `VanishStrategy::execute`
(`crates/nostream-relay/src/strategies/vanish.rs:24`) deletes the author's events except other
kind-62 requests (`:34`), stores the request (`:38`), marks the pubkey vanished (`:43`) and
publishes the membership list (`:46`).

That leaves this interleaving open:

1. a publish from author A passes `is_blocked_by_request_to_vanish` — the flag reads `false`,
2. A's kind-62 runs `delete_by_pubkey_except_kinds`, creates the request and calls
   `set_vanished(A, true)`,
3. the publish from step 1 stores its event.

Reads exclude soft-deleted rows (`events.deleted_at`, e.g.
`crates/nostream-storage/src/postgres/events.rs:199`), not vanished authors, so the event stored
at step 3 is readable. Moving `set_vanished` earlier does not close the window: the publish has
already passed the check.

The TypeScript capture has the same window in the same order: one `isVanished` check before
dispatch (`src/handlers/event-message-handler.ts:423-425`) and a strategy that deletes, creates
and calls `setVanished` (`src/handlers/event-strategies/vanish-event-strategy.ts:22-26`). The
port reproduced it because parity was the job. Issue #975 opens it as a decision because closing
it departs from the capture.

The handler context is one socket's: `HandlerContext`
(`crates/nostream-relay/src/handlers/context.rs:31`) is built per connection by
`Relay::handler_context` (`relay.rs:279`). State shared across sockets sits on `Relay`
(`relay.rs:176`) and reaches every socket through `HandlerContext::new`: the rate limits, the
hidden-content mirror, the membership cache and the adaptive-PoW state.

The issue left two questions open: how to close the window — read-time filtering, a write-seam
check, or per-author coordination — and what the losing publish does — refuse it, or store it
and sweep it.

## Decisions

| id | record | what |
|---|---|---|
| D64 | this ADR | a publish that loses the race to a kind-62 is refused with the existing `blocked: request to vanish active for pubkey` reason; it is not accepted and then swept |
| D65 | this ADR | the relay serializes an author's ordinary publishes and kind-62 requests with a shared per-author async lock registry across sockets, held from the vanish admission check through event strategy execution; no storage API change and no read-time vanished filtering |
| D66 | this ADR | the change is an intentional improvement over the capture, which has the same race, recorded as a deviation rather than a parity repair |
| D67 | this ADR | both orders are covered by deterministic tests gated in the in-memory store; the accepted cost is per-author serialization from the gate through strategy completion |

### D64 — The losing publish is refused, with the reason the gate already returns

When the vanish holds the lock first, the publish reaches
`is_blocked_by_request_to_vanish` after the vanish has finished, reads `is_vanished == true`, and
takes the existing `Gate::Refused("blocked: request to vanish active for pubkey")` path
(`handlers/event.rs:484-487`), answering `["OK", <id>, false, "blocked: request to vanish active
for pubkey"]`. No new reason string is added.

That is the answer a publish arriving after the vanish already gets, so both orders produce the
same outcome the sequential order produces. Accept-then-sweep was rejected: it hands the client
`OK true` for an event the relay intends not to keep, and the sweep is a second write path that
has to find the event again after it was stored — if the sweep fails, the event is alive, which
is the bug the decision exists to close.

### D65 — A per-author lock registry on the relay, from the vanish check through the strategy

Every event that reaches the vanish admission check takes its author's async lock
(`event.pubkey`), the check runs inside the critical section, and the lock is released when the
handler returns or its future drops. The section spans `is_blocked_by_request_to_vanish`
(`event.rs:123`), the remaining gates, and `Strategy::execute` (`:160`) including its store
writes and its frames. Both sides take the same entry: a kind-62 is an event from the same
author and acquires its own author's lock before `VanishStrategy::execute` runs, even though the
gate itself returns `None` for kind-62 (`event.rs:476`). A kind-62 from A and a publish from A
therefore never execute concurrently.

The registry is process-wide relay state: a field on `Relay` (`relay.rs:176`) beside `limits`,
`hidden` and `membership_cache`, handed to `HandlerContext::new` (`relay.rs:279`,
`handlers/context.rs:60`), so every socket's context — and so every spawned handler — resolves
the same entry. A per-socket field would not serialize two sockets of the same author, and a
lock owned by the connection loop would not serialize the handlers either, since both pulses
are spawned futures. An entry is dropped once no handler holds or waits on it, so the map holds
authors in flight, not every author ever seen.

The lock is a mutex, not a queue: two pipelined publishes of one author still enter the section
in whichever order their tasks are scheduled, which is the unordered dispatch ADR 0005 records.
The lock fixes the vanish boundary and establishes no order between two publishes.

No storage API changes: `delete_by_pubkey_except_kinds`, `create`, `set_vanished` and
`is_vanished` keep their signatures and both backends are unchanged. Read-time filtering of
vanished authors was rejected — it would put the `users` store's answer in front of every event
query and change their shape and index needs, as the issue notes. A write-seam re-check in the
store was rejected for a different reason: a second `is_vanished` at `create` still leaves a
window between its read and its write, and it moves the policy into a layer that does not own
the admission gate. The relay is where the gate and the strategy meet, with the author's key in
hand.

### D66 — An intentional improvement over the capture

The capture has the race (`src/handlers/event-message-handler.ts:423-425` and
`src/handlers/event-strategies/vanish-event-strategy.ts:22-26`), so the sequence that v4
refuses is one the capture stores and leaves readable. v4 refuses it and names that as a
deviation. This is the kind of stronger rule ADR 0005 took for `AUTH` ahead of a pipelined
`REQ` (§"Inbound dispatch order"): a real-client guarantee a parity port may take deliberately
rather than reproduce, recorded here because the code shows the rule and this record shows it
is not parity drift. Every sequential case is unchanged, and the refusal string is the gate's
own.

### D67 — Deterministic tests for both orders, and the cost accepted

The two orders are both covered in `crates/nostream-relay/tests/handlers.rs` (which already
holds `a_vanished_pubkey_is_blocked`, `:641`), with the order forced through a gate in the
in-memory store (`crates/nostream-relay/src/testing.rs`), not left to the scheduler — a
`yield_now` or two bare `spawn`s can pass on the base commit, as ADR 0005 measured for its own
pair.

- **Publish before vanish is deleted by vanish.** The publish's store call is held at its
  completion while the kind-62 is spawned; the kind-62 cannot proceed past the lock until the
  publish releases; after both complete the publish is not found and the kind-62 is stored with
  `is_vanished` true.
- **Vanish before publish receives the refusal.** The vanish is parked inside its critical
  section while a publish from the same author is spawned; the publish has not produced a frame
  before the release; after the release it receives
  `["OK", <id>, false, "blocked: request to vanish active for pubkey"]` and is not stored.

**Cost accepted:** an author's events serialize from the vanish check through the end of
strategy execution, which includes the strategy's store reads and writes; the vanish arm also
holds its author's lock across its membership publish, including `PUBLISH_LOCK`
(`crates/nostream-relay/src/nip43_membership.rs:184`). Different authors do not contend. The
publisher takes no author lock, so the two levels stay ordered and there is no cycle; and the
acquire point sits after the rate-limit and validation gates, so a refused or rate-limited
event never queues on an author's lock.

## Consequences

- A publish from an author whose kind-62 completes first is refused with the existing vanish
  message and is not stored; a publish that acquires the lock first is stored and then deleted
  by the vanish's own delete.
- An author's events run one at a time between the vanish check and the end of strategy
  execution; other authors stay parallel.
- No storage query, index or backend changes; no read-time vanished filtering was introduced.
- The behavior is an intentional departure from the TypeScript capture, which still has the
  race; recorded here as ADR 0005 records its own stronger rules.
- The relay gains one process-wide registry of per-author locks; an entry lives only while an
  author's handlers hold or wait on it.
