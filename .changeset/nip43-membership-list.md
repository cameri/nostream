---
---

nip43: publish the relay-signed kind-13534 membership list (#1366)

The rewrite now has v3's membership list: `nip43.publishMembershipList` gates a
relay-signed kind-13534 replaceable event listing every admitted, not-vanished member,
republished after every successful join, leave or vanish. The list carries the NIP-70 `-`
tag and one `member` tag per pubkey in ascending order, is capped at 10,000 entries, and is
stored and broadcast only when the upsert wrote a row. Default off, because publishing it
makes every member's pubkey public.
