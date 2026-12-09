---
"nostream": minor
---

The relay can be managed over NIP-86. A client `POST`s `application/nostr+json+rpc` to the relay URL, signed with a NIP-98 event that binds the body with its payload tag, from a pubkey in `admin.nip98.allowedPubkeys` (and with `admin.enabled` and `admin.nip98.enabled` on). `supportedmethods`, `banpubkey`, `unbanpubkey`, `allowpubkey`, `unallowpubkey`, `listbannedpubkeys` and `listallowedpubkeys` read and change the pubkey blacklist and whitelist the admin console already edits. A session cookie is not accepted on this route. Event, kind, IP and relay-information methods are not part of this change, and the relay does not list NIP-86 in its `supported_nips` yet.
