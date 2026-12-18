---
---

relay: cap one address at 1/32 of the frame-memory budget

#992 divides the process-wide frame-memory budget into 32 per-address shares (8 MiB each at
the shipped 256 MiB budget), so one source address cannot exhaust the budget below its
64-socket cap; a share refusal uses the existing `BudgetExhausted` / `1013`
`FRAME_BUDGET_REASON` path. #1032 drops the pinned numbers from the refusal-pin test's
failure message, which `assert_eq!` already prints, so re-pinning no longer leaves stale
prose.
