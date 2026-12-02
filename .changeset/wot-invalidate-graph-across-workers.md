---
'nostream': patch
---

fix(wot): rebuild the trust graph of every worker when a contact list changes it

Each worker keeps its own Web of Trust graph, and only the worker that handled a contact list rebuilt it. The other workers kept granting a proof-of-work discount for a relationship the author had just removed, until their next rebuild, which could be a whole `wot.refreshIntervalHours` away. A worker that applies a contact list now publishes a token in the cache, and every worker compares it with the one its graph was built under and rebuilds when it differs, and asks again if that rebuild fails, spaced out by `wot.minRebuildIntervalSeconds` like a rebuild for a contact list it handled itself. A lookup reads the token at most once a second. If the cache cannot be read or written, the worker keeps answering from its own graph.
