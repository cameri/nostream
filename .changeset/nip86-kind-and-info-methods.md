---
"nostream": minor
---

The NIP-86 management API can now manage event kinds and the relay information. `allowkind`, `disallowkind`, `listallowedkinds` and `listdisallowedkinds` change and read the kind whitelist and blacklist, and `changerelayname`, `changerelaydescription` and `changerelayicon` set `info.name`, `info.description` and `info.icon`. The relay lists NIP-86 in `supported_nips` of its relay information document while the API is on (`admin.enabled`, `admin.nip98.enabled` and at least one pubkey in `admin.nip98.allowedPubkeys`).
