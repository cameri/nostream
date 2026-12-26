# ADR 0033: A keyless revoke is republished by the daemon's reconcile loop

- **Status:** accepted (job 077, issue #1468)
- **Deciders:** the rewrite team, on this job's spec; the issue named the stale list and the
  spec chose the publisher's shape, the payments call site and the reconcile worker
- **Date:** 2026-12-11

## Context

The relay-signed kind-13534 membership list is published by `publish_membership_list`
(`crates/nostream-relay/src/nip43_membership.rs`) from three relay strategies: a kind-28934 join
(`crates/nostream-relay/src/strategies/join_request.rs:122`), a leave
(`leave_request.rs:94`) and a kind-62 vanish (`vanish.rs:46`). Every other membership
write leaves the stored list naming a pubkey the write removed, and a client reading the list
over an ordinary REQ sees that key as a member.

Two writers never published it:

- `AdminMcp::administer` (`crates/nostream-mcp/src/server.rs:951-969`) applies one of four store
  writes — `admit_user`, `revoke_admission`, `set_vanished(true)`, `set_vanished(false)` — and
  reads the row back. `AdminState` holds the stores and a clock but no `RelayKeySource` and no
  `broadcast::Sender` (`crates/nostream-admin/src/state.rs:285-304`), and the `--mcp-stdio`
  sidecar is a process of its own that shares only the LMDB store
  (`crates/nostream-storage/src/lmdb/mod.rs:334-336`). It is documented with a token file and no
  relay key (`deploying.md:376-420`).
- `PaymentsService::confirm_invoice`
  (`crates/nostream-services/src/services/payments_service.rs:180`) has no publisher call. The
  issue says it revokes; **the code admits** —
  `crates/nostream-services/src/services/payments_service.rs:208-212` is
  `if admission_fee > 0 && amount_paid_msats >= admission_fee { users.admit_user(…) }`, and
  `revoke_admission` is called nowhere in `crates/nostream-services` outside the doubles. v3
  does the same: `src/services/payments-service.ts:225,231` calls `admitUser` on both the plan
  and the admission-fee branch, and the capture's only `revokeAdmission` is the leave strategy.
  So the gap here is the opposite direction: a paid admission is not announced.

A third writer was the relay itself: a publish that failed, was cancelled or had not yet run
left the previous stored list intact, and nothing republished it until the next membership
change.

ADR 0031 (D33–D35) added the state-change guard, and D35 deferred exactly this debt: "the MCP
and payments write paths do not call the publisher and are not given one by this change".

## Decisions

| id | record | what |
|---|---|---|
| D40 | this ADR | the publisher becomes `MembershipListPublisher`, and `publish_membership_list` delegates to it; the gate, `info.self` rule, lock, derived scan, truncation, guard, `created_at` rule, build, upsert and counted broadcast are unchanged |
| D41 | this ADR | `confirm_invoice` publishes immediately after the admission it performs, and nothing on its non-admitting path |
| D42 | this ADR | a `membership-list` reconcile worker publishes once per interval, first tick one interval after start; it is the only new trigger, and it is what closes the sidecar's keyless write |
| D43 | this ADR | the failure mode is "the guard repairs it": no retry, no dirty flag, no new store row or trait; a failed publish is repeated by the next reconcile tick or the next membership change because 0031 D34's exact-sequence comparison runs on every publish. This discharges 0031 D35 |
| D44 | this ADR | sidecar signing and a dirty flag are rejected, for the reasons below |

### D40 — The publisher is a value, and the handler's function delegates to it

`MembershipListPublisher::new(settings, clock, events, users, keys, broadcast)` carries the six
collaborators a `HandlerContext` supplies, and `publish()` holds the old body. The rules are
relocated, not revised: the same `nip43.enabled && publish_membership_list == Some(true)` gate,
the same `resolve(settings.info.relay_url)`, the same `info.self` refusal, the same
`PUBLISH_LOCK` taken after the gate and held across the whole read-modify-write, the same
10 001-row query and 10 000-entry truncation, the same `find_stored_replaceable` slot read and
`find_stored` comparison, the same `created_at = max(now, stored + 1)`, and the same
`broadcast.send` only when the upsert counted a row. `publish()` returns `()` and every refusal
is a `warn!` and a return, so no caller learns that a publish failed — as before.

`publish_membership_list(&HandlerContext)` keeps its signature and becomes the six-field
delegation, so the three strategies and their tests are untouched. The extracted type is what
lets a process that holds no handler — the payments service, the daemon's worker — carry the
same rules rather than a copy of them.

### D41 — The payments path publishes the admission it actually performs

`confirm_invoice` builds its publisher once in `PaymentsService::new`, from the same relay key
and hub the service already holds, and calls it immediately after `admit_user` succeeds, before
the outbox enqueue. A confirm that does not admit — the fee is zero, the payer is whitelisted
out of every schedule, or the paid amount is below the sum — publishes nothing, because the
call sits inside the same predicate that gates the admission. The call is fire-and-forget, as
`join_request.rs:122` treats it: the publisher never fails and the confirm still returns `Ok`.

**Amended by #1510** (ADR 0036, D55–D58): the order is reversed — `confirm_invoice` enqueues the
paid notification before it publishes the membership list. The publish still follows the admission
it performs, inside the same predicate, and nothing else in D41 moves.

### D42 — One interval-first reconcile worker, and the sidecar does not sign

`MembershipListWorker` (`crates/nostream-services/src/workers/membership_list.rs`) holds one
publisher and one interval and publishes once per tick:

```text
interval_at(now + interval, interval) with MissedTickBehavior::Delay
select! { shutdown.wait_for_drain() => Ok(()), tick => publish().await }
```

The first tick is one interval after start, so a restart publishes nothing by itself, and a tick
awaits its publish, so ticks cannot overlap. It is registered beside the maintenance pass in
`crates/nostreamd/src/workers.rs`, with
`MEMBERSHIP_LIST_RECONCILE_INTERVAL_MS = 60_000` — the same figure as the maintenance interval.
An unchanged tick costs one `find_admitted_pubkeys` scan and at most one point read; a tick whose
derived set differs also builds, signs and upserts a row and broadcasts it, which is the publish
the change exists for; a tick with the gate off is two settings reads and no scan.

This is why the sidecar needs no publisher: the door writes the store, and the daemon — the one
process that holds the relay key and the hub — reads that same store and signs. The reconcile
window is one interval plus one publish; the list is served by an ordinary REQ between
publishes, as in v3.

### D43 — The failure mode is the guard, and this discharges ADR 0031's D35

No retry loop, no backoff, no per-publish timer, no boot publish, no dirty flag, no new store
row or trait. A failed publish keeps its `warn!` and return; the stored list stays stale until
the next publish. That publish — the next reconcile tick, or the next join, leave, vanish or
admission — recomputes the derived sequence and compares it with the stored row's tags
(0031 D33/D34); a sequence that differs is written with `created_at = max(now, stored + 1)`, and
a sequence that matches writes nothing. So the guard that skips a no-op publish is also the
mechanism that repairs a failed one, and a revoked key disappears on the next tick even when the
revoke's own publish failed. `a_failed_publish_is_repaired_by_the_next_membership_change` pins
it at relay level.

D35 of ADR 0031 is discharged by this record: the MCP path is covered by the reconcile loop and
the payments path by D41. ADR 0031's text is left as it was, because D35 is its own record of
what that change did not do.

**Amended by #1510** (ADR 0036, D56): the repair described here covers the stored membership list,
not the paid notification. A confirm's notification is enqueued before its publish begins, so the
window this record's guard repairs is the list's; a notification whose own write is lost is not
repaired by the reconcile tick, because the storage seam carries no cross-repository
transaction (ADR 0003; ADR 0011 D3).

### D44 — The rejected alternatives

**The sidecar signs the list itself.** Rejected: `AdminState` and `AdminStateConfig` carry no
`RelayKeySource` and no hub, and `admin_http::compose` takes neither, so a publisher there would
need a new seam through every composition; the sidecar's documented environment is a token file
with no relay key (`deploying.md:376-420`), so the publish would hit the publisher's own
`resolve` arm and silently no-op; `PUBLISH_LOCK` is a process-local `static`, so a sidecar
publish would not be serialised with the relay's read-modify-write; and the replaceable
equal-second tie-break resolves by event id (`crates/nostream-storage/src/postgres/events.rs:27`),
so a second, fresher publisher can lose the slot to the older row it was meant to replace.

**A dirty flag, in the store or in process.** Rejected: no repository holds relay state (the
nine traits are events, invoices, users, nip05, invites, dvm jobs, reports, delivery log,
outbox), and a flag in `AdminState::AdminRuntime` or a `nostream-relay` static is per-process —
the sidecar that would set it is a different process from the relay that would read it. It also
buys nothing the guard does not already do: `find_stored` compares the stored tags with the
derived sequence on every publish, so "stale" needs no marker, only the next publish to happen —
and the reconcile worker is that trigger. A flag would add a write per revoke and a sixth state
to keep true, and could still be lost with the process.

## Consequences

- A revoke through the MCP door is reflected in the stored list within one reconcile interval
  plus one publish, and a paid admission is republished immediately by the confirm that admits.
- A failed publish is repaired by the next tick or the next membership change; nothing retries
  within the failing call, and no caller learns it failed.
- An unchanged admitted set still writes and broadcasts nothing, including on a reconcile tick:
  `an_unchanged_admitted_set_publishes_nothing` and `a_tick_with_an_unchanged_list_writes_and_broadcasts_nothing`.
- The MCP crate's `src/` is untouched: the door stays a writer, and the daemon signs.
- The interval is fixed at 60 000 ms; a shorter one is a later decision, not a setting. The
  cost is bounded to one admitted-set scan per minute at the existing 10 001-row cap.
- The publisher and the reconcile loop are declared as one unit
  (`crates/nostream-relay/spec/nip43-membership.unit.toml`, 29 stories across four targets):
  the import scan covers `nip43_membership.rs` only, and the two call sites in
  `nostream-services` and `nostream-mcp` are pinned by their stories' tests, not by the layer
  rule.

**Amended by #1207**: D40's publisher moved to `nostream_storage::nip43_membership::MembershipListPublisher`, shared by the relay, services and MCP.
