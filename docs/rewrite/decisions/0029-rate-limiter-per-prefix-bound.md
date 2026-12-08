# ADR 0029: The rate-limiter store's ceiling is per prefix

- **Status:** accepted (job 062, issue #1189)
- **Deciders:** the rewrite team, on this job's spec; the arm is Cameri's, approved 2026-12-08
  (job 062's `decision.md`)
- **Date:** 2026-12-08

## Context

ADR 0004 capped each rate-limiter store at 65,536 keys (`MAX_STORE_KEYS`, now
`MAX_KEYS_PER_PREFIX`) and made a full store **refuse** the new key
(`docs/rewrite/decisions/0004-wire-transport.md:148-155`). The cap counts keys, and the
levels key by address or pubkey — one key per string — so one IPv6
`/64` can mint 65,536 distinct connection keys in 144 ms (issue #1189, quoting job 032's
round-6 security lens). After that fill a real client from a different address is refused:
a `GET /admin/session` answered `429`, and the same property already existed on the wire's
`connection_limited` at base. The 900 s login TTL holds the admin store shut for 15 minutes;
the refused client did nothing.

The refusal itself is right — ADR 0004 measured displacement resetting a third party's
exhausted window and rejected it — so the defect is the *scope* of the cap: it is spent by
one network's key minting, not by the clients it exists to bound. The store is one primitive
both surfaces run: the wire's four levels each own a store
(`crates/nostream-relay/src/limits.rs:645-677`) and the admin's `LimiterSlot` is a fifth,
shared by the `admin` and `login` scopes (`crates/nostream-admin/src/state.rs:124-141`), so a
fix in `Store::admit` (`limits.rs:292-305`) reaches both at once.

Cameri chose the arm on 2026-12-08: per-prefix bounding. Eviction when full, raising the
65,536-key ceiling, and a cheaper key representation are rejected, and out of scope here.

## Decisions

| id | record | what |
|---|---|---|
| D27 | this ADR | the ceiling is per prefix — `MAX_KEYS_PER_PREFIX` (65,536) unchanged in value, now bounding one prefix's live keys; refuse-rather-displace stands, per prefix |
| D28 | this ADR | the prefix derivation from the key's address segment — IPv6 `/64`, IPv4 `/24`, v4-mapped as its embedded IPv4 `/24`, unparseable = the whole key verbatim |
| D29 | this ADR | the prefix map is capped at `MAX_PREFIXES` (65,536) live prefixes and recounted by the same sweep |
| D30 | this ADR | the per-store and five-store arithmetic, and the closure table that bounds it |

### D27 — The ceiling is per prefix

`Store::admit` derives the key's prefix and refuses the key only when **its own prefix**
holds `MAX_KEYS_PER_PREFIX` live keys; a key from any other prefix is not refused by that
prefix's count. `MAX_KEYS_PER_PREFIX` (65,536, `limits.rs:164`) is unchanged in value and
now bounds one prefix's live keys. Where the refusal already applied it is untouched: a
refused key's hit answers `limited` at both strategies (`limits.rs:374-381`, `:496-501`),
nothing is displaced, and ADR 0004's refuse-rather-displace stands — per prefix.

### D28 — The prefix comes from the key's address segment

The derivation is a pure function of the key string. Take the key's leading run of
colon-separated segments in which every character is a hex digit or a dot — in every
shipped shape that run is exactly the address segment, because every word that follows it
(`connection`, `message`, `events`, `invites`, `admin-admin`, `admin-login`, a frame class)
contains a character outside that alphabet. Then parse the run:

- It parses as an IPv6 address — take its first 64 bits, a `/64`, the smallest network
  normally delegated to one host.
- It parses as an IPv4 address — take its first 24 bits, a `/24`.
- It parses as the IPv4-mapped `::ffff:a.b.c.d` — bounded as its **embedded IPv4 `/24`**,
  never as the all-zero `/64` its first 64 bits would give: that would collapse the whole
  mapped space into one prefix and make one mapped client's flood refuse every other. The
  mapped and unmapped spellings of one address land in the same `/24`.
- It does not parse — the **whole key** is its own prefix, verbatim. That is every event
  and invite key (the leading segment is a 64-hex pubkey, which no `IpAddr` parses) and the
  admin key under a trusted proxy, where `remoteIpHeader`'s last hop is taken verbatim
  (`crates/nostream-admin/src/utils/http.rs:64-71`) and can be any string. Two different
  keys never share a prefix this way, and the derivation never panics: it is string and
  address arithmetic with no indexing to get wrong. The whole key, not the run alone,
  because a run that fails to parse can be shaped like a prefix that succeeds — `"1.2.3"`
  verbatim would collide with the `/24` of `1.2.3.4` — while a whole key always carries its
  level word and so never collides with an address-derived prefix.

The rule works on the parsed address, not on the string's spelling — `0:0:0:0:1:2:3:4` and
`::1.2.3.4`-style expansions derive the same prefix as their canonical forms — so the
RFC 5952 canonical strings the key builders produce (`crates/nostream-relay/src/relay.rs:410-411`,
`crates/nostream-admin/src/controllers/request_context.rs:95-99`) are what make the run end
at the address, not an assumption the bound depends on.

### D29 — The prefix map is capped, and the sweep recounts it

Per-prefix bounding alone would leave a store's total keys unbounded — each new prefix
another 65,536. So the store keeps a live-key count per prefix, and **that map is capped at
`MAX_PREFIXES`** (65,536; a constant of its own, because it bounds a different unit): a key
whose prefix is not tracked, arriving when the map already holds `MAX_PREFIXES` live
prefixes, is refused — the same refusal one level up, displacing nothing. That is what
bounds the number of prefixes tracked.

**The admin surface’s exposure is bounded, not removed.** A surface whose key’s address segment is attacker-chosen can mint one prefix per request and fill the map at the cap. On the wire that is unreachable (an address is one prefix); on the admin path the segment is the trusted proxy’s `remoteIpHeader`, taken verbatim (`http.rs:64-71`), so it takes a proxy forwarding an unvalidated header to reach — and at the cap a new prefix is refused, so the outcome is a bounded refusal (capped at the TTL) rather than an unbounded store. The honest client is refused, never merged with the crafted ones. Accepted and recorded here; the cap has its own constant (`MAX_PREFIXES`) so the two bounds cannot be confused, though their values match. A prefix leaves the
map when its live count reaches zero: the sweep (`limits.rs:323-339`) already reclaims
lapsed keys at most once per `SWEEP_INTERVAL_MS`, and it recounts the map in the same pass,
so the cadence is ADR 0004's. The lock profile is not: each reclaimed key now derives its
prefix and does one `prefixes` entry lookup, so the pass that reclaims all 65,536 keys
measured 22.8–28.5 ms (median 23.5 ms) at this head, against the 4.26–5.06 ms ADR 0004
measured for the store-wide retain; a pass that frees nothing pays nothing new (0.52–1.08 ms
measured at this head). The count follows actual entries — incremented where a key is
recorded, dropped where the sweep reclaims one — never at admission alone, or a rate-refused
hit that records nothing would spend a prefix's bound without spending its keys. No per-hit
pass over the store is added — sweeping on each hit made a 131,072-key test take 193 s
against 0.2 s (ADR 0004:142-143).

### D30 — The arithmetic, per store and over the five

Per store: at most `MAX_PREFIXES` tracked live prefixes × `MAX_KEYS_PER_PREFIX` live keys per
prefix. The shipped EWMA strategy keeps one entry per key, so a full prefix holds 65,536
entries — the number a full *store* held under ADR 0004 — and the formal per-store ceiling
becomes that times 65,536. The sliding strategy keeps one entry per hit (60 per minute key,
720 per hour key), so a full sliding *prefix* is 65,536 × 720 entries — ADR 0004's per-store
figure, now per prefix. The wire's four levels each have a store and the admin's
`LimiterSlot` is a fifth, so the formal ceiling is five times the per-store product. What
keeps that product a ceiling rather than a target: every key lapses within its own window
plus one sweep (≤ 61 s on the wire's connection level, ≤ 900 s on login, ≤ 1 h + 1 s on
invite), and a prefix must hold live keys to stay tracked, so the map shrinks with the
sweep. Growing a store by another 65,536 keys now costs one new live network prefix — the
recorded trade: a flood distributed over N prefixes still spends N × 65,536 keys, and a real
client sharing the attacker's own prefix is still refused. The prefix is the unit one
network controls; the cap now bounds that unit instead of the whole store.

Two levels never reach the per-prefix bound at all, and the map cap is their ceiling: an
event or invite key's address segment is a pubkey, which never parses, so each key is its
own prefix and the per-prefix bound is vacuous — D29's cap holds ADR 0004's 65,536-keys-per
-store for them unchanged. For IPv4 the bound is de-facto unreachable — a `/24` holds 256
addresses and each address keys at most a handful of windows per level — so the `/24` rule
matters for what a mapped address does *not* collapse into, not for a v4 flood.

## Consequences

The deciding test — `a_flood_from_one_prefix_does_not_refuse_another_prefix_s_client` in
`crates/nostream-relay/tests/limits.rs` — replaces
`a_flood_of_new_keys_never_grows_a_store_past_its_ceiling`, which pinned the store-wide
refusal this record removes: it fills 65,536 keys from one `/64`, refuses the next key from
that same `/64`, and shows a key from a different `/64` admitted; the derivation is exposed
as a pure function so its `/64`, `/24`, mapped and unparseable arms are pinned by assertion.
Everything else ADR 0004 recorded stands: the refusal verdict, the sweep cadence, the TTLs,
the key shapes, the per-level stores, the whitelist bypasses. **Amended by #1189** —
`0004-wire-transport.md`'s §"Rate-limiter stores reclaim their keys, and refuse rather than
displace" (`:119-206`) gains a pointer paragraph to this record, and its ceiling arithmetic
(`:159-164`) reads per prefix per store from here on.
