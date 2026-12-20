# ADR 0031: The NIP-43 membership publisher skips a publish whose list did not change

- **Status:** accepted (job 073, issue #1401)
- **Deciders:** the rewrite team, on this job's spec; the issue named the no-op publish and the
  spec chose where the guard sits and what it may skip
- **Date:** 2026-12-09

## Context

`publish_membership_list` (`crates/nostream-relay/src/nip43_membership.rs`) derives the admitted,
not-vanished member set, reads the stored kind-13534 slot
(`crates/nostream-storage/src/repositories.rs:681-685`) and always builds, signs, upserts and
broadcasts a new list, with `created_at = max(now, stored.created_at + 1)`. One trigger makes
that cycle publish nothing new: a repeated kind-62 from an admitted key passes the handler's
gates, `VanishStrategy::execute` calls `set_vanished(true)` again (the same value) and then calls
the publisher unconditionally (`crates/nostream-relay/src/strategies/vanish.rs:45`). Today every
repetition writes a new row over the slot and sends a full list frame to every subscriber — up to
~780 KB per frame at the 10,001-tag cap.

The slot read carries only `(created_at, event_id)` (`ReconciliationItem`,
`repositories.rs:200-203`), so the member set the stored list names is only in its tags. Reaching
them is one more point read by id through `EventRepository::find_stored`
(`repositories.rs:672`), which returns the whole `EventRecord`, `deleted_at` included.

v3 (`14b7c200:src/utils/nip43-membership.ts`) republishes unconditionally for the same trigger.
Under `CLAUDE.md`'s rule — the TypeScript tree is the specification unless a decision record says
otherwise — that behaviour is legitimate only if this record says what changes and why.

## Decisions

| id | record | what |
|---|---|---|
| D33 | this ADR | the guard sits in `publish_membership_list` after the derived set and the slot read and before the clock, build, write and broadcast; it returns only when a live stored list's tags are exactly the builder's tags for the derived, truncated member sequence |
| D34 | this ADR | everything the guard cannot prove equal publishes: an absent slot, a missing row, a soft-deleted row, a `find_stored` error and any non-canonical tag list; the comparison is exact sequence, not set equality, and the error arm publishes rather than returning |
| D35 | this ADR | this is a deliberate v4 hardening divergence from v3's unconditional republish; the MCP and payments write paths do not call the publisher and are not given one by this change |

### D33 — The guard's rule and position

Inside `PUBLISH_LOCK`, after `find_admitted_pubkeys(QUERY_LIMIT)` has been truncated to
`MAX_MEMBERSHIP_LIST_ENTRIES` and after `find_stored_replaceable` has answered the slot, the
publisher reads the slot's row with `find_stored(&item.event_id)` and compares
`record.event.tags` against the derived member sequence with
`nostream_core::nip43::membership_list_tags_match` (`crates/nostream-core/src/nip43.rs`). When the
row is live and the tags match, the publisher returns before reading the clock, building,
signing, upserting or broadcasting: nothing is written and nothing is sent.

The position is the decision. Every caller of the publisher — the join and leave strategies and
the vanish strategy, plus any later caller — inherits the skip without knowing about it, and the
comparison runs under the same process-wide lock as the write, so no other publisher can move
the slot between the two reads. The comparison is on the truncated sequence the builder would
write, so a change past the 10,000-member cap is not a change to the list, and the stored list
is compared, not the pre-truncation query.

### D34 — The guard publishes everything it cannot prove equal

The skip condition is narrow: a slot exists, the row exists, `deleted_at` is `None`, and
`record.event.tags` is *exactly* the builder's tag list for the derived members — `["-"]` first,
then one `["member", <lowercase hex>]` per member in the derived order. A different order, a
duplicate, an extra tag, a tag of arity other than 1 or 2, a value the `Pubkey` parser refuses,
a missing `["-"]` and an empty stored list against members are all non-matches. It is exact
sequence, not set equality: a list a foreign producer wrote in another order is republished once
and canonicalised by that write.

The fall-through set is the rest of the state space, and each member publishes: an absent slot,
`Ok(None)` from `find_stored`, a row with `deleted_at` set, and a `find_stored` error. The error
arm warns in the function's existing style and then publishes rather than returning. The
asymmetry with `find_admitted_pubkeys` and `find_stored_replaceable` is deliberate: those two
supply the payload, so their failure leaves nothing to publish, while `find_stored` only decides
whether to skip — a read that only decides whether to skip must never become a new reason for a
membership change not to land. Publishing on the error path reproduces today's outcome for the
same state exactly.

### D35 — This is a v4 divergence, and the MCP and payments paths stay as they are

v3 republishes unconditionally for the same repeated kind-62, so this guard is a deliberate v4
hardening divergence and not a parity fix. The issue also asks that the MCP `administer` tool
and the payments `confirm_invoice` path inherit the guard. Neither calls the publisher today:
`crates/nostream-mcp/src/server.rs:951-966` and
`crates/nostream-services/src/services/payments_service.rs:193-199` write admission rows and
answer, and neither crate builds the `HandlerContext` the publisher takes. Giving them a
publisher call would need a new seam and a hub in those crates; this change does not add one, and
the stale-list gap those paths leave stays visible here rather than being silently claimed
closed.

### Revision precheck for direct publishes (#1469)

The relay shares the admitted set across its sockets. Under `PUBLISH_LOCK`, the publisher
reuses it only for the same user store and revision. It samples the revision before the scan
so a concurrent change invalidates the result on the next publish. A failed revision read
means an uncached scan. PostgreSQL sequences advance before commit, so the pooled reader takes
a nonblocking share lock on `users` just for the revision read. If a writer holds the table,
the reader falls back to the scan.

A repeat `set_vanished` with the same flag still returns one (ADR 0018). Both backends leave
`updated_at` and the revision unchanged in this case. This differs from v3 so another kind-62
cannot invalidate the cache just by touching the timestamp. The relay still stores the request,
answers it and checks the stored membership list as in D34.

## Consequences

- A repeated kind-62 whose vanish write changes nothing publishes nothing: the subscriber
  receives no frame, the slot and its `created_at` stand, and the request's `OK` is unchanged.
- A real change — a join, a leave, a vanish flag flipping — still publishes, because the derived
  set differs from the stored tags; the created_at rule and the upsert-wrote-nothing broadcast
  rule are untouched.
- A soft-deleted stored list is republished on the next publish, because the guard treats a
  `deleted_at` row as absent; a failed `find_stored` warns and publishes.
- An unchanged revision skips the 10,001-row scan after warm-up. A cache miss scans once.
  Both paths still read and compare the stored list before skipping the clock, build,
  signature, write and broadcast.
- `EventRepository::find_stored`'s contract now names two callers — the delete path and this
  publisher's stored-list comparison — and keeps the gate for every reader that answers a
  client: the comparison answers no REQ and compares the relay's own event, and a row a client
  must not see is still the right row to compare.
