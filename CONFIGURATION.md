# Configuration

# Environment variables

The following environment variables can be set:

| Name                             | Description                    | Default                |
|----------------------------------|--------------------------------|------------------------|
| SECRET                           | Long random secret.            | changeme               |
| RELAY_PORT                       | Relay's server port            | 8008                   |
| RELAY_PRIVATE_KEY                | Relay's private key in hex     | (auto-generated)       |
| WORKER_COUNT                     | Number of workers override     | No. of available CPUs  |
| LOG_FORMAT                       | Set to `json` to replace the startup banner with one `relay starting` record, so every line the relay writes parses as JSON. | (banner) |
| NOSTREAM_ADMIN_TOKEN            | **Retired.** It used to carry a console session token to `nostreamd --mcp-stdio`; it grants nothing now, and setting it makes the mode refuse to start. See [The admin MCP mode](#the-admin-mcp-mode---mcp-stdio). | (unset: the mode refuses to start if it is set) |
| DB_URI                           | PostgreSQL URI (overrides DB_HOST, DB_PORT, etc.) | |
| DB_HOST                          | PostgresSQL Hostname           |                        |
| DB_PORT                          | PostgreSQL Port                | 5432                   |
| DB_USER                          | PostgreSQL Username            | nostr_ts_relay         |
| DB_PASSWORD                      | PostgreSQL Password              | nostr_ts_relay         |
| DB_NAME                          | PostgreSQL Database name         | nostr_ts_relay         |
| DB_MIN_POOL_SIZE                 | Min. connections per worker      | 0                      |
| DB_MAX_POOL_SIZE                 | Max. connections per worker      | 3                      |
| DB_ACQUIRE_CONNECTION_TIMEOUT    | New connection timeout (ms)      | 60000                  |
| READ_REPLICA_ENABLED             | Read Replica (RR) Toggle         | 'false'                |
| READ_REPLICAS                    | Number of read replicas (RR0, RR1, ..., RRn) | 2          |
| RR0_DB_HOST                      | PostgresSQL Hostname (RR)        |                        |
| RR0_DB_PORT                      | PostgreSQL Port (RR)             | 5432                   |
| RR0_DB_USER                      | PostgreSQL Username (RR)         | nostr_ts_relay         |
| RR0_DB_PASSWORD                  | PostgreSQL Password (RR)         | nostr_ts_relay         |
| RR0_DB_NAME                      | PostgreSQL Database name (RR)    | nostr_ts_relay         |
| RR0_DB_MIN_POOL_SIZE             | Min. connections per worker (RR) | 0                      |
| RR0_DB_MAX_POOL_SIZE             | Max. connections per worker (RR) | 3                      |
| RR0_DB_ACQUIRE_CONNECTION_TIMEOUT| New connection timeout (ms) (RR) | 60000                  |
| RR1_DB_HOST                      | PostgresSQL Hostname (RR)        |                        |
| RR1_DB_PORT                      | PostgreSQL Port (RR)             | 5432                   |
| RR1_DB_USER                      | PostgreSQL Username (RR)         | nostr_ts_relay         |
| RR1_DB_PASSWORD                  | PostgreSQL Password (RR)         | nostr_ts_relay         |
| RR1_DB_NAME                      | PostgreSQL Database name (RR)    | nostr_ts_relay         |
| RR1_DB_MIN_POOL_SIZE             | Min. connections per worker (RR) | 0                      |
| RR1_DB_MAX_POOL_SIZE             | Max. connections per worker (RR) | 3                      |
| RR1_DB_ACQUIRE_CONNECTION_TIMEOUT| New connection timeout (ms) (RR) | 60000                  |
| RRn_DB_HOST                      | PostgresSQL Hostname (RR)        |                        |
| RRn_DB_PORT                      | PostgreSQL Port (RR)             | 5432                   |
| RRn_DB_USER                      | PostgreSQL Username (RR)         | nostr_ts_relay         |
| RRn_DB_PASSWORD                  | PostgreSQL Password (RR)         | nostr_ts_relay         |
| RRn_DB_NAME                      | PostgreSQL Database name (RR)    | nostr_ts_relay         |
| RRn_DB_MIN_POOL_SIZE             | Min. connections per worker (RR) | 0                      |
| RRn_DB_MAX_POOL_SIZE             | Max. connections per worker (RR) | 3                      |
| RRn_DB_ACQUIRE_CONNECTION_TIMEOUT| New connection timeout (ms) (RR) | 60000                  |
| TOR_HOST                         | Tor Hostname                     |                        |
| TOR_CONTROL_PORT                 | Tor control Port                 | 9051                   |
| TOR_PASSWORD                     | Tor control password             | nostr_ts_relay         |
| HIDDEN_SERVICE_PORT              | Tor hidden service port          | 80                     |
| REDIS_URI                        | Redis URI (overrides REDIS_HOST, REDIS_PORT, etc.) | |
| REDIS_HOST                       |                                  |                        |
| REDIS_PORT                       | Redis Port                       | 6379                   |
| REDIS_USER                       | Redis User                       | default                |
| REDIS_PASSWORD                   | Redis Password                   | nostr_ts_relay         |
| RELAY_BROADCAST_FANOUT           | Publish accepted events to a Redis stream so multiple relay containers share live fan-out (`true`/`false`) | `false` |
| RELAY_BROADCAST_STREAM_KEY       | Redis stream key used when `RELAY_BROADCAST_FANOUT` is enabled | `nostream:relay:broadcast` |
| RELAY_BROADCAST_STREAM_MAXLEN    | Approximate max entries retained on the broadcast Redis stream (`XADD` trim). Dominant Redis memory use when fan-out is enabled. | `50000` |
| RELAY_INSTANCE_ID                | Optional stable id for this relay instance (defaults to hostname and pid) | |
| PROMETHEUS_URL                   | Prometheus base URL for admin metrics queries | http://127.0.0.1:9090 |
| PROMETHEUS_QUERY_TIMEOUT_MS      | Timeout for each Prometheus admin metrics query (ms) | 5000 |
| ADMIN_METRICS_SSE_INTERVAL_MS    | Interval between `/admin/metrics` SSE snapshots (ms) | 5000 |
| ADMIN_METRICS_SNAPSHOT_TIMEOUT_MS| Timeout for collecting one `/admin/metrics` snapshot (ms) | 10000 |
| ADMIN_DEPENDENCY_PING_TIMEOUT_MS | Timeout for admin DB/Redis dependency pings (ms) | 3000 |
| GRAFANA_URL                      | Grafana base URL for admin dashboard embeds      | http://127.0.0.1:7777 |
| NOSTR_CONFIG_DIR                 | Configuration directory          | <project_root>/.nostr/ |
| MONITOR_PRIVATE_KEY              | Hex-encoded private key for the NIP-66 monitor identity that will sign kind 30166/10166 events. Configure via environment variable, not settings.yaml. | |
| DEBUG                            | Debugging filter                 |                        |
| ZEBEDEE_API_KEY                  | Zebedee Project API Key          |                        |
| NWC_URL                          | NWC connection URL (`nostr+walletconnect://...`) | |

## The admin MCP mode (`--mcp-stdio`)

`nostreamd --mcp-stdio` serves the admin MCP server (`settings_get`, `settings_set`,
`list_events`, `get_event`, `relay_status`, `delete_event`, `reports_action`, `reports_list`,
`user_admin`, `user_get`, `invoices_list`, `invoices_get`, `maintenance_run` and
`maintenance_last_run`) on stdin/stdout and exits when stdin
closes. It binds no socket,
opens no store of its own, and writes its log lines to **stderr** so nothing but JSON-RPC crosses
stdout.

Its credential is a **scoped token document** of its own — never a console session token and never
an environment variable. Deliver it one of two ways; exactly one is required:

| Flag | What it reads |
|---|---|
| `--admin-token-file <path>` | The document in a **regular** file that carries **no group or other permission** — `mode & 0o077 == 0`, which `0600` satisfies and a read-only `0400` does too — of at most 4 KiB. Anything else refuses the start, naming what it found: a group- or world-accessible mode, a FIFO, a device or a directory there (the mode re-opens the file on every call, and opening a FIFO waits for a writer), or a file too large to be a document. It is re-read on **every call**, so deleting or rewriting it is the revocation: narrowing it to reads takes effect on the next call, with nothing restarted. |
| `--admin-token-fd <n>` | The same document on an inherited descriptor, conventionally `3` (`exec 3<token.json`). It is read **once at start**, so its lifetime is the process's — a rewrite of the file it came from changes nothing until the process is restarted. The descriptor's target is held to the same rules as the file form's: a regular file, no group or other permission, at most 4 KiB. |

The document is JSON, and `scopes` is optional:

```json
{ "scopes": ["write"] }
```

| Document | What it may call |
|---|---|
| `{}` or `{ "scopes": [] }` | The read tools: `settings_get`, `list_events`, `get_event`, `relay_status`, `user_get`, `invoices_list`, `invoices_get`, `reports_list` and `maintenance_last_run`. |
| `{ "scopes": ["write"] }` | The read tools, and the five that change something: `settings_set`, `delete_event` (soft-deletes **any author's** stored event by id — there is no per-author restriction, the holder of the token is the operator), `reports_action` (sets the relay-wide NIP-56 filter for the target an actionable report names), `user_admin` (admits, revokes, vanishes and unvanishes one pubkey) and `maintenance_run` (runs the retention purge in the calling process and records it). |

`write` is the only accepted scope, and an unknown name — a typo, or a document from another tool
— refuses to start rather than being narrowed silently. A call the document's scopes deny is
refused with `Forbidden: <tool> needs the "write" scope` and recorded as one `mcp.denied` line in
`<config>/admin-audit.jsonl`, because it is a call the door authenticated and then denied; a call
with no readable document answers `Unauthorized` and is not recorded, because there is nothing to
attribute it to.

The mode also needs `admin.enabled: true` in the settings (else every call answers `Not Found`).
`SECRET` is **not** a prerequisite: the door derives no session key. The console's own HTTP
surface is unchanged and still authenticates with `SECRET` and `POST /admin/login` sessions.

Run it from the directory that holds `resources/` — the daemon reads its default settings from
`resources/default-settings.yaml`, resolved against the working directory — and from nowhere else:

```sh
install -m 0600 /dev/null /etc/nostream/admin-token.json
printf '{"scopes": ["write"]}\n' > /etc/nostream/admin-token.json
nostreamd --config-dir /etc/nostream --mcp-stdio --admin-token-file /etc/nostream/admin-token.json
```

## I2P

I2P support is provided as a sidecar container (i2pd) via `docker-compose.i2p.yml`, mirroring the Tor setup. No application-level environment variables are needed — the i2pd container creates an I2P server tunnel that forwards traffic to nostream's WebSocket port.

Configuration files live in the `i2p/` directory:

| File | Description |
|------|-------------|
| `i2p/tunnels.conf` | Defines the I2P server tunnel pointing at nostream (port 8008). |
| `i2p/i2pd.conf` | Minimal i2pd daemon configuration. |

Tunnel keys are persisted at `.nostr/i2p/data/` so the `.b32.i2p` address survives container restarts.

The i2pd web console (tunnel status, `.b32.i2p` destinations) is published to the host on **`127.0.0.1:7070`** only. Remove the `ports:` mapping in `docker-compose.i2p.yml` to disable host-side access.

- Start with I2P: `nostream start --i2p`

If you've set READ_REPLICAS to 4, you should configure RR0_ through RR3_.

## Database indexes and benchmarking

The schema ships with a small, query-driven set of indexes. The most important ones for relay hot paths are:

| Index                                        | Covers                                                                                                   |
|----------------------------------------------|----------------------------------------------------------------------------------------------------------|
| `events_active_pubkey_kind_created_at_idx`   | `REQ` with `authors`+`kinds` ordered by `created_at DESC, event_id ASC`; `hasActiveRequestToVanish`; by-pubkey deletes. Composite key `(event_pubkey, event_kind, event_created_at DESC, event_id)` so the ORDER BY tie-breaker is satisfied from the index without a sort step. |
| `events_deleted_at_partial_idx`              | Retention purge over soft-deleted rows. Partial on `deleted_at IS NOT NULL`.                             |
| `invoices_pending_created_at_idx`            | `findPendingInvoices` poll (`ORDER BY created_at ASC`). Partial on `status = 'pending'`.                  |
| `event_tags (tag_name, tag_value)`           | NIP-01 generic tag filters (`#e`, `#p`, `#K`, `#I`, …) via the normalized `event_tags` table. Both lowercase and uppercase single-letter tag filters are supported. |
| `events_event_created_at_index`              | Time-range scans (`since` / `until`).                                                                    |
| `events_event_kind_index`                    | Kind-only filters and purge kind-whitelist logic.                                                        |

Run the read-only benchmark against your own database to confirm the planner is using the expected indexes and to record baseline latencies:

```sh
pnpm db:benchmark
pnpm db:benchmark --runs 5 --kind 1 --limit 500
```

The `db:benchmark` script loads the local `.env` file automatically (via `node --env-file-if-exists=.env`), using the same `DB_HOST`/`DB_PORT`/`DB_USER`/`DB_PASSWORD`/`DB_NAME` variables as the relay. The benchmark issues only `EXPLAIN (ANALYZE, BUFFERS)` and `SELECT` statements — it never writes. Flags: `--runs <n>` (default 3), `--kind <n>` (default 1 / `TEXT_NOTE`; pass `0` for SET_METADATA), `--limit <n>` (default 500), `--horizon-days <n>` (default 7), `--help`.

For a full before/after proof of the index impact (seeds a throwaway dataset, drops and recreates the indexes, and prints a BEFORE/AFTER table), use:

```sh
pnpm db:verify-index-impact
```

The hot-path index migration (`20260420_120000_add_hot_path_indexes.js`) uses `CREATE INDEX CONCURRENTLY`, so it can be applied to a running relay without taking `ACCESS EXCLUSIVE` locks on the `events` or `invoices` tables.

## Tag filter scope

Subscription filters support single-letter tag filters using the `#<letter>` key syntax (NIP-01). Both lowercase (`#a`–`#z`) and uppercase (`#A`–`#Z`) variants are accepted.

| Scope | Examples | Usage |
|-------|---------|-------|
| Lowercase (`#a`–`#z`) | `#e`, `#p`, `#a`, `#k` | Standard NIP-01 tag queries; parent-level references in NIP-22 comment threading |
| Uppercase (`#A`–`#Z`) | `#E`, `#P`, `#A`, `#K`, `#I` | Root-level references in NIP-22 comment threading and other NIPs that use uppercase to distinguish root vs. parent scope |

**NIP-22 comment threading (kind 1111):** NIP-22 comment events use lowercase tags (`#e`, `#a`, `#i`, `#k`) to reference the immediate parent and uppercase tags (`#E`, `#A`, `#I`, `#K`) to reference the root item. Filters must therefore accept both cases to allow clients to query the full comment thread hierarchy. For example, to find all comments on a root event: `{"kinds":[1111],"#E":["<root-event-id>"]}`, or to find comments of a specific root kind: `{"kinds":[1111],"#K":["1"]}`.

# Settings

Running `nostream` for the first time creates the settings file in `<project_root>/.nostr/settings.yaml`. If the file is not created and an error is thrown ensure that the `<project_root>/.nostr` folder exists. The configuration directory can be changed by setting the `NOSTR_CONFIG_DIR` environment variable. `nostream` will pick up any changes to this settings file without needing to restart.

The settings below are listed in alphabetical order by name. Please keep this table sorted when adding new entries.

| Name                                        | Description                                                                   |
|---------------------------------------------|-------------------------------------------------------------------------------|
| admin.nip98.allowedPubkeys                  | Hex pubkeys allowed to use NIP-98 on the admin API. Empty means nobody (fail-closed). Defaults to []. |
| admin.nip98.enabled                         | Accept `Authorization: Nostr` (NIP-98) on protected admin API routes alongside session auth. Defaults to false. Clients must sign `u` using the HTTP(S) scheme and host derived from `info.relay_url` (`ws`/`http` → `http`, `wss`/`https` → `https`; never the request Host), plus the public path prefix and `/admin/...`. Successful auth events are one-time through `created_at + maxSkewSeconds` (Redis). |
| admin.nip98.maxSkewSeconds                  | Max skew in seconds between now and the auth event `created_at`. Replay claims last until that window ends (inclusive). Defaults to 60. |
| dvm.workers[].args                          | Arguments passed to the spawned command. Optional. |
| dvm.workers[].command                       | Command to spawn for this DVM worker (e.g. an interpreter or executable path). |
| dvm.workers[].kinds                         | NIP-90 job request kinds (5000-5999) this worker accepts. Optional. |
| dvm.workers[].timeoutMs                     | Max time in ms to wait for a job result before considering it timed out. Optional. |
| eventStore.backend                          | Where events are stored. Only `postgres` for now. Read once at startup, so changing it needs a restart; an unsupported value stops the relay. Defaults to `postgres`. |
| info.banner                                 | Public banner image URL for the relay information document. |
| info.contact                                | Relay operator's contact. (e.g. mailto:operator@relay-your-domain.com) |
| info.description                            | Public description of your relay. (e.g. Toronto Bitcoin Group Public Relay) |
| info.icon                                   | Public icon image URL for the relay information document. |
| info.name                                   | Public name of your relay. (e.g. TBG's Public Relay) |
| info.pubkey                                 | Relay operator's Nostr pubkey in hex format. |
| info.relay_url                              | Public-facing URL of your relay. (e.g. wss://relay.your-domain.com) |
| info.self                                   | Optional. The relay's own signing pubkey (hex or `npub1...`), used to gate kind 28935 invite requests: a configured, non-empty value that does not match the key the relay signs with disables them; unset or empty skips the check. It is **not** what NIP-11 publishes — the document's `self` is the relay's derived signing pubkey, read from the daemon's status document. Run `nostream info` to print the derived value. |
| info.terms_of_service                       | Public URL to relay terms of service. |
| limits.admissionCheck.ipWhitelist           | List of IPs (IPv4 or IPv6) to ignore rate limits. |
| limits.admissionCheck.rateLimits[].period   | Rate limit period in milliseconds. |
| limits.admissionCheck.rateLimits[].rate     | Maximum number of admission checks during period. |
| limits.client.subscription.maxFilters       | Maximum number of filters per subscription. Defaults to 10. Disabled when set to zero. |
| limits.client.subscription.maxFilterValues  | Maximum number of values allowed in each filter, counting its array criteria (`ids`, `authors`, `kinds`, `#<tag>`) together. Defaults to 2500. Disabled when set to zero. |
| limits.client.subscription.maxSubscriptions | Maximum number of subscriptions per connected client. Defaults to 10. Disabled when set to zero. |
| limits.connection.maxConnectionsPerIp      | Maximum number of live sockets one source address may hold at once. Unit: sockets. Defaults to 64. Zero is invalid, and so is a value above 131072, the number of fully-queued sockets the budget's own ceiling can buffer; either is an issue. |
| limits.event.content[].kinds                | List of event kinds to apply limit. Use `[min, max]` for ranges. Optional. |
| limits.event.content[].maxLength            | Maximum length of `content`. Defaults to 1 MB. Disabled when set to zero. |
| limits.event.createdAt.maxNegativeDelta     | Maximum number of seconds an event's `created_at` can be in the past. Defaults to zero. Disabled when set to zero. |
| limits.event.createdAt.maxPositiveDelta     | Maximum number of seconds an event's `created_at` can be in the future. Defaults to 900 (15 minutes). Disabled when set to zero. |
| limits.event.eventId.minLeadingZeroBits     | Leading zero bits required on every incoming event for proof of work. Defaults to zero. Disabled when set to zero. Ignored on the client path while `limits.event.pow.enabled` is true. |
| limits.event.kind.blacklist                 | List of event kinds to always reject. Leave empty to allow any. |
| limits.event.kind.whitelist                 | List of event kinds to always allow. Leave empty to allow any. |
| limits.event.pow.ceilingBits                | Maximum adaptive PoW difficulty, reached at approximately 2x `targetEventsPerSecond` and beyond. |
| limits.event.pow.enabled                    | Enables load-aware PoW difficulty scaling on the eventId check only, in place of the static `eventId.minLeadingZeroBits` value. Does not affect `pubkey.minLeadingZeroBits`, which stays a static, non-adaptive knob regardless of this setting -- a pubkey requirement is a one-time offline identity cost, not a per-event load signal. Defaults to false. |
| limits.event.pow.floorBits                  | Minimum adaptive PoW difficulty, used at or below approximately `targetEventsPerSecond`. With the default `floorBits: 0`, the load signal costs an attacker nothing to drive; set a non-zero floor if the gate should cost something even under light load. |
| limits.event.pow.periodMs                   | EWMA half-life (ms) used to smooth the observed event rate. |
| limits.event.pow.targetEventsPerSecond      | Event-rate threshold (in real events/sec) above which the adaptive difficulty starts climbing toward `ceilingBits`. |
| limits.event.pow.wotThresholds[].difficultyFactor | Fraction of the computed adaptive difficulty required at this threshold's `maxDistance`: 0 bypasses eventId PoW entirely, 1 requires the full computed difficulty. |
| limits.event.pow.wotThresholds[].maxDistance | Reporters at or under this WoT distance (from `wot.seedPubkey`) get this threshold's `difficultyFactor`. The eligible threshold with the smallest `maxDistance` applies. Requires `wot.enabled`; a pubkey outside the trust graph always pays the full computed difficulty. |
| limits.event.pubkey.blacklist               | List of public keys to always reject. Public keys in this list will not be able to post to this relay. |
| limits.event.pubkey.minLeadingZeroBits      | Leading zero bits required on the public key of incoming events for proof of work. Defaults to zero. Disabled when set to zero. Always enforced regardless of `limits.event.pow.enabled` -- adaptive PoW never applies to the pubkey check (see `limits.event.pow.enabled`). |
| limits.event.pubkey.whitelist               | List of public keys to always allow. Only public keys in this list will be able to post to this relay. Use for private relays. |
| limits.event.rateLimits[].kinds             | List of event kinds rate limited. Use `[min, max]` for ranges. Optional. |
| limits.event.rateLimits[].period | Rate limiting period in milliseconds. For `sliding_window`: the time window during which requests are counted. For `ewma`: the half-life of the exponential decay — shorter values forget bursts faster, longer values are stricter on bursty clients. |
| limits.event.rateLimits[].rate              | Maximum number of events during period. |
| limits.event.retention.kind.whitelist       | Event kinds excluded from retention purge. NIP-62 `REQUEST_TO_VANISH` is always excluded from retention purge, even if not listed here. |
| limits.event.retention.maxDays              | Maximum number of days to retain events. Purge deletes events that are expired (`expires_at`), soft-deleted (`deleted_at`), or older than this window (`created_at`). Any non-positive value disables retention purge. |
| limits.event.retention.pubkey.whitelist     | Public keys excluded from retention purge. |
| limits.event.whitelists.ipAddresses         | List of IPs (IPv4 or IPv6) to ignore rate limits. |
| limits.event.whitelists.pubkeys             | List of public keys to ignore rate limits. |
| limits.invite.rateLimits[].period            | Rate limit period in milliseconds for NIP-43 kind 28935 invite requests, counted per requesting pubkey. |
| limits.invite.rateLimits[].rate              | Maximum number of invite requests a single pubkey may make during period. Each granted request writes a row to `invite_codes`, so this is the main defence against a code flood. Defaults to 5 per hour. |
| limits.message.ipWhitelist                  | List of IPs (IPv4 or IPv6) to ignore rate limits. |
| limits.message.rateLimits[].period          | Rate limit period in milliseconds. |
| limits.client.subscription.maxSubscriptions | Maximum number of subscriptions per connected client. Defaults to 10. Disabled when set to zero. |
| limits.client.subscription.maxFilters       | Maximum number of filters per subscription. Defaults to 10. Disabled when set to zero. |
| limits.message.rateLimits[].period | Rate limiting period in milliseconds. For `sliding_window`: the time window. For `ewma`: the half-life of the decay function. |
| limits.message.rateLimits[].rate            | Maximum number of messages during period. |
| mirroring.static[].address                  | Address of mirrored relay. (e.g. ws://100.100.100.100:8008) |
| mirroring.static[].filters                  | Subscription filters used to mirror. |
| mirroring.static[].limits.event             | Event limit overrides for this mirror. See configurations under limits.event. |
| mirroring.static[].secret                   | Secret to pass to relays. Nostream relays only. Optional. |
| mirroring.static[].skipAdmissionCheck       | Disable the admission fee check for events coming from this mirror. |
| network.frameMemoryBudgetBytes              | The queued outbound payload bytes every socket of this relay shares. Unit: bytes. Defaults to 268435456 (256 MiB). Zero is invalid, and so is a value above 1099511627776 (1 TiB); either is an issue. |
| network.maxPayloadSize                      | Maximum number of bytes accepted per WebSocket frame |
| network.remoteIpHeader                      | HTTP header from proxy containing IP address from client. |
| nip05.domainBlacklist                       | List of domains blocked from NIP-05 verification. Authors with NIP-05 at these domains will be rejected. |
| nip05.domainWhitelist                       | List of domains allowed for NIP-05 verification. If set, only authors verified at these domains can publish. |
| nip05.maxConsecutiveFailures                | Number of consecutive verification failures before giving up on an author. Defaults to 20. |
| nip05.mode                                  | NIP-05 verification mode: `enabled` requires verification, `passive` verifies without blocking, `disabled` does nothing. Defaults to `disabled`. Verification requests go out directly over HTTPS and ignore `HTTPS_PROXY` unless `nip05.proxy` is `pin`, so the relay needs direct outbound HTTPS or `nip05.proxy`; a domain or redirect target that resolves to a loopback, private or link-local address is not contacted. A change takes effect after a restart. |
| nip05.proxy                                 | How NIP-05 verification requests reach the internet: `disabled` (default) connects directly and ignores `HTTPS_PROXY`; `pin` goes through the HTTP or HTTPS proxy in `HTTPS_PROXY` (`NO_PROXY` is not read). The relay resolves the host itself, refuses a private address, and asks the proxy for `CONNECT <address>:443` with the address it checked, then checks the certificate against the host name, a redirect target included. A proxy that refuses the `CONNECT` makes the verification fail with a reason naming the proxy and the host. With `pin` and no `HTTPS_PROXY` the connection is direct. A change to `nip05.proxy` or `HTTPS_PROXY` takes effect after a restart. |
| nip05.verifyExpiration                      | Time in milliseconds before a successful NIP-05 verification expires and needs re-checking. Defaults to 604800000 (1 week). |
| nip05.verifyUpdateFrequency                 | Minimum interval in milliseconds between re-verification attempts for a given author. Defaults to 86400000 (24 hours). |
| nip42.authRequired                          | When true, clients must NIP-42 AUTH as the event author before publishing events. Advertised in NIP-11 as `limitation.restricted_writes` (not `auth_required`, which means AUTH before any connection action). Defaults to false. |
| nip42.sessionExpirySeconds                  | Seconds after which an authenticated pubkey must AUTH again on the same WebSocket. `0` (default) keeps the session for the connection lifetime. |
| nip42.restrictedReads.enabled               | Enable NIP-42 auth-based read filtering. When enabled, events of the restricted kinds are only delivered to clients that have authenticated as the event's author or as a pubkey listed in the event's `p` tags. Applies to stored events (REQ), live broadcasts and COUNT queries. Subscriptions that exclusively target restricted kinds from unauthenticated clients are closed with an `auth-required:` reason. Defaults to false. |
| nip42.restrictedReads.kinds                 | List of event kinds (or `[min, max]` ranges) protected by auth-based read filtering. Defaults to `[4, 1059]` (NIP-04 encrypted direct messages and NIP-59 gift wraps). |
| nip43.enabled                               | Enable NIP-43 invite-based membership. When true, only admitted members may publish. Defaults to false. |
| nip43.inviteCodeExpirySeconds               | Seconds until a newly minted invite code expires. `0` means the code never expires. Defaults to 600 (10 minutes). |
| nip43.defaultMaxUses                        | How many times a newly minted invite code can be claimed. Defaults to 1. |
| nip43.allowInviteRequests                   | Answer REQs for kind 28935 by minting an invite code on the fly and returning it as a relay-signed ephemeral event on that subscription. NIP-43 requires relays to opt in to this explicitly. Requesters must be authenticated via NIP-42, and `info.self` must match the relay's signing pubkey. Defaults to false. |
| nip43.inviteRequestWhitelist                | Public keys allowed to request kind 28935 invite codes. Empty (the default) means any authenticated pubkey may request one; a non-empty list restricts minting to those pubkeys. |
| nip43.publishMembershipList                | Publish the relay-signed kind-13534 membership list after every successful join, leave, vanish or paid admission. The daemon also reconciles the list every 60 seconds, so a membership write by the keyless MCP sidecar is republished within one interval. Defaults to false because it makes every member's pubkey public. The event is signed by the relay, and its size can exceed `network.maxPayloadSize`, which bounds inbound frames only. |
| nip45.enabled                               | Enable or disable NIP-45 COUNT handling. Defaults to true. |
| nip50.enabled                               | Enable or disable NIP-50 full-text search. Defaults to false. When enabled, clients can include a `search` field in REQ filters to perform text queries against event content. Requires the GIN full-text index migration. |
| nip50.language                              | PostgreSQL text-search configuration name. Defaults to `simple` (language-agnostic tokenization). Set to `english`, `spanish`, etc. for stemming support. See [PostgreSQL text search configurations](https://www.postgresql.org/docs/current/textsearch-configuration.html). **Note:** The GIN index migration is built with the `simple` configuration. If you change this value, you must manually rebuild the index: `DROP INDEX CONCURRENTLY events_content_fts_idx; CREATE INDEX CONCURRENTLY events_content_fts_idx ON events USING gin (to_tsvector('<your_language>', event_content));` — otherwise the planner cannot use the index and queries fall back to sequential scans. |
| nip50.maxQueryLength                        | Maximum length of the search query string. Queries exceeding this are truncated. Defaults to 256. |
| nip56.enabled                               | Enable NIP-56 content reporting. When true, kind-1984 report events are stored and scored by the reporter's WoT distance from `wot.seedPubkey`. Defaults to false. If `wot.enabled` is false, every non-moderator report is still stored, but its WoT distance is always undefined, so it scores weight 0 and never becomes actionable — easy to misread as a misconfiguration. `reports` rows have no automatic retention/pruning: they can outlive the kind-1984 event that produced them (which is itself subject to normal event retention/deletion) and accumulate indefinitely; operators who want bounded growth need to prune the table themselves. |
| nip56.trustedModerators                     | Pubkeys (hex) whose reports are always maximum-weight and actionable, regardless of WoT distance. Reports from any other pubkey are stored and weighted, but never trigger automatic actions on their own. Defaults to []. |
| nip56.hideActionableReports                 | When true, events matching an actionable report are excluded from REQ/COUNT results: a pubkey-targeted report hides every event from that pubkey, an event-targeted report hides just that event. Has no effect unless `nip56.enabled` is also true. Defaults to false, so enabling reporting alone never changes what existing subscribers see. Requires the `reports_actionable_reported_event_id_idx`/`reports_actionable_reported_pubkey_idx` partial indexes (added by migration) to stay efficient at scale. |
| nip66.dnsCacheTtlSeconds                    | DNS cache TTL in seconds for repeated probe lookups of the same hostname. Defaults to 300. |
| nip66.enabled                               | Enable NIP-66 relay monitoring. When true, starts a `relay-monitor` cluster worker that probes targets on an interval and stores the latest snapshot in Redis. Defaults to false. |
| nip66.probeIntervalSeconds                  | Seconds between scheduled relay probe runs. Defaults to 3600. |
| nip66.targets                               | Public WebSocket URLs to probe (for example `wss://relay.example.com`). When empty, defaults to `info.relay_url`. |
| nip66.geohash                               | Optional NIP-52 geohash describing this monitor's network vantage. Published on kind `10166` monitor announcements when set. |
| nip66.historyRetentionRuns                  | Maximum probe run snapshots kept for the admin Network Health history API and timeline. Defaults to 168. |
| nip66.historyRetentionHours                 | Optional maximum age in hours for retained probe history. When unset, history is trimmed by run count only. |
| nip66.timeouts.dnsMs                        | DNS probe timeout in milliseconds. Defaults to 10000. |
| nip66.timeouts.nip11Ms                      | NIP-11 fetch timeout in milliseconds. Defaults to 10000. |
| nip66.timeouts.tlsMs                        | TLS probe timeout in milliseconds. Defaults to 10000. |
| nip66.timeouts.wsRttMs                      | WebSocket open RTT probe timeout in milliseconds. Defaults to 10000. |
| nip77.enabled                               | Enable NIP-77 (Negentropy) set-reconciliation sync, so clients and other relays can find which events differ without downloading them all. Defaults to false. Only answers when `eventStore.backend` is `postgres`; other backends bring their own negentropy implementation. While active, the relay lists `77` in the NIP-11 `supported_nips`; it is left out when this is off or another backend is used. All `nip77.*` settings can be edited in the admin console and the CLI settings menu. When `nip42.restrictedReads` is enabled, reconciliation would list the ids of restricted events, so a `NEG-OPEN` filter that could match one (it names a restricted kind or no kinds at all) is only accepted when scoped by `authors` or `#p` to pubkeys the client has authenticated as, and is re-checked on every `NEG-MSG`; otherwise the session is closed with `NEG-ERR auth-required:`. Each open session holds the ids of every event matching its filter in memory, so size the limits below for your hardware. |
| nip77.maxEventsPerSession                   | Most events one session may cover. A `NEG-OPEN` whose filter matches more is rejected with `NEG-ERR blocked:` (clients should split the sync into `since`/`until` windows). The filter's `limit` is ignored, since reconciliation needs the whole set. Defaults to 100000. |
| nip77.maxSessionsPerConnection              | Concurrent negentropy sessions one websocket connection may hold; opening an id that is already open replaces it. Further `NEG-OPEN`s are rejected with `NEG-ERR blocked:`. Defaults to 3. |
| nip77.sessionIdleTimeoutMs                  | A session that receives no `NEG-MSG` for this many milliseconds is closed with `NEG-ERR closed:`. Defaults to 60000. |
| paymentProcessors.lnbits.baseURL            | Base URL of your Lnbits instance. |
| paymentProcessors.lnbits.callbackBaseURL    | Public-facing Nostream's Lnbits Callback URL. (e.g. https://relay.your-domain.com/callbacks/lnbits) |
| paymentProcessors.lnurl.invoiceURL          | [LUD-06 Pay Request](https://github.com/lnurl/luds/blob/luds/06.md) provider URL. (e.g. https://getalby.com/lnurlp/your-username) |
| paymentProcessors.zebedee.baseURL           | Zebedee's API base URL. |
| paymentProcessors.zebedee.callbackBaseURL   | Public-facing Nostream's Zebedee Callback URL (e.g. https://relay.your-domain.com/callbacks/zebedee) |
| paymentProcessors.zebedee.ipWhitelist       | List with Zebedee's API Production IPs. See [ZBD API Documentation](https://api-reference.zebedee.io/#c7e18276-6935-4cca-89ae-ad949efe9a6a) for more info. |
| payments.enabled                            | Enabled payments. Defaults to false. |
| payments.feeSchedules.admission[].amount    | Admission fee amount in msats. |
| payments.feeSchedules.admission[].enabled   | Enables admission fee. Defaults to false. |
| payments.feeSchedules.admission[].whitelists.event_kinds | List of event kinds to waive admission fee. Use `[min, max]` for ranges. |
| payments.feeSchedules.admission[].whitelists.pubkeys | List of pubkeys to waive admission fee. |
| payments.processor                          | Either `zebedee`, `lnbits`, `lnurl`. |
| payments.subscriptionPlans                  | Recurring membership plans. Leave empty to keep the one-time admission fee. With plans and `payments.enabled`, `POST /invoices` takes a `planId` instead of a fee schedule, a payment of at least the plan price starts or extends a period (from the period end while access is still running, otherwise from now), and writes need an active subscription or grace period. Admitted users with no subscription keep access. About three days before a period ends the relay creates a renewal invoice and sends it to the subscriber in a kind 402 event, replacing it if it expires unpaid; it moves the subscription through grace to expired once the period and grace pass without payment. Users still have to pay renewal invoices themselves, since Lightning cannot be charged automatically. The invoice page lets users pick a plan. Clients see the plans in the NIP-11 document under `fees.subscription` (`id`, `amount` in msats, `unit`, `period` in seconds, and `description` when set), and with plans `limitation.restricted_writes` is true. `GET /subscriptions/status?pubkey=<hex or npub>` returns a pubkey's `planId`, `status`, `active`, `currentPeriodEnd` and `accessEndsAt` (without a subscription `active` is false and the other fields are null), counted against `limits.invoice.rateLimits`; it answers 404 while plans are off. |
| payments.subscriptionPlans[].id             | Unique plan name, for example `basic`. `grandfathered` is reserved: users admitted before plans existed are moved onto it and keep access without a paid period. |
| payments.subscriptionPlans[].amount         | Price of one period in msats. Must be unique across plans. A payment below it does not start or extend a period. |
| payments.subscriptionPlans[].intervalSeconds | Length of one paid period, in seconds. |
| payments.subscriptionPlans[].graceSeconds   | How long access lasts after a period ends without a renewal, in seconds. `0` ends access straight away. |
| payments.subscriptionPlans[].description    | Optional text shown to users. |
| payments.subscriptionPlans[].limits.rateLimits | Optional event rate limits for subscribers on this plan, in the same format as `limits.event.rateLimits`. They replace the global limits for a subscriber while their subscription gives access, grace period included; an empty list means no limit. Everyone else, and subscribers whose subscription ended, keep the global limits. The plan is cached with admission, so a change of plan takes effect within five minutes. |
| payments.subscriptionPlans[].limits.retentionMaxDays | Optional event retention in days for subscribers on this plan. It replaces `limits.event.retention.maxDays` for a subscriber while their subscription gives access, so it only applies while that is set. Once the subscription ends, the global window purges their events at the next pass. The kind and pubkey whitelists apply as before. |
| workers.count                               | Number of workers to spin up to handle incoming connections. |
|                                             | Spin workers as many CPUs are available when set to zero. Defaults to zero. |
| limits.message.ipWhitelist                  | List of IPs (IPv4 or IPv6) to ignore rate limits. |
| limits.admissionCheck.rateLimits[].period | Rate limiting period in milliseconds. For `sliding_window`: the time window. For `ewma`: the half-life of the decay function. |
| limits.admissionCheck.rateLimits[].rate            | Maximum number of admission checks during period. |
| limits.admissionCheck.ipWhitelist                  | List of IPs (IPv4 or IPv6) to ignore rate limits. |
| limits.rateLimiter.strategy | Rate limiting strategy. Either `ewma` or `sliding_window`. Defaults to `ewma`. When using `ewma`, the `period` field in each rate limit serves as the half-life for the exponential decay function. Note: when switching from `sliding_window` to `ewma`, consider increasing `rate` values slightly as EWMA penalizes bursty behavior more aggressively. |
| network.maxPayloadSize                      | Maximum number of bytes accepted per WebSocket frame |
| network.remoteIpHeader                      | HTTP header from proxy containing IP address from client. |
| network.trustedProxies                      | Optional allow-list of proxy IPs allowed to set `network.remoteIpHeader`; otherwise socket remote IP is used. |
| nip05.domainBlacklist                       | List of domains blocked from NIP-05 verification. Authors with NIP-05 at these domains will be rejected. |
| nip05.domainWhitelist                       | List of domains allowed for NIP-05 verification. If set, only authors verified at these domains can publish. |
| nip05.maxConsecutiveFailures                | Number of consecutive verification failures before giving up on an author. Defaults to 20. |
| nip05.mode                                  | NIP-05 verification mode: `enabled` requires verification, `passive` verifies without blocking, `disabled` does nothing. Defaults to `disabled`. Verification requests go out directly over HTTPS and ignore `HTTPS_PROXY` unless `nip05.proxy` is `pin`, so the relay needs direct outbound HTTPS or `nip05.proxy`; a domain or redirect target that resolves to a loopback, private or link-local address is not contacted. A change takes effect after a restart. |
| nip05.proxy                                 | How NIP-05 verification requests reach the internet: `disabled` (default) connects directly and ignores `HTTPS_PROXY`; `pin` goes through the HTTP or HTTPS proxy in `HTTPS_PROXY` (`NO_PROXY` is not read). The relay resolves the host itself, refuses a private address, and asks the proxy for `CONNECT <address>:443` with the address it checked, then checks the certificate against the host name, a redirect target included. A proxy that refuses the `CONNECT` makes the verification fail with a reason naming the proxy and the host. With `pin` and no `HTTPS_PROXY` the connection is direct. A change to `nip05.proxy` or `HTTPS_PROXY` takes effect after a restart. |
| nip05.verifyExpiration                      | Time in milliseconds before a successful NIP-05 verification expires and needs re-checking. Defaults to 604800000 (1 week). |
| nip05.verifyUpdateFrequency                 | Minimum interval in milliseconds between re-verification attempts for a given author. Defaults to 86400000 (24 hours). |
| paymentProcessors.lnbits.baseURL            | Base URL of your Lnbits instance. |
| paymentProcessors.lnbits.callbackBaseURL    | Public-facing Nostream's Lnbits Callback URL. (e.g. https://relay.your-domain.com/callbacks/lnbits) |
| paymentProcessors.lnurl.invoiceURL          | [LUD-06 Pay Request](https://github.com/lnurl/luds/blob/luds/06.md) provider URL. (e.g. https://getalby.com/lnurlp/your-username) |
| paymentProcessors.zebedee.baseURL           | Zebedee's API base URL. |
| paymentProcessors.zebedee.callbackBaseURL   | Public-facing Nostream's Zebedee Callback URL (e.g. https://relay.your-domain.com/callbacks/zebedee) |
| paymentProcessors.zebedee.ipWhitelist       | List with Zebedee's API Production IPs. See [ZBD API Documentation](https://api-reference.zebedee.io/#c7e18276-6935-4cca-89ae-ad949efe9a6a) for more info. |
| payments.enabled                            | Enabled payments. Defaults to false. |
| payments.feeSchedules.admission[].amount    | Admission fee amount in msats. |
| payments.feeSchedules.admission[].enabled   | Enables admission fee. Defaults to false. |
| payments.feeSchedules.admission[].whitelists.event_kinds | List of event kinds to waive admission fee. Use `[min, max]` for ranges. |
| payments.feeSchedules.admission[].whitelists.pubkeys | List of pubkeys to waive admission fee. |
| payments.processor                          | Either `zebedee`, `lnbits`, `lnurl`, `nodeless`, `opennode`, `nwc`. |
| peering.contact                             | Contact URI (e.g. `mailto:peering@your-domain.com`) advertised to other relays for establishing peering. At least one of `contact` or `endpoint` is required when peering is enabled. |
| peering.enabled                             | Advertise a `peering` section in the NIP-11 document. This only expresses feeds and terms; it does not accept peers. Defaults to false. |
| peering.endpoint                            | WebSocket endpoint (`ws://` or `wss://`) peers should connect to, advertised to other relays. At least one of `contact` or `endpoint` is required when peering is enabled. |
| peering.minRequestPowDifficulty             | NIP-13 proof-of-work bits required on peering requests, advertised as `peering.min_pow_difficulty`. `0` (default) means none. Applies to peering requests only, never to operational traffic. |
| peering.peers[].enabled                     | Whether this configured peer is active. Defaults to true. |
| peering.peers[].pubkey                      | Peer relay's own pubkey (hex or `npub1...`). Peers are identified by this key: a valid NIP-42 AUTH from any other key gets no peer recognition. |
| peering.peers[].relayUrl                    | WebSocket URL (`ws://` or `wss://`) used when connecting outbound to this peer. Its host must match the peer's advertised `info.relay_url`, because NIP-42 verifies the `relay` tag host. Inbound recognition uses the pubkey, never the URL. |
| peering.scopes[].kinds                      | Event kinds this feed covers, as kinds or `[min, max]` ranges. Required for every scope. At least one scope is required when peering is enabled. |
| peering.scopes[].since                      | Inclusive lower bound of the feed's time range as a unix timestamp in seconds. Omit for no lower bound. Mutually exclusive with `windowSeconds`. |
| peering.scopes[].until                      | Inclusive upper bound of the feed's time range as a unix timestamp in seconds. Omit for a feed that stays current. Mutually exclusive with `windowSeconds`. |
| peering.scopes[].windowSeconds              | Rolling window in seconds: the feed covers the most recent `windowSeconds` of events. Mutually exclusive with `since` and `until`. |
| peering.terms[].amount                      | Fee amount charged per peering period, denominated in `unit`. |
| peering.terms[].period                      | Peering period in seconds. |
| peering.terms[].unit                        | Fee unit (for example `msats`). An empty `terms` list means settlement-free peering. |
| workers.count                               | Number of workers to spin up to handle incoming connections. Spin workers as many CPUs are available when set to zero. Defaults to zero. |
| wot.enabled                                 | Enables the Web of Trust graph, rooted at `wot.seedPubkey`, built from NIP-02 contact lists. Defaults to false. |
| wot.maxDepth                                | How many hops out from `wot.seedPubkey` the trust graph extends. Direct follows are distance 1. Defaults to 2. |
| wot.minimumFollowers                        | Minimum number of already-trusted accounts that must follow a pubkey before it enters the graph at 2+ hops. Direct follows are always trusted. Defaults to 1. |
| wot.refreshIntervalHours                    | Reserved for a future periodic full rebuild; not yet read by any code (real-time kind-3 ingestion already keeps the graph current). Defaults to 24. |
| wot.seedPubkey                              | The relay owner's pubkey in hex. Root of the trust graph. Required when `wot.enabled` is true. |

## Peering advertisement (NIP-11)

When `peering.enabled` is true, the relay information document served with
`Accept: application/nostr+json` includes a `peering` section built from the
settings above:

```json
{
  "peering": {
    "enabled": true,
    "contact": "mailto:peering@your-domain.com",
    "endpoint": "wss://relay.example.com",
    "min_pow_difficulty": 0,
    "scopes": [
      { "kinds": [1, 6], "window_seconds": 3600 },
      { "kinds": [3, 10002], "since": 1700000000 }
    ],
    "terms": [
      { "amount": 1000, "unit": "msats", "period": 2592000 }
    ]
  }
}
```

`terms` uses the NIP-11 fee-object shape (`amount`, `unit`, `period`). An empty
`terms` list is settlement-free peering: the absence of a fee entry is the
signal, not a zero amount. `min_pow_difficulty` is the NIP-13 work a peering
request must carry; `0` means there is no requirement. When peering is
disabled, the section is published as `{ "enabled": false }` and no scopes,
terms, or contact details are exposed.

## Peering identity

`peering.peers` is the inbound trust list. A connection is recognized as a peer
only when a NIP-42 AUTH event proves one of those pubkeys; matching a URL or
self-declaring a key is not enough. The relay's own identity, key storage, and
the AUTH exchange are documented in [docs/PEERING.md](docs/PEERING.md).
