---
"nostream": patch
---

A deletion request (kind 5) that names an earlier deletion request no longer deletes it. NIP-09 says such a request has no effect and that relays should keep serving deletion requests, but the relay soft-deleted the earlier one, so clients stopped seeing it. The new request is still stored. Imports and peering sync, which delete through the same statement, behave the same way.
