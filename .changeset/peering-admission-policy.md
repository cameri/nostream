---
"nostream": patch
---

fix(peering): apply the relay's admission policy to live feed events

A peer could previously push an event over the live peering feed that a local
client would have been refused for: the sync worker wrote live traffic through
the bulk-import persister, which applies vanish and delete semantics but not
content, tag, `created_at`, PoW, blocklist, admission or NIP-05 policy.

The admission decision is now shared with the normal `EVENT` path. Live peering
events are checked before they are stored or broadcast, so a blocked pubkey,
over-limit content, insufficient PoW or unverified author no longer reaches the
relay through a feed. Historical backfill keeps the policy-free batch persister.
