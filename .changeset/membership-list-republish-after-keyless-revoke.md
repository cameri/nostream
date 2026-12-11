---
---

feat(services): republish the membership list after a keyless revoke (#1468)

The daemon now reconciles the relay-signed kind-13534 list once a minute, and a paid admission republishes it, so a revoke or admission written by a process with no relay key is no longer left unannounced.

The relay-signed kind-13534 list was only republished by the join, leave and vanish strategies, so a revoke through the keyless `--mcp-stdio` door left the revoked pubkey named until the next membership change, and `confirm_invoice` announced neither the admission it performs nor the list. The publisher is now `MembershipListPublisher`, the payments confirm publishes after the admission it performs, and a daemon-side reconcile worker republishes once per 60 s so the sidecar's store write is signed by the one process that holds the key. The failure mode is ADR 0031's state-change guard: a failed publish is repaired by the next tick or the next membership change, with no retry and no dirty flag. ADR 0033 records the decisions. No TypeScript package changes.
