---
"nostream": patch
---

fix(peering): apply the relay's admission policy to live feed events

A peer could previously push an event over the live peering feed that a local
client would have been refused for: the sync worker wrote live traffic through
the bulk-import persister, which applies vanish and delete semantics but not
content, tag, `created_at`, PoW, blocklist, admission or NIP-05 policy.

The admission decision is now shared with the normal `EVENT` path. Live peering
events are checked before they are stored or broadcast on the live path, so a
blocked pubkey, over-limit content, insufficient PoW or unverified author no
longer reaches the relay through a live feed. Fetched reconciliation events keep
the policy-free backfill path. Socket-only checks (rate limits, AUTH-derived author
identity and protected events) stay on the local path. Accepted live events feed
the adaptive PoW rate, and a live kind-0 profile starts the same NIP-05
verification as a local one, guarded so a late lookup cannot restore a replaced
identity. Historical backfill keeps the policy-free batch persister.
