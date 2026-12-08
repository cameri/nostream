---
---

fix(nip05): refuse the deprecated and network-specific IPv4 embedding forms

The NIP-05 egress guard judged three residual IPv6 forms as ordinary global unicast: the
deprecated IPv4-compatible `::/96` and IPv4-translated `::ffff:0:0:0/96` forms, and any
RFC 6052 network-specific NAT64 prefix inside `64:ff9b::/32` outside the well-known `/96`
(RFC 8215's `64:ff9b:1::/48` is the realistic case). `embedded_ipv4` now extracts the low 32
bits of the two deprecated forms, so `::127.0.0.1` and `::ffff:0:169.254.169.254` reach the
IPv4 refusal list while a public embedding such as `::808:808` stays diallable, and
`is_public_address` refuses every non-`/96` `64:ff9b::/32` address outright — its IPv4's
position depends on the prefix length, so no extraction is possible and no setting is added.
