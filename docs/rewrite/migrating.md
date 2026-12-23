# Migrating a Postgres deployment onto LMDB

The operator's runbook for `nostream-cli migrate pg-to-lmdb`, run against `9c25d743`. The
migration's design — the paged read, the exact-per-row write, the manifest and what the copy
does not move — is `docs/rewrite/decisions/0013-pg-to-lmdb-migration.md`'s; this page owns the
order the operator runs things in, the sentences the tool refuses with, and what its `--verify`
does and does not prove.

**The shape of the command.** The source is Postgres, from `DB_URI`, else the `DB_*` parts. The
target is a store root: the LMDB environment is `<DIR>/lmdb` and the manifest
`<DIR>/migration-manifest.json` (`crates/nostream-cli/src/commands/migrate.rs:31-34`). The tool
is a subcommand of the operator CLI, not a separate binary:

```
$ nostream-cli migrate pg-to-lmdb --help
Copy every table from Postgres into an LMDB store, with the relay stopped.

The source is Postgres from `DB_URI`, else the `DB_*` parts. The target is a store root: the
environment is `<DIR>/lmdb` and the manifest `<DIR>/migration-manifest.json`.
...
Usage: nostream migrate pg-to-lmdb [OPTIONS] --target <DIR>

Options:
      --target <DIR>     The store root (the environment lives under `<DIR>/lmdb`)
      --batch-size <N>   Rows per batch, and the page size verify reads with  [default: 1000]
      --verify           Verify the store against the manifest and recorded source counts
exit 0
```

`--batch-size` defaults to 1000 (`crates/nostream-cli/src/app.rs:706-707`) and a zero is
refused by the parser before the tool runs:

```
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/zero --batch-size 0
error: invalid value '0' for '--batch-size <N>': 0 is not in 1..18446744073709551615
exit 2
```

**Stop the relay first, on both stores.** Nothing coordinates the two: the copy reads a table in
pages while the relay keeps accepting events, and nothing may write to either store while a run
is in progress. The preflight below is a safety net for the target, not a lock.

## Preflight

The run does not open the target to judge it; it asks the filesystem, in this order, and it
refuses before reading a single source row (`crates/nostream-cli/src/commands/migrate.rs:800-905`):

1. the target and `<target>/lmdb`: a **symlink** is refused; then the **owner** (a directory
   whose owner is not the user running the copy); then **not a directory**; then any **group or
   other write bit**;
2. every **ancestor** of the target: a writable, non-sticky one is refused, and an ancestor
   owned by neither the caller nor root (`crates/nostream-cli/src/commands/migrate.rs:923-1000`);
3. the data file `<target>/lmdb/data.mdb`: a symlink, a non-regular file, or one owned by
   another user.

A target that does not exist yet cannot be judged, so the tool creates it and runs the same
checks over what is then on disk. Preflight passes on a fresh `0700` directory, and the source
is only read afterwards:

```
$ mkdir -p /tmp/046-scratch/mig/clean && chmod 0700 /tmp/046-scratch/mig/clean
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/clean
Migration failed: no source is configured: set DB_URI (for example postgres://user:pass@host:5432/nostream), or DB_HOST and DB_NAME. Nothing was read.
exit 1
```

That last sentence is the preflight's own: the target was accepted, and the run stopped at the
source, having read nothing.

**A source schema older than the copy.** Before the first row is read or the manifest is
written, the copy makes one read-only `information_schema` check that
`peering_payments.settled_invoice_ids` exists. A source that predates the additive settlement-
history migration is refused with the embedded-migration prerequisite rather than failing after
earlier tables were checkpointed. On a fresh target the refusal is not marked resumable; on a
target whose manifest already records progress it is, so applying the migrations with the relay
stopped and re-running resumes the copy. [unverified] because no Postgres was reachable here:
the sentence is code-read from `crates/nostream-storage/src/postgres/migration.rs` and
`crates/nostream-storage/src/error.rs`, and the ignored `migration_pg` target exercises the
refusal and upgrade in CI.

## Refusals

Each sentence below is the tool's own, measured against a target built to trip it. They are the
operator-facing contract: an operator who reads one of these knows which of the three filesystem
premises the run stood on.

**A target group or other can write to.** The copy lands as the LMDB environment, and another
local user who can write the directory can pre-place the store and read what lands in it.

```
$ mkdir /tmp/046-scratch/mig/open && chmod 0777 /tmp/046-scratch/mig/open
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/open
Migration failed: /tmp/046-scratch/mig/open is writable by group or other (0777): the target must be a directory only its owner can write to
exit 1
```

The same refusal names `0770` for a group-writable target:

```
$ chmod 0770 /tmp/046-scratch/mig/grp
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/grp
Migration failed: /tmp/046-scratch/mig/grp is writable by group or other (0770): the target must be a directory only its owner can write to
exit 1
```

**A symlinked target.**

```
$ ln -s /tmp/046-scratch/mig/real /tmp/046-scratch/mig/link
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/link
Migration failed: /tmp/046-scratch/mig/link is a symlink: the target must be the directory the copy lands in
exit 1
```

**A target that is not a directory.**

```
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/afile
Migration failed: /tmp/046-scratch/mig/afile is not a directory: --target takes the store root, and the environment is created under it
exit 1
```

**A writable ancestor with no sticky bit.** This is the `refuse_swappable_ancestry` condition:
the target itself may be `0700` and still sit under a directory another user can rename it out
of.

```
$ mkdir -p /tmp/046-scratch/mig/wide/child && chmod 0777 /tmp/046-scratch/mig/wide && chmod 0700 /tmp/046-scratch/mig/wide/child
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/wide/child
Migration failed: /tmp/046-scratch/mig/wide is writable by group or other (0777) and has no sticky bit: another user could replace /tmp/046-scratch/mig/wide/child before the store opens. Put the target under a directory only its owner can write to, or under one with the sticky bit
exit 1
```

The sticky bit is what makes `/tmp` itself acceptable (`1777`), which is why every target above
under `/tmp` was judged on its own mode and not refused for its parent.

**What cannot be produced here.** The owner branches — a target owned by another uid, and an
ancestor owned by neither the caller nor root — need a second user account, and this sandbox has
one uid.

[unverified] because no second uid exists in this sandbox, so the owner branches of
`refuse_unsafe_target` and `refuse_swappable_ancestry` are code readings
(`crates/nostream-cli/src/commands/migrate.rs:846-853`, `:955-963`) and not measurements.

## Resume

The manifest is the checkpoint. Each batch is written to the store first and the manifest is
replaced atomically second, so a crash between the two replays one batch; every write is a put
of the source's own key and value, so the replay is idempotent and the merged entry is unchanged
(`crates/nostream-cli/src/commands/migrate.rs:7-10`). Per table the manifest records the rows
written, a running checksum, the last written key (`after`) and whether the table's read has
completed (`crates/nostream-cli/src/commands/migrate.rs:427-436`). A re-run reads the manifest
and continues from `after`; it does not start over.

**Deleting the manifest does not restart a half-filled store.** A store that holds rows and no
manifest is refused, and the hazard is the one the code names: copying over it leaves the
displaced rows' *index* entries behind — a completed invoice keeps its `invoices_pending` entry —
and `--verify` scans the primary databases only, so it could never report them
(`crates/nostream-cli/src/commands/migrate.rs:160-172`). The copy's sentence is
`<target> already holds rows (<table>): an empty target, or one that carries a manifest, is
required` (`crates/nostream-cli/src/commands/migrate.rs:163-171`).

`--verify` says the same thing from the other side, and that one is measurable here — a store
seeded with three events and no manifest:

```
$ nostream-cli seed --count 3 --data-dir /tmp/046-scratch/mig/seed      # a store with rows, no manifest
Seed completed with 3 events requested
exit 0
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/seed --verify
No manifest at /tmp/046-scratch/mig/seed/migration-manifest.json
exit 1
```

Starting over therefore takes a fresh `--target`, or removing the manifest and the store
together — which is what the help text says and what the two refusals protect.

**A manifest of the previous format is the same dead end.** A copy interrupted under a build
that wrote `format: 1`, `format: 2` or `format: 3` cannot advance that manifest: this tool
refuses it by its format, `… manifest format 1 is not supported; this tool reads and writes
4; restart on a fresh --target` (`crates/nostream-cli/src/commands/migrate.rs:697-705`), and
because a store that holds rows and carries no manifest is refused too, the run restarts on a
fresh `--target` (ADR 0013, D7). The format-2 refusal is deliberate: that manifest has no
`peering_payments` entry. The format-3 refusal is deliberate: its checksum was computed
without `settled_invoice_ids`, so a pre-history copy that lost settlement history could still
verify; restarting under format 4 makes the checksum cover the history. The refusal is the
copy arm's as well as `--verify`'s: the copy reads the manifest before it dials the source
(`crates/nostream-cli/src/commands/migrate.rs:96`, `:170`).

[unverified] because the copy's own rows refusal is only reached after the source connects, and
no Postgres exists here: its sentence above is a code reading
(`crates/nostream-cli/src/commands/migrate.rs:163-171`), not a transcript, and the resume path
rests on the manifest's fields (`:7-10`, `:427-436`).

## What a copy prints

The copy prints as it goes, on stdout, and the closing lines come last. The formats below are
ADR 0013's D13, taken from the in-process harness
(`crates/nostream-cli/tests/migrate_cli.rs`), not from a terminal transcript: no Postgres
exists in this sandbox to copy.

For every incomplete table the manifest records progress for, before its first read:

```
Resuming {table} from {rows}/{source_rows} rows, after {cursor}
```

and for a table's first batch, each crossing of 100 000 rows, the read that completes it, and
the one read of an empty table:

```
{table}: {rows}/{source_rows} rows, after {cursor}
```

`{cursor}` is the manifest's `after` in hex, `none` before a table's first batch, and
`after redacted` for `invite_codes`, whose cursor is the invite code itself (ADR 0013, D5).

The closing block is four lines, in this order:

```
Migrated {total} rows in {ms} ms
Events throughput: {rate} events/s
Store: {path}
Migration total: {rows} rows ({total} this run)
```

The first three are ADR 0013 D8's and D6's; the last is the migration's own total, the sum the
manifest's entries carry, beside this run's count. `{total}` is this run's own row count — D8's —
and the last line's `{rows}` is the migration's sum.

A closed stdout (`… | head`) ends the copy at the first progress line that fails to write, with
exit 1 and `Migration failed: unable to write the migration's output: …`; the manifest keeps
every batch that was durable, so re-running the same command resumes.

## Verify

`--verify` reads the store and compares it to the manifest, table by table, and to the source
count the copy recorded: the rows the store's scan returns against the manifest's `rows`, the
row sum against the manifest's `checksum`, and the same row count against the manifest's
`source_rows` — the source's own `count(*)`, taken once before that table's first page
(`crates/nostream-cli/src/commands/migrate.rs:311-392`). It reads nothing from the source. A
store that matches the manifest verifies clean only when its row count also matches what the
source held, so a copy that ended a table early is refused rather than called complete. Format
4's checksum also covers `peering_payments.settled_invoice_ids`, so a target that lost
settlement history fails verification instead of passing under the old frozen projection.

A clean run prints the claim it checked:

```
Verified 10 tables, 30 rows: the store matches the manifest, and the copy read every source row
```

Demonstrated by handing the tool a manifest of the right shape (format 4) that records no rows,
beside a store holding three events:

```
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/seed --verify
[dvm_jobs] the manifest is incomplete
[events] manifest 0 rows, target 3 rows
[invite_codes] the manifest is incomplete
[invoices] the manifest is incomplete
[nip05_verifications] the manifest is incomplete
[notification_delivery_log] the manifest is incomplete
[notification_outbox] the manifest is incomplete
[peering_payments] the manifest is incomplete
[reports] the manifest is incomplete
[users] the manifest is incomplete
exit 1
```

`manifest 0 rows, target 3 rows` is the target-side half: the target's number is the store's
own, and the number it is compared to is the manifest's. The source-side half is
`[<table>] source {n} rows, target {m} rows`, which fires when the store's count differs from
the source count the copy recorded; both failures exit 1.

That gap was [#1306](https://github.com/cameri/nostream/issues/1306): `verify` proved the store
matched its manifest, not that the copy had read the whole source, because a source read that
ended a table early was recorded as that table's complete total and verified clean against
itself. The manifest now records the source's own count per table and verify asserts it, and the
short-page case is an executing test — `a_short_page_from_the_source_is_refused_by_verify` in
`crates/nostream-cli/tests/migrate_cli.rs` — so a cursor or checksum regression that truncates a
table reaches the cutover as a failure. [#1314](https://github.com/cameri/nostream/issues/1314),
which recorded that neither the copy loop nor the verify loop had an executing test, no longer
describes this tree: the copy and verify passes are driven by the tests in that file.

Two refusals guard the manifest's shape before any table is scanned — the format one applies to
the copy arm too, and what it means for an interrupted run is §Resume's:

```
$ echo '{"format":1,...}' > /tmp/046-scratch/mig/seed/migration-manifest.json
$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/seed --verify
Migration failed: /tmp/046-scratch/mig/seed/migration-manifest.json: manifest format 1 is not supported; this tool reads and writes 4; restart on a fresh --target
exit 1

$ nostream-cli migrate pg-to-lmdb --target /tmp/046-scratch/mig/empty --verify
No store at /tmp/046-scratch/mig/empty/lmdb: a re-run resumes once the store is back. To start over, use a fresh --target, or remove /tmp/046-scratch/mig/empty/migration-manifest.json and the store together
exit 1
```

**An older store missing a newer named database.** `--verify` and a rerun against a completed
manifest open the store read-only and never create named databases. A store written before this
build added a named database (for example the two `peering_payments` databases) is refused with
a `StorageError::OutdatedStore` refusal naming every absent database and the upgrade prerequisite:
keep the relay stopped (ADR 0013 D9) and open the store once for initialization through
`LmdbBackend::open` with a writable build of the current version so it creates the missing
databases, then re-run verification. That prerequisite is not `--verify` and not daemon startup:
`nostreamd --data-dir` does not select LMDB (Postgres is the default), and an LMDB daemon
startup enqueues `relay.restarted` into the manifest-covered `notification_outbox` before
serving, which would change the rows verification checks. The refusal also names the alternative for a migration target,
starting over on a fresh `--target`. The failed verify creates no named database and mutates no
row; the initialization-only writable open creates only the missing names, and an older build
ignores extra named databases if rolled back before any new-feature writes. ADR 0011 records the decision and the rollback implications. The
storage-level refusal is covered by `open_existing_names_missing_newer_databases_and_creates_nothing`
and the CLI refusal, non-mutation, and post-upgrade success by
`verify_refuses_an_older_store_missing_newer_databases_with_the_upgrade_prerequisite`.

**The source half cannot run here.** No Postgres, no Docker daemon: the copy was never executed
end to end in this sandbox, so what the copy does with a live database is the ADR's and the
parity targets' — the three `#[ignore]`d storage tests, one of which (`migration_pg`) seeds a
scratch database and copies it into a temporary LMDB store.

[unverified] because this sandbox has no Postgres and no Docker daemon, so no end-to-end copy
was run: the source arm is read from `crates/nostream-storage/src/postgres/migration.rs:1-11`
and exercised only by the ignored `nostream-storage` migration tests in CI.

## Rollback

There is no rollback command, and the runbook's answer is one sentence: **start the old
backend.** The copy is additive — it reads the Postgres store and writes an LMDB one, and it
issues no `INSERT`, `UPDATE`, `DELETE` or DDL against the source
(`crates/nostream-storage/src/postgres/migration.rs:8-11`). The Postgres store after a migration
is the store that was there before it.

That is lossless only **until the LMDB-backed daemon accepts its first write.** From that moment
the two stores diverge: Postgres keeps the state the copy read, and an event, soft delete, report
action or console write the LMDB relay accepted afterwards exists only in LMDB. Restarting on
Postgres therefore serves the older state, not the one the relay had been serving. Nothing copies
the other way — the tool's one direction is Postgres to LMDB
(`crates/nostream-storage/src/postgres/migration.rs:8-11`) and `migrate` has one subcommand
(`crates/nostream-cli/src/app.rs:684`) — so an operator who rolls back after that must either
reconcile the newer writes into the Postgres store by hand or decide explicitly that they are
discarded. The rollback does not do it for them, and neither store is opened by it.

So rollback is a settings change and a restart:

1. stop the daemon;
2. set `eventStore.backend: postgres` (the shipped default) and point `DB_URI` or the `DB_*`
   parts at the same database it used before;
3. start the daemon again, without `--data-dir`.

The LMDB store is left where it is; it is a second copy and deleting it is not part of the
rollback. What the Rust daemon then serves is the Postgres store as the rewrite reads it, which
is the parity the storage targets measure — not the TypeScript relay's reading of it.

**Rolling the binary back over a retained LMDB store.** Peering-payment LMDB values carrying
settlement history use row format version 2; rows with empty history stay version 1, and this
build reads both. An older binary accepts only version 1: it can still inspect empty-history
rows, but refuses a version-2 value before its `save` can rewrite the row without
`settled_invoice_ids`, so binary rollback cannot silently drop settlement history and let a
later head treat an older paid invoice as new. Its seller-ledger `list` returns an error at the
first version-2 row rather than skipping it, so do not use the older binary as a read-only
fallback when any history row exists.

Use the current build's read-only seller-ledger inspector instead:

```
$ nostream-cli peering ledger --data-dir <store-root>
```

It opens the retained LMDB store through `LmdbBackend::open_existing`, lists every seller-side
row (including both version-1 empty-history rows and version-2 rows with
`settled_invoice_ids`), and writes no rows; `--json` prints the same rows as JSON. It works
with the relay stopped and does not require the older binary or a writable store open. Rows
written before settlement history existed carry only `last_settled_invoice_id`; an invoice
older than that displaced summary cannot be recovered from the store, so the replay guarantee
covers history recorded after upgrade (and the legacy summary id). See ADR 0011 and `docs/PEERING.md`.

[unverified] because no Postgres was reachable, so the settings switch was not run: the
sentence rests on the copy's read-only source access, which is
`crates/nostream-storage/src/postgres/migration.rs:8-11`'s.

## Not covered

- **The Postgres side's own preflight beyond the additive column.** Whether the database is
  reachable and sized for the copy is `DB_URI`'s and the pool's
  (`crates/nostream-storage/src/postgres/mod.rs:355-373`); the copy checks only the additive
  `peering_payments.settled_invoice_ids` prerequisite (above) and never migrates the source, so
  further schema drift fails with the driver's own error (ADR 0013, D12).
- **The two tables that do not move.** `event_tags` is a trigger-maintained index the LMDB
  event write keeps instead, and `user_subscriptions` has a TypeScript repository and no Rust
  trait yet. Both are recorded in the manifest as `not_migrated`
  (`crates/nostream-storage/src/migration.rs:67`) and in
  `crates/nostream-storage/src/lib.rs:26-33`; the subscription surface is #1036's.
- **The cutover run itself.** A parallel run, a cutover date and the TypeScript retirement are
  #869's; this page moves a store, not a deployment.
- **What `verify` cannot tell you** is stated above rather than repeated here: the source count
  is cardinality, not content, so it proves how many rows the copy moved and not what they held
  (ADR 0013, D4).
- **Performance.** How long a copy takes, at what batch size, and what it does to the source's
  load is not measured by the 030 workload; the TypeScript/Postgres baseline recorded at
  `docs/rewrite/benchmarks/ts-pg-50k-seed7.json` measures repository calls, not a copy.
