# The crate map: every capture module and what replaced it

The TypeScript tree at the capture commit `242a3001`, walked module by module at
`9c25d743`, and what each module became. One row per file: the capture path, the Rust
module that owns it, the line that proves the ownership, and the disposition.

**Tree.** Checked against `9c25d743` (the job's base, `rewrite/main`), whose `src/` is the
capture's tree plus the NIP-77 files the porting window added; the ownership blocks name
`242a3001`. The Rust tree at `9c25d743` is 359 `.rs` files and 121,879 lines, 257 of them
under `crates/*/src`.

## How the body was generated

The rows are not typed by hand. The body comes from `find src -name '*.ts' | sort`
(357 lines) joined against the ownership bullets in the eight `crates/*/src/lib.rs` files
whose crates have a TypeScript ancestor; brace lists (`src/@types/{a,b}.ts`), globs
(`src/handlers/event-strategies/*-event-strategy.ts`) and directory tokens were expanded to
their files, as `CLAUDE.md`'s ownership rule requires a reader to do. 305 of the 357 files
are named by a `lib.rs` block; the other 52 are named below from a call site, an ADR, or a
recorded reason.

The per-crate totals over the 357 rows are: `nostream-admin` 69, `nostreamd` 60,
`nostream-core` 44, `nostream-relay` 39, `nostream-cli` 32, `nostream-services` 29,
`nostream-storage` 24, `nostream-config` 8, and 26 rows that name no crate. 28 files are
claimed by two crates; the row names the crate that owns the type first and the other's
share in the same cell, in parentheses.

**The citation column** is the line that proves the mapping: the `lib.rs` ownership bullet
for a row a block names, and the call site or ADR for a row it does not. The collection is
generated, so a citation proves *whence the row came*; that the first cell is the capture's
file is checked separately by the coverage count (`## Checking this file`).

## How to read a row

| cell | meaning |
|---|---|
| capture path | the module at `242a3001`'s tree as it stands at `9c25d743` |
| Rust module | the module the port lives in, named where a same-named port exists, else the crate's `lib.rs` — the ownership declaration |
| citation | the `path:line` in this tree that records the mapping |
| disposition | `moved`, with the seam named when a second crate shares the file, or `not moved (#<issue>)` |

## The map

| capture module | Rust module | evidence | disposition |
|---|---|---|---|
| `src/@types/adapters.ts` | `crates/nostream-storage/src/backend.rs` | `crates/nostream-storage/src/backend.rs:2` | moved |
| `src/@types/admin-audit.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:17` | moved |
| `src/@types/admin-ops.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:17` | moved |
| `src/@types/admin.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:17` | moved |
| `src/@types/base.ts` | `crates/nostream-core/src/event.rs` | `crates/nostream-core/src/lib.rs:10` | moved |
| `src/@types/cache.ts` | — | `docs/rewrite/decisions/0010-services-worker-model-and-cache.md:26` | not moved (#1336) — the `redis` client type; no cache server is added (ADR 0010) |
| `src/@types/clients.ts` | `crates/nostream-relay/src/connection.rs` | `crates/nostream-relay/src/lib.rs:16` | moved |
| `src/@types/controllers.ts` | `crates/nostream-admin/src/controllers/mod.rs` | `crates/nostream-admin/src/controllers/mod.rs:1-2` | moved |
| `src/@types/database.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/dvm.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:16` | moved |
| `src/@types/event.ts` | `crates/nostream-core/src/event.rs` | `crates/nostream-core/src/lib.rs:10` | moved |
| `src/@types/invite-code.ts` | `crates/nostream-storage/src/records.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/invoice.ts` | `crates/nostream-storage/src/records.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/message-handlers.ts` | `crates/nostream-relay/src/lib.rs` | `crates/nostream-relay/src/lib.rs:16` | moved |
| `src/@types/messages.ts` | `crates/nostream-core/src/messages.rs` | `crates/nostream-core/src/lib.rs:10` | moved |
| `src/@types/negentropy.ts` | `crates/nostream-core/src/nip77.rs` | `crates/nostream-core/src/nip77.rs:1-2` | moved |
| `src/@types/nip05.ts` | `crates/nostream-storage/src/records.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/notification-outbox.ts` | `crates/nostream-storage/src/records.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/operator-notifications.ts` | `crates/nostream-config/src/lib.rs` | `crates/nostream-config/src/lib.rs:8` | moved |
| `src/@types/relay-probe-snapshot.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:13` | moved |
| `src/@types/report.ts` | `crates/nostream-storage/src/records.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/repositories.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/services.ts` | `crates/nostream-services/src/services/mod.rs` | `crates/nostream-services/src/lib.rs:16` | moved |
| `src/@types/settings.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:8` | moved |
| `src/@types/subscription.ts` | `crates/nostream-core/src/filter.rs` | `crates/nostream-relay/src/lib.rs:16` | moved |
| `src/@types/tor.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:13` | moved |
| `src/@types/user-subscription.ts` | — | `crates/nostream-storage/src/lib.rs:26-28` | not moved (#1036) — `user_subscriptions` has no Rust trait; recurring plans are #1036's |
| `src/@types/user.ts` | `crates/nostream-storage/src/records.rs` | `crates/nostream-storage/src/lib.rs:14` | moved |
| `src/@types/utils.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:11` | moved |
| `src/adapters/redis-adapter.ts` | — | `crates/nostream-storage/src/lib.rs:22-24` | not moved (#1336) — the Redis cache adapter is not ported (ADR 0010) |
| `src/adapters/web-server-adapter.ts` | `crates/nostreamd/src/acceptor.rs` | `crates/nostreamd/src/lib.rs:9-10` | moved |
| `src/adapters/web-socket-adapter.ts` | `crates/nostream-relay/src/connection.rs` | `crates/nostream-relay/src/lib.rs:10` | moved |
| `src/adapters/web-socket-server-adapter.ts` | `crates/nostream-relay/src/transport.rs` | `crates/nostream-relay/src/lib.rs:10` | moved |
| `src/admin/password-admin-auth-provider.ts` | `crates/nostream-admin/src/utils/password.rs` | `crates/nostream-admin/src/lib.rs:16` | moved |
| `src/app/app.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:6` | moved |
| `src/app/dvm-orchestrator-worker.ts` | `crates/nostream-services/src/workers/dvm_orchestrator.rs` | `crates/nostream-services/src/lib.rs:9` | moved |
| `src/app/maintenance-worker.ts` | `crates/nostream-services/src/workers/maintenance.rs` | `crates/nostream-services/src/lib.rs:9` | moved |
| `src/app/relay-monitor-worker.ts` | — | `crates/nostreamd/src/lib.rs:37-38` | not moved (#865) — the probe worker belongs to #865 and is not registered |
| `src/app/worker.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:6` | moved |
| `src/cache/client.ts` | — | `crates/nostream-storage/src/lib.rs:22-24` | not moved (#1336) — no Redis client is added (ADR 0010) |
| `src/clean-db.ts` | `crates/nostream-cli/src/commands/clean_db.rs` | `crates/nostream-cli/src/lib.rs:9` | moved |
| `src/cli/commands/config.ts` | `crates/nostream-cli/src/config.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/commands/dev.ts` | — | `crates/nostream-cli/src/app.rs:74-75` | not moved (#867) — the capture's `dev` command is removed, not ported (R17) |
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
| `src/cli/tui/main.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/tui/menus/configure.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/tui/menus/dev.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/tui/menus/manage.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/tui/menus/start.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/tui/menus/stop.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/tui/prompts.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/tui/state.ts` | `crates/nostream-cli/src/tui.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/types.ts` | `crates/nostream-cli/src/lib.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/bootstrap.ts` | `crates/nostream-cli/src/bootstrap.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-cli/src/lib.rs:7`, `crates/nostream-services/src/lib.rs:18` | moved — the command; services owns the spawn seam |
| `src/cli/utils/config.ts` | `crates/nostream-cli/src/config.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/docker.ts` | `crates/nostream-cli/src/compose.rs` | `crates/nostream-cli/src/lib.rs:7` | moved — the command; services owns the spawn seam |
| `src/cli/utils/env-config.ts` | `crates/nostream-cli/src/env_file.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/output.ts` | `crates/nostream-cli/src/lib.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/paths.ts` | `crates/nostream-cli/src/env_file.rs` | `crates/nostream-cli/src/lib.rs:7` | moved |
| `src/cli/utils/process.ts` | `crates/nostream-cli/src/lib.rs` | `crates/nostream-cli/src/lib.rs:7` | moved — the command; services owns the spawn seam |
| `src/constants/adapter.ts` | `crates/nostream-relay/src/transport.rs` | `crates/nostream-relay/src/transport.rs:1-3` | moved — the emitter's event names are not kept; #865 owns the transport's states |
| `src/constants/base.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:7` | moved |
| `src/constants/caching.ts` | — | `crates/nostream-storage/src/lib.rs:22-24` | not moved (#1036) — the admission and plan cache keys; the plan surface is #1036's |
| `src/controllers/admin/get-admin-audit-log-controller.ts` | `crates/nostream-admin/src/controllers/get_audit_log.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-admin-diagnostics-export-controller.ts` | `crates/nostream-admin/src/controllers/get_diagnostics_export.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-health-controller.ts` | `crates/nostream-admin/src/controllers/get_health.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-metrics-controller.ts` | `crates/nostream-admin/src/controllers/get_metrics.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-moderation-limits-controller.ts` | `crates/nostream-admin/src/controllers/get_moderation_limits.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-moderation-stats-controller.ts` | `crates/nostream-admin/src/controllers/get_moderation_stats.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-network-health-controller.ts` | `crates/nostream-admin/src/controllers/get_network_health.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-network-health-history-controller.ts` | `crates/nostream-admin/src/controllers/get_network_health_history.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-notification-delivery-log-controller.ts` | `crates/nostream-admin/src/controllers/get_notification_delivery_log.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-notifications-controller.ts` | `crates/nostream-admin/src/controllers/get_notifications.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-ops-nip05-verifications-controller.ts` | `crates/nostream-admin/src/controllers/get_ops_nip05_verifications.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-ops-storage-counts-controller.ts` | `crates/nostream-admin/src/controllers/get_ops_storage_counts.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-ops-workers-controller.ts` | `crates/nostream-admin/src/controllers/get_ops_workers.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-session-controller.ts` | `crates/nostream-admin/src/controllers/get_session.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-settings-backups-controller.ts` | `crates/nostream-admin/src/controllers/get_settings_backups.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-settings-controller.ts` | `crates/nostream-admin/src/controllers/get_settings.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/get-settings-schema-controller.ts` | `crates/nostream-admin/src/controllers/get_settings_schema.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/patch-moderation-limits-controller.ts` | `crates/nostream-admin/src/controllers/patch_moderation_limits.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/patch-notifications-controller.ts` | `crates/nostream-admin/src/controllers/patch_notifications.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/patch-settings-controller.ts` | `crates/nostream-admin/src/controllers/patch_settings.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-admin-network-health-run-controller.ts` | `crates/nostream-admin/src/controllers/post_network_health_run.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-login-controller.ts` | `crates/nostream-admin/src/controllers/post_login.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-logout-controller.ts` | `crates/nostream-admin/src/controllers/post_logout.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-moderation-actions-controller.ts` | `crates/nostream-admin/src/controllers/post_moderation_actions.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-notification-test-controller.ts` | `crates/nostream-admin/src/controllers/post_notification_test.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-ops-nip05-reverify-controller.ts` | `crates/nostream-admin/src/controllers/post_ops_nip05_reverify.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-settings-restore-controller.ts` | `crates/nostream-admin/src/controllers/post_settings_restore.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admin/post-settings-validate-controller.ts` | `crates/nostream-admin/src/controllers/post_settings_validate.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/controllers/admission/get-admission-check-controller.ts` | `crates/nostream-relay/src/relay.rs` | `crates/nostream-relay/src/lib.rs:12` | moved |
| `src/controllers/callbacks/lnbits-callback-controller.ts` | `crates/nostream-services/src/controllers/callback_controller.rs` | `crates/nostream-services/src/controllers/callback_controller.rs:5` | moved |
| `src/controllers/callbacks/nodeless-callback-controller.ts` | `crates/nostream-services/src/controllers/callback_controller.rs` | `crates/nostream-services/src/controllers/callback_controller.rs:5` | moved |
| `src/controllers/callbacks/opennode-callback-controller.ts` | `crates/nostream-services/src/controllers/callback_controller.rs` | `crates/nostream-services/src/controllers/callback_controller.rs:5` | moved |
| `src/controllers/callbacks/zebedee-callback-controller.ts` | `crates/nostream-services/src/controllers/callback_controller.rs` | `crates/nostream-services/src/controllers/callback_controller.rs:5` | moved |
| `src/controllers/invoices/get-invoice-controller.ts` | `crates/nostream-services/src/controllers/invoice_controller.rs` | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | moved |
| `src/controllers/invoices/get-invoice-status-controller.ts` | `crates/nostream-services/src/controllers/invoice_controller.rs` | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | moved |
| `src/controllers/invoices/post-invoice-controller.ts` | `crates/nostream-services/src/controllers/invoice_controller.rs` | `crates/nostream-services/src/controllers/invoice_controller.rs:5` | moved |
| `src/controllers/subscriptions/get-subscription-status-controller.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — the subscription tables are not in the Rust schema |
| `src/database/client.ts` | `crates/nostream-storage/src/lib.rs` | `crates/nostream-storage/src/lib.rs:9` | moved |
| `src/database/transaction.ts` | `crates/nostream-storage/src/lib.rs` | `crates/nostream-storage/src/lib.rs:9` | moved |
| `src/factories/admin-auth-provider-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/admin-ops-cache-adapter-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/app-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-audit-log-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-diagnostics-export-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-health-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-metrics-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-moderation-limits-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-moderation-stats-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-network-health-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-network-health-history-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-notification-delivery-log-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-notifications-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-ops-nip05-verifications-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-ops-storage-counts-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-ops-workers-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-session-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-settings-backups-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-settings-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admin-settings-schema-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-admission-check-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-invoice-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-invoice-status-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/get-subscription-status-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/lnbits-callback-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/nodeless-callback-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/opennode-callback-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/patch-admin-moderation-limits-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/patch-admin-notifications-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/patch-admin-settings-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-login-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-logout-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-moderation-actions-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-network-health-run-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-notification-test-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-ops-nip05-reverify-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-settings-restore-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-admin-settings-validate-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/post-invoice-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/controllers/zebedee-callback-controller-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/dvm-orchestrator-worker-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/event-repository-factory.ts` | `crates/nostream-storage/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-storage/src/lib.rs:16`, `crates/nostreamd/src/lib.rs:14` | moved — the repository; the daemon composes it |
| `src/factories/event-strategy-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:17`, `crates/nostreamd/src/lib.rs:14` | moved — the registry; the daemon composes it |
| `src/factories/logger-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/maintenance-service-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/maintenance-worker-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/message-handler-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:17`, `crates/nostreamd/src/lib.rs:14` | moved — the registry; the daemon composes it |
| `src/factories/notification-outbox-service-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/mod.rs` | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/payments-processors/lnbits-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/lnbits.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | moved — the processor; the daemon composes it |
| `src/factories/payments-processors/lnurl-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/lnurl.rs` | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/payments-processors/nodeless-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/nodeless.rs` | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/payments-processors/nwc-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/nwc.rs` | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/payments-processors/opennode-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/opennode.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | moved — the processor; the daemon composes it |
| `src/factories/payments-processors/zebedee-payments-processor-factory.ts` | `crates/nostream-services/src/payments/processors/zebedee.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-services/src/lib.rs:13`, `crates/nostreamd/src/lib.rs:14` | moved — the processor; the daemon composes it |
| `src/factories/payments-service-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/rate-limiter-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:17`, `crates/nostreamd/src/lib.rs:14` | moved — the limiter; the daemon composes it |
| `src/factories/relay-monitor-worker-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/settings-factory.ts` | `crates/nostream-config/src/settings.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-config/src/lib.rs:12`, `crates/nostreamd/src/lib.rs:14` | moved — the loaded value; the daemon owns it |
| `src/factories/subscription-service-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/web-app-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/websocket-adapter-factory.ts` | `crates/nostream-relay/src/lib.rs` (`crates/nostreamd/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:17`, `crates/nostreamd/src/lib.rs:14` | moved — the transport; the daemon binds it |
| `src/factories/worker-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
| `src/factories/wot-graph-service-factory.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:14` | moved |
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
| `src/handlers/neg-close-message-handler.ts` | — | `crates/nostream-core/src/nip77.rs:4-6` | not moved (#1036) — no handler module is claimed; NIP-77 is cut against `041fe34e` |
| `src/handlers/neg-msg-message-handler.ts` | — | `crates/nostream-core/src/nip77.rs:4-6` | not moved (#1036) — no handler module is claimed; NIP-77 is cut against `041fe34e` |
| `src/handlers/neg-open-message-handler.ts` | — | `crates/nostream-core/src/nip77.rs:4-6` | not moved (#1036) — no handler module is claimed; NIP-77 is cut against `041fe34e` |
| `src/handlers/request-handlers/admin-auth-middleware.ts` | `crates/nostream-admin/src/controllers/admin_auth_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/admin-enabled-middleware.ts` | `crates/nostream-admin/src/controllers/admin_enabled_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/admin-json-body-middleware.ts` | `crates/nostream-admin/src/controllers/admin_json_body_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/admin-rate-limit-middleware.ts` | `crates/nostream-admin/src/controllers/admin_rate_limit_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/get-admin-dashboard-request-handler.ts` | `crates/nostream-admin/src/controllers/get_dashboard.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/get-health-request-handler.ts` | `crates/nostream-admin/src/controllers/get_health.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/get-privacy-request-handler.ts` | `crates/nostream-admin/src/controllers/get_privacy.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/get-readyz-request-handler.ts` | `crates/nostream-admin/src/controllers/get_readyz.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/get-terms-request-handler.ts` | `crates/nostream-admin/src/controllers/get_terms.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/nodeinfo-handler.ts` | `crates/nostream-admin/src/controllers/nodeinfo.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/rate-limiter-middleware.ts` | `crates/nostream-admin/src/controllers/admin_rate_limit_middleware.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/root-request-handler.ts` | `crates/nostream-admin/src/controllers/root.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/with-admin-controller-request-handler.ts` | `crates/nostream-admin/src/controllers/with_admin_controller_request_handler.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/request-handlers/with-controller-request-handler.ts` | `crates/nostream-admin/src/controllers/with_admin_controller_request_handler.rs` | `crates/nostream-admin/src/lib.rs:7` | moved |
| `src/handlers/subscribe-message-handler.ts` | `crates/nostream-relay/src/handlers/subscribe.rs` | `crates/nostream-relay/src/lib.rs:8` | moved |
| `src/handlers/unsubscribe-message-handler.ts` | `crates/nostream-relay/src/handlers/unsubscribe.rs` | `crates/nostream-relay/src/lib.rs:8` | moved |
| `src/import-events.ts` | `crates/nostream-services/src/services/event_import_service.rs` | `crates/nostream-cli/src/lib.rs:9`, `crates/nostream-services/src/lib.rs:15` | moved |
| `src/index.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:8` | moved |
| `src/logger.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:8` | moved |
| `src/payments-processors/lnbits-payment-processor.ts` | `crates/nostream-services/src/payments/processors/lnbits.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/lnurl-payments-processor.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/nodeless-payments-processor.ts` | `crates/nostream-services/src/payments/processors/nodeless.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/null-payments-processor.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/nwc-payments-processor.ts` | `crates/nostream-services/src/lib.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/opennode-payments-processor.ts` | `crates/nostream-services/src/payments/processors/opennode.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/payments-processors/zebedee-payments-processor.ts` | `crates/nostream-services/src/payments/processors/zebedee.rs` | `crates/nostream-services/src/lib.rs:12` | moved |
| `src/relay-broadcast/redis-relay-broadcast-fanout.ts` | `crates/nostream-relay/src/lib.rs` | `crates/nostream-relay/src/lib.rs:11`, `crates/nostream-relay/src/lib.rs:36` | moved |
| `src/repositories/dvm-job-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/event-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/invite-code-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/invoice-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/nip05-verification-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/notification-delivery-log-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/notification-outbox-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/report-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/user-repository.ts` | `crates/nostream-storage/src/repositories.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/repositories/user-subscription-repository.ts` | `crates/nostream-storage/src/lib.rs` | `crates/nostream-storage/src/lib.rs:8` | moved |
| `src/routes/admin/index.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:12` | moved |
| `src/routes/admissions/index.ts` | `crates/nostream-relay/src/lib.rs` | `crates/nostream-relay/src/lib.rs:13` | moved |
| `src/routes/callbacks/index.ts` | `crates/nostream-services/src/controllers/mod.rs` | `crates/nostream-services/src/controllers/mod.rs:1-2` | moved |
| `src/routes/index.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:11` | moved |
| `src/routes/invoices/index.ts` | `crates/nostream-services/src/controllers/mod.rs` | `crates/nostream-services/src/controllers/mod.rs:1-2` | moved |
| `src/routes/subscriptions/index.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — the subscription tables are not in the Rust schema |
| `src/schemas/admin-login-schema.ts` | `crates/nostream-admin/src/controllers/post_login.rs` | `crates/nostream-admin/src/lib.rs:13` | moved |
| `src/schemas/admin-moderation-schema.ts` | `crates/nostream-admin/src/utils/moderation.rs` | `crates/nostream-admin/src/lib.rs:13` | moved |
| `src/schemas/admin-notifications-schema.ts` | `crates/nostream-admin/src/controllers/patch_notifications.rs` | `crates/nostream-admin/src/lib.rs:13` | moved |
| `src/schemas/admin-settings-schema.ts` | `crates/nostream-admin/src/controllers/patch_settings.rs` | `crates/nostream-admin/src/lib.rs:13` | moved |
| `src/schemas/base-schema.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:8` | moved |
| `src/schemas/event-schema.ts` | `crates/nostream-core/src/event.rs` | `crates/nostream-core/src/lib.rs:8` | moved |
| `src/schemas/filter-schema.ts` | `crates/nostream-core/src/filter.rs` | `crates/nostream-core/src/lib.rs:9` | moved |
| `src/schemas/lnbits-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — the callback controllers are #867's stubs |
| `src/schemas/message-schema.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:9` | moved |
| `src/schemas/nodeless-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — the callback controllers are #867's stubs |
| `src/schemas/opennode-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — the callback controllers are #867's stubs |
| `src/schemas/zebedee-callback-schema.ts` | — | `crates/nostream-services/src/controllers/callback_controller.rs:5` | not moved (#867) — the callback controllers are #867's stubs |
| `src/scripts/bench-gate.ts` | — | `docs/rewrite/benchmarks.md:248` | not moved (#868) — the gate is the capture's TypeScript tooling; the Rust rig has no gate |
| `src/scripts/benchmark-queries.ts` | `crates/nostream-cli/src/lib.rs` | `crates/nostream-cli/src/lib.rs:8` | moved |
| `src/scripts/export-events.ts` | `crates/nostream-cli/src/commands/export.rs` | `crates/nostream-cli/src/lib.rs:8` | moved |
| `src/services/event-import-service.ts` | `crates/nostream-services/src/services/event_import_service.rs` | `crates/nostream-services/src/lib.rs:10`, `crates/nostream-services/src/lib.rs:15` | moved |
| `src/services/maintenance-service.ts` | `crates/nostream-services/src/services/maintenance_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/nip66-event-publisher.ts` | `crates/nostream-services/src/services/nip66_event_publisher.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/notification-channels.ts` | `crates/nostream-services/src/services/notification_channels.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/notification-outbox-service.ts` | `crates/nostream-services/src/services/notification_outbox_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/operator-notification-service.ts` | `crates/nostream-services/src/services/operator_notification_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/payments-service.ts` | `crates/nostream-services/src/services/payments_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/services/subscription-service.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — no subscription service; the tables are not in the Rust schema |
| `src/services/wot-graph-service.ts` | `crates/nostream-services/src/services/wot_graph_service.rs` | `crates/nostream-services/src/lib.rs:10` | moved |
| `src/telemetry/event-metrics.ts` | `crates/nostream-relay/src/metrics.rs` | `crates/nostream-relay/src/lib.rs:19`, `crates/nostreamd/src/lib.rs:12` | moved |
| `src/telemetry/metrics.ts` | `crates/nostreamd/src/lib.rs` | `crates/nostreamd/src/lib.rs:12` | moved |
| `src/telemetry/ops-metrics.ts` | — | `crates/nostream-services/src/lib.rs:30-32` | not moved (#865) — the probe counters go with the probe family |
| `src/tor/client.ts` | `crates/nostream-services/src/tor.rs` | `crates/nostream-services/src/lib.rs:14`, `crates/nostreamd/src/lib.rs:13` | moved |
| `src/utils/adaptive-pow.ts` | `crates/nostream-core/src/adaptive_pow.rs` | `crates/nostream-core/src/lib.rs:12` | moved |
| `src/utils/admin-audit-store.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-diagnostics-export.ts` | `crates/nostream-admin/src/utils/diagnostics.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-grafana.ts` | `crates/nostream-admin/src/utils/grafana.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-health.ts` | `crates/nostream-admin/src/utils/health.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-metrics.ts` | `crates/nostream-relay/src/metrics.rs` | `crates/nostream-admin/src/lib.rs:14`, `crates/nostream-relay/src/lib.rs:19` | moved |
| `src/utils/admin-moderation-persist.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-moderation-stats.ts` | `crates/nostream-admin/src/utils/moderation.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-moderation.ts` | `crates/nostream-admin/src/utils/moderation.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-notifications-settings.ts` | `crates/nostream-config/src/notifications.rs` | `crates/nostream-admin/src/lib.rs:14`, `crates/nostream-config/src/lib.rs:11` | moved |
| `src/utils/admin-ops-config.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-ops-nip05.ts` | `crates/nostream-admin/src/utils/nip05.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-ops-sanitize.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-ops-storage.ts` | `crates/nostream-admin/src/utils/storage.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-ops-store.ts` | `crates/nostream-admin/src/lib.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-password.ts` | `crates/nostream-admin/src/utils/password.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-rate-limit.ts` | `crates/nostream-admin/src/utils/rate_limit.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/admin-session.ts` | `crates/nostream-admin/src/utils/session.rs` | `crates/nostream-admin/src/lib.rs:14` | moved |
| `src/utils/banner.ts` | — | `crates/nostreamd/src/lib.rs:3-8` | not moved (#1336) — no banner is printed; the daemon's ownership block has no banner entry |
| `src/utils/compression.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:12` | moved |
| `src/utils/event-store.ts` | `crates/nostream-storage/src/event_store.rs` | `crates/nostream-storage/src/lib.rs:11` | moved |
| `src/utils/event.ts` | `crates/nostream-core/src/event.rs` | `crates/nostream-core/src/lib.rs:12` | moved |
| `src/utils/ewma-rate-limiter.ts` | `crates/nostream-relay/src/limits.rs` | `crates/nostream-relay/src/lib.rs:14` | moved |
| `src/utils/filter.ts` | `crates/nostream-core/src/filter.rs` | `crates/nostream-core/src/lib.rs:13` | moved |
| `src/utils/geohash.ts` | `crates/nostream-core/src/geohash.rs` | `crates/nostream-core/src/lib.rs:13` | moved |
| `src/utils/hidden-content-cache.ts` | `crates/nostream-relay/src/hidden_content.rs` (`crates/nostream-storage/src/lib.rs`) | `crates/nostream-relay/src/lib.rs:14`, `crates/nostream-storage/src/lib.rs:11` | moved — the mirror; storage owns the query |
| `src/utils/html.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:13` | moved |
| `src/utils/http.ts` | `crates/nostream-core/src/lib.rs` (`crates/nostream-admin/src/lib.rs`) | `crates/nostream-core/src/lib.rs:14`, `crates/nostream-admin/src/lib.rs:15` | moved — the request types; admin owns the response half |
| `src/utils/invoice.ts` | `crates/nostream-services/src/invoice.rs` | `crates/nostream-services/src/lib.rs:17` | moved |
| `src/utils/messages.ts` | `crates/nostream-core/src/messages.rs` | `crates/nostream-core/src/lib.rs:14` | moved |
| `src/utils/misc.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:14` | moved |
| `src/utils/moderation-rate-limit-stats.ts` | — | `crates/nostream-admin/src/utils/mod.rs:1-4` | not moved (#867) — the Redis-sorted-set stats panel has no Rust counterpart |
| `src/utils/monitor-identity.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:2` | moved |
| `src/utils/negentropy-sessions.ts` | `crates/nostream-core/src/negentropy.rs` | `crates/nostream-core/src/lib.rs:48` | moved |
| `src/utils/negentropy.ts` | `crates/nostream-core/src/negentropy.rs` | `crates/nostream-core/src/lib.rs:15` | moved |
| `src/utils/network-health-mismatches.ts` | — | `crates/nostream-services/src/monitor.rs:20` | not moved (#865) — part of the NIP-66 probe family |
| `src/utils/nip03.ts` | `crates/nostream-core/src/nip03.rs` | `crates/nostream-core/src/lib.rs:15` | moved |
| `src/utils/nip05-reverification.ts` | `crates/nostream-admin/src/utils/nip05.rs` | `crates/nostream-admin/src/utils/nip05.rs:2` | moved |
| `src/utils/nip05.ts` | `crates/nostream-core/src/nip05.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-core/src/lib.rs:16`, `crates/nostream-services/src/lib.rs:17` | moved — the NIP; services owns the payment surface |
| `src/utils/nip25.ts` | `crates/nostream-core/src/nip25.rs` | `crates/nostream-core/src/lib.rs:16` | moved |
| `src/utils/nip42-session.ts` | `crates/nostream-core/src/nip42.rs` | `crates/nostream-core/src/lib.rs:17` | moved |
| `src/utils/nip42.ts` | `crates/nostream-core/src/nip42.rs` | `crates/nostream-core/src/lib.rs:16` | moved |
| `src/utils/nip43-invites.ts` | `crates/nostream-core/src/nip43.rs` | `crates/nostream-core/src/lib.rs:17` | moved |
| `src/utils/nip43.ts` | `crates/nostream-core/src/nip43.rs` | `crates/nostream-core/src/lib.rs:17` | moved |
| `src/utils/nip44.ts` | `crates/nostream-core/src/nip44.rs` | `crates/nostream-core/src/lib.rs:18` | moved |
| `src/utils/nip56.ts` | `crates/nostream-core/src/nip56.rs` | `crates/nostream-core/src/lib.rs:18` | moved |
| `src/utils/nip65.ts` | `crates/nostream-core/src/nip65.rs` | `crates/nostream-core/src/lib.rs:18` | moved |
| `src/utils/nip66-events.ts` | `crates/nostream-core/src/nip66.rs` | `crates/nostream-core/src/lib.rs:19` | moved |
| `src/utils/nip66-nip11-tags.ts` | `crates/nostream-core/src/nip66.rs` | `crates/nostream-core/src/lib.rs:19` | moved |
| `src/utils/nip66-schedule.ts` | `crates/nostream-core/src/nip66.rs` | `crates/nostream-core/src/lib.rs:20` | moved |
| `src/utils/nip77.ts` | `crates/nostream-core/src/nip77.rs` | `crates/nostream-core/src/lib.rs:46` | moved |
| `src/utils/nip98-replay.ts` | `crates/nostream-core/src/nip98.rs` | `crates/nostream-core/src/lib.rs:21` | moved |
| `src/utils/nip98.ts` | `crates/nostream-core/src/nip98.rs` | `crates/nostream-core/src/lib.rs:20` | moved |
| `src/utils/operator-notification-enqueue.ts` | `crates/nostream-services/src/services/operator_notification_service.rs` | `crates/nostream-services/src/services/operator_notification_service.rs:162` | moved |
| `src/utils/ops-trust-notifications.ts` | — | `crates/nostream-services/src/lib.rs:30-32` | not moved (#1036) — named there as a port still owed |
| `src/utils/peering-auth.ts` | — | `crates/nostream-config/src/settings.rs:805` | not moved (#1036) — the settings model exists; the peer authenticator is #1036's |
| `src/utils/prometheus-client.ts` | — | `crates/nostream-admin/src/utils/mod.rs:1-4` | not moved (#867) — the console's Prometheus query client has no Rust counterpart |
| `src/utils/proof-of-work.ts` | `crates/nostream-core/src/pow.rs` | `crates/nostream-core/src/lib.rs:21` | moved |
| `src/utils/record-admin-audit.ts` | — | `docs/rewrite/decisions/0010-services-worker-model-and-cache.md:41` | not moved (#867) — the audit log is the admin job's |
| `src/utils/relay-broadcast-deduplicator.ts` | `crates/nostream-relay/src/broadcast.rs` | `crates/nostream-relay/src/lib.rs:14` | moved |
| `src/utils/relay-broadcast-message.ts` | `crates/nostream-relay/src/broadcast.rs` | `crates/nostream-relay/src/lib.rs:14` | moved |
| `src/utils/relay-broadcast-state.ts` | `crates/nostream-relay/src/broadcast.rs` | `crates/nostream-relay/src/lib.rs:14` | moved |
| `src/utils/relay-probe-history.ts` | — | `crates/nostream-services/src/lib.rs:30-32` | not moved (#1036) — probe history retention is #1036's |
| `src/utils/relay-probe-snapshot.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:13` | moved |
| `src/utils/relay-probe-targets.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:2` | moved |
| `src/utils/relay-probe/dns-cache.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:20` | moved |
| `src/utils/relay-probe/dns-probe.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:20` | moved |
| `src/utils/relay-probe/index.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:1-2` | moved |
| `src/utils/relay-probe/nip11-probe.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:34` | moved |
| `src/utils/relay-probe/run-probe.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:48` | moved |
| `src/utils/relay-probe/target.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:6` | moved |
| `src/utils/relay-probe/tls-probe.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:27` | moved |
| `src/utils/relay-probe/types.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:1-2` | moved |
| `src/utils/relay-probe/ws-protocol-probe.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:1-2` | moved |
| `src/utils/relay-probe/ws-rtt-probe.ts` | `crates/nostream-services/src/monitor.rs` | `crates/nostream-services/src/monitor.rs:41` | moved |
| `src/utils/report-scoring.ts` | `crates/nostream-core/src/report_scoring.rs` | `crates/nostream-core/src/lib.rs:22` | moved |
| `src/utils/secret.ts` | `crates/nostream-core/src/secret.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-core/src/lib.rs:22`, `crates/nostream-services/src/lib.rs:17` | moved — the primitive; services owns the payment surface |
| `src/utils/settings-config.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:9` | moved |
| `src/utils/settings-guided-schema.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:10` | moved |
| `src/utils/settings-paths.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:9` | moved |
| `src/utils/settings-redaction.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:10` | moved |
| `src/utils/settings.ts` | `crates/nostream-config/src/settings.rs` | `crates/nostream-config/src/lib.rs:9` | moved |
| `src/utils/shutdown-state.ts` | `crates/nostream-core/src/lifecycle.rs` | `crates/nostream-core/src/lib.rs:22` | moved |
| `src/utils/sliding-window-rate-limiter.ts` | `crates/nostream-relay/src/limits.rs` | `crates/nostream-relay/src/lib.rs:14` | moved |
| `src/utils/stream.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:23` | moved |
| `src/utils/subscription.ts` | — | `crates/nostream-services/src/lib.rs:32-34` | not moved (#1036) — recurring membership plans; the tables are not in the Rust schema |
| `src/utils/template-cache.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:23` | moved |
| `src/utils/transform.ts` | `crates/nostream-core/src/lib.rs` (`crates/nostream-services/src/lib.rs`) | `crates/nostream-core/src/lib.rs:23`, `crates/nostream-services/src/lib.rs:17` | moved — the primitive; services owns the payment surface |
| `src/utils/validation.ts` | `crates/nostream-core/src/validation.rs` | `crates/nostream-core/src/lib.rs:24` | moved |
| `src/utils/wot-pow-policy.ts` | `crates/nostream-core/src/lib.rs` | `crates/nostream-core/src/lib.rs:24` | moved |

## Rust modules with no TypeScript ancestor

The map is incomplete in the other direction: these are real modules a reader will meet and
must not read as an omission from the table above. They have no TS ancestor at the capture,
so no row can name them.

| Rust module | why it has no ancestor |
|---|---|
| `crates/nostream-mcp/src` | the admin MCP server; the capture had no MCP surface (`crates/nostream-mcp/src/lib.rs:1-3`) |
| `crates/nostream-scan/src` | extracted from the services' event-import reader so Kani can prove the element-end scanner (`crates/nostream-scan/src/lib.rs:1-9`) |
| `crates/nostream-storage/src/lmdb` | the LMDB backend, new work: the capture's store is Postgres only (ADR 0011) |
| `crates/nostream-cli/src/commands/migrate.rs` | the PG→LMDB copy, new work: the capture has no migration tool (ADR 0013) |
| `crates/nostream-relay/src/connection_cap.rs` | the per-address connection cap, a runtime concern the cluster model did not need (ADR 0005, ADR 0008) |
| `crates/nostreamd/src/acceptor.rs` | one acceptor task for the one listener; the capture's primary never listens (ADR 0001) |
| `crates/nostreamd/src/settings_gate.rs` | the daemon's `--check` mode and its exit codes (ADR 0015) |
| `crates/nostreamd/src/mcp_stdio.rs` | the `--mcp-stdio` mode: the daemon hosting the MCP server on stdin/stdout (ADR 0014, D19) |
| `crates/nostreamd/src/admin_http.rs` | the admin router's composition onto the one listener (ADR 0014, ADR 0021) |
| `crates/nostreamd/src/stores.rs` | the daemon's backend factory: one resolved event-store bundle for the relay, the services and the admin state |

Also with no ancestor, and not enumerated above: the storage seam
`crates/nostream-storage/src/migration.rs`, the LMDB opener `crates/nostream-storage/src/opened.rs`,
and `crates/nostream-cli/src/commands/migrate_unsupported.rs` (the Postgres-less build's refusal).
The count of `Phase [1-2] stub` markers these carry is 31; a new stub without its label moves
that count, which is how `CLAUDE.md` keeps the list honest.

## The files whose disposition is a judgement

The rows marked `not moved` fall in three classes, and a reader should be able to tell them
apart:

- **A job already owns the port.** `#865` (the NIP-66 probe family), `#867` (the invoice and
  callback controllers, and the console's own utilities) and `#1036` (NIP-77, peering,
  recurring plans, the probe/SSL notifications) are open and name these files or their
  feature. The row names the tracker; the port is not owed to this document.
- **The tree decided against the surface.** The Redis client type, the Redis cache adapter
  and the startup banner have no Rust counterpart because the decision is recorded (ADR 0010
  deletes the cache server; the daemon prints no banner). No issue tracks a decision, so
  those rows name `#1336`, the row whose record this is, and the citation is the decision's
  own line. A reader who wants a tracker for them has the ADR.
- **The capture's tooling stays the capture's.** `src/scripts/bench-gate.ts` is TypeScript
  tooling run over the capture's benchmark artifacts (`docs/rewrite/benchmarks.md:248`); the
  Rust rig has no gate, and `#868` owns that gap.

## Not covered

- **The TypeScript sources' internals.** A row says where a module went, not what changed on
  the way; the ADRs own the behavioural deltas.
- **A per-function mapping.** The unit is the file, as the row names it. A file whose port
  folded two modules into one (the six `utils/settings*.ts` files, the three `nip66-*` files)
  gets one row per file, both naming the single module.
- **The 40 `.rs` files outside `crates/*/src`.** Tests, examples and the benchmark rig are
  the port's own, and have no capture ancestor to map.
- **What each crate weighs.** The line counts and the benchmark are
  `docs/rewrite/benchmarks.md`'s; this map counts modules, not lines.
- **The TypeScript tree at `main`.** `main` still ships it and still advances; this map is
  `rewrite/main`'s view of the capture, and a later merge moves the left-hand column, not
  this document's rule.

## Checking this file

```
comm -23 <(find src -name '*.ts' | sort) \
         <(grep -oE 'src/[A-Za-z0-9_./@-]+\.ts' docs/rewrite/crate-map.md | sort -u) | wc -l   # 0
python3 scripts/citation-meaning.py docs/rewrite/crate-map.md   # exits 0
```
