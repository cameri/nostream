---
---

perf(relay): build the read guard once per delivery and read the authenticated set only for restricted kinds (#1308)

The stored read built `read_authorization_guard()` for every delivered row, cloning the restricted-kind list and the socket's authenticated set under the session lock each time, even with restricted reads off, where the set is never consulted. The guard now holds only the restricted kinds, is built once per REQ (and once per live dispatch, as before), and snapshots the authenticated set only when asked about an event of a restricted kind. Rust-only; no published package changes.
