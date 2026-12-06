---
"nostream": patch
---

fix(nip05): refuse IPv6 addresses carrying a private IPv4 in the NIP-05 egress guard

A NIP-05 domain is author-controlled, so the egress guard now extracts the IPv4 embedded in NAT64 `64:ff9b::/96`, 6to4 `2002::/16` and Teredo `2001::/32` forms and applies the same v4 refusal list a plain IPv4 gets: the form is judged on the address it carries, never on the prefix, so a public embedded address stays diallable while a private one (or one in the CGN, benchmarking, `0/8` or broadcast ranges) is refused.
