# Plan: the rewrite, the cutover, and what waits

This is the stable half of the plan, written for a reader who is reviewing a pull request and
needs to know what the change is *for*. The daily half lives on the trackers named at the
bottom; nothing that changes week to week belongs in this file.

## The goal

`rewrite/main` is the Rust relay that replaces the TypeScript one **in place, crate by crate**.
It takes over on **1 January 2027**. From that date new features ship here only. `v3` receives
security and bug fixes until **30 June 2027**, then retires. The website is not part of this and
does not move.

Both lines live in one tree until cutover: `src/` is v3 TypeScript, `crates/` is v4 Rust, and
they are separate pipelines. A change to one is not a change to the other.

## What "done" means

Cutover is a checklist, not a date. Four gates decide it, and a pull request that weakens one of
them is a regression even when its tests pass:

1. **The NIP ledger is complete.** Every advertised NIP is `ported` with a Rust test and a
   recorded inversion. The ledger and its readings are in [`nip-porting.md`](nip-porting.md);
   the rule that keeps it honest is in [`kpis.md`](kpis.md) §1.
2. **The differential harness runs clean.** Both relays side by side on the production corpus
   snapshot for 48 hours with zero divergences. Divergence here is a finding, not flakiness.
3. **The PG→LMDB migration is gated by checksums.** The migration is the offline step of the
   cutover and its checksum gate must match a production-corpus snapshot; see
   [`migrating.md`](migrating.md) and [ADR 0013](decisions/0013-pg-to-lmdb-migration.md).
4. **Release packaging exists.** `nostreamd` image, the release workflow, and a recorded decision
   on how release notes are produced.

The cutover checklist itself is [cameri/nostream#869](https://github.com/cameri/nostream/issues/869).

## What is deliberately out of scope until after cutover

A capability in this list is **not a defect for its absence**, and a pull request that adds one
before the flag flips is out of scope for review:

- the operator write-policy plugin surface (strfry's sifter) — [#1373](https://github.com/cameri/nostream/issues/1373)
- relay-to-relay tooling: sync, stream, router, export — [#1374](https://github.com/cameri/nostream/issues/1374)
- zero-downtime restart and hot config reload — [#1375](https://github.com/cameri/nostream/issues/1375)
- LMDB compaction, filter-addressed delete, dictionary compression — [#1376](https://github.com/cameri/nostream/issues/1376)

Row [#1371](https://github.com/cameri/nostream/issues/1371) audits the v3 commits that have not
been ported; its verdicts are the authority on whether a v3 behaviour is missing or obsolete.

## What the reader should not assume

- The default branch is not what this work merges into. `rewrite/main` is the base, `Closes #N`
  is inert against it, and an issue stays open after merge until someone closes it by hand.
- A missing feature is not automatically a gap: some v3 behaviours were deliberately not carried
  over, and the decision records under [`decisions/`](decisions/) say why.
- The phase plan and the daily queue are written elsewhere and move constantly. If a change
  looks out of order, check the trackers rather than this file.

## Where the live plan is

| what | where |
|---|---|
| cutover checklist and its gates | [#869](https://github.com/cameri/nostream/issues/869) |
| what the factory is building this week | [#122](https://github.com/cameri/phoenix-server/issues/122) |
| demand and the ranked backlog | [#123](https://github.com/cameri/phoenix-server/issues/123) |
| the numbers and the thresholds that fire | [`kpis.md`](kpis.md) |
| architecture decisions, one file each | [`decisions/`](decisions/) |
| crate ownership and what landed where | [`crate-map.md`](crate-map.md) |

## Maintenance

This file changes only when a date, a gate or the out-of-scope list changes. If it goes stale,
regenerate it from #869 and delete the parts that are no longer true — a plan a reviewer cites
must be one someone would defend.
