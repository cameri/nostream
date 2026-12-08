---
---

fix(relay): bound the rate-limiter store per prefix, not per store (#1189)

`Store::admit` refused every new key once the store held `MAX_STORE_KEYS` (65,536), so one IPv6
`/64` could mint the whole cap in 144 ms and a real client behind another network was answered
`429` for the login scope's 900 s TTL. A key is now refused only when its own prefix — IPv6
`/64`, IPv4 `/24`, a v4-mapped address's embedded `/24`, or the whole key when its leading
segment is not an address — holds that many live keys, and the per-prefix map is itself capped
at 65,536 live prefixes and kept level by the existing sweep. `MAX_STORE_KEYS` does not move
and nothing is displaced. The prefix derivation is `nostream_relay::limits::key_prefix`; ADR
0029 records the decision (D27–D30). Rust-only: no published package changes.
