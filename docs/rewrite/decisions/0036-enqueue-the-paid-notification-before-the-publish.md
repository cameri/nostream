# ADR 0036: The paid admission's notification is enqueued before the membership list is published

- **Status:** accepted (job 082, issue #1510)
- **Deciders:** the rewrite team, on this job's spec; the issue named the window and the spec chose
  the order, the crash-window oracle and the refusal to coalesce the walk's publishes
- **Date:** 2026-12-12

## Context

ADR 0033 D41 gave `confirm_invoice` its publisher and fixed the order as admission, publish, then
outbox enqueue. That order has a window: the publish awaits five times inside it, and a process or
task that stops at one of those awaits leaves the invoice confirmed, the admission written and no
paid notification.

`PaymentsService::confirm_invoice`
(`crates/nostream-services/src/services/payments_service.rs`) runs the three guards, the invoice
confirmation, the fee sum, `admit_user`, `self.membership_list.publish()` and the
`ADMISSION_INVOICE_PAID` enqueue. At the base commit the publish sits between the admission and the
enqueue. The publish is fire-and-forget — `MembershipListPublisher::publish` returns `()`
(`crates/nostream-relay/src/nip43_membership.rs:87`) and every arm inside it returns `()`: the read
and build failures warn and return (`:129-133`, `:150-155`, `:181-185`), the stored-row read error
at `:171` warns and continues to the build, deliberately — a read that only decides whether to
skip must not stop a membership change from landing (`:157-161`) — the upsert's `Err` arm at `:199`
warns and the function ends, and the skip guard returns with nothing to publish (`:162-169`). So a
publish that fails is not the hazard: every path still reaches the enqueue. The hazard is the
future **ending** while parked inside the publish.

Nothing repairs the lost notification. The invoice leaves the pending page when it is confirmed
(`crates/nostream-storage/src/lmdb/invoices.rs:39-59`; Postgres reads `WHERE status = 'pending'`,
`crates/nostream-storage/src/postgres/invoices.rs:133-139`), so the walk's confirm-on-change never
returns it; the outbox only retries rows that exist
(`crates/nostream-services/src/services/notification_outbox_service.rs:47`); and the 60 s reconcile
worker republishes the stored list (`crates/nostream-services/src/workers/membership_list.rs:52-60`),
not the notification.

## Decisions

| id | record | what |
|---|---|---|
| D55 | this ADR | `confirm_invoice` enqueues the paid row before it publishes; the publish stays in the method after the enqueue and inside the admission predicate; this reverses ADR 0033 D41's order and only its order |
| D56 | this ADR | the crash window is the future ending at one of the five awaits inside `publish()`, not a publish error; nothing retries a missing row, and the order is the only in-process repair; the enqueue's own write failure is not covered because the storage seam carries no cross-repository transaction (ADR 0003; ADR 0011 D3) |
| D57 | this ADR | the acceptance is the crash-window test, not a call-order trace, which cannot see this flow; two regression tests keep the publish and the unconditional paid row |
| D58 | this ADR | coalescing the walk's up-to-one-publish-per-invoice is rejected for this change: it moves the publish out of `confirm_invoice` and changes when an admission becomes visible |

### D55 — The order: enqueue, then publish

`confirm_invoice` evaluates the admission predicate once into a local, admits under it, enqueues
`ADMISSION_INVOICE_PAID`, and then publishes under the same local:

```text
admit_user(...)                        # only when the predicate holds
notification_outbox.enqueue(PAID, ...) # always, outside the predicate
membership_list.publish()              # only when the predicate holds
```

The publish does not move out of the method and does not leave the admission predicate: a confirm
that admits nobody still calls neither, and a confirm that admits calls both. D41's text is left as
it was and carries a pointer here, because D41 is its own record of what that change decided. This
reverses D41's **order** and nothing else — the publisher, its gate, `PUBLISH_LOCK`, the derived
scan, the guard, `created_at = max(now, stored + 1)` and the counted broadcast are unchanged, and
`publish()` keeps its `()` signature, so a failed publish still leaves the confirm `Ok`.

The enqueue stays outside the admission predicate on purpose: the paid row is a payment
notification, not an admission notification, so a below-fee payer and a whitelisted payer each
still get exactly one row. Moving it inside the predicate would silently redefine what the
notification counts.

### D56 — The crash window, and why the order is the repair

Five awaits sit inside `publish()` between its gate and its return, and a future dropped at any of
them leaves the window open:

| # | await | line | when |
|---|---|---|---|
| 1 | `PUBLISH_LOCK.lock().await` | `crates/nostream-relay/src/nip43_membership.rs:125` | always, once the gate passes |
| 2 | `users.find_admitted_pubkeys(QUERY_LIMIT).await` | `crates/nostream-relay/src/nip43_membership.rs:127` | always |
| 3 | `events.find_stored_replaceable(…).await` | `crates/nostream-relay/src/nip43_membership.rs:144-148` | always |
| 4 | `events.find_stored(…).await` | `crates/nostream-relay/src/nip43_membership.rs:163` | only when a stored slot exists |
| 5 | `events.upsert(&record).await` | `crates/nostream-relay/src/nip43_membership.rs:189` | only when the guard's comparison differs |

Two cancellations end the future there: SIGKILL or power loss, and the supervisor's drain —
`Scheduler::run` waits `drain_deadline` and then calls `tasks.abort_all()`
(`crates/nostream-services/src/scheduler.rs:158-171`), which drops the pass future wherever it is
parked; no timeout wraps `walk_invoices`
(`crates/nostream-services/src/workers/maintenance.rs:182-185`).

The consequence of stopping at any of the five is the same: the invoice is confirmed, so the next
pending page does not return it (`crates/nostream-storage/src/lmdb/invoices.rs:39-59`;
`crates/nostream-storage/src/postgres/invoices.rs:133-139`); the outbox claims only rows that exist
(`crates/nostream-services/src/services/notification_outbox_service.rs:47`); and the reconcile tick
repairs the stored list, not the notification
(`crates/nostream-services/src/workers/membership_list.rs:52-60`) — ADR 0033 D43's "repaired by the
next tick" is about the list. With the row written first, the outbox has something to claim, and
that is the whole in-process repair this change adds.

**Not covered:** the enqueue's own write can still fail, and then the `?` returns before the
publish and no row exists either way — for that path the stored list waits for the reconcile tick
(≤ 60 s) and the row is lost exactly as it was before this change. Closing it needs a transaction
across the invoice, admission and outbox writes; the storage seam carries no cross-repository
transaction today (ADR 0003; ADR 0011 D3).

### D57 — The acceptance is the crash window, not a call trace

The shared `testing::Trace` (`crates/nostream-services/src/testing.rs:67-92`) is wired to the users,
invoices, outbox and processor doubles, but the invoice double's `confirm_invoice` pushes nothing
(`crates/nostream-services/src/testing.rs:901-915`) and the event double has no trace field. The
only entries this flow produces are `user.admit` (`:1051`) and `outbox.enqueue` (`:1159`), so
`[user.admit, outbox.enqueue]` is identical under either order — an order assertion would pass at
the base commit and prove nothing.

The oracle is therefore a dropped future: a `UserRepository` delegating to the services double,
whose first `find_admitted_pubkeys` call signals on a channel and then parks on a `oneshot`, and a
`tokio::select!` that completes on the signal and so drops the `confirm_invoice` future at the scan.
The assertions are that the admission was written and exactly one `admission.invoice.paid` row
exists at that instant. At the base order the row is absent; with D55's order it is present. A run
in which `confirm_invoice` completes instead of being dropped fails the test, as does a publish
that never reaches its scan.

Two regression tests keep the rest of the behaviour: one asserts that an admitting confirm still
writes exactly one paid row and one stored list (so a fix that drops the publish fails), and one
asserts that a below-fee and a whitelisted payer each write exactly one paid row and publish nothing
(so a fix that moves the enqueue inside the predicate fails).

### D58 — The walk's per-invoice publish is not coalesced

The walk publishes up to once per admitting invoice in a page of ten
(`PENDING_INVOICE_PAGE_SIZE`). Coalescing one publish after the loop would be sound for content —
the list is derived at publish time, the guard compares whole sequences, and `created_at` advances
once per page instead of once per invoice — but it moves the publish out of `confirm_invoice`, so a
callback-confirmed admission would wait for the reconcile tick's ≤ 60 s instead of becoming visible
with the call. When a confirmed admission becomes visible to readers is a different question from
this crash window, and the stubbed callback controllers (#867) will be a second caller with the
same expectation. Rejected for this change.

## Consequences

- A confirm that stops inside its publish has already written its paid row; the outbox delivers it
  on the next pass.
- A confirm that admits still publishes the list after the enqueue, in the same call and under the
  same predicate; a confirm that admits nobody still writes its paid row and publishes nothing.
- An enqueue whose own write fails now returns before the publish, so that confirm's list change
  waits for the reconcile tick; the row is lost for the same reason as before, because the
  storage seam carries no cross-repository transaction (ADR 0003; ADR 0011 D3).
- The walk publishes once per admitting invoice as before; coalescing is D58's rejected option and
  its own future decision.
