---
"nostream": minor
---

Serve NIP-11 on the public relay listener: add the `peering` block, resolve `self` from the
relay signing key, and answer `GET /` with `application/nostr+json` even when the admin surface
is off.
