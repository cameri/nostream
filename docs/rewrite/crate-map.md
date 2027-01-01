# The crate map: every capture module and what replaced it

The TypeScript tree at the capture commit `242a3001`, walked module by module at
`9c25d743`, and what each module became. Two labelled groups — the capture's modules, then
the files the porting window added — because the left column is the capture's tree and not
today's.

**Tree.** Checked against `9c25d743` (the job's base, `rewrite/main`), whose `src/` holds 357
`.ts` files; the ownership blocks name `242a3001`. The Rust tree at `9c25d743` is 363 `.rs`
files: 359 under `crates/` — 121,879 lines there, 257 of those files and 69,552 of those lines
under `crates/*/src` — and the four `fuzz/fuzz_targets` files outside it.

## The three counts, and why the groups exist

```
$ git ls-tree -r 242a3001 -- src | grep -c '\.ts$'        # the capture
298
$ find src -name '*.ts' | wc -l                            # this branch's head
357
$ git diff --name-status 242a3001..9c25d743 -- src | cut -f1 | sort | uniq -c
     61 A
      2 D
     62 M
```

So of the capture's 298 modules, **296 are still in the tree and 2 were deleted**, and **62
files were added** after the capture. 296 + 62 = 358 rows. One of the 62 is a v3-`main`
addition the capture-to-head window diff cannot produce — `src/utils/nip43-membership.ts`,
which landed on `main` after the capture and is ported here by job 053. The two deleted
modules are named below rather than given rows, because a row's left column must resolve in
this tree.

The 62 additions are not one wave: 21 under `src/utils/`, 13 controller factories, 12 admin
controllers, 4 `@types`, 3 NIP-77 handlers, and the rest single files (`src/utils/nip77.ts`,
`src/utils/negentropy-sessions.ts`, `src/scripts/bench-gate.ts` and others). They are rows
because a reader of the port meets them; they are a separate group because they were not
part of the surface the rewrite set out to replace. A row in that group carries
`added after the capture` in its disposition.

### The two capture modules deleted since the capture

- `src/app/static-mirroring-worker.ts` and `src/factories/static-mirroring.worker-factory.ts`
  — deleted at `e4174378` ("chore: sunset the StaticMirroringWorker (#924)"), so neither has a
  Rust counterpart and neither can be a row here: `#924` retired the feature on the
  TypeScript side. The daemon's ownership block still names
  `static-mirroring.worker-factory` (`crates/nostreamd/src/lib.rs:16`), which is a stale name in
  the block and not a mapping this map can make.

## How the body was generated

The rows are not typed by hand. The body comes from `git ls-tree -r 242a3001 -- src` (298)
joined against `find src -name '*.ts'` (357), then matched against the ownership bullets in the
eight `crates/*/src/lib.rs` files whose crates have a TypeScript ancestor; brace lists
(`src/@types/{a,b}.ts`), globs (`src/handlers/event-strategies/*-event-strategy.ts`) and
directory tokens were expanded to their files. 305 of the 357 head files are named by a `lib.rs`
block; the others are named here from a call site, an ADR, or a recorded reason.

**Totals over the 358 rows**, counted at `4a6ac813`, by the crate named first in column 2: `nostream-admin` 91, `nostreamd` 14, `nostream-services` 38, `nostream-core` 38, `nostream-relay` 43, `nostream-cli` 22, `nostream-storage` 23, `nostream-config` 9; 80 rows
name no crate because nothing replaced them. By class: `moved` 216, `split` 32,
`type-only` 30, and 80 rows that are `not moved`, naming `#865` 19, `#867` 41, `#868` 1, `#1036` 10, `#1336` 9.

## How to read a row

| cell | meaning |
|---|---|
| capture path | the module: at `242a3001` for the first group, added later for the second |
| Rust module | the module the port lives in, named where a same-named port exists, else the crate's `lib.rs` — the ownership declaration |
| citation | the `path:line` in this tree that records the mapping |
| disposition | the class, then the reason: see below |

Where no same-named module exists the row names the crate root — `shortcut: the crate's lib.rs
where no same-named module exists (48 rows), upgrade when a per-module attribution is needed for
the cutover audit`.

The disposition's first word is the class, from the list the spec fixes:

- `moved` — one Rust module holds the port.
- `split` — two crates claim the file; the one that owns the type is first and the other's share
  is in the parentheses beside it.
- `type-only` — the file is types only; the module named declares them.
- `not moved (#<issue>)` — nothing replaced the file. The oracle requires a row with no
  `crates/` target to open with those two words, so the class word follows the issue:
  `dropped` when the surface was decided against or is still owed, `added-after-capture` when the
  file itself postdates the capture.
- A row whose only Rust answer is a `Phase 1`/`Phase 2` stub is `not moved`, never `moved`: a
  stub is not a port, and every factory that composes it says the same thing. A module that
  merely names the capture file in its doc comment is not a port either.

## The capture's modules (296 rows)

| capture module | Rust module | evidence | disposition |
|---|---|---|---|
| `src/@types/adapters.ts` | `crates/nostream-storage/src/backend.rs` | `crates/nostream-storage/src/backend.rs:2` | type-only |
| `src/@types/admin.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:17` | type-only |
| `src/@types/base.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:10` | type-only |
| `src/@types/cache.ts` | — | `docs/rewrite/decisions/0010-services-worker-model-and-cache.md:26` | not moved (#1336) — dropped: the `redis` client type; no cache server is added (ADR 0010) |
| `src/@types/clients.ts` | `crates/nostream-services/src/payments/mod.rs` | `crates/nostream-services/src/payments/mod.rs:32` | type-only — the processor's invoice contract; the relay block names the file but holds no invoice type |
| `src/@types/controllers.ts` | `crates/nostream-admin/src/controllers/mod.rs` | `crates/nostream-admin/src/controllers/mod.rs:1-2` | type-only |
| `src/@types/database.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14-15` | type-only — declared in `repositories.rs`, implemented in `records.rs` |
| `src/@types/dvm.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:16` | type-only |
| `src/@types/event.ts` | `crates/nostream-core/src/event.rs` | `crates/nostream-core/src/lib.rs:10` | type-only |
| `src/@types/invite-code.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14-15` | type-only — declared in `repositories.rs`, implemented in `records.rs` |
| `src/@types/invoice.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14-15` | type-only — declared in `repositories.rs`, implemented in `records.rs` |
| `src/@types/message-handlers.ts` | `crates/nostream-relay/src/lib.rs` | `crates/nostream-relay/src/lib.rs:14` | type-only |
| `src/@types/messages.ts` | `crates/nostream-core/src/messages.rs` | `crates/nostream-core/src/lib.rs:10` | type-only |
| `src/@types/nip05.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14-15` | type-only — declared in `repositories.rs`, implemented in `records.rs` |
| `src/@types/notification-outbox.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14-15` | type-only — declared in `repositories.rs`, implemented in `records.rs` |
| `src/@types/operator-notifications.ts` | `crates/nostream-config/src/lib.rs` | `crates/nostream-config/src/lib.rs:8` | type-only |
| `src/@types/relay-probe-snapshot.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:13` | type-only |
| `src/@types/report.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14-15` | type-only — declared in `repositories.rs`, implemented in `records.rs` |
| `src/@types/repositories.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14` | type-only |
| `src/@types/services.ts` | `crates/nostream-services/src/services/mod.rs` | `crates/nostream-services/src/lib.rs:16` | type-only |
| `src/@types/settings.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:8` | type-only |
| `src/@types/subscription.ts` | `crates/nostream-relay/src/connection.rs` | `crates/nostream-relay/src/lib.rs:14`, `crates/nostream-relay/src/connection.rs:29` | type-only — `Subscription` lives in the relay's connection module |
| `src/@types/tor.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:13` | type-only |
| `src/@types/user.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14-15` | type-only — declared in `repositories.rs`, implemented in `records.rs` |
| `src/@types/utils.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:11` | type-only |
| `src/adapters/redis-adapter.ts` | — | `crates/nostream-storage/src/lib.rs:22-24` | not moved (#1336) — dropped: the Redis cache adapter is not ported (ADR 0010) |
| `src/adapters/web-server-adapter.ts` | `crates/nostreamd/src/acceptor.rs` | `crates/nostreamd/src/lib.rs:9-10` | moved |
| `src/adapters/web-socket-adapter.ts` | `crates/nostream-relay/src/connection.rs` | `crates/nostream-relay/src/lib.rs:10` | moved |
| `src/adapters/web-socket-server-adapter.ts` | `crates/nostream-relay/src/transport.rs` | `crates/nostream-relay/src/lib.rs:10` | moved |
| `src/admin/password-admin-auth-provider.ts` | `crates/nostream-admin/src/utils/password.rs` | `crates/nostream-admin/src/lib.rs:16` | moved |
| `src/app/app.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:6` | moved |
| `src/app/dvm-orchestrator-worker.ts` | `crates/nostream-services/src/workers/dvm_orchestrator.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:9`, `crates/nostreamd/src/lib.rs:6` | split — the worker; the daemon registers it |
| `src/app/maintenance-worker.ts` | `crates/nostream-services/src/workers/maintenance.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:9`, `crates/nostreamd/src/lib.rs:6` | split — the worker; the daemon registers it |
| `src/app/relay-monitor-worker.ts` | — | `crates/nostreamd/src/lib.rs:37-38` | not moved (#865) — dropped: the probe worker belongs to #865 and is not registered |
| `src/app/worker.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:6` | moved |
| `src/cache/client.ts` | — | `crates/nostream-storage/src/lib.rs:22-24` | not moved (#1336) — dropped: no Redis client is added (ADR 0010) |
| `src/clean-db.ts` | `crates/nostream-cli/src/commands/clean_db.rs` | `crates/nostream-cli/src/lib.rs:9` | moved |
| `src/cli/commands/config.ts` | `crates/nostream-cli/src/config.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/dev.ts` | — | `crates/nostream-cli/src/app.rs:74-75` | not moved (#867) — dropped: the capture's `dev` command is removed, not ported (R17) |
| `src/cli/commands/export.ts` | `crates/nostream-cli/src/commands/export.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/import.ts` | `crates/nostream-cli/src/commands/import.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/info.ts` | `crates/nostream-cli/src/commands/info.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/invite.ts` | `crates/nostream-cli/src/commands/invite.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/seed.ts` | `crates/nostream-cli/src/commands/seed.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/setup.ts` | `crates/nostream-cli/src/commands/setup.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/start.ts` | `crates/nostream-cli/src/commands/start.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/stop.ts` | `crates/nostream-cli/src/commands/stop.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/update.ts` | `crates/nostream-cli/src/commands/update.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/index.ts` | `crates/nostream-cli/src/app.rs` | `crates/nostream-cli/src/lib.rs:11-14` | moved |
| `src/cli/tui/main.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/tui/menus/configure.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/tui/menus/dev.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/tui/menus/manage.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/tui/menus/start.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/tui/menus/stop.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/tui/prompts.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/tui/state.ts` | — | `crates/nostream-cli/src/tui.rs:5` | not moved (#867) — dropped: only the Phase 1 stub exists |
| `src/cli/types.ts` | `crates/nostream-cli/src/lib.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/bootstrap.ts` | `crates/nostream-cli/src/bootstrap.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-cli/src/lib.rs:7`, `crates/nostream-services/src/lib.rs:18` | split — the command; services owns the spawn seam |
| `src/cli/utils/config.ts` | `crates/nostream-cli/src/config.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/docker.ts` | `crates/nostream-cli/src/compose.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-cli/src/lib.rs:7`, `crates/nostream-services/src/lib.rs:18` | split — the command; services owns the spawn seam |
| `src/cli/utils/env-config.ts` | `crates/nostream-cli/src/env_file.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/output.ts` | `crates/nostream-cli/src/lib.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/paths.ts` | `crates/nostream-cli/src/env_file.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/process.ts` | `crates/nostream-cli/src/lib.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-cli/src/lib.rs:7`, `crates/nostream-services/src/lib.rs:18` | split — the command; services owns the spawn seam |
| `src/constants/adapter.ts` | `crates/nostream-relay/src/transport.rs` | `crates/nostream-relay/src/transport.rs:1-3` | moved — the emitter's event names are not kept; #865 owns the transport's states |
| `src/constants/base.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:7` | moved |
| `src/constants/caching.ts` | — | `crates/nostream-storage/src/lib.rs:22-24` | not moved (#1336) — dropped: the cache keys have no cache to key (ADR 0010) |
| `src/controllers/admin/get-health-controller.ts` | `crates/nostream-admin/src/controllers/get_admin_health.rs` | `crates/nostream-admin/src/controllers/get_admin_health.rs:2` | moved — mounted at crates/nostream-admin/src/routes/mod.rs:222 |
| `src/controllers/admin/get-metrics-controller.ts` | `crates/nostream-admin/src/controllers/get_metrics.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-network-health-controller.ts` | `crates/nostream-admin/src/controllers/get_network_health.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-notification-delivery-log-controller.ts` | `crates/nostream-admin/src/controllers/get_notification_delivery_log.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-notifications-controller.ts` | `crates/nostream-admin/src/controllers/get_notifications.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-session-controller.ts` | `crates/nostream-admin/src/controllers/get_session.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-settings-backups-controller.ts` | `crates/nostream-admin/src/controllers/get_settings_backups.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-settings-controller.ts` | `crates/nostream-admin/src/controllers/get_settings.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-settings-schema-controller.ts` | `crates/nostream-admin/src/controllers/get_settings_schema.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/patch-notifications-controller.ts` | `crates/nostream-admin/src/controllers/patch_notifications.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/patch-settings-controller.ts` | `crates/nostream-admin/src/controllers/patch_settings.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-login-controller.ts` | `crates/nostream-admin/src/controllers/post_login.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-logout-controller.ts` | `crates/nostream-admin/src/controllers/post_logout.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-notification-test-controller.ts` | `crates/nostream-admin/src/controllers/post_notification_test.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-settings-restore-controller.ts` | `crates/nostream-admin/src/controllers/post_settings_restore.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-settings-validate-controller.ts` | `crates/nostream-admin/src/controllers/post_settings_validate.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admission/get-admission-check-controller.ts` | `crates/nostream-relay/src/relay.rs` | `crates/nostream-relay/src/lib.rs:11` | moved |
| `src/controllers/callbacks/lnbits-callback-controller.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/controllers/callbacks/nodeless-callback-controller.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/controllers/callbacks/opennode-callback-controller.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/controllers/callbacks/zebedee-callback-controller.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/controllers/invoices/get-invoice-controller.ts` | — | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/controllers/invoices/get-invoice-status-controller.ts` | — | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/controllers/invoices/post-invoice-controller.ts` | — | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/database/client.ts` | `crates/nostream-storage/src/lib.rs` | `crates/nostream-storage/src/lib.rs:9` | moved |
| `src/database/transaction.ts` | `crates/nostream-storage/src/lib.rs` | `crates/nostream-storage/src/lib.rs:9` | moved |
| `src/factories/admin-auth-provider-factory.ts` | `crates/nostream-admin/src/auth.rs` | `crates/nostream-admin/src/auth.rs:1` | moved — the constructor; the factory has no module |
| `src/factories/app-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-health-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_admin_health.rs` | `crates/nostream-admin/src/controllers/get_admin_health.rs:2` | moved |
| `src/factories/controllers/get-admin-metrics-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_metrics.rs` | `crates/nostream-admin/src/controllers/get_metrics.rs:2` | moved |
| `src/factories/controllers/get-admin-network-health-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_network_health.rs` | `crates/nostream-admin/src/controllers/get_network_health.rs:2` | moved |
| `src/factories/controllers/get-admin-notification-delivery-log-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_notification_delivery_log.rs` | `crates/nostream-admin/src/controllers/get_notification_delivery_log.rs:2` | moved |
| `src/factories/controllers/get-admin-notifications-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_notifications.rs` | `crates/nostream-admin/src/controllers/get_notifications.rs:2` | moved |
| `src/factories/controllers/get-admin-session-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_session.rs` | `crates/nostream-admin/src/controllers/get_session.rs:2` | moved |
| `src/factories/controllers/get-admin-settings-backups-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_settings_backups.rs` | `crates/nostream-admin/src/controllers/get_settings_backups.rs:2` | moved |
| `src/factories/controllers/get-admin-settings-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_settings.rs` | `crates/nostream-admin/src/controllers/get_settings.rs:2` | moved |
| `src/factories/controllers/get-admin-settings-schema-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_settings_schema.rs` | `crates/nostream-admin/src/controllers/get_settings_schema.rs:2` | moved |
| `src/factories/controllers/get-admission-check-controller-factory.ts` | `crates/nostream-relay/src/limits.rs` | `crates/nostream-relay/src/lib.rs:11-12` | moved — the limiter and the cap; the factory has no module |
| `src/factories/controllers/get-invoice-controller-factory.ts` | — | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | not moved (#867) — dropped: it composes a controller that is a stub |
| `src/factories/controllers/get-invoice-status-controller-factory.ts` | — | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | not moved (#867) — dropped: it composes a controller that is a stub |
| `src/factories/controllers/lnbits-callback-controller-factory.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: it composes a controller that is a stub |
| `src/factories/controllers/nodeless-callback-controller-factory.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: it composes a controller that is a stub |
| `src/factories/controllers/opennode-callback-controller-factory.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: it composes a controller that is a stub |
| `src/factories/controllers/patch-admin-notifications-controller-factory.ts` | `crates/nostream-admin/src/controllers/patch_notifications.rs` | `crates/nostream-admin/src/controllers/patch_notifications.rs:2` | moved |
| `src/factories/controllers/patch-admin-settings-controller-factory.ts` | `crates/nostream-admin/src/controllers/patch_settings.rs` | `crates/nostream-admin/src/controllers/patch_settings.rs:3` | moved |
| `src/factories/controllers/post-admin-login-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_login.rs` | `crates/nostream-admin/src/controllers/post_login.rs:26` | moved |
| `src/factories/controllers/post-admin-logout-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_logout.rs` | `crates/nostream-admin/src/controllers/post_logout.rs:20` | moved |
| `src/factories/controllers/post-admin-notification-test-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_notification_test.rs` | `crates/nostream-admin/src/controllers/post_notification_test.rs:2` | moved |
| `src/factories/controllers/post-admin-settings-restore-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_settings_restore.rs` | `crates/nostream-admin/src/controllers/post_settings_restore.rs:2` | moved |
| `src/factories/controllers/post-admin-settings-validate-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_settings_validate.rs` | `crates/nostream-admin/src/controllers/post_settings_validate.rs:2` | moved |
| `src/factories/controllers/post-invoice-controller-factory.ts` | — | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | not moved (#867) — dropped: it composes a controller that is a stub |
| `src/factories/controllers/zebedee-callback-controller-factory.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: it composes a controller that is a stub |
| `src/factories/dvm-orchestrator-worker-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/event-repository-factory.ts` | `crates/nostream-storage/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-storage/src/lib.rs:16`, `crates/nostreamd/src/lib.rs:14` | split — the repository; the daemon composes it |
| `src/factories/event-strategy-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:15`, `crates/nostreamd/src/lib.rs:14` | split — the registry; the daemon composes it |
| `src/factories/logger-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/maintenance-service-factory.ts` | `crates/nostream-services/src/services/maintenance_service.rs` | `crates/nostream-services/src/services/maintenance_service.rs:1` | moved — the constructor; the factory has no module |
| `src/factories/maintenance-worker-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/message-handler-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:15`, `crates/nostreamd/src/lib.rs:14` | split — the registry; the daemon composes it |
| `src/factories/notification-outbox-service-factory.ts` | `crates/nostream-services/src/services/notification_outbox_service.rs` | `crates/nostream-services/src/services/notification_outbox_service.rs:1` | moved — the constructor; the factory has no module |
| `src/factories/payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/mod.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | split — the selection; the daemon composes it |
| `src/factories/payments-processors/lnbits-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/lnbits.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | split — the processor; the daemon composes it |
| `src/factories/payments-processors/lnurl-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/lnurl.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | split — the processor; the daemon composes it |
| `src/factories/payments-processors/nodeless-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/nodeless.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | split — the processor; the daemon composes it |
| `src/factories/payments-processors/nwc-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/nwc.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | split — the processor; the daemon composes it |
| `src/factories/payments-processors/opennode-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/opennode.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | split — the processor; the daemon composes it |
| `src/factories/payments-processors/zebedee-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/zebedee.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | split — the processor; the daemon composes it |
| `src/factories/payments-service-factory.ts` | `crates/nostream-services/src/services/payments_service.rs` | `crates/nostream-services/src/services/payments_service.rs:1` | moved — the constructor; the factory has no module |
| `src/factories/rate-limiter-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:16`, `crates/nostreamd/src/lib.rs:14` | split — the limiter; the daemon composes it |
| `src/factories/relay-monitor-worker-factory.ts` | — | `crates/nostreamd/src/lib.rs:37-38` | not moved (#865) — dropped: it composes the probe worker #865 does not register |
| `src/factories/settings-factory.ts` | `crates/nostream-config/src/settings.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-config/src/lib.rs:12`, `crates/nostreamd/src/lib.rs:14` | split — the loaded value; the daemon owns it |
| `src/factories/web-app-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/websocket-adapter-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:16`, `crates/nostreamd/src/lib.rs:14` | split — the transport; the daemon binds it |
| `src/factories/worker-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/wot-graph-service-factory.ts` | `crates/nostream-services/src/services/wot_graph_service.rs` | `crates/nostream-services/src/services/wot_graph_service.rs:1` | moved — the constructor; the factory has no module |
| `src/handlers/auth-message-handler.ts` | `crates/nostream-relay/src/handlers/auth.rs` | `crates/nostream-relay/src/lib.rs:8` | moved |
| `src/handlers/count-message-handler.ts` | `crates/nostream-relay/src/handlers/count.rs` | `crates/nostream-relay/src/lib.rs:8` | moved |
| `src/handlers/event-message-handler.ts` | `crates/nostream-relay/src/handlers/event.rs` | `crates/nostream-relay/src/lib.rs:8` | moved |
| `src/handlers/event-strategies/contact-list-event-strategy.ts` | `crates/nostream-relay/src/strategies/contact_list.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/default-event-strategy.ts` | `crates/nostream-relay/src/strategies/default.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/delete-event-strategy.ts` | `crates/nostream-relay/src/strategies/delete.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/dvm-job-request-event-strategy.ts` | `crates/nostream-relay/src/strategies/dvm_job_request.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/ephemeral-event-strategy.ts` | `crates/nostream-relay/src/strategies/ephemeral.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/gift-wrap-event-strategy.ts` | `crates/nostream-relay/src/strategies/gift_wrap.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/group-event-strategy.ts` | `crates/nostream-relay/src/strategies/group.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/invite-request-event-strategy.ts` | `crates/nostream-relay/src/strategies/invite_request.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/join-request-event-strategy.ts` | `crates/nostream-relay/src/strategies/join_request.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/leave-request-event-strategy.ts` | `crates/nostream-relay/src/strategies/leave_request.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/parameterized-replaceable-event-strategy.ts` | `crates/nostream-relay/src/strategies/parameterized_replaceable.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/replaceable-event-strategy.ts` | `crates/nostream-relay/src/strategies/replaceable.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/report-event-strategy.ts` | `crates/nostream-relay/src/strategies/report.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/timestamp-event-strategy.ts` | `crates/nostream-relay/src/strategies/timestamp.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/event-strategies/vanish-event-strategy.ts` | `crates/nostream-relay/src/strategies/vanish.rs` | `crates/nostream-relay/src/lib.rs:9` | moved |
| `src/handlers/request-handlers/admin-auth-middleware.ts` | `crates/nostream-admin/src/controllers/admin_auth_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/admin-enabled-middleware.ts` | `crates/nostream-admin/src/controllers/admin_enabled_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/admin-json-body-middleware.ts` | `crates/nostream-admin/src/controllers/admin_json_body_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/admin-rate-limit-middleware.ts` | `crates/nostream-admin/src/controllers/admin_rate_limit_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/get-admin-dashboard-request-handler.ts` | `crates/nostream-admin/src/controllers/get_dashboard.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/get-health-request-handler.ts` | — | `crates/nostream-admin/src/controllers/get_health.rs:5` | not moved (#867) — dropped: the document handler stays a Phase 1 stub |
| `src/handlers/request-handlers/get-privacy-request-handler.ts` | — | `crates/nostream-admin/src/controllers/get_privacy.rs:5` | not moved (#867) — dropped: the document handler stays a Phase 1 stub |
| `src/handlers/request-handlers/get-readyz-request-handler.ts` | — | `crates/nostream-admin/src/controllers/get_readyz.rs:5` | not moved (#867) — dropped: the document handler stays a Phase 1 stub |
| `src/handlers/request-handlers/get-terms-request-handler.ts` | — | `crates/nostream-admin/src/controllers/get_terms.rs:5` | not moved (#867) — dropped: the document handler stays a Phase 1 stub |
| `src/handlers/request-handlers/nodeinfo-handler.ts` | — | `crates/nostream-admin/src/controllers/nodeinfo.rs:5` | not moved (#867) — dropped: the document handler stays a Phase 1 stub |
| `src/handlers/request-handlers/rate-limiter-middleware.ts` | `crates/nostream-admin/src/controllers/admin_rate_limit_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/root-request-handler.ts` | — | `crates/nostream-admin/src/controllers/root.rs:5` | not moved (#867) — dropped: the document handler stays a Phase 1 stub |
| `src/handlers/request-handlers/with-admin-controller-request-handler.ts` | `crates/nostream-admin/src/controllers/with_admin_controller_request_handler.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/with-controller-request-handler.ts` | `crates/nostream-admin/src/controllers/with_admin_controller_request_handler.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/subscribe-message-handler.ts` | `crates/nostream-relay/src/handlers/subscribe.rs` | `crates/nostream-relay/src/lib.rs:8` | moved |
| `src/handlers/unsubscribe-message-handler.ts` | `crates/nostream-relay/src/handlers/unsubscribe.rs` | `crates/nostream-relay/src/lib.rs:8` | moved |
| `src/import-events.ts` | `crates/nostream-services/src/services/event_import_service.rs` (`crates/nostream-cli/src/lib.rs`) | `crates/nostream-services/src/lib.rs:15`, `crates/nostream-cli/src/lib.rs:9` | split — the importer; the CLI is the command |
| `src/index.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:8` | moved |
| `src/logger.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:8` | moved |
| `src/payments-processors/lnbits-payment-processor.ts` | `crates/nostream-services/src/payments/processors/lnbits.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/lnurl-payments-processor.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/nodeless-payments-processor.ts` | `crates/nostream-services/src/payments/processors/nodeless.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/null-payments-processor.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/nwc-payments-processor.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/opennode-payments-processor.ts` | `crates/nostream-services/src/payments/processors/opennode.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/zebedee-payments-processor.ts` | `crates/nostream-services/src/payments/processors/zebedee.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/relay-broadcast/redis-relay-broadcast-fanout.ts` | — | `crates/nostream-relay/src/lib.rs:32-35` | not moved (#865) — dropped: cross-worker Redis broadcast stub removed (#1313); in-process fan-out uses `Relay::hub` |
| `src/repositories/dvm-job-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/event-repository.ts` | `crates/nostream-storage/src/repositories.rs` (`crates/nostream-kinds/src/lib.rs`) | `crates/nostream-storage/src/lib.rs:9`, `crates/nostream-kinds/src/lib.rs:2` | split — storage writes the event and nostream-kinds decides which event wins |
| `src/repositories/invite-code-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/invoice-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/nip05-verification-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/notification-delivery-log-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/notification-outbox-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/report-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/user-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/routes/admin/index.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/routes/admissions/index.ts` | `crates/nostream-relay/src/lib.rs` | `crates/nostream-relay/src/lib.rs:12` | moved |
| `src/routes/callbacks/index.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/routes/index.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:11` | moved |
| `src/routes/invoices/index.ts` | — | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | not moved (#867) — dropped: only the Phase 2 stub exists |
| `src/schemas/admin-login-schema.ts` | `crates/nostream-admin/src/controllers/post_login.rs` | `crates/nostream-admin/src/lib.rs:13` | moved |
| `src/schemas/admin-notifications-schema.ts` | `crates/nostream-admin/src/controllers/patch_notifications.rs` | `crates/nostream-admin/src/lib.rs:13` | moved |
| `src/schemas/admin-settings-schema.ts` | `crates/nostream-admin/src/controllers/patch_settings.rs` | `crates/nostream-admin/src/lib.rs:13` | moved |
| `src/schemas/base-schema.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:8` | moved |
| `src/schemas/event-schema.ts` | `crates/nostream-core/src/event.rs` | `crates/nostream-core/src/lib.rs:8` | moved |
| `src/schemas/filter-schema.ts` | `crates/nostream-core/src/filter.rs` | `crates/nostream-core/src/lib.rs:9` | moved |
| `src/schemas/lnbits-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: the controllers its schema serves are stubs |
| `src/schemas/message-schema.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:9` | moved |
| `src/schemas/nodeless-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: the controllers its schema serves are stubs |
| `src/schemas/opennode-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: the controllers its schema serves are stubs |
| `src/schemas/zebedee-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — dropped: the controllers its schema serves are stubs |
| `src/scripts/benchmark-queries.ts` | `crates/nostream-cli/src/lib.rs` | `crates/nostream-cli/src/lib.rs:8` | moved |
| `src/scripts/export-events.ts` | `crates/nostream-cli/src/commands/export.rs` | `crates/nostream-cli/src/lib.rs:8` | moved |
| `src/services/event-import-service.ts` | `crates/nostream-services/src/services/event_import_service.rs` | `crates/nostream-services/src/lib.rs:10`, `crates/nostream-services/src/lib.rs:15` | moved |
| `src/services/maintenance-service.ts` | `crates/nostream-services/src/services/maintenance_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/nip66-event-publisher.ts` | — | `crates/nostream-services/src/services/nip66_event_publisher.rs:5` | not moved (#865) — dropped: only the Phase 2 stub exists |
| `src/services/notification-channels.ts` | `crates/nostream-services/src/services/notification_channels.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/notification-outbox-service.ts` | `crates/nostream-services/src/services/notification_outbox_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/operator-notification-service.ts` | `crates/nostream-services/src/services/operator_notification_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/payments-service.ts` | `crates/nostream-services/src/services/payments_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/wot-graph-service.ts` | `crates/nostream-services/src/services/wot_graph_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/telemetry/event-metrics.ts` | `crates/nostream-relay/src/metrics.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:17`, `crates/nostreamd/src/lib.rs:12` | split — the counters; the daemon exports them |
| `src/telemetry/metrics.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:12` | moved |
| `src/tor/client.ts` | `crates/nostream-services/src/tor.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:14`, `crates/nostreamd/src/lib.rs:13` | split — the control-port client; the daemon spawns it |
| `src/utils/adaptive-pow.ts` | `crates/nostream-core/src/adaptive_pow.rs` | `crates/nostream-core/src/lib.rs:12` | moved |
| `src/utils/admin-grafana.ts` | `crates/nostream-admin/src/utils/grafana.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-health.ts` | `crates/nostream-admin/src/utils/health.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-metrics.ts` | `crates/nostream-relay/src/metrics.rs` (`crates/nostream-admin/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:17`, `crates/nostream-admin/src/lib.rs:14` | split — the counters; admin renders the consult |
| `src/utils/admin-notifications-settings.ts` | `crates/nostream-config/src/notifications.rs` (`crates/nostream-admin/src/lib.rs`) | `crates/nostream-config/src/lib.rs:11`, `crates/nostream-admin/src/lib.rs:14` | split — the settings family |
| `src/utils/admin-password.ts` | `crates/nostream-admin/src/utils/password.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-rate-limit.ts` | `crates/nostream-admin/src/utils/rate_limit.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-session.ts` | `crates/nostream-admin/src/utils/session.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/compression.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:12` | moved |
| `src/utils/event-store.ts` | `crates/nostream-storage/src/event_store.rs` | `crates/nostream-storage/src/lib.rs:11` | moved |
| `src/utils/event.ts` | `crates/nostream-core/src/event.rs` (`crates/nostream-kinds/src/lib.rs`, `crates/nostream-keys/src/filter.rs`) | `crates/nostream-core/src/lib.rs:12`, `crates/nostream-kinds/src/lib.rs:1`, `crates/nostream-keys/src/filter.rs:1` | split — core owns the event type, nostream-kinds classifies its kind and nostream-keys matches the indexed filter clauses |
| `src/utils/ewma-rate-limiter.ts` | `crates/nostream-relay/src/limits.rs` | `crates/nostream-relay/src/lib.rs:13` | moved |
| `src/utils/filter.ts` | `crates/nostream-core/src/filter.rs` (`crates/nostream-keys/src/filter.rs`) | `crates/nostream-core/src/lib.rs:13`, `crates/nostream-keys/src/filter.rs:2` | split — core counts filter values and identifies generic tag queries, and nostream-keys matches the #g wildcard |
| `src/utils/geohash.ts` | `crates/nostream-core/src/filter.rs` | `crates/nostream-core/src/filter.rs:19`, `crates/nostream-core/src/filter.rs:550-552` | moved — the alphabet and validation of #g filter criteria |
| `src/utils/hidden-content-cache.ts` | `crates/nostream-relay/src/hidden_content.rs` (`crates/nostream-storage/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:13`, `crates/nostream-storage/src/lib.rs:11` | split — the mirror; storage owns the query |
| `src/utils/html.ts` | `crates/nostream-admin/src/controllers/get_dashboard.rs` | `crates/nostream-admin/src/controllers/get_dashboard.rs:19-24` | moved — the only escape helper the tree needs, in the dashboard it renders |
| `src/utils/http.ts` | `crates/nostream-core/src/lib.rs` (`crates/nostream-admin/src/lib.rs`) | `crates/nostream-core/src/lib.rs:14`, `crates/nostream-admin/src/lib.rs:15` | split — the request types; admin owns the response half |
| `src/utils/invoice.ts` | `crates/nostream-services/src/invoice.rs` | `crates/nostream-services/src/lib.rs:17` | moved |
| `src/utils/messages.ts` | `crates/nostream-core/src/messages.rs` | `crates/nostream-core/src/lib.rs:14` | moved |
| `src/utils/misc.ts` | — | `crates/nostream-core/src/lib.rs:14` | not moved (#1336) — dropped: `delayMs` is `tokio::time::sleep`; no module of the name exists |
| `src/utils/monitor-identity.ts` | — | `crates/nostream-services/src/monitor.rs:2` | not moved (#865) — dropped: the module names the family and implements none of it |
| `src/utils/negentropy.ts` | `crates/nostream-core/src/negentropy.rs` | `crates/nostream-core/src/lib.rs:15` | moved |
| `src/utils/network-health-mismatches.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: part of the NIP-66 probe family |
| `src/utils/nip03.ts` | `crates/nostream-core/src/nip03.rs` | `crates/nostream-core/src/lib.rs:15` | moved |
| `src/utils/nip05.ts` | `crates/nostream-core/src/nip05.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-core/src/lib.rs:16`, `crates/nostream-services/src/lib.rs:17` | split — the NIP; services owns the payment surface |
| `src/utils/nip25.ts` | `crates/nostream-core/src/nip25.rs` | `crates/nostream-core/src/lib.rs:16` | moved |
| `src/utils/nip42-session.ts` | `crates/nostream-core/src/nip42.rs` | `crates/nostream-core/src/lib.rs:17` | moved |
| `src/utils/nip42.ts` | `crates/nostream-core/src/nip42.rs` | `crates/nostream-core/src/lib.rs:16` | moved |
| `src/utils/nip43-invites.ts` | `crates/nostream-core/src/nip43.rs` (`crates/nostream-storage/src/nip43_membership.rs`) | `crates/nostream-core/src/lib.rs:17`, `crates/nostream-storage/src/nip43_membership.rs:274-299` | split — `relay_self` is v3's `isRelaySelfConsistent`/`parseRelayPubkey`; the pure code parsing stays in core |
| `src/utils/nip43.ts` | `crates/nostream-core/src/nip43.rs` (`crates/nostream-storage/src/nip43_membership.rs`) | `crates/nostream-core/src/lib.rs:17`, `crates/nostream-storage/src/nip43_membership.rs:274-299` | split — `relay_self` is v3's `isRelaySelfConsistent`/`parseRelayPubkey`; the builder and parsing stay in core |
| `src/utils/nip44.ts` | `crates/nostream-core/src/nip44.rs` | `crates/nostream-core/src/lib.rs:18` | moved |
| `src/utils/nip56.ts` | `crates/nostream-core/src/nip56.rs` | `crates/nostream-core/src/lib.rs:18` | moved |
| `src/utils/nip65.ts` | — | `crates/nostream-core/src/nip65.rs:16` | not moved (#867) — dropped: the entry is a modelled type; the reader is a Phase 1 stub |
| `src/utils/nip66-events.ts` | `crates/nostream-core/src/nip66.rs` | `crates/nostream-core/src/lib.rs:19` | moved |
| `src/utils/nip66-nip11-tags.ts` | `crates/nostream-core/src/nip66.rs` | `crates/nostream-core/src/lib.rs:19` | moved |
| `src/utils/nip66-schedule.ts` | `crates/nostream-core/src/nip66.rs` | `crates/nostream-core/src/lib.rs:20` | moved |
| `src/utils/nip98-replay.ts` | — | `crates/nostream-core/src/nip98.rs:3-4` | not moved (#867) — dropped: the replay claim needs the cache and belongs to the admin job (ADR 0010) |
| `src/utils/nip98.ts` | `crates/nostream-core/src/nip98.rs` | `crates/nostream-core/src/lib.rs:20` | moved |
| `src/utils/operator-notification-enqueue.ts` | `crates/nostream-services/src/services/operator_notification_service.rs` | `crates/nostream-services/src/services/operator_notification_service.rs:162` | moved |
| `src/utils/prometheus-client.ts` | — | `crates/nostream-admin/src/utils/mod.rs:1-4` | not moved (#867) — dropped: the console's Prometheus query client has no counterpart |
| `src/utils/proof-of-work.ts` | `crates/nostream-core/src/pow.rs` | `crates/nostream-core/src/lib.rs:21` | moved |
| `src/utils/relay-broadcast-deduplicator.ts` | — | `crates/nostream-relay/src/lib.rs:32-35` | not moved (#865) — dropped: cross-worker Redis broadcast stub removed (#1313); in-process fan-out uses `Relay::hub` |
| `src/utils/relay-broadcast-message.ts` | — | `crates/nostream-relay/src/lib.rs:32-35` | not moved (#865) — dropped: cross-worker Redis broadcast stub removed (#1313); in-process fan-out uses `Relay::hub` |
| `src/utils/relay-broadcast-state.ts` | — | `crates/nostream-relay/src/lib.rs:32-35` | not moved (#865) — dropped: cross-worker Redis broadcast stub removed (#1313); in-process fan-out uses `Relay::hub` |
| `src/utils/relay-probe-snapshot.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:13` | type-only |
| `src/utils/relay-probe-targets.ts` | — | `crates/nostream-services/src/monitor.rs:2` | not moved (#865) — dropped: the module names the family and implements none of it |
| `src/utils/relay-probe/dns-cache.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: the probe is a Phase 2 stub |
| `src/utils/relay-probe/dns-probe.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: the probe is a Phase 2 stub |
| `src/utils/relay-probe/index.ts` | — | `crates/nostream-services/src/monitor.rs:2` | not moved (#865) — dropped: the module names the family and implements none of it |
| `src/utils/relay-probe/nip11-probe.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: the probe is a Phase 2 stub |
| `src/utils/relay-probe/run-probe.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: the probe is a Phase 2 stub |
| `src/utils/relay-probe/target.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:6` | type-only |
| `src/utils/relay-probe/tls-probe.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: the probe is a Phase 2 stub |
| `src/utils/relay-probe/types.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:6-18` | type-only |
| `src/utils/relay-probe/ws-protocol-probe.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: the probe is a Phase 2 stub |
| `src/utils/relay-probe/ws-rtt-probe.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — dropped: the probe is a Phase 2 stub |
| `src/utils/report-scoring.ts` | `crates/nostream-core/src/report_scoring.rs` | `crates/nostream-core/src/lib.rs:22` | moved |
| `src/utils/secret.ts` | `crates/nostream-core/src/secret.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-core/src/lib.rs:22`, `crates/nostream-services/src/lib.rs:17` | split — the primitive; services owns the payment surface |
| `src/utils/settings-config.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:9` | moved |
| `src/utils/settings-guided-schema.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:10` | moved |
| `src/utils/settings-paths.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:9` | moved |
| `src/utils/settings-redaction.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:10` | moved |
| `src/utils/settings.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:9` | moved |
| `src/utils/shutdown-state.ts` | `crates/nostream-core/src/lifecycle.rs` | `crates/nostream-core/src/lib.rs:22` | moved |
| `src/utils/sliding-window-rate-limiter.ts` | `crates/nostream-relay/src/limits.rs` | `crates/nostream-relay/src/lib.rs:13` | moved |
| `src/utils/stream.ts` | — | `crates/nostream-core/src/lib.rs:22-24` | not moved (#1336) — dropped: the block claims it, but core holds no stream helper (`grep -rn 'stream_map' crates` prints nothing) |
| `src/utils/template-cache.ts` | — | `crates/nostream-core/src/lib.rs:23` | not moved (#1336) — dropped: the block claims it, but no module caches a template |
| `src/utils/transform.ts` | `crates/nostream-core/src/lib.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-core/src/lib.rs:23`, `crates/nostream-services/src/lib.rs:17` | split — the primitive; services owns the payment surface |
| `src/utils/validation.ts` | `crates/nostream-core/src/validation.rs` | `crates/nostream-core/src/lib.rs:24` | moved |
| `src/utils/wot-pow-policy.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:24` | moved |

## Added after the capture (62 rows)

These files did not exist at `242a3001`; each
row has the same shape as the group above, and a disposition that postdates the capture
says so.

| capture module | Rust module | evidence | disposition |
|---|---|---|---|
| `src/@types/admin-audit.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:17` | type-only — added after the capture |
| `src/@types/admin-ops.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:17` | type-only — added after the capture |
| `src/@types/negentropy.ts` | `crates/nostream-core/src/nip77.rs` | `crates/nostream-core/src/nip77.rs:1-2` | type-only — added after the capture |
| `src/@types/user-subscription.ts` | — | `crates/nostream-storage/src/lib.rs:26-28` | not moved (#1036) — added-after-capture: `user_subscriptions` has no Rust trait |
| `src/controllers/admin/get-admin-audit-log-controller.ts` | `crates/nostream-admin/src/controllers/get_audit_log.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/get-admin-diagnostics-export-controller.ts` | `crates/nostream-admin/src/controllers/get_diagnostics_export.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/get-moderation-limits-controller.ts` | `crates/nostream-admin/src/controllers/get_moderation_limits.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/get-moderation-stats-controller.ts` | `crates/nostream-admin/src/controllers/get_moderation_stats.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/get-network-health-history-controller.ts` | `crates/nostream-admin/src/controllers/get_network_health_history.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/get-ops-nip05-verifications-controller.ts` | `crates/nostream-admin/src/controllers/get_ops_nip05_verifications.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/get-ops-storage-counts-controller.ts` | `crates/nostream-admin/src/controllers/get_ops_storage_counts.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/get-ops-workers-controller.ts` | `crates/nostream-admin/src/controllers/get_ops_workers.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/patch-moderation-limits-controller.ts` | `crates/nostream-admin/src/controllers/patch_moderation_limits.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/post-admin-network-health-run-controller.ts` | `crates/nostream-admin/src/controllers/post_network_health_run.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/post-moderation-actions-controller.ts` | `crates/nostream-admin/src/controllers/post_moderation_actions.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/admin/post-ops-nip05-reverify-controller.ts` | `crates/nostream-admin/src/controllers/post_ops_nip05_reverify.rs` | `crates/nostream-admin/src/lib.rs:12` | moved — added after the capture |
| `src/controllers/subscriptions/get-subscription-status-controller.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — added-after-capture: the subscription tables are not in the Rust schema |
| `src/factories/admin-ops-cache-adapter-factory.ts` | — | `crates/nostream-storage/src/lib.rs:22-24` | not moved (#1336) — added-after-capture: the ops cache is the Redis adapter ADR 0010 does not port |
| `src/factories/controllers/get-admin-audit-log-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_audit_log.rs` | `crates/nostream-admin/src/controllers/get_audit_log.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-admin-diagnostics-export-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_diagnostics_export.rs` | `crates/nostream-admin/src/controllers/get_diagnostics_export.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-admin-moderation-limits-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_moderation_limits.rs` | `crates/nostream-admin/src/controllers/get_moderation_limits.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-admin-moderation-stats-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_moderation_stats.rs` | `crates/nostream-admin/src/controllers/get_moderation_stats.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-admin-network-health-history-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_network_health_history.rs` | `crates/nostream-admin/src/controllers/get_network_health_history.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-admin-ops-nip05-verifications-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_ops_nip05_verifications.rs` | `crates/nostream-admin/src/controllers/get_ops_nip05_verifications.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-admin-ops-storage-counts-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_ops_storage_counts.rs` | `crates/nostream-admin/src/controllers/get_ops_storage_counts.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-admin-ops-workers-controller-factory.ts` | `crates/nostream-admin/src/controllers/get_ops_workers.rs` | `crates/nostream-admin/src/controllers/get_ops_workers.rs:2` | moved — added after the capture |
| `src/factories/controllers/get-subscription-status-controller-factory.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — added-after-capture: it composes the subscription controller |
| `src/factories/controllers/patch-admin-moderation-limits-controller-factory.ts` | `crates/nostream-admin/src/controllers/patch_moderation_limits.rs` | `crates/nostream-admin/src/controllers/patch_moderation_limits.rs:2` | moved — added after the capture |
| `src/factories/controllers/post-admin-moderation-actions-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_moderation_actions.rs` | `crates/nostream-admin/src/controllers/post_moderation_actions.rs:2` | moved — added after the capture |
| `src/factories/controllers/post-admin-network-health-run-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_network_health_run.rs` | `crates/nostream-admin/src/controllers/post_network_health_run.rs:2` | moved — added after the capture |
| `src/factories/controllers/post-admin-ops-nip05-reverify-controller-factory.ts` | `crates/nostream-admin/src/controllers/post_ops_nip05_reverify.rs` | `crates/nostream-admin/src/controllers/post_ops_nip05_reverify.rs:2` | moved — added after the capture |
| `src/factories/subscription-service-factory.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — added-after-capture: it composes the service the crate does not own |
| `src/handlers/neg-close-message-handler.ts` | `crates/nostream-relay/src/handlers/neg_close.rs` | `crates/nostream-relay/src/handlers/neg_close.rs:1` | moved — added after the capture (#1671) |
| `src/handlers/neg-msg-message-handler.ts` | `crates/nostream-relay/src/handlers/neg_msg.rs` | `crates/nostream-relay/src/handlers/neg_msg.rs:1` | moved — added after the capture (#1671) |
| `src/handlers/neg-open-message-handler.ts` | `crates/nostream-relay/src/handlers/neg_open.rs` | `crates/nostream-relay/src/handlers/neg_open.rs:1` | moved — added after the capture (#1671) |
| `src/repositories/user-subscription-repository.ts` | — | `crates/nostream-storage/src/lib.rs:26-28` | not moved (#1036) — added-after-capture: `user_subscriptions` has no Rust trait |
| `src/routes/subscriptions/index.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — added-after-capture: the subscription tables are not in the Rust schema |
| `src/schemas/admin-moderation-schema.ts` | `crates/nostream-admin/src/utils/moderation.rs` | `crates/nostream-admin/src/lib.rs:13` | moved — added after the capture |
| `src/scripts/bench-gate.ts` | — | `docs/rewrite/benchmarks.md:248` | not moved (#868) — added-after-capture: the gate is the capture's TypeScript tooling |
| `src/services/subscription-service.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — added-after-capture: no subscription service; the tables are not in the Rust schema |
| `src/telemetry/ops-metrics.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — added-after-capture: the probe counters go with the probe family |
| `src/utils/admin-audit-store.ts` | `crates/nostream-admin/src/state.rs` | `crates/nostream-admin/src/state.rs:582` | moved — added after the capture |
| `src/utils/admin-diagnostics-export.ts` | `crates/nostream-admin/src/utils/diagnostics.rs` | `crates/nostream-admin/src/lib.rs:14` | moved — added after the capture |
| `src/utils/admin-moderation-persist.ts` | `crates/nostream-admin/src/utils/moderation.rs` | `crates/nostream-admin/src/utils/moderation.rs:168` | moved — added after the capture |
| `src/utils/admin-moderation-stats.ts` | `crates/nostream-admin/src/utils/moderation.rs` | `crates/nostream-admin/src/lib.rs:14` | moved — added after the capture |
| `src/utils/admin-moderation.ts` | `crates/nostream-admin/src/utils/moderation.rs` | `crates/nostream-admin/src/lib.rs:14` | moved — added after the capture |
| `src/utils/admin-ops-config.ts` | `crates/nostream-admin/src/utils/workers.rs` | `crates/nostream-admin/src/utils/workers.rs:45` | moved — added after the capture |
| `src/utils/admin-ops-nip05.ts` | `crates/nostream-admin/src/utils/nip05.rs` | `crates/nostream-admin/src/lib.rs:14` | moved — added after the capture |
| `src/utils/admin-ops-sanitize.ts` | — | `crates/nostream-admin/src/utils/mod.rs:3` | not moved (#867) — added-after-capture: the module list claims the ops helpers and none truncates an error |
| `src/utils/admin-ops-storage.ts` | `crates/nostream-admin/src/utils/storage.rs` | `crates/nostream-admin/src/lib.rs:14` | moved — added after the capture |
| `src/utils/admin-ops-store.ts` | `crates/nostream-admin/src/utils/workers.rs` | `crates/nostream-admin/src/utils/workers.rs:106` | moved — added after the capture |
| `src/utils/banner.ts` | — | `crates/nostreamd/src/lib.rs:3-8` | not moved (#1336) — added-after-capture: no banner is printed; the ownership block has no entry |
| `src/utils/moderation-rate-limit-stats.ts` | — | `crates/nostream-admin/src/utils/mod.rs:1-4` | not moved (#867) — added-after-capture: the Redis-sorted-set stats panel has no Rust counterpart |
| `src/utils/negentropy-sessions.ts` | `crates/nostream-relay/src/negentropy_sessions.rs` | `crates/nostream-relay/src/negentropy_sessions.rs:1` | moved — added after the capture (#1671) |
| `src/utils/nip05-reverification.ts` | `crates/nostream-admin/src/utils/nip05.rs` | `crates/nostream-admin/src/utils/nip05.rs:2` | moved — added after the capture |
| `src/utils/nip43-membership.ts` | `crates/nostream-storage/src/nip43_membership.rs` | `crates/nostream-storage/src/lib.rs:43` | moved — added after the capture |
| `src/utils/nip77.ts` | `crates/nostream-relay/src/nip77.rs` | `crates/nostream-relay/src/nip77.rs:1` | moved — added after the capture (#1671); the wire types live in `crates/nostream-core/src/nip77.rs` |
| `src/utils/ops-trust-notifications.ts` | — | `crates/nostream-config/src/notifications.rs:70-76` | not moved (#1036) — added-after-capture: dropped, the three toggles are modelled and the emitter is not |
| `src/utils/peering-auth.ts` | `crates/nostream-relay/src/peering_auth.rs` | `crates/nostream-relay/src/peering_auth.rs:1` | moved — partial: inbound peer lookup and normalization are ported; outbound AUTH event construction and peer-socket authentication are deferred until after cutover (added after the capture, #1671); the settings model is in `crates/nostream-config` |
| `src/utils/record-admin-audit.ts` | — | `docs/rewrite/decisions/0010-services-worker-model-and-cache.md:41` | not moved (#867) — added-after-capture: the audit log is the admin job's |
| `src/utils/relay-probe-history.ts` | — | `crates/nostream-config/src/settings.rs:688` | not moved (#1036) — added-after-capture: dropped, `nip66.historyRetentionRuns` is modelled and nothing retains history |
| `src/utils/subscription.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — added-after-capture: recurring plans; the tables are not in the Rust schema |

## Rust modules with no TypeScript ancestor

The map is incomplete in the other direction: these are real modules a reader will meet and
must not read as an omission from the tables above. They have no TS ancestor at the capture,
so no row can name them.

| Rust module | why it has no ancestor |
|---|---|
| `crates/nostream-mcp/src` | the admin MCP server; the capture had no MCP surface (`crates/nostream-mcp/src/lib.rs:1-3`) |
| `crates/nostream-scan/src` | extracted from the services' event-import reader so Kani can prove the element-end scanner (`crates/nostream-scan/src/lib.rs:1-9`) |
| `crates/nostream-keys/src/lib.rs` | storage key codecs, index ranges and fixed event headers for LMDB (ADR 0011). The filter predicates have TypeScript ancestors listed under `src/utils/event.ts` and `src/utils/filter.ts` above. |
| `crates/nostream-storage/src/lmdb` | the LMDB backend, new work: the capture's store is Postgres only (ADR 0011) |
| `crates/nostream-cli/src/commands/migrate.rs` | the PG→LMDB copy, new work: the capture has no migration tool (ADR 0013) |
| `crates/nostream-relay/src/connection_cap.rs` | the per-address connection cap, a runtime concern the cluster model did not need (ADR 0005, ADR 0008) |
| `crates/nostream-relay/src/reconciliation_budget.rs` | the process-wide NIP-77 reconciliation read budget, a port-only pool protection reserving write headroom (#1689, #1690, ADR 0005) |
| `crates/nostream-relay/src/handlers/reconciliation_read.rs` | the bounded, cancellable read lease shared by NIP-77 `NEG-OPEN` and snapshot refresh (#1689/#1690, ADR 0005) |
| `crates/nostreamd/src/acceptor.rs` | one acceptor task for the one listener; the capture's primary never listens (ADR 0001) |
| `crates/nostreamd/src/settings_gate.rs` | the daemon's `--check` mode and its exit codes (ADR 0015) |
| `crates/nostreamd/src/mcp_stdio.rs` | the `--mcp-stdio` mode: the daemon hosting the MCP server on stdin/stdout (ADR 0014, D19) |
| `crates/nostreamd/src/admin_http.rs` | the admin router's composition onto the one listener (ADR 0014, ADR 0021) |
| `crates/nostreamd/src/stores.rs` | the daemon's backend factory: one resolved event-store bundle for the relay, the services and the admin state |

Also with no ancestor: the storage seam `crates/nostream-storage/src/migration.rs`, the LMDB
opener `crates/nostream-storage/src/opened.rs`, and
`crates/nostream-cli/src/commands/migrate_unsupported.rs` (the Postgres-less build's refusal).
The count of `Phase [1-2] stub` markers these and the stub-only rows carry is 31; a new stub
without its label moves that count, which is how `CLAUDE.md` keeps the list honest.

## The files whose disposition is a judgement

Three classes, which a reader should be able to tell apart:

- **A job already owns the port.** `#865` (the NIP-66 probe family and the relay's cross-worker
  fan-out), `#867` (the invoice and callback controllers, the CLI's TUI, the document handlers,
  and the console's own utilities) and `#1036` (recurring plans and the probe/SSL
  notifications) are open and name these files or their feature. The row names the tracker; the
  port is not owed to this document.
- **The tree decided against the surface.** The Redis client type, the Redis cache adapter, the
  cache keys, the startup banner and the `utils` helpers the runtime absorbed (a stream mapper, a
  template cache, `delayMs`) have no Rust counterpart because the decision is recorded (ADR 0010
  deletes the cache server; the daemon prints no banner; `tokio` supplies the rest). No issue
  tracks a decision, so those rows name `#1336`, the row whose record this is, and the citation is
  the decision's own line. Three of them also record a block that claims a module it does not
  have: `src/utils/{stream,template-cache,misc}.ts` are named by
  `crates/nostream-core/src/lib.rs` and have no counterpart there.
- **The capture's tooling stays the capture's.** `src/scripts/bench-gate.ts` is TypeScript
  tooling run over the capture's benchmark artifacts (`docs/rewrite/benchmarks.md:248`); the
  Rust rig has no gate, and `#868` owns that gap.

Two rows record a block that is wrong about itself rather than a gap, and the row says so:
`src/@types/clients.ts` is named by the relay's ownership bullet but is the payment processor's
invoice contract, and `src/@types/subscription.ts` is named by the same bullet while its
`Subscription` type lives in `crates/nostream-relay/src/connection.rs:29`.

## Not covered

- **The TypeScript sources' internals.** A row says where a module went, not what changed on
  the way; the ADRs own the behavioural deltas.
- **A per-function mapping.** The unit is the file, as the row names it. A file whose port
  folded two modules into one (the five `utils/settings*.ts` files, the three `nip66-*` files)
  gets one row per file, both naming the single module.
- **The `.rs` files outside `crates/*/src`.** 102 of them are the tests, their `common`
  helpers and one example; four are the fuzz targets `docs/rewrite/fuzz.md` owns. They are the
  port's own, and have no capture ancestor to map.
- **What each crate weighs.** The line counts and the benchmark are
  `docs/rewrite/benchmarks.md`'s; this map counts modules, not lines.
- **The TypeScript tree at `main`.** `main` still ships it and still advances; this map is
  `rewrite/main`'s view of the capture, and a later merge moves the left-hand column, not
  this document's rule.

## Checking this file

```
git ls-tree -r 242a3001 -- src | grep -c '\.ts$'                # 298
find src -name '*.ts' | wc -l                                    # 357
comm -23 <(find src -name '*.ts' | sort) \
         <(grep -oE 'src/[A-Za-z0-9_./@-]+\.ts' docs/rewrite/crate-map.md | sort -u) | wc -l   # 0
python3 scripts/citation-meaning.py docs/rewrite/crate-map.md    # exits 0
```
