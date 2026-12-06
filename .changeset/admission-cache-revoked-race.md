---
"nostream": patch
---

A member who left (NIP-43 leave request) could keep publishing for up to five minutes. An admission check that had read the member as admitted before the leave could write its "admitted" verdict to the cache after the leave had deleted the cached one, and the stale verdict was then trusted for its whole lifetime. The check now reads the admission again once the verdict is cached, and removes the entry and turns the sender away if the member has left in the meantime.
