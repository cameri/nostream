# Deploying the Rust relay

What an operator needs to run `nostreamd`, the daemon this branch builds, and what to expect
from each surface. Every command below was run once against `9c25d743` (the tree this branch
is checked out at) and its real output is quoted. The port is the job's, `5744`; the default
is `8008`.

The decisions behind these surfaces are the ADRs and are linked, not restated here:
the one acceptor in `docs/rewrite/decisions/0001-runtime-and-telemetry.md`, the storage seam
in `0003`, the administrative surface in `0014`, the CLI in `0015`, and the scrape endpoint in
`0021`. What this document owns is the operator's command line and its measured outcome.

**The two binaries.** `nostreamd` is the daemon (`crates/nostreamd/Cargo.toml:10-13`) and it is
what serves the relay and the admin surface. `nostream-cli` is the operator command line
(`crates/nostream-cli/Cargo.toml:10-13`); its `start` and `stop` drive `docker compose` over the
TypeScript stack (`crates/nostream-cli/src/compose.rs:1-14`) and **do not start `nostreamd`**.
That split is the first thing to know about this deployment: there is no `nostream-cli start`
that starts the Rust daemon.

## How to read the transcripts

Each block is one command and what it printed, with the exit code on the next line. Three
things are elided or split and are called out where they occur:

- A listen address is written with its port **on separate lines**, because a `host:port` pair
  is read as a `path:line` citation by `scripts/citation-meaning.py`.
- A home directory in an output line is shown as `<home>`, so no host path lands in this
  repository.
- Response headers that carry no operator meaning (the date, and the console's CSP header) are
  omitted from the `curl -i` blocks; the status line, the content type and the body are kept.

## The store

The backend is chosen by `eventStore.backend`, which is exactly `postgres` or `lmdb`
(`resources/default-settings.yaml:230-232`). The shipped value is `postgres`; the LMDB
backend is the one this branch completes.

```
$ nostreamd --config-dir /tmp/046-scratch/cfg --data-dir /tmp/046-scratch/data --listen-port 5744
INFO event store backend resolved backend=Lmdb
INFO the lmdb search index is being rebuilt path=/tmp/046-scratch/data/lmdb
INFO the lmdb search index is rebuilt path=/tmp/046-scratch/data/lmdb rows=0 keys=0 elapsed_ms=1
INFO the lmdb store is open path=/tmp/046-scratch/data/lmdb map_size=68719476736 used_bytes=8192 used_percent=1.1920928955078125e-5
INFO event store opened backend=Lmdb
INFO the acceptor is listening at=0.0.0.0
                                   :5744
INFO workers registered workers=1
INFO Tor hidden service: disabled
exit 0
```

**`--data-dir` is required when the backend is `lmdb`**, and the daemon refuses to guess one.
Without it, the same command prints one line and exits 1:

```
$ nostreamd --config-dir /tmp/046-scratch/cfg --listen-port 5744
INFO event store backend resolved backend=Lmdb
event store: the lmdb backend needs --data-dir <path>
exit 1
```

The flag's own help says it (`crates/nostreamd/src/main.rs:29-34`), and both the CLI and the
migration tool use the same shape: the store root is a directory, the environment lives at
`<root>/lmdb`.

**The layout is three files in the root's `lmdb` directory** — `data.mdb`, `lock.mdb` and
`search-index.lock` — and the directory is created `0700` regardless of the umask
(`crates/nostream-storage/src/backend.rs:96-110`):

```
$ ls -la /tmp/046-scratch/data/lmdb
drwx------ 2 node node   4096 Nov 30 05:23 .
-rw------- 1 node node 102400 Nov 30 05:31 data.mdb
-rw------- 1 node node  32896 Nov 30 05:31 lock.mdb
-rw-r--r-- 1 node node      0 Nov 30 05:23 search-index.lock
```

The two LMDB files are `0600` and the directory is `0700`, even when the umask says otherwise.
`search-index.lock` is the one file created without a mode, so it takes the umask; that is
tracked as [#1316](https://github.com/cameri/nostream/issues/1316), a finding this page does not
fix.

**`map_size` is 64 GiB and never grows.** The number is a constant,
`LMDB_MAP_SIZE = 64 << 30` (`crates/nostream-storage/src/lmdb/mod.rs:51`), and the open log
prints it as `map_size=68719476736`. Usage is read against that bound, not against the disk; a
store that fills it refuses the write rather than growing. The measurements that justify the
size are `docs/rewrite/benchmarks.md`'s.

**Postgres** is still the default and still works: `eventStore.backend: postgres` reads
`DB_URI`, or the `DB_*` parts, with `DB_URI` winning when both are set
(`crates/nostream-storage/src/postgres/mod.rs:355-373`). Its schema is 37 `.sql` files under
`crates/nostream-storage/migrations/`, embedded at compile time by `sqlx::migrate!("./migrations")`
(`crates/nostream-storage/src/postgres/mod.rs:316`) — **and the daemon does not apply them.** The
backend is built by `PostgresBackend::from_lookup` (`crates/nostreamd/src/stores.rs:57`), which
goes through `with_pools` (`crates/nostream-storage/src/postgres/mod.rs:276-291`) and connects the
pools without touching the migrator; `migrate_pool` is reached only through
`PostgresBackend::migrate` (`crates/nostream-storage/src/postgres/mod.rs:140-141`), whose callers
outside the tests are the bench example (`crates/nostream-storage/examples/bench.rs:720`) and
nothing in the daemon. So a Postgres deployment's schema is set up out of band: this tree ships no
command that applies it (`nostream migrate` has one subcommand, `pg-to-lmdb`,
`crates/nostream-cli/src/app.rs:684`), and the migration tool reads that store read-only (ADR 0013,
D12; `docs/rewrite/migrating.md`). Against an empty database nothing in the start path checks the
schema, so the first query meets the driver's own missing-relation error.

[unverified] because this sandbox has no Postgres: the call graph above is read from the sources,
not run, and no missing-relation error was captured here.

## Settings

**Which files are read, in order.** The config directory is `--config-dir`, else
`NOSTR_CONFIG_DIR`, else `<cwd>/.nostr` — the flag arm is the daemon's
(`crates/nostreamd/src/main.rs:115-118`), and the variable and the `<cwd>` fallback are the
resolver's (`crates/nostream-config/src/paths.rs:22-25`). The shipped defaults are always
`<cwd>/resources/default-settings.yaml` (`crates/nostream-config/src/paths.rs:35`), and the user
file is deep-merged over them (`crates/nostream-config/src/load.rs:414-417`). Four measurements,
each one exit code from the same binary:

```
$ NOSTR_CONFIG_DIR=/tmp/046-scratch/cfg-bad nostreamd --check --config-dir /tmp/046-scratch/cfg
settings valid: 0 issues
exit 0                                        # the flag wins over the variable

$ NOSTR_CONFIG_DIR=/tmp/046-scratch/cfg-bad nostreamd --check
eventStore.backend: backend must be one of: postgres, lmdb
settings invalid: 1 issues
exit 2                                        # the variable is read when the flag is absent

$ cd /tmp/046-scratch/cwdtest && nostreamd --check
settings valid: 0 issues
exit 0                                        # neither set: <cwd>/.nostr, which is empty here

$ cd /tmp/046-scratch/cwdtest && nostreamd --check      # now with .nostr/settings.yaml present
eventStore.backend: backend must be one of: postgres, lmdb
settings invalid: 1 issues
exit 2
```

The defaults file is **cwd-relative, not config-dir-relative**, so the daemon has to be started
from a directory that has `resources/` in it. Started anywhere else, it fails before reading any
setting:

```
$ cd /tmp && nostreamd --check --config-dir /tmp/046-scratch/cfg
daemon setup failed: failed to read /tmp/resources/default-settings.yaml: No such file or directory (os error 2)
exit 1
```

**`--check` and a refused store selection are the only modes that exit 2.** `--check` validates
and stops (`crates/nostreamd/src/settings_gate.rs`); a serve path refuses when the rejected
document selected an event store the substitution would override (ADR 0022, below). The exit
codes are 0 for success, 2 for invalid settings, 1 for anything else
(`crates/nostreamd/src/main.rs:97-111`):

```
$ nostreamd --check --config-dir /tmp/046-scratch/cfg
settings valid: 0 issues
exit 0

$ nostreamd --check --config-dir /tmp/046-scratch/cfg-bad
eventStore.backend: backend must be one of: postgres, lmdb
settings invalid: 1 issues
exit 2

$ nostreamd --check --config-dir /tmp/046-scratch/cfg-badyaml
$: failed to load user settings: failed to parse /tmp/046-scratch/cfg-badyaml/settings.yaml: did not find expected ',' or ']' at line 3 column 1, while parsing a flow sequence at line 2 column 12
settings invalid: 1 issues
exit 2
```

**A bad setting in a document that names no store does not stop a run** — the daemon says so and
continues on the shipped defaults, which is the behaviour to know before wondering why a setting
had no effect:

```
$ nostreamd --config-dir /tmp/046-scratch/cfg-limits --data-dir /tmp/046-scratch/data --listen-port 5744
limits.rateLimiter.strategy: strategy must be ewma or sliding_window
nostreamd: continuing on the shipped defaults (1 issue(s) in the user settings)
INFO event store backend resolved backend=Postgres
```

**A refused store selection stops a run.** A rejected document that selected an event store the
substitution would override — `eventStore.backend` naming a backend other than the one that
would serve, or a fault at `eventStore` or below it — refuses to start before the gate resolves a
backend or opens a store, because serving the shipped Postgres while the deployment was
configured for LMDB would write into the wrong store (ADR 0022):

```
$ DB_URI=postgres://postgres:postgres@127.0.0.1:1/nostream nostreamd --config-dir /tmp/048-scratch/cfg-bad-lmdb --listen-port 5744
limits.rateLimiter.strategy: strategy must be ewma or sliding_window
nostreamd: refusing to start: the rejected settings document sets eventStore.backend=lmdb; the shipped defaults would serve postgres
settings invalid: 1 issues
exit 2
```

A document that cannot be parsed has no readable selection, so it keeps the continuation above
(ADR 0022, decision 5).

**The port** is `--listen-port`, then `PORT`, then `RELAY_PORT`, then `8008`
(`crates/nostreamd/src/main.rs:149-161`). Measured, each with the same `--data-dir`:

```
$ PORT=6001 nostreamd --config-dir /tmp/046-scratch/cfg --data-dir /tmp/046-scratch/data --listen-port 5744
INFO the acceptor is listening at=0.0.0.0
                                   :5744        # the flag wins

$ PORT=6001 nostreamd ... (no --listen-port)
INFO the acceptor is listening at=0.0.0.0
                                   :6001

$ RELAY_PORT=6002 nostreamd ... (nothing else set)
INFO the acceptor is listening at=0.0.0.0
                                   :6002

$ nostreamd ... (nothing set)
INFO the acceptor is listening at=0.0.0.0
                                   :8008
```

**The address is `0.0.0.0`** — every interface — and no setting reaches it
(`crates/nostreamd/src/main.rs:162`). A deployment that used to rely on a loopback bind needs a
firewall rule or a reverse proxy in front, and a second daemon on a busy port says so plainly:

```
$ nostreamd --config-dir /tmp/046-scratch/cfg --data-dir /tmp/046-scratch/data --listen-port 5744
daemon setup failed: bind 0.0.0.0
                    :5744: Address already in use (os error 98)
```

**`WORKER_COUNT` is the tokio runtime's thread count**, not a number of relay workers: it is
read before the runtime is built, and falls back to `workers.count`, then to the CPU count
(`crates/nostreamd/src/main.rs:165-172`, `crates/nostream-services/src/scheduler.rs:242`). With
four CPUs on this host, the thread count is the runtime's workers plus the blocked ones:

```
$ WORKER_COUNT=1 nostreamd ... &  ; awk '/^Threads:/{print $2}' /proc/$!/status
3
$ WORKER_COUNT=4 nostreamd ... &  ; awk '/^Threads:/{print $2}' /proc/$!/status
6
$ WORKER_COUNT=abc nostreamd ... & ; awk '/^Threads:/{print $2}' /proc/$!/status
6            # a non-numeric value is ignored and the CPU count is used
```

The value no longer selects a cluster: there is one acceptor and no `SO_REUSEPORT` sharding
(ADR 0001).

**There is no Redis.** The cache server is deleted from the rewrite's model, and rate limiting
runs in process over the relay's own store (ADR 0010,
`crates/nostream-relay/src/limits.rs`); the storage crate says the adapter is not ported
(`crates/nostream-storage/src/lib.rs:22-24`). No `REDIS_*` variable is read by anything this
branch builds. The rows of `CONFIGURATION.md` that still describe a Redis cache, a Redis stream
fan-out and a Redis NIP-66 snapshot are stale and tracked as
[#1337](https://github.com/cameri/nostream/issues/1337).

## Metrics

`METRICS_ENABLED` switches the scrape endpoint on, and it accepts exactly `true` or `1`. The
credential is `METRICS_TOKEN`, sent as a bearer token — the admin session cookie does not
authenticate it. Both are read once at the edge, not per request
(`crates/nostreamd/src/admin_http.rs:219-228`); the endpoint's decision, its counters and the
token's shape are `docs/rewrite/decisions/0021-prometheus-metrics.md:62-71`'s.

The path is `GET <prefix>/metrics`, where the prefix is `info.relay_url`'s path and not
`/admin` (`crates/nostream-admin/src/routes/mod.rs:32-35`).

```
$ METRICS_ENABLED=true nostreamd ... (no METRICS_TOKEN)
$ curl -isS http://localhost:5744/metrics
HTTP/1.1 401 Unauthorized
content-type: application/json
content-length: 24

{"error":"Unauthorized"}
```

```
$ METRICS_ENABLED=true METRICS_TOKEN=s3cr3t-scrape-token nostreamd ...
$ curl -isS -H 'Authorization: Bearer s3cr3t-scrape-token' http://localhost:5744/metrics
HTTP/1.1 200 OK
content-type: text/plain; version=0.0.4; charset=utf-8
content-length: 1390

# HELP nostream_connections_active Current number of active WebSocket connections
# TYPE nostream_connections_active gauge
nostream_connections_active 0

$ curl -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer wrong' http://localhost:5744/metrics
401
```

The body is 1390 bytes on an idle relay and every line is a `nostream_*` counter; the counters
are `crates/nostream-relay/src/metrics.rs`'s and what each measures is ADR 0021's.

**The prefix follows `info.relay_url`.** With `info.relay_url: wss://relay.example.com/prefix`
in the settings, the scrape moves with it and the unprefixed path stops answering:

```
$ curl -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer tok' http://localhost:5744/prefix/metrics
200
$ curl -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer tok' http://localhost:5744/metrics
404
```

With `METRICS_ENABLED` unset, the path is not mounted at all and the admin router's fallback
answers instead — a `404`, the same one a missing admin route gets.

## Admin

`admin.enabled` defaults to `false` and `admin.sessionTtlSeconds` to `86400`
(`resources/default-settings.yaml:440-442`). Disabled, the whole surface is a `404` in plain
text — the same answer a missing path gets, which is the point of the gate:

```
$ curl -isS http://localhost:5744/admin/
HTTP/1.1 404 Not Found
content-type: text/plain
content-length: 9

Not Found
```

Enabled, the console page is served from the same listener as the relay — one socket, two
routers (ADR 0014):

```
$ curl -o /dev/null -w 'status=%{http_code} type=%{content_type} bytes=%{size_download}\n' http://localhost:5744/admin/
status=200 type=text/html; charset=utf8 bytes=41028
```

**The console is read from `--console-root`** (default `<cwd>/resources`): the page is
`admin/dashboard.html` and the assets are in `admin/assets/`. With `admin.enabled: true` the
daemon checks both before the listener binds and refuses to start, exit 1, naming the first one
missing (#1330), instead of answering `500` for the page and `404` for each asset once a browser
asks. With the surface disabled nothing is checked, because nothing is served.

**Enabling the gate needs `SECRET`.** Without it the page is served and every login and session
check answers 500; the daemon warns at startup
(`WARN admin.enabled is true and SECRET is not set; every admin login and session check will answer 500`).

**`ADMIN_PASSWORD` overrides the configured password** when it is non-empty
(`crates/nostreamd/src/admin_http.rs:230-236`). With `SECRET` set and `ADMIN_PASSWORD=scratchpass`:

```
$ curl -isS -X POST -H 'content-type: application/json' -d '{"password":"scratchpass"}' http://localhost:5744/admin/login
HTTP/1.1 200 OK
content-type: application/json
set-cookie: admin_session=<token>; Path=/admin; HttpOnly; SameSite=Strict; Max-Age=86400
content-length: 45

{"authenticated":true,"expiresAt":1796120619}
```

The cookie's name, path, `HttpOnly`, `SameSite=Strict` and `Max-Age` are the constants at
`crates/nostream-admin/src/utils/session.rs:18` and the format at
`crates/nostream-admin/src/utils/session.rs:146-152`; the TTL in the cookie is
`admin.sessionTtlSeconds`. A wrong password is a `401`, and the session route is `401` before a
login and `200` after it:

```
$ curl -o /dev/null -w '%{http_code}\n' -X POST -H 'content-type: application/json' -d '{"password":"nope"}' http://localhost:5744/admin/login
401
$ curl -isS http://localhost:5744/admin/session
HTTP/1.1 401 Unauthorized
$ curl -o /dev/null -w '%{http_code}\n' -H 'Cookie: admin_session=<token>' http://localhost:5744/admin/session
200
```

**The health card can never read `ok`.** `redis.ok` is `false` by construction — the cache it
used to ping is deleted — and the status is `ok` only when both dependencies answer, so it is
always `degraded` (`crates/nostream-admin/src/utils/health.rs:66-73`). Measured:

```
$ curl -sS -H 'Cookie: admin_session=<token>' http://localhost:5744/admin/health
{"database":{"ok":true},"redis":{"ok":false},"status":"degraded","uptimeSeconds":6,"worker":{"type":"primary"}}
```

That is a permanent fault reported as one, and it is tracked as
[#1334](https://github.com/cameri/nostream/issues/1334); treat a `degraded` card with
`database.ok: true` as healthy until that issue lands.

## MCP

`nostreamd --mcp-stdio` serves the admin MCP server on stdin/stdout in a process of its own; it
binds no socket and reads no `--listen-port`. The credential is a token document, by
`--admin-token-file <path>` (re-read on every call, so rewriting or deleting it is the
revocation) or by `--admin-token-fd <n>` (read once) — exactly one of the two. The server, its
fourteen tools and the document's rules are `crates/nostream-mcp/src/lib.rs:1-26`'s and
ADR 0014's (D19); the document's shape is `crates/nostream-mcp/src/credential.rs:32-55`.

**The document is a regular file, 0600 or stricter, at most 4096 bytes, carrying scopes from
`["write"]` only.** Each violation refuses the start, with the reason:

```
$ printf '{"scopes":["write"]}' > /tmp/046-scratch/token-0644.json && chmod 0644 ...
$ nostreamd --mcp-stdio --admin-token-file /tmp/046-scratch/token-0644.json
daemon setup failed: the admin token file /tmp/046-scratch/token-0644.json is mode 0644: it must carry no group or other permission (0600 is the usual mode), so no one but its owner can read or rewrite it
exit 1

$ chmod 0600 ... ; printf '{"scopes":["write","admin"]}' > ...
daemon setup failed: the admin token document /tmp/046-scratch/token-badscope.json names an unknown scope "admin": the accepted set is ["write"], and reading is granted to every token
exit 1

$ wc -c /tmp/046-scratch/token-big.json
4100 /tmp/046-scratch/token-big.json
daemon setup failed: the admin token file /tmp/046-scratch/token-big.json is 4100 bytes: a token document is at most 4096 bytes — it lists scope names and carries nothing else
exit 1
```

`NOSTREAM_ADMIN_TOKEN` is retired; setting it refuses the mode, so an old deployment's
environment cannot silently authenticate a new door
(`crates/nostreamd/src/main.rs:60-67`):

```
$ NOSTREAM_ADMIN_TOKEN=xyz nostreamd --mcp-stdio --admin-token-file /tmp/046-scratch/token-0600.json
daemon setup failed: NOSTREAM_ADMIN_TOKEN is retired: a console session token does not authenticate --mcp-stdio. Start the mode with --admin-token-file <path> (a regular file with no group or other permission, 0600 being the usual mode) or --admin-token-fd <n>.
exit 1
```

With a 0600 document and a store it can open, the mode serves: two JSON-RPC lines on stdin, the
handshake and the tool list. A `tools/list` reply carries each tool's description and schema, so
the transcript prints the names:

```
$ printf '%s\n%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"probe","version":"0"}}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
    | NOSTR_CONFIG_DIR=/tmp/046-scratch/cfg nostreamd --mcp-stdio --data-dir /tmp/046-scratch/data \
        --admin-token-file /tmp/046-scratch/token-0600.json 2>/dev/null \
    | grep '"id":2' | grep -o '"name":"[a-z_]*"' | cut -d'"' -f4
delete_event
get_event
invoices_get
invoices_list
list_events
maintenance_last_run
maintenance_run
relay_status
reports_action
reports_list
settings_get
settings_set
user_admin
user_get
exit 0
```

The `initialize` reply before it reports `"protocolVersion":"2025-06-18"` and
`"serverInfo":{"name":"nostream","version":"0.1.0"}`, and an `instructions` field naming the
scoped document as the authority. Those fourteen are the tools ADR 0014 (D19) fixes, in the
server's own order. The document's scopes decide which of them answer: a document with no scopes
grants the nine read tools, and `["write"]` adds the five that write.

The mode also needs `admin.enabled: true`, opens the same store the relay door does, and logs to
stderr so no log line can corrupt the protocol on stdout
(`crates/nostreamd/src/telemetry.rs:1-10`). At `--log-level debug` the MCP SDK's (`rmcp`) own
debug lines are suppressed: the SDK logs every inbound request's arguments verbatim, so a
`settings_set` call would put a target's bot token in the log, and in this mode the log is stderr.
The suppression holds whatever sets the level — the flag, `LOG_LEVEL` or
`RUST_LOG=rmcp::service=debug` — so an MCP session shows nothing from the SDK below INFO (the
`received request`/`response message` lines are gone); nostream's own debug lines and the
`mcp server on stdio` banner are unaffected. The decision is ADR 0025's (D20), in
`docs/rewrite/decisions/0025-mcp-debug-log-redaction.md`. Its audit sink is the same
`<config>/admin-audit.jsonl` the console appends to, and one config directory has one writer:
run the console or the pipe, not both (`crates/nostream-mcp/src/lib.rs:9-13`).

## The relay surface

A WebSocket upgrade on `/` is served, and a plain `GET /` is `404 Not Found` in plain text:

```
$ curl -isS http://localhost:5744/
HTTP/1.1 404 Not Found
content-type: text/plain

Not Found
```

**NIP-11 is not served yet.** The document's builder exists
(`crates/nostream-relay/src/lib.rs:37-39`) and nothing mounts it, so the relay-status request
gets the `404` above; that decision and what it takes to serve it are ADR 0016's
(`docs/rewrite/decisions/0016-relay-status-and-nip11.md`). `nostream-cli info` prints the
self-key the document would carry, or says why it cannot:

```
$ nostream-cli info
Nostream v0.1.0
Relay: nostream.your-domain.com (wss://nostream.your-domain.com)
Signing pubkey (NIP-11 self): unavailable (SECRET not set)
Payments: disabled
Tor hostname: not found
Onion key path: <home>/.nostr/v3_onion_private_key
Events: unavailable
Uptime: unavailable
exit 0
```

`RELAY_PRIVATE_KEY` wins over `SECRET`, and the key is `HMAC-SHA256(SECRET, relay_url)`
otherwise (`crates/nostream-relay/src/relay_key.rs:4-8`).

The CLI's flags belong to its subcommands, not to the binary: `nostream info --config-dir` is
rejected, and so is the top-level form:

```
$ nostream-cli --config-dir /tmp/046-scratch/cfg info
Unknown command: --config-dir
... the whole help page ...
exit 2
```

Neither `nostream info` nor the binary takes `--config-dir`; the CLI reads
`NOSTR_CONFIG_DIR`, the same variable the daemon falls back to:

```
$ NOSTR_CONFIG_DIR=/tmp/046-scratch/cfg nostream-cli info --config-dir /tmp/046-scratch/cfg
error: unexpected argument '--config-dir' found
exit 2
$ NOSTR_CONFIG_DIR=/tmp/046-scratch/cfg nostream-cli info
Nostream v0.1.0
Relay: nostream.your-domain.com (wss://nostream.your-domain.com)
Signing pubkey (NIP-11 self): unavailable (SECRET not set)
exit 0
```

## Not covered

- **A container image.** None exists: `Dockerfile` builds the TypeScript relay (`pnpm build`,
  `node src/index.js`), no target builds `nostreamd`, and `docker-compose.yml` is the Postgres,
  Redis and TypeScript stack. Packaging is the cutover's (#869); this document says how to build
  and run the binary, which is `cargo build --release -p nostreamd -p nostream-cli` and then
  `./target/release/nostreamd`.
- **TLS termination.** The daemon speaks plain HTTP and WS on the one socket; a reverse proxy or
  a load balancer does TLS. The admin session cookie gets `Secure` only when **two** things hold:
  the connecting peer is in the settings' `trustedProxies`
  (`crates/nostream-config/src/settings.rs:75`) **and** it sends `x-forwarded-proto: https` for
  the first hop — that is what `is_secure_request` decides
  (`crates/nostream-admin/src/utils/http.rs:78-94`), and the login controller puts its answer on
  the cookie (`crates/nostream-admin/src/controllers/request_context.rs:122`,
  `crates/nostream-admin/src/controllers/post_login.rs:64`). An untrusted proxy in front of an
  HTTPS deployment — or one that does not forward the header — yields session cookies without
  `Secure`. The URL prefix changes the cookie's path, not that flag.
- **The admin console's own JavaScript.** It is served as assets from `<cwd>/resources/`; what
  it does when a panel's data is missing is the console's, and the open findings about it are
  #1317-#1333.
- **Payments.** Enabling them needs `SECRET` for the relay path (the daemon refuses the pairing
  it cannot sign with); the processors' setup, their callbacks and the invoice lifecycle are
  `docs/rewrite/decisions/0017-report-and-event-writes.md` and `0018`'s, and #867 owns what is
  still a stub.
- **Tor.** The bootstrap attempt is measured only as `Tor hidden service: disabled` on a host
  with no control port; a real hidden service needs a Tor control port and has no measurement
  here.
- **The Postgres arm's cutover behaviour.** This document does not describe running the two
  backends side by side or switching between them; that run is
  `docs/rewrite/migrating.md`'s and #869's.
- **What a Postgres deployment needs of `DB_URI`.** The shape refusal, the acquisition bound and
  the pool's behaviour are `crates/nostream-storage/src/postgres/mod.rs`'s; no database was
  reachable from the sandbox that wrote this page, so every Postgres claim here is a code
  reading. [unverified] because this sandbox has no Postgres and no Docker daemon, so no
  Postgres boot, migration or query was run.
