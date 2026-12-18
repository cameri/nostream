# ADR 0038: A per-address share of the frame-memory budget

- **Status:** accepted (job 094, issue #992)
- **Deciders:** the rewrite team, on issue #992 and this job's spec; the issue chose the
  per-address share, the existing refusal path and the record, and left N to this ADR
- **Date:** 2026-12-18

## Context

ADR 0008 §6 (`docs/rewrite/decisions/0008-frame-memory-budget.md`) recorded the shared budget's
blast radius as a cost, not a defect:

> one address stays below its own 64-socket cap and still exhausts the budget — and then every
> other client's next frame is refused and its socket closed … and it is recorded here as a cost of
> it, not as a defect.

That is what #992 asked to supersede. The shared 256 MiB budget has no per-address ceiling, so an
address holding enough sockets can exhaust it below its own 64-socket cap and cause another
address's frame — including a new client's AUTH challenge — to be refused. The issue requires one
address to hold no more than `budget / N` however many sockets it has, while the global 256 MiB
budget remains the outer limit, the existing `Refusal::BudgetExhausted` / `1013`
`FRAME_BUDGET_REASON` refusal path stays, `max_connections_per_ip` does not change, and a
legitimate single-socket reader is not refused because another address is at its share.

## Decisions

| id | record | what |
|---|---|---|
| D63 | this ADR | the frame-memory budget keeps its 256 MiB limit and is divided into 32 per-address shares (`FRAME_BUDGET_ADDRESS_SHARES`), so one source address holds at most `budget / 32` (8 MiB at the shipped defaults) across every socket it has; a share refusal reuses `Refusal::BudgetExhausted` / `1013` `FRAME_BUDGET_REASON` and adds no refusal byte |

### D63 — N is 32, the share is derived from the budget, and the refusal stays the budget's

`FRAME_BUDGET_ADDRESS_SHARES` (`crates/nostream-relay/src/sink.rs:120`) divides the budget, and
`FrameBudget` (`crates/nostream-relay/src/sink.rs:129`) derives each address's share once in
`FrameBudget::new`: `limit_bytes / 32`, 8 MiB at the shipped 256 MiB budget. The derivation is the
two shipped numbers: 256 MiB is 32 × the 8 MiB default `frame_queue_bytes` bound. That makes 32 the
largest divisor whose share still holds one socket's whole queue bound; a smaller N lets one
address hold several full sockets' worth, and a larger N would make the share bind a legitimate
single socket below its own queue bound, which is the second charge #992 forbids. At 32, one
address can hold no more than one fully buffered socket (8 MiB) whatever its 64-socket cap, and a
single socket reading normally is never refused because another address is at its share.

The budget stays 256 MiB and remains the outer limit; `max_connections_per_ip` is unchanged and no
new refusal byte exists. A share refusal takes the existing `Refusal::BudgetExhausted` path: `1013`
with `FRAME_BUDGET_REASON` and no text frame. The divisor is a fixed 32 taken from the shipped
defaults rather than recalculated from each configured budget, so an operator who lowers
`network.frameMemoryBudgetBytes` below 256 MiB gets a share below 8 MiB and the share can bind one
socket before its own queue bound does.

**The caveat: this is accounted bytes, not RSS.** The unit is still `text.len()` (ADR 0008, *What
"frame memory" means here*), whose measured resident-per-queued ratio is 1.04×–2.83×. So 8 MiB
accounted per address is not an 8 MiB resident ceiling: at that ratio it can hold roughly 8.3–22.6
MiB resident, and the global 256 MiB accounted can hold roughly 266–725 MiB resident. The share
narrows who can hold the budget; it does not make either number a memory limit.

**The lifecycle is exact across both bounds.** Each socket holds a `FrameBudgetMember`
(`crates/nostream-relay/src/sink.rs:262`), created in `Relay::run_connection`
(`crates/nostream-relay/src/relay.rs:466`) from the same `peer.ip().to_string()` key
`ConnectionCap` uses; the map entry is inserted by `FrameBudget::member`
(`crates/nostream-relay/src/sink.rs:203`) on the first socket and removed by `FrameBudgetMember`'s
`Drop` (`crates/nostream-relay/src/sink.rs:311`) on the last. Admission charges the address share
first (`admit_bytes`, `crates/nostream-relay/src/sink.rs:330`) and then the budget; a global
refusal refunds the share it just charged. In `send_frame` (`crates/nostream-relay/src/sink.rs:514`),
a frame refused by either bound subtracts the frame's length from the socket's own queue, so all
three counters (`queued_bytes`, the address share and `accounted`) are left as they were. The drain
arm's `FrameSink::release` (`crates/nostream-relay/src/sink.rs:594`) returns bytes to the own
queue, the share and the budget together; `Account`'s `Drop`
(`crates/nostream-relay/src/sink.rs:409`) does the same for whatever was never written before the
membership drops. No exit leaks any of the three, and a dead address leaves no map entry.

**Test evidence.**

- `cargo test --locked -p nostream-relay --all-features` → `38 passed; 0 failed` in the lib target
  and `21 passed; 0 failed` in `tests/transport.rs`.
- `sink::tests::one_address_cannot_exceed_its_share_while_global_room_remains` — two sockets on one
  address fill its four-frame share; the next frame is refused `BudgetExhausted` with the global
  counter still at four frames and `accounted() < limit()`.
- `sink::tests::another_address_is_unaffected_while_one_is_at_its_share` — an address at its share
  refuses its own next frame while another address's socket is admitted, both shares accounted
  separately.
- `sink::tests::a_single_socket_is_not_refused_while_another_address_is_at_its_share` — one
  address holds its whole share; another address's single socket fills its own queue bound, drains
  it and sends again with `Refusal::None` and `refusals() == 0`.
- `sink::tests::the_budget_binds_across_sockets_and_is_shared` — 32 addresses at one frame each
  fill the budget; a 33rd address's frame is refused by the global bound and its share charge is
  refunded; releasing one written frame admits the next.
- `sink::tests::the_budget_release_refunds_only_the_closing_sockets_bytes` and
  `sink::tests::the_budget_is_never_over_committed_by_racing_senders` — the drop refund and the
  32-sender race leave both counters exact, and `tracked_addresses()` returns to zero.
- `tests/transport.rs::a_shared_budget_refusal_closes_the_socket_without_waiting_for_a_tick` — a
  socket idle on its own queue is closed with `1013` `FRAME_BUDGET_REASON` when its address's
  share is full, without waiting for a liveness tick.
