# ADR 0030: The NIP-05 egress guard refuses deprecated and network-specific IPv4 embeddings

- **Status:** accepted (job 066, issue #1420)
- **Deciders:** the rewrite team, on this job's spec; the issue named the two options and the
  spec chose between them
- **Date:** 2026-12-08

## Context

The embedded-IPv4 guard for NIP-05 egress shipped as the fix for issue #1402 (PR #1421, merge
`b323c67d`): `is_public_address` (`crates/nostream-services/src/http.rs:231-255`) judges an
IPv6 address that carries an IPv4 by that IPv4, and `embedded_ipv4`
(`crates/nostream-services/src/http.rs:268-290`) extracts it for three forms — the well-known
NAT64 prefix `64:ff9b::/96`, 6to4 `2002::/16` and Teredo `2001::/32`. Its commit message left
three residual forms open and filed them as #1420. No decision record covers the guard;
this is the first, and it records only the residuals — the three extraction rules the
`embedded_ipv4` doc comment states are unchanged.

The residuals, all reachable today and all currently judged public:

1. **IPv4-compatible `::/96`** (RFC 4291 §2.5.5.1, deprecated). `to_ipv4_mapped`
   (`http.rs:235`) does not cover it and `embedded_ipv4` has no arm for it, so
   `::127.0.0.1` and `::a9fe:a9fe` fall through the ordinary-unicast chain
   (`http.rs:243-253`) and return `true`.
2. **IPv4-translated `::ffff:0:0:0/96`** (RFC 2765 SIIT). The `ffff` sits at segments[4],
   not segments[5] as in the mapped `::ffff:0:0/96` form, so `to_ipv4_mapped` declines it and
   `::ffff:0:127.0.0.1` also falls through as ordinary unicast.
3. **RFC 6052 network-specific NAT64 prefixes** (32/40/48/56/64-bit). The well-known arm at
   `http.rs:275` requires segments 2–5 to be zero; any longer prefix inside `64:ff9b::/32` —
   for instance RFC 8215's local-use `64:ff9b:1::/48` — fails that test and passes as ordinary
   global unicast. It is pinned allowed today at `http.rs:920-922`, with the comment that it
   is "ordinary global unicast, not an embedding form".

The reach is the DNS answer, on both paths: `GuardedResolver::resolve`
(`http.rs:197-219`) drops each address `is_public_address` refuses and fails the resolution
only when none is left, and the tunnel's `resolve_checked`
(`crates/nostream-services/src/nip05_egress.rs:314-349`) refuses the hop when any resolved
address is refused. A stored NIP-05 domain is author-controlled, and on a host that routes one
of these forms to IPv4 (an SIIT/sit route, or a NAT64 prefix longer than the well-known
`/96`), a plain AAAA answer reaches loopback, link-local or the instance metadata address.
A URL literal is *not* the reach: `is_redirect_target_safe` refuses every bracketed IPv6
literal outright (`http.rs:403-405`), so these forms arrive as resolved addresses.

Both residual classes were measured **not exploitable on the nostream-dev host today** — no
`sit` interface, no SIIT, and only the well-known `64:ff9b::/96` routed (#1420's measurement).
The guard is written for the next host, so the decision has to be right without that fact.

## Decisions

| id | record | what |
|---|---|---|
| D31 | this ADR | the IPv4-compatible `::/96` and IPv4-translated `::ffff:0:0:0/96` forms are judged by the low-32 IPv4 `embedded_ipv4` extracts from them; a private embedding is refused, a public one stays diallable |
| D32 | this ADR | every `64:ff9b::/32` address outside the well-known `/96` is refused unconditionally, and no NAT64 prefix setting is added |

### D31 — The deprecated forms are judged by their embedded IPv4

`embedded_ipv4` gains two arms beside the existing three, each extracting
`Ipv4Addr::new(octets[12], octets[13], octets[14], octets[15])`:

- segments 0–5 all zero — IPv4-compatible `::/96`;
- segments 0–5 equal to `[0, 0, 0, 0, 0xffff, 0]` — IPv4-translated `::ffff:0:0:0/96`.

The decision is the same one the guard already makes: the embedded address decides, never the
prefix. `::127.0.0.1` and `::ffff:0:127.0.0.1` reach the v4 refusal list and are refused; a
compatible or translated address wrapping a public IPv4 stays diallable, exactly as
`64:ff9b::808:808` does. Refusing the two forms outright was rejected: it would refuse a public
address (a NIP-05 verification that fails for no security gain) and would contradict the
extractor's stated rule that the prefix is never the subject.

The compatible arm also matches `::` and `::1`; both extract `0.0.0.0`/`0.0.0.1` and are
refused by the v4 list's `0/8` and unspecified rules, which is the verdict the existing chain
already gives them (`http.rs:856-857` pins both), so no call's answer changes.

### D32 — Every longer `64:ff9b::/32` prefix is refused, with no setting

An address whose first 32 bits are `64:ff9b` and whose segments 2–5 are not all zero is
refused by `is_public_address` before any extraction. The v4 position for those prefixes is a
function of the prefix length — RFC 6052 splits the 32-bit IPv4 around the `u` octet for the
40/48/56/64-bit lengths, so `64:ff9b:1::a9fe:a9fe` carries its v4 at bytes 6, 7, 9 and 10, and
its low 32 bits are not the v4 — and the length is not in the address. Any single-shift extraction
is therefore wrong for four of five lengths, and being wrong can either admit a private IPv4
or refuse a public one. Guessing was rejected.

The alternative the issue named — a configured prefix set, defaulting to the well-known
`/96` — was rejected for two reasons. Its default refuses nothing new: the residual form the
issue names would still be admitted until an operator declares their NAT64 prefix, so the
shipped configuration fails open on exactly this defect. And it is a settings surface:
`Nip05Settings` (`crates/nostream-config/src/settings.rs:707-722`) has no prefix field, and
plumbing one runs through the validator, the four `ReqwestClient` constructors
(`http.rs:92-147`), both composition sites (`crates/nostreamd/src/main.rs:284`,
`crates/nostreamd/src/mcp_stdio.rs:92`), the tunnel path
(`nip05_egress.rs:325`, `:342`) and `CONFIGURATION.md` — a list that exists only to leave the
default unsafe.

The choice between the two failure modes was made on the issue's rule: prefer a refused public
fetch over one that can break a host's IPv4 egress. Refusing the non-`/96` space inside
`64:ff9b::/32` cannot break general egress — the well-known `/96` is the prefix hosts route
for DNS64, and it is untouched — while a setting's default can break the guard silently.

## Consequences

- A domain whose only resolved address is one of the refused forms fails its NIP-05
  verification closed. The direct path returns the resolver's `refusing to resolve <host>:
  every address is private, loopback, link-local, multicast or unspecified`
  (`http.rs:209-214`); the tunnel path returns `refused NIP-05 target <host> resolving to a
  private address` (`nip05_egress.rs:319-323`). Both surface as `CoreError::Fetch`, hence
  `VerificationOutcome::Error`: the author's stored verification is kept as it was and the
  admin surface answers 502, the contract ADR 0023's consequences already state for a refused
  hop.
- `64:ff9b::808:808` stays public (pinned at `http.rs:913`), and so does any compatible or
  translated address wrapping a public IPv4. The composed test table changes in one entry:
  `64:ff9b:1::a9fe:a9fe` moves from the allowed list to the refused list.
- A host that *does* route a network-specific prefix under `64:ff9b::/32` — RFC 8215's
  `64:ff9b:1::/48` is the realistic case — can no longer verify NIP-05 at a domain resolving
  into it, even when the routed IPv4 is public. This is the accepted cost: it is a refused
  fetch, it fails closed, and no general IPv4 egress depends on that block.
- No setting is added, so `Nip05Settings` is unchanged, ADR 0023's load-once rule is not
  touched, and `CONFIGURATION.md`'s `nip05.*` rows need no new entry.
