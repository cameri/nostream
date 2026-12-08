# ADR 0021: A Prometheus scrape endpoint, and the counters the relay keeps

- **Status:** accepted (job 042, Phase 2)
- **Deciders:** the rewrite team, on the operator's proposal in #595 and this job's spec
- **Date:** 2026-11-29

## Context

#595 asks for a `GET /metrics` endpoint in Prometheus text format, an HTML `/stats` page, and a
`MetricsStore` singleton the relay's components increment. This job takes the first item and the
counters it needs, and leaves `/stats` to the console-parity work.

The process has one HTTP surface. `nostreamd` binds one `TcpListener`, and every non-upgrade
request head is served by the daemon's fallback `AdminHttp`, which serves `nostream_admin`'s axum
`Router` over hyper (ADR 0014, decision 1 and decision 13). That router mounts every route under
`<prefix>/admin`, where the prefix is `info.relay_url`'s path (ADR 0014, decision 10), and three
facts about it decide this record:

- `GET <prefix>/admin/metrics` is already the console's SSE stream, so a text endpoint cannot
  share the path.
- Two layers wrap the whole router — `content_security` outermost, `admin_enabled` inside it —
  and `admin_enabled` answers the capture's `404 text/plain "Not Found"` for every admin path
  while `admin.enabled` is false.
- The only credential they admit is the 24 h HMAC session cookie; `Authorization: Nostr` is
  ruled out (ADR 0014, decision 6).

None of the numbers #595 lists exists at this commit. There is no accept counter, no per-kind
counter, no verdict counter, no process-wide subscription gauge and no EOSE instrument; the
tree's mechanism for this class of work is plain in-process atomics behind narrow accessors, as
`ConnectionCap` and `FrameBudget` already are (ADR 0008). The capture counts at
`src/telemetry/event-metrics.ts:6-15` and exports over OTLP, read by a collector; the rewrite's
OTLP feature returns `NotImplemented`, and the name contract ADR 0001, decision 9 states has no
implementation behind it at this commit.

Three numbers #595 asks for cannot be kept honestly here. `nostream_db_query_duration_seconds`
has no instrument: `EventRepository` is a 20-method trait with nothing wrapping its calls, so
timing it means a decorator over all 20, which this row does not add. The daemon does serve from
a real store — the backend `eventStore.backend` names, opened in
`crates/nostreamd/src/stores.rs` since #1206 — so such a sample would time a real query at this
branch's base, `1514e7f2`; on the tree before #1206, which composed the `unavailable` store
seams, every sample would have timed a failure instead. `nostream_process_*` has no source in
any daemon crate, and the capture's own values are host load and a V8 heap reading.

## Decisions

### D1 — the path and the mount

The endpoint is `GET <prefix>/metrics`: the admin surface's prefix with `/metrics` below it, and
no path when `info.relay_url` has none. It is outside `/admin`, because the console's SSE stream
owns `<prefix>/admin/metrics` and content negotiation on one path would make both harder to
reason about. It is mounted outside the admin layers: `mount` builds the scrape route into its
own `Router` and merges it after the admin router has been `with_state`d, so `admin_enabled`,
`content_security` and the admin rate limiter do not apply to it, and axum keeps the admin
router's own fallback for every other path. The route exists only when the composition root
enabled it; when it does not, the path falls through to the admin fallback's
`404 text/plain "Not Found"`, which is the tree's existing answer.

**Cost:** the endpoint is mounted at router-build time from `info.relay_url`, like the admin
surface itself, so a prefix change needs a restart rather than a reload; and the process now
serves a second surface from the one router, which a reader must be told about because it
carries none of the admin's protections.

### D2 — the credential and the switch

The credential is a bearer token from `METRICS_TOKEN`, compared in constant time: equal lengths,
then one XOR-accumulated loop over the bytes. The switch is `METRICS_ENABLED`, off unless the
value is exactly `true` or `1`, case-sensitively; both are read once at the daemon's edge, so
changing either — rotating the token included — is a restart rather than a reload, and the
parsed state is what the router receives. The arms are decided in one order: an unregistered
endpoint answers `404` without reading a header; an enabled endpoint with no configured token,
no `Authorization` header, no `Bearer ` prefix, or a mismatched token answers the same
`401 {"error":"Unauthorized"}`. An enabled endpoint with no token therefore refuses everything
rather than falling back to `404`, because `404` would tell an operator the path is wrong. What a
scrape discloses is aggregate counts and the two label sets — connections, event kinds and
rejection reasons — never an event's content, a client address or a credential.

Neither existing credential can serve a scraper. The session cookie is a 24 h HMAC token with no
server-side revocation: a scrape configuration holding one stops working within a day, and a
token that had to be re-minted is a token something has to mint. NIP-98 is not an authentication
path in this slice (ADR 0014, decision 6), and adding one for a machine endpoint would be its own
decision. `admin.enabled` is **not** the switch: it is a per-request gate over the whole console,
so using it would expose the console, its pages and its login to enable a scrape, put the
endpoint under the console's CSP layer, and tie a machine endpoint's credential to a browser's —
and it is a settings field this job must not change.

**Cost:** two environment variables instead of one settings field, so a deployment's `.env` is
the only place they can live and there is no guided catalogue entry to discover them; and an
enabled endpoint with no token answers `401` to everything with no warning at start, which is
deliberate and invisible until the first scrape fails.

### D3 — the encoder

The exposition is hand-written Prometheus text format 0.0.4 — no crate, no registry, no
collector. Seven families, in #595's order and under the `nostream_<section>_<name>` contract of
ADR 0001, decision 9: `nostream_connections_active`,
`nostream_connections_total`, `nostream_events_received_total`,
`nostream_events_accepted_total`, `nostream_events_rejected_total`,
`nostream_subscriptions_active` and `nostream_eose_duration_seconds`, with the HELP lines and the
six bucket boundaries #595's sample proposes. Two label vocabularies are closed and published as
constants: the event kind in decimal, capped at 1024 distinct kinds with an `other` overflow, and
the rejection reason's prefix from twelve names, with `expired` for the bare `event is expired`
and `other` for anything unrecognised. Labeled families print only the values observed at least
once. The EOSE block is taken as one snapshot — `_count` and `_sum` once, then the buckets from
the largest boundary down, each clamped to at least the next-smaller one's value — because
`observe_eose_millis` moves the buckets, the count and the sum one atomic at a time: a scrape
interleaved with an in-flight sample would otherwise print a bucket above one that includes it,
and Prometheus reads a cumulative counter that fell as a reset.

One name departs from the capture's: this endpoint's connections gauge is
`nostream_connections_active`, while the TS tree emits `nostream_websocket_connections`
(`src/utils/admin-metrics.ts:33`) for the same number. The OTLP/SSE path is untouched and
unimplemented, so nothing reads both names today; a later exporter must keep the difference in
mind rather than treat the two as one series.

Three families #595 lists are not here, for the reasons the Context gives: no
`nostream_db_query_duration_seconds` (no instrument — nothing wraps the repository calls to
time them), no `nostream_process_cpu_load_percent` or `nostream_process_memory_used_mb` (no
source in any daemon crate). `/stats` is not here either: it is the console's document-handler
family, which is still stubbed, and console-parity work belongs to another row.

**Cost:** the encoder and its escaping are the tree's to keep correct, and a Prometheus scrape has
no way to ask for a different format — OpenMetrics or protobuf would be a rewrite of this module.
The labeled families print observed values only, so a dashboard shows "no data" rather than zero
until a rejection or a kind has happened.

### D4 — the counter home

`RelayMetrics` lives on `Relay`, the one value every connection task already receives, and the
scrape endpoint reads it across the dependency `nostream-admin` already has on `nostream-relay`.
The connection total moves in `Relay::run_connection` after `Connection::accept` returns `Ok`, so
a socket the cap, the attempt limiter or the upgrade refused never counts. The subscription gauge
is adjusted inside `Connection`'s `subscribe`, `unsubscribe` and `close`, so no path can remove a
subscription without decrementing, and a re-`REQ` replaces in place without adding. The event
counters move at the event handler's entry and inside `HandlerContext::send_ok`, with AUTH carved
out into `HandlerContext::send_auth_ok`: the capture counts at the event handler's OK builder,
and AUTH's three replies — its `true` and its two `invalid: …` refusals — are counted in neither
family. The EOSE sample is stamped at registration and recorded when the sink admits the EOSE frame,
immediately after the connection's queue accepts it; the connection task may deliver the frame
before the sample is recorded. An aborted read sends no EOSE and records none.

**Cost:** every counter is a relay-crate fact, and the admin crate reads it across a dependency
rather than owning a registry; the AUTH carve-out is a second send method that a future handler
could bypass, and only the counters' tests pin it — without it a successful AUTH's `true` reply
would go through `send_ok` and count as an accepted event; and `nostream_events_accepted_total`
only ever counts what `HandlerContext::send_ok` decides, so a process that answers every EVENT
`error: unable to process event` reports `0`. This branch's base, `1514e7f2`, sits on #1206 and
serves from the store `eventStore.backend` names (`crates/nostreamd/src/stores.rs`), so a daemon
built from it reports real accepted traffic; the `0` is what the pre-#1206 tree's `unavailable`
seams produced. On such a process the zero is an honest measurement, not a stub, and a dashboard
pointed at it stays flat.

## Consequences

The relay keeps five counters and one histogram, and the daemon serves them as text at
`<prefix>/metrics` behind a bearer token and an off-by-default switch. Nothing under
`resources/default-settings.yaml` moves: the switch is the environment, not a settings field, so
the shipped document is still the schema for `validate_document` and the defaults round-trip.

What does not move: `ADMIN_ROUTES` is still the capture's thirty routes, the SSE stream at
`<prefix>/admin/metrics` is unchanged, the console assets and `resources/admin/**` are untouched,
and `admin.enabled` still gates every admin path and nothing else. The admin's `unavailable`
snapshot and the OTLP export are a later row's work, as are Grafana artefacts and scrape
configurations; the store wiring (#1206) has landed, so the accepted and rejected families read
the store the daemon actually serves from rather than a zero.

The observability path #595 proposed — an OTel `MetricsStore` exported through a collector — is
not this endpoint's path. Operators who already run Prometheus point a scrape at this route and
get the seven families; operators who want the console's dashboard keep the console.
