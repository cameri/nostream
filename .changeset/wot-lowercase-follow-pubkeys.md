---
'nostream': patch
---

fix(wot): use one lowercase form for every pubkey in the trust graph and its cache

The value of a `p` tag in a contact list is any string, while an event's author is always lowercase hex. The Web of Trust graph kept a followed pubkey as it was written, so an uppercase spelling could sit in the graph and in the `wot:follows:` cache next to the lowercase form of the same account, and an account the graph had reached only through an uppercase tag did not trigger a rebuild when its own contact list changed. The graph and its cache keys now lowercase every pubkey they take in, including entries an earlier version left in the cache, and a `p` tag without a value is ignored. A `wot.seedPubkey` written in uppercase, which its pattern allows, is read as the same lowercase pubkey, so the seed is the account whose events are lowercase.
