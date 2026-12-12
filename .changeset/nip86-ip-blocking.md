---
"nostream": minor
---

Block and unblock IP addresses over NIP-86 with `blockip`, `unblockip` and `listblockedips`. `limits.connection.ipBlacklist` is now read: a blocked address cannot open a WebSocket connection or make an HTTP request, unless it is on `limits.connection.ipWhitelist`.
