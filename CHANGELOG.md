# nostream

## 3.20.1

### Patch Changes

- [#1735](https://github.com/cameri/nostream/pull/1735) [`7ccc61b`](https://github.com/cameri/nostream/commit/7ccc61b791a8ad4ad797c711907f7476fd5c46ef) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump ws from 8.23.1 to 8.23.4

- [#1736](https://github.com/cameri/nostream/pull/1736) [`166d9e1`](https://github.com/cameri/nostream/commit/166d9e18fca1fabfe7306136876dbe2efa6e8010) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump js-yaml from 4.3.2 to 4.3.3

## 3.20.0

### Minor Changes

- [#1677](https://github.com/cameri/nostream/pull/1677) [`1b57409`](https://github.com/cameri/nostream/commit/1b574098e38ec90bbe5da0be39ab2fb20930fd53) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - `REDIS_KEY_PREFIX` puts a prefix in front of every Redis key the relay uses, including the keys its scripts touch and the broadcast stream, so several relays can share one Redis and an ACL can confine each one to its own keys (`~relay-a:*`). Unset, keys are unchanged. See docs/REDIS.md.

### Patch Changes

- [#1585](https://github.com/cameri/nostream/pull/1585) [`3e61777`](https://github.com/cameri/nostream/commit/3e61777dc6bfbe38f0276a4dd8dab1e6e8c96348) Thanks [@Aarohii2004](https://github.com/Aarohii2004)! - A report, DVM job request or contact list event that the relay has banned is now answered with `blocked:` instead of `duplicate:`.

- [#1654](https://github.com/cameri/nostream/pull/1654) [`0e691d4`](https://github.com/cameri/nostream/commit/0e691d414c5a06bbca85e248b0f8c3e284a0d296) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump axios from 1.20.0 to 1.21.0

- [#1605](https://github.com/cameri/nostream/pull/1605) [`6f076ea`](https://github.com/cameri/nostream/commit/6f076eae6a4284f4bd54bc8e5106367164080739) Thanks [@Ferryx349](https://github.com/Ferryx349)! - A deletion request (kind 5) that names an earlier deletion request no longer deletes it. NIP-09 says such a request has no effect and that relays should keep serving deletion requests, but the relay soft-deleted the earlier one, so clients stopped seeing it. The new request is still stored. Imports and peering sync, which delete through the same statement, behave the same way.

- [#1731](https://github.com/cameri/nostream/pull/1731) [`2aa9683`](https://github.com/cameri/nostream/commit/2aa9683cd849e10f83c4d347050864118bc41990) Thanks [@Aarohii2004](https://github.com/Aarohii2004)! - The default OpenNode baseURL now has https://, so invoices no longer fail with Invalid URL.

- [#1607](https://github.com/cameri/nostream/pull/1607) [`62e5f37`](https://github.com/cameri/nostream/commit/62e5f3754daf8f7db400cedd844921d06f474db7) Thanks [@Aarohii2004](https://github.com/Aarohii2004)! - Answer a refused contact-list or replaceable insert with `error: unable to store event` instead of `duplicate:` when no newer event of the same slot is stored.

- [#1697](https://github.com/cameri/nostream/pull/1697) [`dd85815`](https://github.com/cameri/nostream/commit/dd8581557ca4064416bb6c4f2f8b1be8b4f54d2d) Thanks [@Aarohii2004](https://github.com/Aarohii2004)! - The terms page no longer uses an inline style, which the relay's content security policy made browsers refuse.

## 3.19.0

### Minor Changes

- [#1492](https://github.com/cameri/nostream/pull/1492) [`cc2af0d`](https://github.com/cameri/nostream/commit/cc2af0df15a55500ef49493be7781fef83e62cec) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - Manage banned events over NIP-86 with `banevent`, `allowevent` and `listbannedevents`. A banned event is deleted and refused when it is published again, including through event import and sync.

- [#1548](https://github.com/cameri/nostream/pull/1548) [`91eef9b`](https://github.com/cameri/nostream/commit/91eef9b285b4204d99366802a54069bc64222172) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - Block and unblock IP addresses over NIP-86 with `blockip`, `unblockip` and `listblockedips`. `limits.connection.ipBlacklist` is now read: a blocked address cannot open a WebSocket connection or make an HTTP request, unless it is on `limits.connection.ipWhitelist`.

- [#1482](https://github.com/cameri/nostream/pull/1482) [`2d19cbc`](https://github.com/cameri/nostream/commit/2d19cbcc6701b5ccea9cee5a7deb6836f5dab2ca) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - The NIP-86 management API can now manage event kinds and the relay information. `allowkind`, `disallowkind`, `listallowedkinds` and `listdisallowedkinds` change and read the kind whitelist and blacklist, and `changerelayname`, `changerelaydescription` and `changerelayicon` set `info.name`, `info.description` and `info.icon`. The relay lists NIP-86 in `supported_nips` of its relay information document while the API is on (`admin.enabled`, `admin.nip98.enabled` and at least one pubkey in `admin.nip98.allowedPubkeys`).

### Patch Changes

- [#1567](https://github.com/cameri/nostream/pull/1567) [`25e45b1`](https://github.com/cameri/nostream/commit/25e45b16f637564e8d6c75ed4e6b479a8301e3c3) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - A failed settings audit-log write after a saved moderation change is now logged instead of turning the saved change into an error response.

- [#1575](https://github.com/cameri/nostream/pull/1575) [`46a7d8f`](https://github.com/cameri/nostream/commit/46a7d8f576c2163e0e17ef43e8941aebaf28f32c) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - A failed settings audit-log write after a saved settings change, a saved notifications change or a settings restore is now logged instead of turning the saved change into an error response.

- [#1590](https://github.com/cameri/nostream/pull/1590) [`8806dba`](https://github.com/cameri/nostream/commit/8806dba9ee0c4c84fa1d2078af0250cab96d5155) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - `nostream config set` and `config env set` accept a value that starts with `-` when it follows `--`, such as `nostream config set limits.event.retention.maxDays -- -1` to restore the shipped default. Before, the value was read as an unknown option, and with `--` it was dropped, so there was no way to set it.

- [#1590](https://github.com/cameri/nostream/pull/1590) [`d29a080`](https://github.com/cameri/nostream/commit/d29a080c0c8cc6d4827c930103cdbff56bbaae29) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - `nostream stop` (and `stop --all` or `--nginx`) works again when `RELAY_DOMAIN` and `CERTBOT_EMAIL` are not set. Stopping loads the nginx overlay, which requires both, so compose refused to run `down`; `stop` now gives compose a placeholder for each one that is unset. Values you set are passed through unchanged.

- [#1479](https://github.com/cameri/nostream/pull/1479) [`a5c361e`](https://github.com/cameri/nostream/commit/a5c361eee7a3edd405922723891a9d2b5c3d9c2d) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - The NIP-86 method tables and param readers now live in `src/utils/nip86-methods.ts`, so the controller only dispatches. No change in behaviour.

- [#1554](https://github.com/cameri/nostream/pull/1554) [`b9be4dc`](https://github.com/cameri/nostream/commit/b9be4dcd0aefd400651138acbb1309aedefb1fc8) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - `ADMIN_PASSWORD` set in `.env` now reaches the relay container in Docker Compose, so the admin console login works with it as `.env.example` describes. An empty value still falls back to `admin.passwordHash`.

## 3.18.0

### Minor Changes

- [#1341](https://github.com/cameri/nostream/pull/1341) [`21ddb8e`](https://github.com/cameri/nostream/commit/21ddb8e59eca732250b42d701396bd687e4b4d4f) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(nip05): verify through an egress proxy by pinning the address that was checked (`nip05.proxy`)

  NIP-05 verification connects directly and ignores `HTTPS_PROXY`, because a proxy resolves the host name itself and so skips the check that refuses private addresses. A relay that reaches the internet only through an egress proxy could therefore not verify NIP-05 identifiers at all. The new setting `nip05.proxy` (`disabled`, the default, or `pin`) gives that relay a way back. With `pin`, the relay sends the requests through the proxy in `HTTPS_PROXY`, but resolves the host itself, refuses a private, loopback or link-local address before the proxy is contacted, and asks the proxy for `CONNECT <address>:443` with the address it checked. TLS runs through the tunnel with the host name as `servername`, so the certificate is still checked against the host. A redirect target goes through the same steps. A proxy that refuses the `CONNECT` makes the verification fail with a reason naming the proxy and the host. With the setting absent or `disabled`, nothing changes.

- [#1445](https://github.com/cameri/nostream/pull/1445) [`df9ab0d`](https://github.com/cameri/nostream/commit/df9ab0d2005c3dc2a7fdc0d325819266acb609e8) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - The relay can be managed over NIP-86. A client `POST`s `application/nostr+json+rpc` to the relay URL, signed with a NIP-98 event that binds the body with its payload tag, from a pubkey in `admin.nip98.allowedPubkeys` (and with `admin.enabled` and `admin.nip98.enabled` on). `supportedmethods`, `banpubkey`, `unbanpubkey`, `allowpubkey`, `unallowpubkey`, `listbannedpubkeys` and `listallowedpubkeys` read and change the pubkey blacklist and whitelist the admin console already edits. A session cookie is not accepted on this route. Event, kind, IP and relay-information methods are not part of this change, and the relay does not list NIP-86 in its `supported_nips` yet.

### Patch Changes

- [#1412](https://github.com/cameri/nostream/pull/1412) [`afc517f`](https://github.com/cameri/nostream/commit/afc517fadc767a682792a9e8a1715bedeae6a4ac) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - A member who left (NIP-43 leave request) could keep publishing for up to five minutes. An admission check that had read the member as admitted before the leave could write its "admitted" verdict to the cache after the leave had deleted the cached one, and the stale verdict was then trusted for its whole lifetime. The check now reads the admission again once the verdict is cached, and removes the entry and turns the sender away if the member has left in the meantime.

- [#1380](https://github.com/cameri/nostream/pull/1380) [`daf3285`](https://github.com/cameri/nostream/commit/daf3285584c3f51a6c57e3e14b2124b453a9a577) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - `nostream start` now mounts the configuration directory it prepared settings in (`NOSTR_CONFIG_DIR`) into the relay container. The compose file mounted `.nostr` in the project whatever `NOSTR_CONFIG_DIR` was, so a relay started with another directory read the default settings from the project instead, without the admission restrictions saved in the directory the CLI had set up. A plain `docker compose up` still mounts `.nostr` in the project.

- [#1415](https://github.com/cameri/nostream/pull/1415) [`54aa25f`](https://github.com/cameri/nostream/commit/54aa25f9de5b9a5d3985e549789419400a344702) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(admin): give the console's primary buttons dark text so they meet WCAG AA contrast

  The admin console's login, settings Apply and notifications Save buttons painted white text on the pink fill: 3.50:1, and 3.07:1 on hover, below the 4.5:1 WCAG 2.1 AA asks for normal text (the labels are 10.8–12.3 px). They now use the console's `--bg` (`#08080a`) for the text: 5.72:1, and 6.53:1 on hover. A unit test reads the token block and the button rules from `dashboard.css` and checks both states.

- [#1457](https://github.com/cameri/nostream/pull/1457) [`15580ac`](https://github.com/cameri/nostream/commit/15580ac6ff91174bd67d38bcb12eb120f132aa53) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump ws from 8.21.0 to 8.23.0

- [#1458](https://github.com/cameri/nostream/pull/1458) [`e101f39`](https://github.com/cameri/nostream/commit/e101f39af3703d32eda37b07af7088226c1d01c3) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump zod from 3.25.76 to 4.6.7

- [#1398](https://github.com/cameri/nostream/pull/1398) [`38b0620`](https://github.com/cameri/nostream/commit/38b06204b4b3f569dd007c0a8a2174440ad6b70a) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - The admin settings API now reports a change to `dvm` settings as restart-required instead of hot-reload. Each DVM orchestrator is started for one entry of `dvm.workers` and keeps the configuration it started with, so a narrowed `kinds` list, a removed worker or a new command was reported as applied while the running orchestrator went on dispatching jobs under the old policy. The default settings file now says the same.

- [#1241](https://github.com/cameri/nostream/pull/1241) [`3ac2880`](https://github.com/cameri/nostream/commit/3ac28808e46f3ec32b4991c4cda1924327c5675f) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(nip56): start the hidden-content cache on every worker, not only when reporting is on at boot

  A worker started the cache of hidden report targets only if `nip56.enabled` was true when it booted. On a relay that turned reporting and `hideActionableReports` on later, through a settings reload or a backup restore, the live-delivery check was active but the cache stayed empty, so reported pubkeys and events were still sent to open subscriptions until the next restart. The cache now starts on every worker. Each tick still reads the settings first and queries the database only while `hideActionableReports` is on, so a relay that does not use reporting pays no database cost.

- [#1393](https://github.com/cameri/nostream/pull/1393) [`c0acdd6`](https://github.com/cameri/nostream/commit/c0acdd69477e85915ebbd1f2069a6d27d051ad88) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - Cargo's `target` directory at the workspace root is now in `.gitignore`. It was neither tracked nor ignored, so a release build left about 5 GB in the checkout where `git status` reported it as untracked and any `git add -A` would have staged the build tree, including object files and incremental state. A checkout that builds the Rust workspace the usual way no longer carries it into Git.

- [#1394](https://github.com/cameri/nostream/pull/1394) [`86c8499`](https://github.com/cameri/nostream/commit/86c849993738e58c1e5fbb68322ac01e028f6731) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - `nostream import` no longer reads a JSONL line of any length. The importer held a whole line in memory before parsing it, so a small gzip or xz file that decodes to one newline-free line of gigabytes could exhaust its memory. A line longer than 8 MiB, counted before it is trimmed, now stops the import with an error that names the line, and the input and its decompressor are closed. Lines are also read in a single pass, so a very long line is read much faster.

- [#1287](https://github.com/cameri/nostream/pull/1287) [`4925f70`](https://github.com/cameri/nostream/commit/4925f702ec68dc559dadab75bda0f2b4991afe0c) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(relay): index tag filters instead of comparing every tag with every value

  Matching an event against a `#<letter>` filter compared every tag of the event with every value of the filter, and the live broadcast rebuilt each subscription's matcher for every event. One event could therefore cost tags × values comparisons per filter on the worker's event loop, with both sides chosen by clients (security issue [#1256](https://github.com/cameri/nostream/issues/1256)).

  A REQ's filters are now compiled once for live delivery and once for its stored events, not per event. An event's single-letter tag values are indexed once and shared by every filter and client of a broadcast. Each tag name then costs set lookups on the smaller side, plus one binary search per `#g` prefix over values sorted once per event. A tag with no value is now skipped; before, it made `#g` prefix filters throw, which cut the broadcast short and stopped a REQ's stored events before `EOSE`.

  A deliberate limit: this adds no per-connection allowance; `maxSubscriptions`, `maxFilters` and `maxFilterValues` still govern admission. `ids`, `authors` and NIP-50 `search` matching are unchanged.

- [#1392](https://github.com/cameri/nostream/pull/1392) [`9921537`](https://github.com/cameri/nostream/commit/992153739951e5465759a9f46d73495216fd02b2) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - The LNURL payments processor no longer requests a verify URL that points at a private, loopback or link-local address. The URL comes from the provider's answer to an invoice request, so a malicious provider could use it to make the relay send GET requests to services it can reach. A verify URL on the origin of the configured `invoiceURL` is requested as before, which keeps a provider on a private network working. Any other verify URL has its host resolved by the relay and checked, and no redirect from a verify URL is followed.

- [#1444](https://github.com/cameri/nostream/pull/1444) [`709c03c`](https://github.com/cameri/nostream/commit/709c03c6cd17587cfeb4b7b1cd9e80d02cf79462) Thanks [@Ferryx349](https://github.com/Ferryx349)! - NIP-11 discovery followed redirects after checking only the URL string, so a redirect to a hostname that resolves to a private address could reach internal services. Redirects are now handled explicitly: every hop is syntax-checked and resolved, and any private/loopback/link-local answer is refused before the next request. IPv4 literals are judged against the shared blocklist, which also closes ranges such as CGNAT and the documentation/test networks that the old check allowed.

- [#1417](https://github.com/cameri/nostream/pull/1417) [`0f313ed`](https://github.com/cameri/nostream/commit/0f313ed22b9f5b094fffe2deb8244b4379614367) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): apply the relay's admission policy to live feed events

  A peer could previously push an event over the live peering feed that a local
  client would have been refused for: the sync worker wrote live traffic through
  the bulk-import persister, which applies vanish and delete semantics but not
  content, tag, `created_at`, PoW, blocklist, admission or NIP-05 policy.

  The admission decision is now shared with the normal `EVENT` path. Live peering
  events are checked before they are stored or broadcast on the live path, so a
  blocked pubkey, over-limit content, insufficient PoW or unverified author no
  longer reaches the relay through a live feed. Fetched reconciliation events keep
  the policy-free backfill path. Socket-only checks (rate limits, AUTH-derived author
  identity and protected events) stay on the local path. Accepted live events feed
  the adaptive PoW rate, and a live kind-0 profile starts the same NIP-05
  verification as a local one, guarded so a late lookup cannot restore a replaced
  identity. Historical backfill keeps the policy-free batch persister.

- [#1427](https://github.com/cameri/nostream/pull/1427) [`1afa5db`](https://github.com/cameri/nostream/commit/1afa5dbc93dafe2d3c7a7c308ab349609933f28e) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): re-validate held invoices against budget, expiry and current terms before paying

  Manual approval no longer bypasses the peering spend control. `approve()` now re-resolves the configured peer, refuses holds past `expiresAt`, re-reads the peer's NIP-11 terms and refuses a payment whose amount no longer matches, and charges peer and global budgets through the same limit-checked reservation as auto-pay. The unchecked `addBudgetSpend` repository path is removed so no caller can record spend past a configured budget.

- [#1456](https://github.com/cameri/nostream/pull/1456) [`28bd0db`](https://github.com/cameri/nostream/commit/28bd0dbd691ea12bda84ab9634946a2767196de0) Thanks [@Ferryx349](https://github.com/Ferryx349)! - perf(peering): query only current budget windows and prune old ones

  The admin budget summary no longer loads the whole `peering_budgets` history or
  runs one invoice-count query per peer. It asks for only the windows it is
  summarising and gets their invoice counts in one grouped query. The maintenance
  worker prunes windows that ended more than 90 days ago once a day, and a
  `period_end` index keeps that delete cheap.

- [#1443](https://github.com/cameri/nostream/pull/1443) [`6d26352`](https://github.com/cameri/nostream/commit/6d26352bfd2411156a88d7657c5fd3971530b039) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): stop a peer from claiming another peer's invoice

  A duplicate BOLT11 payment hash from a different peer no longer increments the
  stored invoice's seen count or short-circuits as a normal redelivery. The row
  stays attributed to the peer that first published it, and an undecided invoice
  is held as `unknown_peer` for review. Paid and in-flight invoices are left
  untouched.

- [#1399](https://github.com/cameri/nostream/pull/1399) [`87b2fff`](https://github.com/cameri/nostream/commit/87b2ffffad5dea5cf40a9f95e4eda7039c10e6c6) Thanks [@Ferryx349](https://github.com/Ferryx349)! - The peering lifecycle sweep now resumes after the last row it read instead of counting the rows it could not handle. A renewed peer keeps its `period_end` and only gains a `renewal_invoice_id`, so it stayed in the query that found it: the old offset never moved past it, each page re-read the same ten rows, and every peer behind them was never sent a renewal and was later lapsed.

- [#1442](https://github.com/cameri/nostream/pull/1442) [`c368f70`](https://github.com/cameri/nostream/commit/c368f7063294ae9d1cde48abd36f69393178f16d) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): reconcile the oldest stuck peer invoices first

  `recover()` now pages through every stale `PAYING` peer invoice oldest-first using `(payment_activity_at, payment_hash)` keyset pagination, instead of reading a single newest-first page of 100. A backlog larger than one page can no longer hide its oldest rows, so their budget reservations are released and the admin console stops showing them as permanently stuck.

- [#1295](https://github.com/cameri/nostream/pull/1295) [`df1f672`](https://github.com/cameri/nostream/commit/df1f6723a93a14386d4059f75bddda1f14f88f47) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(admin): hide a webhook url in the settings-change notification when a parent path is replaced

  The notification sent to the operator's recipients after a settings change redacts secrets by the settings path of each value. A change to a path above a webhook target, such as replacing `admin.notifications` or `admin`, carried the whole object as its value, and the redaction ran on it without that path, so the `url` of each notification target (a Discord or Slack webhook with a token in it) went out in the notification. The value of each change is now redacted with the path it was written at, so the url is replaced by `***` in the notification and in the response of the settings request.

- [#1361](https://github.com/cameri/nostream/pull/1361) [`6a2e8a8`](https://github.com/cameri/nostream/commit/6a2e8a809bee3edb3c8f31bf15b546f650d56945) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - `nostream update` no longer stashes the files under `nginx/ssl`. They were neither tracked nor ignored, so the stash took the certificates the nginx compose file mounts, private keys included, into a Git object any local account can read, and restoring them did not keep the owner-only mode they had. The directory is now in `.gitignore`, and the stash command leaves it out as well, because it runs before the pull that brings that rule to an older checkout.

- [#1428](https://github.com/cameri/nostream/pull/1428) [`363975a`](https://github.com/cameri/nostream/commit/363975ab1178fb117c0d2bddfec8f58ea5b06d2e) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - An event published while its author's request to vanish was being applied could stay stored and deliverable after the vanish had succeeded. The check of the vanish flag and the insert were separate statements, so an event that passed the check could be inserted after the author's events had been deleted. A new migration adds a trigger on `events` that refuses an insert from a vanished author (kind 62, the request itself, excepted) under a shared lock on the author's `users` row, and the vanish now sets the flag before it deletes, so an insert either lands before the flag and is deleted, or is refused. The importer applies a request to vanish in the same order. An event refused this way is reported like a duplicate.

- [#1339](https://github.com/cameri/nostream/pull/1339) [`f0a3325`](https://github.com/cameri/nostream/commit/f0a3325eca03cdf2463933de06a08fb741743e2b) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(wot): bound a trust graph rebuild and space out the rebuilds contact lists trigger

  A Web of Trust rebuild read follow lists one at a time with no limit on accounts, lists or follows, and every contact list (kind 3) from an account in the graph started or queued another full rebuild. A rebuild now stops at `wot.maxPubkeys`, `wot.maxFollowListReads` or `wot.maxEdges` (defaults 500000, 10000 and 2000000), logs which limit it hit, and keeps the graph built so far, which can only trust fewer accounts, never more. Follow lists are read 100 at a time, and a `p` value that is not a 64-character hex key is no longer looked up as an author prefix. Rebuilds triggered by contact lists wait `wot.minRebuildIntervalSeconds` (default 60) after the previous one ended. A deliberate limit: a follow-list change can take up to that interval longer to reach the graph.

- [#1294](https://github.com/cameri/nostream/pull/1294) [`76fa452`](https://github.com/cameri/nostream/commit/76fa4520054bd51202cefd4967501dbc361c8bc6) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(wot): count one vote per follower and stop serving a trust graph built for other settings

  Two gaps in the Web of Trust graph could grant a proof-of-work discount to an account that should not have it. A contact list (kind 3) that repeated the same `p` tag counted once per repetition towards `wot.minimumFollowers` when its follow list was read from the database, so one account could satisfy a threshold meant for several. Each follower now counts once. The built graph also stayed in use after `wot.seedPubkey`, `wot.maxDepth` or `wot.minimumFollowers` changed through a settings reload, so the old distances kept granting discounts until another event happened to trigger a rebuild. The graph now remembers the settings it was built for, is rebuilt when they change, and grants nothing while a rebuild for the new settings has not completed or has failed.

- [#1348](https://github.com/cameri/nostream/pull/1348) [`bc40555`](https://github.com/cameri/nostream/commit/bc405551cf113d724ae2be1611e47cfd831573cb) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(wot): rebuild the trust graph of every worker when a contact list changes it

  Each worker keeps its own Web of Trust graph, and only the worker that handled a contact list rebuilt it. The other workers kept granting a proof-of-work discount for a relationship the author had just removed, until their next rebuild, which could be a whole `wot.refreshIntervalHours` away. A worker that applies a contact list now publishes a token in the cache, and every worker compares it with the one its graph was built under and rebuilds when it differs, and asks again if that rebuild fails, spaced out by `wot.minRebuildIntervalSeconds` like a rebuild for a contact list it handled itself. A lookup reads the token at most once a second. If the cache cannot be read or written, the worker keeps answering from its own graph.

- [#1342](https://github.com/cameri/nostream/pull/1342) [`da83636`](https://github.com/cameri/nostream/commit/da83636c9a0d76a05dfdcf7fd3a722ab76714828) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(wot): use one lowercase form for every pubkey in the trust graph and its cache

  The value of a `p` tag in a contact list is any string, while an event's author is always lowercase hex. The Web of Trust graph kept a followed pubkey as it was written, so an uppercase spelling could sit in the graph and in the `wot:follows:` cache next to the lowercase form of the same account, and an account the graph had reached only through an uppercase tag did not trigger a rebuild when its own contact list changed. The graph and its cache keys now lowercase every pubkey they take in, including entries an earlier version left in the cache, and a `p` tag without a value is ignored. A `wot.seedPubkey` written in uppercase, which its pattern allows, is read as the same lowercase pubkey, so the seed is the account whose events are lowercase.

## 3.17.1

### Patch Changes

- [#1242](https://github.com/cameri/nostream/pull/1242) [`d41c9fc`](https://github.com/cameri/nostream/commit/d41c9fca14048839ac65ca5358488a6d8681efd9) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(cli): show control characters in `nostream import` error messages as escapes

  When a line of an import file could not be parsed, `nostream import` printed the parser's message as it is, and that message quotes part of the file. A file with a terminal escape sequence in a malformed record could therefore change the operator's display or, where the terminal allows it, replace the clipboard. The per-line errors, the failure message and an error that quotes the input path (for example a file that does not exist) now show control characters as visible escapes (for example `\x1b`), so the context stays readable and nothing is sent to the terminal.

- [#1284](https://github.com/cameri/nostream/pull/1284) [`7340237`](https://github.com/cameri/nostream/commit/73402379618e455e1d77f829091c206af0f1491d) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(storage): stop invoices and vanish checks from overwriting a user's admission and vanish state

  Creating an admission or subscription invoice upserted its pubkey with `is_admitted` and `is_vanished` set to false, so it cleared both for an existing user. A renewal invoice, including the ones the relay creates itself, took a paying subscriber's admission away, so their events were refused once the admission cache expired, and an invoice anyone could request for a vanished pubkey lifted its request to vanish. An existing row now keeps the admission, vanish and terms fields the caller did not supply, and a new row created without a vanish state starts vanished when a request to vanish for the pubkey is stored. The vanish check for a pubkey without a row no longer overwrites a row another writer created in the meantime and returns that row's state. Both look for the stored request on the primary instead of a replica that may not have it yet. A deliberate limit: any undeleted stored request to vanish counts, as it already did when a user's first event created the row, so one that names only another relay also starts a new row vanished.

- [#1278](https://github.com/cameri/nostream/pull/1278) [`85d0481`](https://github.com/cameri/nostream/commit/85d0481d5695164bad8e4db440ebdf5e26b31b62) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(nip05): refuse a verification host that resolves to a private address

  NIP-05 verification fetched the domain from an author's kind-0 profile but only checked the text of a redirect URL, so a domain whose DNS points at loopback, a private network or a cloud metadata address was still fetched, on the first request and on its redirect. Each host is now resolved and refused before connecting when any of its addresses is on the private-address blocklist the NIP-11 probe already used (now shared, with `fec0::/10` added), a redirect to an IPv4 literal is checked against the same list, and the request ignores `HTTPS_PROXY` and `NODE_USE_ENV_PROXY`, because a proxy would resolve the name itself and skip the check. A deliberate limit: a relay that reaches the internet only through a proxy can no longer verify NIP-05 identifiers.

- [#1274](https://github.com/cameri/nostream/pull/1274) [`ddcaafd`](https://github.com/cameri/nostream/commit/ddcaafd00315c327ef1c521066a1c07ee84ef130) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(notifications): never buffer the response a notification delivery gets back

  A delivery is a POST whose only interesting part is the status code, but axios advertised every encoding it can decode, decompressed whatever a receiver sent back and buffered the whole result while nothing read it. A receiver answering with a small gzip body that decodes to hundreds of megabytes therefore spent the delivery worker's heap for a value nobody consumed (security issue [#1257](https://github.com/cameri/nostream/issues/1257)).

  Deliveries now ask for `accept-encoding: identity`, take the response as a stream so no body is buffered or parsed at all, and drain at most 8 KiB of it before dropping the socket. Success is the status and only the status: no response size can turn a notification the receiver accepted into a `FAILED` row the outbox then retries. The request side stays unbounded on purpose, because a `settings.changed` envelope carries the changed values and a blacklist edit alone can produce a body past any small cap.

- [#1270](https://github.com/cameri/nostream/pull/1270) [`8ee4974`](https://github.com/cameri/nostream/commit/8ee49744ad992e83d1ae794e721432b7f38bac9d) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): bound the buyer invoice queue

  A slow wallet can no longer let a peer grow the queued kind-402 invoice promise
  chain without limit. The queue is capped at 100 events or 2 MiB; exceeding
  either closes the peering connection and reconnects. Pending events are
  discarded on reconnect and only one wallet call can remain in flight. The
  handshake barrier is a fixed sequence, so later invoices cannot postpone the
  live feed, and its waiter is released when the connection closes. Invoice
  dedupe and the seller's re-issued open invoice make the reconnect safe.

- [#1279](https://github.com/cameri/nostream/pull/1279) [`0d07f6b`](https://github.com/cameri/nostream/commit/0d07f6b439dcc85540781da7ff9c8d410a74f5b9) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(settings): keep the rest of a default array when one of its fields is set

  An array in `settings.yaml` replaces the default array as a whole. With a `settings.yaml` that has no `payments.feeSchedules.admission`, `nostream config set payments.feeSchedules.admission[0].enabled true` (also what the TUI and the admin dashboard write) saved `admission: [{ enabled: true }]`, so the admission fee lost its default `amount` and whitelists. Setting `limits.event.content[1].maxLength` saved `[null, { maxLength }]`, which no longer validated once the relay read it back, and is refused since the out-of-range index fix. `PATCH /admin/settings` and `nostream config set` now copy the effective array into `settings.yaml` before writing the field, so the other entries and fields keep their values.

- [#1279](https://github.com/cameri/nostream/pull/1279) [`6fffd86`](https://github.com/cameri/nostream/commit/6fffd861f67324d7afed4d2e74ce2a62286e1d54) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(settings): reject an out-of-range array index instead of filling the gap

  Setting a path such as `dvm.workers[2000000000]` through `PATCH /admin/settings` or `nostream config set` grew the array one element at a time up to that index, inside the request and before the value was validated. A single request could hold the settings lock and fill the heap for as long as that took. A path may now name an array index only up to `MAX_SETTINGS_PATH_INDEX` (10,000), checked with the other path checks before the settings are read. Inside the array, a write must target an index that already exists or append one element at the end. Anything else is refused: the admin API answers with a 400 and a validation issue on the path, and the CLI prints the error. Updating an existing index and appending with `array[<length>]` work as before.

## 3.17.0

### Minor Changes

- [#1199](https://github.com/cameri/nostream/pull/1199) [`cce55b6`](https://github.com/cameri/nostream/commit/cce55b6a06f83555f7fe287cecd041943be3bad6) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(nip43): publish the kind 13534 membership list

  With the new `nip43.publishMembershipList` setting (off by default) the relay publishes a replaceable kind 13534 event, signed by its own key, with the NIP-70 `-` tag and one `member` tag per admitted pubkey, and refreshes it after every successful join or leave, and when a member's request to vanish is accepted, so that pubkey is taken out of it. Joins and leaves that are rejected or change nothing do not refresh it. Nothing is published when `info.self` does not match the relay's signing pubkey, since NIP-43 requires that signer. The list makes every member's pubkey public to anyone who can read the relay, which is why the setting defaults to off. It is a convenience for clients, not the source of truth for who may publish, and it holds at most the first 10,000 members. Users who asked to vanish are left out. Admissions made another way, for example a paid admission, do not refresh it.

- [#1216](https://github.com/cameri/nostream/pull/1216) [`36ce4d5`](https://github.com/cameri/nostream/commit/36ce4d58507d84c835ce8d50be49e9d57ac1f5d6) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): show relationship state, terms and traffic split in admin

  The Peering console now shows each peer's relationship state and current terms,
  reconciliation and peer-request activity, and the existing budget and
  held-invoice panels in one place. Relationship state follows the same access
  window as the relay, so an ended period no longer appears active.

- [#1169](https://github.com/cameri/nostream/pull/1169) [`cbc9c1d`](https://github.com/cameri/nostream/commit/cbc9c1da68309f2b7214d4b0c78ab215a1e6843c) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): surface buyer invoices and budgets in the admin console

  Watches the peer's signed kind 402 invoice stream over the authenticated sync
  connection, pays through LNbits or NWC, and exposes held invoices with
  operator approve/reject actions, budget spend/remaining, and invoice counts.

- [#1167](https://github.com/cameri/nostream/pull/1167) [`be2aba4`](https://github.com/cameri/nostream/commit/be2aba440a06d42f030886bec6ce411c95b733b6) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): add the buyer invoice ledger and budget primitives

  Adds the storage and decoding foundation for buying peering: a
  `peering_invoices` ledger deduped by BOLT11 payment hash, per-peer/global
  `peering_budgets` counters, a narrow BOLT11 decoder, and the buyer settings
  contracts. Automatic payment and admin approval ship in the follow-up slices.

- [#1168](https://github.com/cameri/nostream/pull/1168) [`9c5917d`](https://github.com/cameri/nostream/commit/9c5917da350c17b6642008d4b609b8712d28be42) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): enforce buyer budgets before paying peer invoices

  Adds the buying-side policy: verify a peer invoice against its advertised
  NIP-11 term, dedupe on the payment hash, reserve per-peer and global budget
  counters atomically, pay through the configured wallet, and hold anything
  outside the envelope for operator approval.

- [#1233](https://github.com/cameri/nostream/pull/1233) [`7bbf889`](https://github.com/cameri/nostream/commit/7bbf889cb3cfea5a6cc46242afad9a4ba938acc5) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): add owner-attested peering requests

  Peers can present a one-time, owner-signed request over their authenticated
  NIP-42 connection. The receiving relay verifies the owner signature, the AUTH
  relay key, the requested scopes, the current terms snapshot and NIP-13
  proof-of-work, stores the accepted attestation, and returns a relay-signed
  acceptance. Operators choose `required`, `preferred` or `waived`; configured
  peers keep working without proof-of-work by default. `nostream peering request`
  produces and sends the request using an owner key supplied outside settings.
  Operational traffic never requires the owner's key.

### Patch Changes

- [#1234](https://github.com/cameri/nostream/pull/1234) [`bef8c4a`](https://github.com/cameri/nostream/commit/bef8c4a13eeb1d1819002cd00da0dd489f6eccbd) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(admin): record a logout in the audit history only when it ends a session

  `POST /admin/logout` is public, because it has to clear the session cookie whoever sends the request, and it wrote an `admin.logout` record to the audit history for every request, with or without a session. Anyone who could reach the admin routes could post to it repeatedly and fill the shared, size-limited audit history in Redis with logouts that never happened, pushing real administrator records out of it. The record is now written only by the logout that ends a session: a request with a valid session (as a cookie or a Bearer token) whose session had not been revoked yet. Revoking a session now tells the caller whether it was this call that did it, in one atomic step, so a copy of a token that was already logged out, or several logouts of the same session at once, write nothing more. Every such request still gets the cookie cleared and a 200.

- [#1231](https://github.com/cameri/nostream/pull/1231) [`593ad2d`](https://github.com/cameri/nostream/commit/593ad2d2a80b7bd3e23281ec10b9aa08d3f9301d) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(admin): the settings API cannot change the admin password hash through a parent path

  `PATCH /admin/settings` refused a change to `admin.passwordHash`, but it only looked at the path of the request. A request for the path `admin` with a new `admin` object, alone or inside a batch of changes, replaced the object and so wrote or removed `admin.passwordHash` without being refused. Anyone holding a valid admin session, or a copy of its token, could set a password hash they chose, or delete it, without knowing the current password, and the change outlived the session. The API now compares every write-protected value in the settings it is about to save with the stored ones and refuses the whole request when one differs (changed, added or removed), whichever path or batch caused it. Replacing the `admin` object with the same hash in it, and changing any other admin setting, still work.

- [#1200](https://github.com/cameri/nostream/pull/1200) [`49dd6f8`](https://github.com/cameri/nostream/commit/49dd6f8bd356c203f7f63413fba9a264de8d98e1) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(cli): do not shadow settings.json with the defaults

  `nostream start` and `nostream setup` copy the default settings to `.nostr/settings.yaml` when that file is missing. The relay reads `settings.yaml` first and falls back to the deprecated `settings.json` only when there is no yaml, so on a deployment that still had only a `settings.json` the copy replaced every override in it with the defaults: an admission policy such as `nip43.enabled`, payment settings and limits stopped applying, silently. The defaults are now copied only when neither file exists, so a `settings.json` keeps working until the admin console or `nostream config` writes a `settings.yaml`.

- [#1236](https://github.com/cameri/nostream/pull/1236) [`1ab0404`](https://github.com/cameri/nostream/commit/1ab0404d4680c257801cf069c155da93b1ab3efd) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(cli): keep the .env file private to its owner

  `nostream setup` and `nostream config env set` wrote `.env` with the default file mode, which under the usual umask makes it readable by every local account that can reach the project directory. The file holds `SECRET`, which signs the admin session tokens, and other credentials. The CLI now creates `.env` readable by its owner only (mode 0600), including when it starts from `.env.example`, and restricts an existing `.env` to the owner whenever it writes to it. An existing `.env` that setup does not need to change is left as it is. Where the permissions cannot be changed, for example on a file system without Unix permissions, the write still succeeds.

- [#1237](https://github.com/cameri/nostream/pull/1237) [`65d5455`](https://github.com/cameri/nostream/commit/65d5455a3921682c2971c0491fb941e457c739c4) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(cli): mask DB_URI and REDIS_URI in `nostream config env` output

  `nostream config env list` and `config env get` hide the value of secret keys unless `--show-secrets` is given, but they only recognised keys with SECRET, PASSWORD, API_KEY or PRIVATE_KEY in the name. `DB_URI` and `REDIS_URI` can carry a password (`postgresql://user:password@host/db`), so it was printed as it was. These two keys are now masked like the other secrets, and shown in full with `--show-secrets`.

- [#1239](https://github.com/cameri/nostream/pull/1239) [`baa1c81`](https://github.com/cameri/nostream/commit/baa1c81e5c46d15ef9e94768098c35ba3700f048) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(cli): show control characters in `nostream info` output as escapes

  `nostream info` printed the relay name, URL and other settings values as they are. These can be changed through the admin settings, so a value containing a newline or terminal escape sequence could add forged lines to the output or send commands to the operator's terminal, such as replacing the clipboard where the terminal allows it. The text output now shows control characters as visible escapes (for example `\x0a`). `nostream info --json` is unchanged.

- [#1160](https://github.com/cameri/nostream/pull/1160) [`1267cec`](https://github.com/cameri/nostream/commit/1267cec935fac56b325711f5de54ec201ed340a6) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(nip42): require auth to COUNT a filter that names no kinds when restricted reads are on

  With `nip42.restrictedReads` enabled, a COUNT filter that named a restricted kind (4, 1059, ...) had to be scoped to the client's own pubkeys, but a filter that named no kinds was not checked, and the count still included the restricted events. An unauthenticated client could count, for example, `{"#p": [pubkey]}` and learn how many private messages a pubkey had received. A COUNT filter without `kinds` is now treated like one that names a restricted kind, the same rule NIP-77 reconciliation already follows: it must be scoped with `authors` or `#p` to the authenticated client's own pubkeys. Relays that do not enable `nip42.restrictedReads` are not affected.

- [#1232](https://github.com/cameri/nostream/pull/1232) [`63bb7b5`](https://github.com/cameri/nostream/commit/63bb7b5da8f3bfca73d04ed3e092cd5ea7a92488) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(nip09): collect the ids of a deletion request in one pass

  `DeleteEventStrategy` built the list of event ids from the `e` tags of a kind-5 event with `[...eventIds, tag[1]]` inside a `reduce`, which copies everything collected so far for each tag. An event with several thousand `e` tags (a message can hold about 7,000) therefore blocked the worker for tens of milliseconds before a single id was looked up, and it did so on every such event. The ids are now collected in one pass, and an id that appears more than once is asked for once. Which events are deleted is unchanged.

- [#1269](https://github.com/cameri/nostream/pull/1269) [`616c16e`](https://github.com/cameri/nostream/commit/616c16e9d2d4d4fd03feb9540b23a43629a9ed89) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(import): collect the ids of a deletion request in one loop and cap them at 65,533

  The importer collected the ids a kind-5 deletion request names by copying the list for every `e` tag, so a request with 50,000 tags held the import for seconds, and one with more than 65,533 valid `e` tags overflowed PostgreSQL's bind parameters and ended the whole import. The ids are now collected in one loop, and a repeated id is asked for once. A request whose `e` tags name more than 65,533 distinct event ids, the most one delete statement can carry, is refused: nothing is deleted or stored, it counts as an error, and the import goes on. No request a v3 relay could have applied is over this limit. Peering sync, which writes through the same code, gets the faster collection but no cap; its frames are already limited to 2 MiB.

- [#1172](https://github.com/cameri/nostream/pull/1172) [`dddbcc0`](https://github.com/cameri/nostream/commit/dddbcc08d6ef008618baf6d8d8a8465fc5c3fb7c) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(nip05): a changed NIP-05 identifier does not inherit the earlier verification

  When an author published a kind-0 profile with a different `nip05` and the lookup failed with a transient error (a timeout, a 5xx), the new identifier and domain were saved with the previous identifier's `isVerified` and `lastVerifiedAt`. With NIP-05 mode `enabled` that treated the new domain as verified, so an author could keep publishing under a domain the relay's allow or block list now rejected, or under an identifier they had not proven, without ever passing a lookup. The earlier verification is now kept after a transient error only when the identifier and domain are the same (ignoring letter case); a changed identifier starts unverified until a lookup succeeds.

- [#1174](https://github.com/cameri/nostream/pull/1174) [`98d2359`](https://github.com/cameri/nostream/commit/98d23593fd6c14569b34f4e9727822949041358c) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(nip05): a replaced kind-0 profile no longer changes the author's NIP-05 verification

  A relay accepts an older kind-0 profile for an author who has already published a newer one (the replace is a no-op and the client is answered `duplicate:`), but the NIP-05 handling ran for it anyway. Anyone could take a public, validly signed older profile of an author, one without a `nip05` field or with another identifier, and publish it again to delete the author's current verification, or replace it with the older identifier, which with NIP-05 mode `enabled` blocked the author from publishing. The NIP-05 handling now runs only for a profile that is the author's current one (the later `created_at`, and the lower id on a tie, which is the one the replaceable upsert keeps). The stored profile is read the way the upsert sees it, so a current profile that subscriptions hide (a NIP-56 reported or a deleted one) still counts. If the check itself fails the profile is processed as before.

- [#1169](https://github.com/cameri/nostream/pull/1169) [`b5789fb`](https://github.com/cameri/nostream/commit/b5789fb3ebf873a02f8e7a57385c7d61dc005189) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): keep wallet payments recoverable and request invoices before the feed

  Subscribe to the seller's invoice stream before opening a paid feed, so a feed
  rejected until payment no longer closes the connection first. Wallet submits
  now report whether they settled; pending, unknown and ambiguous transport
  outcomes keep their reservation and stay `PAYING` for recovery, while outgoing
  LNbits expiry no longer counts as a failed payment. Each payment attempt owns
  its row, may only leave `PAYING` once, and serializes submission against
  recovery, so a stale lookup cannot release a charge that is still in flight.
  Renewal invoices are only offered inside the period-relative renewal window, so
  ordinary reconnects cannot buy extra periods.

- [#1261](https://github.com/cameri/nostream/pull/1261) [`42ed600`](https://github.com/cameri/nostream/commit/42ed600f7bad57911ea97a52053a54d48084c96f) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): retry serialization conflicts in invoice settlement

  A serializable peering settlement that loses a concurrent race now retries the
  whole confirmation transaction up to three times. Deterministic failures
  (missing peer, missing term snapshot) and underpayments are not retried.

- [#1248](https://github.com/cameri/nostream/pull/1248) [`14010af`](https://github.com/cameri/nostream/commit/14010afc398c1566cde47b5b305b476f343ab294) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): count failed invoice settlements and alert once

  A paid peering invoice whose settlement rolls back is now retried with a
  persisted attempt counter and last error. After
  `peering.settlementFailureThreshold` failures (default 5), one
  `peering.payment.failed` notification is enqueued for the operator, and the
  invoice stays in the retry set. Duplicate callbacks and underpayments are not
  counted.

- [#1260](https://github.com/cameri/nostream/pull/1260) [`55987d8`](https://github.com/cameri/nostream/commit/55987d86429a8faae43a170a53a3d0ee153dfcfb) Thanks [@Ferryx349](https://github.com/Ferryx349)! - docs(peering): explain the unconfirmed-settlement cursor

  The maintenance worker's retry offset can skip an invoice until a short page
  resets it. Document that this is a starvation guard, not an exact resume point,
  and that it delays a retry without losing it.

- [#1259](https://github.com/cameri/nostream/pull/1259) [`fb4a892`](https://github.com/cameri/nostream/commit/fb4a892cd458a178f2f39b9961bfd33b0ef405a1) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(peering): keep unconfirmed settlements in the retry set

  A processor report that downgrades a completed peering invoice with
  `confirmed_at` still null no longer overwrites the stored `COMPLETED` status.
  The invoice remains in the settlement retry set until the period is committed.

- [#1159](https://github.com/cameri/nostream/pull/1159) [`8f39038`](https://github.com/cameri/nostream/commit/8f390382ba19d48283ab58d46c4a3a8e2f68cfac) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(ops): retry a probe alert that could not be saved

  When a probe run changed status (ok to failed, or back to ok), the new status was stored first and the alert was written to the notification outbox afterwards. If the database was unavailable at that moment the alert was lost: the next run saw the same status and sent nothing, so an operator never heard about that outage or recovery. The status is now recorded only after the alert has been stored, and a short claim keeps two runs from sending the same alert, so a failed save is tried again by the next run that observes the same change.

- [#1271](https://github.com/cameri/nostream/pull/1271) [`f42a762`](https://github.com/cameri/nostream/commit/f42a762fddf4c43787a80ebaedfd55ecf0941651) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(subscriptions): stop an aborted REQ from stranding its database connection

  A REQ aborted before its query was running (a CLOSE, a closed socket or a rate-limit refusal that lands while the read waits for a pooled connection) destroyed knex's stream too early. Before knex held a connection the release threw the `__knexUid` TypeError the web worker logs as "Unable to acquire connection"; before pg had submitted the queued query the cursor close was a no-op, so pg ran it afterwards and the connection sat `active` in `ClientRead` for good. Each one cost a connection until the pool was full and every REQ on that worker hung. The read is now aborted through a wrapper that ends the subscription at once and closes the cursor only when that is safe, and a REQ aborted before its query starts no longer starts one.

- [`bbf014e`](https://github.com/cameri/nostream/commit/bbf014e4b356615fc10374b95a9f0614dd8af03f) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(admin): refuse pubkeys in the settings lists that cannot match an event

  The pubkey blacklist, the pubkey whitelist and the rate-limit bypass list (`limits.event.pubkey.blacklist`, `limits.event.pubkey.whitelist` and `limits.event.whitelists.pubkeys`) are compared with the pubkey of each event as they are written, and an event's pubkey is always 64 lowercase hex characters. The settings API saved any value in them, so a blacklist entry written in uppercase hex was stored and then never matched, and the pubkey it was meant to ban could still publish. Settings validation now rejects an entry that is not a 64-character lowercase hex pubkey, and says which entry, for the settings API, the CLI, backup restore and the validate endpoint. Pubkeys added through the moderation endpoints are already normalized and are not affected. A settings file that already holds an entry written another way is not rejected at startup, but the next settings change made through those paths is refused until the entry is fixed.

- [#1175](https://github.com/cameri/nostream/pull/1175) [`470d3f9`](https://github.com/cameri/nostream/commit/470d3f9a2de0ccecb79f3d8694243c70863113a9) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - docs: split the README into a landing page and reference guides

  The README had grown to 731 lines and carried a full payments walkthrough, an operations manual and a duplicate of the standalone setup steps. It is now 264 lines: what the relay is, the supported NIPs, requirements, the Docker quick start, and a table pointing at the guide for each task. The payments and operations material moved to `docs/PAYMENTS.md` and `docs/OPERATIONS.md` verbatim, and the standalone setup points at the development quick start in `CONTRIBUTING.md` instead of repeating it. `docs/SETUP.md` now links its payments pointer at the new file. The moved instructions were then checked against the code: the importer write semantics, the admission-fee sum, the knex fallback database name, the LNURL `/callback` convention, and the standalone database and Redis steps. `docker-compose.yml` now forwards `NWC_URL`, and `.env.example` names it correctly.

## 3.16.0

### Minor Changes

- [#1088](https://github.com/cameri/nostream/pull/1088) [`e1f92ad`](https://github.com/cameri/nostream/commit/e1f92adb9ebdfc3698ba7ce7826120448bdb6d9e) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): deliver paid peering invoices and gate peer feeds

  Configured peers can request their BOLT11 invoice as a signed `kind 402` event
  and pay it through Relay B's existing processor. Feed `REQ`, `COUNT` and NIP-77
  requests are refused with a payment-required reason until a paid period is
  active. Expired invoices are reissued after a cooldown, and a missed webhook is
  rechecked before access is denied.

- [#1087](https://github.com/cameri/nostream/pull/1087) [`1d5c473`](https://github.com/cameri/nostream/commit/1d5c473041dd9bfb985be3c9c8ba321aff42b429) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): add the paid peering billing ledger

- [#1089](https://github.com/cameri/nostream/pull/1089) [`15de73a`](https://github.com/cameri/nostream/commit/15de73a62191a50ae82f65e45871149f9ac3ae31) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): renew, lapse and expose paid peering access

  The billing worker now issues renewal invoices before a period ends, rechecks
  pending payments before lapsing a peer, closes live peer sockets on lapse, and
  keeps stored events and sync state for a later resume. `GET /admin/peering` and
  the dashboard show billing status, access end, the open invoice and the last
  processor error. NEG-MSG rechecks paid access so an open NIP-77 session cannot
  keep syncing after the paid period ends.

### Patch Changes

- [#1145](https://github.com/cameri/nostream/pull/1145) [`afb381f`](https://github.com/cameri/nostream/commit/afb381fd32be065ef5ada9a444706d4669594074) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(admin): revoke the session token at logout, not only its cookie

  `POST /admin/logout` deleted the browser cookie but the session token itself stayed valid until it expired (24 hours by default), because the token was only `<expiresAt>.<signature>` and nothing on the server recorded a logout. A copy of the token kept elsewhere (a `Bearer` client, a log, a proxy) could restore administrator access after sign-out. The token now carries a random session id under the same signature, logout records that id in Redis until the token would have expired, and every admin request checks it, so a logout on one worker ends the session on all of them and ends only that session. If Redis cannot be read the token is refused, and a logout that cannot record the id answers 500 (and still clears the cookie).

  Tokens issued before this change have no session id and are refused, so every administrator signs in once more after the upgrade.

- [#1091](https://github.com/cameri/nostream/pull/1091) [`6b3db4d`](https://github.com/cameri/nostream/commit/6b3db4dca34cf4bca1dc2a3beb9e6476f868f6a5) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(cli): reject a SECRET that cannot be saved to .env and read back unchanged

- [#1156](https://github.com/cameri/nostream/pull/1156) [`69197f7`](https://github.com/cameri/nostream/commit/69197f755acb094ba6dce8506cf3d919ed71b8d7) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(logging): do not write credential headers to debug logs

  Debug logging of incoming requests printed every header, so the admin session cookie, an `Authorization` bearer token, API keys and webhook signatures could be read from the logs and reused. The rate-limit middleware, the WebSocket connection log and the four payment callback controllers now log the headers with the value of every credential-bearing header replaced by `[redacted]`.

- [#1157](https://github.com/cameri/nostream/pull/1157) [`8e90d9e`](https://github.com/cameri/nostream/commit/8e90d9e7226c7ffed50896fd8ef6332fe7bceb59) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(settings): reload settings when either settings.yaml or settings.json changes

  A worker watched only the settings file whose extension existed when it started. The loader reads `settings.yaml` first and falls back to the deprecated `settings.json`, and the admin console and the CLI always write `settings.yaml`, so a worker that started from `settings.json` never reloaded after the yaml file was written. A change such as removing a pubkey from the NIP-98 admin allowlist stayed unseen by that worker until it restarted. The watcher now reloads on a change to either file.

- [#1118](https://github.com/cameri/nostream/pull/1118) [`5c4b4f0`](https://github.com/cameri/nostream/commit/5c4b4f0c246f4b83368afa63c67e65630936c7b5) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(admin): serialize every settings-file writer with the settings write lock

  The lock records its owner hostname and refreshes a heartbeat, so a relay in a
  container no longer steals a live CLI lock just because the host PID does not
  exist in its own PID namespace. On the same host the lock checks the owner's
  process start time, so a reused PID is reclaimed without ever evicting a slow
  writer, and async writers keep the lock until they settle.

## 3.15.3

### Patch Changes

- [#1130](https://github.com/cameri/nostream/pull/1130) [`ef017e5`](https://github.com/cameri/nostream/commit/ef017e5e34b5e4a4371c3aa9e77faef58d93a9fb) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump astro from 7.4.4 to 7.4.7

- [#1092](https://github.com/cameri/nostream/pull/1092) [`508d8c1`](https://github.com/cameri/nostream/commit/508d8c10bbb659bba7aaa5408a349af6937047f4) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(payments): a payment for a cheaper plan no longer downgrades a pubkey whose dearer plan is still running

## 3.15.2

### Patch Changes

- [#1072](https://github.com/cameri/nostream/pull/1072) [`81edd16`](https://github.com/cameri/nostream/commit/81edd16652a5472e25fa8c1627dc9b1fdbda57df) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - test(relay): add non-sequential socket test suite for connection and command races

  Adds deterministic real-socket test cases covering racing connection states:
  - Reconnect storm with immediate REQ on the open tick across multiple concurrent sockets
  - Pipelined commands in a single write buffer preserving arrival order
  - REQ immediately followed by CLOSE of the same subscription ID
  - EVENT sent on open tick
  - Binary-framed JSON commands
  - Socket resilience and valid command processing following malformed JSON

## 3.15.1

### Patch Changes

- [#1075](https://github.com/cameri/nostream/pull/1075) [`4b4b247`](https://github.com/cameri/nostream/commit/4b4b247f67a8f2a5ca2177254b960eb4620dcd5d) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - Admission now runs inside a serializable transaction. `admit_user()` opens with `PERFORM ASSERT_SERIALIZED()`, so calling it on the default read-committed connection raised `SN_NOT_SERIALIZABLE` and every NIP-43 join request failed. A caller that supplies its own client (the payments path) still runs inside the transaction it passes.

## 3.15.0

### Minor Changes

- [#1068](https://github.com/cameri/nostream/pull/1068) [`d6b98ab`](https://github.com/cameri/nostream/commit/d6b98ab845d3f2e4e819ca39fa676876e502f87e) Thanks [@aikido-autofix](https://github.com/apps/aikido-autofix)! - feat(web): set security headers on every web response

  The web app now sends `Strict-Transport-Security`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: SAMEORIGIN`, `Referrer-Policy`, `X-DNS-Prefetch-Control`, `X-Permitted-Cross-Domain-Policies` and the cross-origin isolation headers through Helmet.

  The app's own nonce-based `Content-Security-Policy` remains the single CSP on a response: Helmet's default policy is disabled, because a second CSP would intersect with the app's and block the nonce'd inline scripts the dashboard uses. Embedding the web UI in another origin is now refused by `X-Frame-Options`; the dashboard's own Grafana frame is unaffected.

### Patch Changes

- [#1067](https://github.com/cameri/nostream/pull/1067) [`0832ffd`](https://github.com/cameri/nostream/commit/0832ffdfea2f52d2b9558d6cd5c0dab8dd959136) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(payments): accept LNbits 1.x callback bodies

  LNbits 1.x sends the payment object as a JSON string inside the webhook body.
  The callback route now allows a top-level JSON string, the controller parses it
  before validation, and the body schema accepts and strips LNbits' extra payment
  fields while still requiring a valid `payment_hash`.

  Non-JSON string bodies still return `400 Malformed body`; the HMAC query check
  and the invoice lookup from LNbits remain unchanged.

## 3.14.0

### Minor Changes

- [#1059](https://github.com/cameri/nostream/pull/1059) [`dfcc967`](https://github.com/cameri/nostream/commit/dfcc967afff43be401164650de6b9112e1754aee) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): account for peer on-demand requests

  Records on-demand `REQ`, `COUNT`, and `NEG-OPEN` requests and the events served
  for each authenticated peer pubkey in Redis. The admin console's Peering table
  shows the request and event-served counts per peer, and the diagnostics export
  includes the same counters. Accounting is best-effort and never fails the
  request it describes.

## 3.13.0

### Minor Changes

- [#1053](https://github.com/cameri/nostream/pull/1053) [`e37b284`](https://github.com/cameri/nostream/commit/e37b284b9174968134e5fe3d7290e398b6781715) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): rate-limit on-demand requests from authenticated peers

  Authenticated peers can request events outside their standing feed with a
  normal `REQ`, `COUNT`, or ad-hoc `NEG-OPEN` session. Those requests continue to
  use peer subscription and NIP-77 limits instead of client limits, and are now
  bounded per peer pubkey by `limits.peer.request.rateLimits` (default 300
  requests/minute across `REQ`, `COUNT`, and `NEG-OPEN`).

  Refused `REQ`/`COUNT` calls receive `CLOSED` with a `rate-limited:` reason and
  retry hint; refused `NEG-OPEN` sessions receive `NEG-ERR`. The limiter fails
  closed when its store is unavailable, and unidentified clients are unaffected.
  Per-peer request/event accounting and admin-console visibility are left to the
  dedicated admin-console follow-up.

### Patch Changes

- [#1058](https://github.com/cameri/nostream/pull/1058) [`ba8691a`](https://github.com/cameri/nostream/commit/ba8691ac9232303ff7938406b6a48da989cc0504) Thanks [@avantikonde](https://github.com/avantikonde)! - fix(cli): reject placeholder secret inherited from env or prompt in setup ([#1018](https://github.com/cameri/nostream/issues/1018))

  Setup now rejects the default placeholder secret (`change_me_to_something_long_and_random`) when read from inherited environment variables or interactive prompt input, and validates the resolved secret before persisting to `.env`. If a placeholder is detected, setup automatically generates a fresh cryptographically secure 64-byte random hex secret.

## 3.12.1

### Patch Changes

- [#1045](https://github.com/cameri/nostream/pull/1045) [`ccb1c40`](https://github.com/cameri/nostream/commit/ccb1c40c0b2e370d248518d6de505bef2bf57191) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(relay): handle messages sent immediately after a WebSocket opens

  Attaches a temporary message listener before the awaited connection
  rate-limit check, pauses the socket during admission, and buffers early
  frames with bounded limits (64 messages / 1 MiB). Once admission succeeds the
  adapter is created, buffered frames are replayed in arrival order, and the
  socket resumes. Rate-limited connections are still terminated before any
  message is processed, and buffer overflow closes with code 1009 instead of
  silently dropping frames. Adds regression tests for early-message replay,
  rate-limited rejection, and overflow handling.

## 3.12.0

### Minor Changes

- [#1034](https://github.com/cameri/nostream/pull/1034) [`e410a75`](https://github.com/cameri/nostream/commit/e410a759cc126e01ce0b198c670d828807762448) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): treat authenticated peers as feeds, not clients

  Adds `limits.peer`, a separate limit set for connections that have proven a
  configured `peering.peers` pubkey with NIP-42 AUTH. Peer subscriptions use
  `limits.peer.subscription` instead of `limits.client.subscription`, and peer
  messages use `limits.peer.message` in a separate rate-limit bucket, so a
  full-feed subscription cannot trip the client EWMA limiter or the client
  `max_subscriptions` cap.

  Peers are eligible for full feeds by default: `maxLimit` is uncapped and the
  subscription caps are higher. An omitted peer REQ `limit` queries the full
  stored feed instead of the client 500-event default, and peer filter counts are
  not rejected by the protocol's former fixed ten-filter cap. Raw filter counts are
  still bounded before deduplication, and stored reads wait for the socket's
  send-flush callback so a slow peer cannot grow worker memory. Deleted and expired rows
  are excluded in SQL before the limit, so they cannot consume a page slot.

  A high but finite peer message rate keeps the credential from becoming an
  unbounded egress path. Unauthenticated or unconfigured connections keep the
  existing client limits exactly as before. The new limits are validated with the
  rest of the settings document and documented in `CONFIGURATION.md` and
  `docs/PEERING.md`.

- [#1043](https://github.com/cameri/nostream/pull/1043) [`7090cbb`](https://github.com/cameri/nostream/commit/7090cbb853d48361492448a8757cfae0ab7592ab) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): sync configured peers over NIP-77 and a live feed

  Adds an outbound peering-sync worker. For every enabled `peering.peers`
  entry it reads the peer's NIP-11 `peering.scopes`, authenticates with NIP-42
  using the relay's own keypair, reconciles each scope over NIP-77 negentropy,
  fetches only the missing ids, and keeps a live subscription for the same
  scopes. Periodic reconciliation and reconnect-and-resync close gaps the live
  feed can miss, and a new or restarted peer converges without a full dump.

  Fetched and live events are accepted only when they match the agreed scope,
  were requested by id, and pass id/signature verification. They are applied with
  the same kind rules as local writes (addressable `d`-tag keys, kind-5 deletes,
  kind-62 vanishes, ephemeral broadcast-only), and authors under an active vanish
  request are skipped. Live events are broadcast to local subscribers; backfill is
  not, so a full sync does not fan out a dump. Wide scopes are split by kind and
  time, overflowed fetch batches are retried in smaller pieces, live re-checks use
  the scope bounds rather than the subscription overlap, and fetch/live buffers are
  bounded by count and bytes. Per-peer sync state (status, last reconciliation,
  lag, missing count) is heartbeat-refreshed during long reconciliations, recorded
  in Redis, exposed at `GET /admin/peering`, shown in the admin console's
  Operations view, and included in diagnostics exports.

## 3.11.0

### Minor Changes

- [#1030](https://github.com/cameri/nostream/pull/1030) [`9b585db`](https://github.com/cameri/nostream/commit/9b585db93796b4149d3932487686a46a597b7643) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): authenticate peer relays with NIP-42 using the relay keypair

  Adds the peering identity layer: a configured `peering.peers` trust list keyed
  by relay pubkey (hex or `npub`), outbound NIP-42 AUTH signed with the relay's own
  keypair, and inbound recognition of a verified peer pubkey on the connection
  state. Peer status is tied to the NIP-42 session, so it expires or clears with
  the socket; a valid AUTH from an unconfigured pubkey stays an ordinary client.

  `peering.peers[].relayUrl` is the outbound address only — identity is always the
  verified pubkey, never the URL. Relay key storage and the AUTH exchange are
  documented in `docs/PEERING.md`, and the new fields are validated with the rest
  of the settings document.

### Patch Changes

- [#1024](https://github.com/cameri/nostream/pull/1024) [`eb304b8`](https://github.com/cameri/nostream/commit/eb304b80c9cb997634509df8ef8155fe8ef619dd) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(deps): bump knex to 3.2.9 for the search_path SQL injection (AIKIDO-2026-10469)

  knex 0.0.1–3.2.8 interpolates values passed to `searchPath` for the Postgres
  dialect into generated SQL without validating or escaping them, so a value an
  attacker can influence becomes an injected identifier. 3.2.9 escapes the double
  quotes ([#6411](https://github.com/cameri/nostream/issues/6411)); this repository declares `knex` 2.4.2 on both the default branch
  and `rewrite/main`.

  nostream never sets `searchPath` — `grep -rn "search_path" src/` finds nothing —
  so the reachable path is not exercised today, and the bump is taken to remove a
  vulnerable dependency from the image, not to close a reachable hole.

  knex 3.0.0 drops Node < 16, which the repo already requires (>=24.14.1), and 3.2.0
  tightens `RawBinding`. The one compile error that surfaced,
  `src/scripts/benchmark-queries.ts` passing `bindings as readonly unknown[]` to
  `db.raw()`, is fixed by dropping the assertion: `toSQL().bindings` is already the
  accepted type. The emitted JavaScript is byte-identical with and without the
  assertion.

## 3.10.2

### Patch Changes

- [#986](https://github.com/cameri/nostream/pull/986) [`3696f3e`](https://github.com/cameri/nostream/commit/3696f3e418063418e027cd2a5756dfe19fe8ad58) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(admin): Greptile follow-ups for moderation limits and activity stats

  Moderation limit PATCH and ban/unban actions could interleave read–update–save across workers and drop updates. Those paths now run under an async settings write lock that yields while waiting and reclaims stale locks without deleting a fresh holder’s file. Activity stats windows filter on `first_seen` (when the relay first saw the event), not `event_created_at`, with partial indexes on live rows for those queries. IPv6 addresses on the rate-limit bypass list are normalized the same way as connection IPs so bypass rules cannot be skipped by formatting, including when removing entries stored in another spelling. PATCH rejects kind ranges with `start` greater than `end`. PATCH and moderation actions return the normalized limits read back from settings after save.

## 3.10.1

### Patch Changes

- [#1011](https://github.com/cameri/nostream/pull/1011) [`fd7679b`](https://github.com/cameri/nostream/commit/fd7679bed7ba2b10f5148f50ece415e869814475) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(rate-limit): send the backoff the strategy actually means, name an outage as an error, and bucket messages by type

  Three defects on one wire path, from the spike in [#1004](https://github.com/cameri/nostream/issues/1004).

  **The EWMA backoff was a half-life, sent as a delay.** `RateLimit.period` is the decay half-life under `ewma`, so the time until a limit lifts is `period · log2(R_new / rate)`, not `period`. With `rate: 6, period: 60000`, a client four times over the limit was told to wait 60 s and needed 120 s. The Lua script now returns its score instead of a yes/no, and the limiter returns `period · log2(score / rate)`. It was only accidentally safe before: the hash carried a TTL of exactly `period`, so a quiet client's state expired anyway — an unstated coupling that would break the moment anyone lengthened the TTL to keep state warm.

  **A limiter outage was announced as `rate-limited`.** A failing backend made every connected client back off for a fault on this side. It now answers `error: rate limiter unavailable` and still rejects the event; fail-closed behaviour is unchanged.

  **The message bucket ignored the message type.** One bucket per client meant a `REQ` could be refused because its `EVENT`s had filled it — the wrong message throttled, and the wrong one told to back off. The bucket key now carries the type, read from a bounded prefix of the frame because the limiter runs before validation.

  `IRateLimiter.hit` returns `IRateLimiterResult` (`limited`, plus `retryAfterMs` when the strategy can estimate one) so each strategy answers in its own terms; a caller with no estimate keeps sending the period.

- [#1012](https://github.com/cameri/nostream/pull/1012) [`d8095de`](https://github.com/cameri/nostream/commit/d8095de9bdf8f5174c62cc2f1372472731e286ae) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(startup): print the banner as text, and let `LOG_FORMAT=json` opt out of it

  `docker compose logs nostream` showed the logo as a single log record with the newlines escaped. The banner and its centred facts now go to stdout as text.

  A pipeline that requires every line to parse sets `LOG_FORMAT=json`: the logo is then replaced by one `relay starting` record carrying the same facts as fields (`version`, `supportedNips`, `payments`, `eventStore`, `clientWorkers`, …). Any other value keeps the banner, which is what a person reading the logs wants.

## 3.10.0

### Minor Changes

- [#922](https://github.com/cameri/nostream/pull/922) [`fcb33de`](https://github.com/cameri/nostream/commit/fcb33de228c9d53fd0a2dcae412996563ca1ed99) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(payments): add per-plan event rate limits and retention

### Patch Changes

- [#1009](https://github.com/cameri/nostream/pull/1009) [`ad8c5c4`](https://github.com/cameri/nostream/commit/ad8c5c4b9d2e6df34704741465d2505d811fe7b7) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - build: pin the node base image in every file that names one

  `Dockerfile` pinned `node:24.22.1-alpine` by digest, but `Dockerfile.railwayapp`, `Dockerfile.test`, `docker-compose.yml` and `test/integration/docker-compose.yml` still said `node:24-alpine`. The relay image, the CI image, the Railway image and both migration containers could each start from a different base, and a floating tag moves under a release — so the same commit built twice could run different node code without a change saying so.

  All five now carry the same tag and digest, and a unit test holds them there: it fails if any reference loses its digest, and it fails if two different references appear.

- [#1010](https://github.com/cameri/nostream/pull/1010) [`fa54cb0`](https://github.com/cameri/nostream/commit/fa54cb074beda6af556c93c25a7f77f569dc82dd) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(settings): state that rate-limit periods are milliseconds and reject a period that is not one

  Every shipped limit counts in milliseconds — `1000`, `60000`, `900000`, `3600000` — but nothing said so. `RateLimit.period` is a bare `number`, so an operator writing `period: 60` for a minute got a 60 ms window — and because `rate` is hits per window, that is a limit a thousand times **looser** than intended, honoured without complaint, and caught by nothing.

  The unit is now stated on `RateLimit` and on every `rateLimits` block in `resources/default-settings.yaml`, and `validateRateLimitPeriods` rejects what cannot be a count of milliseconds: a fraction, a string, a non-number, or anything below one millisecond. A whole number is not enough to tell 60 from 60000, which is why the unit is documented where it is set.

## 3.9.0

### Minor Changes

- [#999](https://github.com/cameri/nostream/pull/999) [`469f1b1`](https://github.com/cameri/nostream/commit/469f1b17851c1e8be1836c3e49b0d248ca5df306) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(peering): advertise peering terms and scopes in NIP-11

  The relay information document now carries a `peering` section built from the new
  `peering` settings block. It advertises whether peering is offered, the feeds
  available as `kinds` scopes with an absolute `since`/`until` range or a rolling
  `windowSeconds`, terms in the existing NIP-11 fee-object shape (`amount`, `unit`,
  `period`) where an empty `terms` list means settlement-free, a peer `contact` or
  WebSocket `endpoint`, and `min_pow_difficulty` — the NIP-13 work a peering request
  must carry, `0` meaning none.

  Disabled peering publishes only `{ "enabled": false }`, so half-configured terms are
  never read as an accepted peer: this is the discovery surface other relays read
  before connecting, not a peer-acceptance path. Settings validation rejects invalid
  scopes, terms, time ranges, endpoints and proof-of-work bounds with a clear path, and
  all `peering.*` fields are documented in `CONFIGURATION.md` with an example document.

  Closes [#932](https://github.com/cameri/nostream/issues/932).

- [#926](https://github.com/cameri/nostream/pull/926) [`2819e30`](https://github.com/cameri/nostream/commit/2819e3044aef89298955c4aef6272a1c7132ff09) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(payments): let clients see their subscription tier

### Patch Changes

- [#972](https://github.com/cameri/nostream/pull/972) [`a46ae06`](https://github.com/cameri/nostream/commit/a46ae06afc508735eac23f7a8eb4b7f7fbfb400e) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(compose): keep dynamic container addresses off the static ones

  `docker-compose.yml` pins `nostream`, `nostream-db` and `nostream-cache` to `10.10.10.2`–`.4`, but dynamic allocation drew from the bottom of the same `/24`. The observability stack has no dependency that orders it after `nostream`, so `otel-collector` could be given `.2` and `nostream` then failed to start with `Address already in use` — most reliably after a host reboot, when the daemon starts containers in arbitrary order.

  Dynamic allocation is now confined to `10.10.10.128/26`. The subnet and gateway are unchanged, so `10.10.10.1` stays the trusted proxy, and the overlay pins (`.5`, `.252`, `.253`) stay outside the pool.

- [#1005](https://github.com/cameri/nostream/pull/1005) [`b185f35`](https://github.com/cameri/nostream/commit/b185f35cd4de4ba20f60ac0b2dc5876e6c710343) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - ci(deploy): retry the website deploy on a transient Cloudflare failure

  Run 40103130697 failed at `Deploy the preview worker` with Cloudflare API error
  `code: 10013` after a build that had already succeeded, and the next push deployed
  the same commit successfully — a transient upstream failure, not a defect in the
  site or the workflow.

  Both website deploys now run through `.github/scripts/deploy-with-retry.sh`, which
  wraps the deploy step (not the build) in three attempts with a 10 s then 30 s
  backoff, a per-attempt timeout, and a step-level `timeout-minutes`. It retries only
  `code: 10013`, an HTTP 5xx, a connection reset and an expired attempt timeout; an
  authentication failure, a missing environment or a wrangler validation error still
  fails on the first attempt. Every retry emits a `::warning::` naming the attempt and
  the reason, so the flake rate stays visible instead of disappearing behind a
  passing job.

- [#1000](https://github.com/cameri/nostream/pull/1000) [`dff00ba`](https://github.com/cameri/nostream/commit/dff00baca20dba191858abc1de50b69a743063e7) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - Add canonical first-party production relay setup guide at `/docs/setup` and replace outdated third-party guides in `README.md`.

- [#1003](https://github.com/cameri/nostream/pull/1003) [`80b0a9e`](https://github.com/cameri/nostream/commit/80b0a9e52412ce4f554065fe5a6c6fac62af99b6) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - test(redis): prove the relay keeps publishing after the cache loses its scripts

  Nothing is shipped in this change — it is coverage for [#1002](https://github.com/cameri/nostream/issues/1002). The relay issues `EVALSHA`, and Lua scripts live in the cache's memory, so a Redis restart leaves every script call answering `NOSCRIPT`. The adapter's retry for that was added in [#920](https://github.com/cameri/nostream/issues/920) and had only a stubbed unit test: `evalSha` was mocked, which cannot catch a retry that stops working through the workers that actually call it.

  The new integration scenario publishes, runs `SCRIPT FLUSH` against the same Redis, then publishes twice more. `SCRIPT FLUSH` is the whole of a restart as far as the relay can tell, and it is deterministic — no container to restart and no reconnect to wait for. The scenario configures a message rate limit on purpose, because both limiters return early on an empty list and a scenario without one would pass whether or not the fallback existed.

## 3.8.0

### Minor Changes

- [#941](https://github.com/cameri/nostream/pull/941) [`42ed39e`](https://github.com/cameri/nostream/commit/42ed39edf61ef6e8091e2fa32cad8e76823bb67d) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): moderation tools for pubkey, kind, and IP limits (closes [#634](https://github.com/cameri/nostream/issues/634))

  Adds admin API and console view to read and update event pubkey/kind lists, rate-limit bypass lists, quick ban/unban actions, and activity stats for top publishers, client IPs, and rate-limit hits.

### Patch Changes

- [#968](https://github.com/cameri/nostream/pull/968) [`98bd234`](https://github.com/cameri/nostream/commit/98bd2340af5bfd79deaa83bcd3a145550e269343) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - chore(deps): build and test on Node 24.22.1, which patches the Brotli decoder

  CVE-2026-111497 is an out-of-bounds write in every Brotli decoder up to 1.2.0,
  reachable by anything that decodes a `br` stream. Node bundles its own decoder,
  so the fix is the Node release: 24.22.1 on the 24 line. `.nvmrc` and both
  Dockerfile stages move from floating `node:24-alpine` to a pinned
  `node:24.22.1-alpine`.

- [#945](https://github.com/cameri/nostream/pull/945) [`062ee00`](https://github.com/cameri/nostream/commit/062ee007d150b7c4d0daff5032be3ad71de7773e) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - Namespace EWMA rate-limiter keys so they cannot collide with sliding-window keys

  The two strategies store different Redis types under the same key name: a sliding
  window keeps a sorted set, EWMA keeps a hash. A cache volume carried over from 2.x,
  or an operator switching `limits.rateLimiter.strategy`, therefore left EWMA reading a
  sorted set as a hash — a `WRONGTYPE` error on every connection and message until the
  old key expired. EWMA now writes under an `ewma:` prefix, which also keeps both
  strategies' windows intact if the strategy is switched back.

- [#965](https://github.com/cameri/nostream/pull/965) [`ee65257`](https://github.com/cameri/nostream/commit/ee652577236a2a2da6499f3a58f98e0ed3e581c4) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(ci): publish legal image tags and keep `latest` off prereleases

  A changesets relay release is tagged `nostream@3.7.0`, and `@` is not legal in a
  Docker tag, so the `type=ref,event=tag` rule handed buildx a tag it refused: the
  first live run of the Release workflow failed with `invalid tag ...: invalid
reference format` and published no image for the release ([#964](https://github.com/cameri/nostream/issues/964)).

  The tags are now computed by a shell step, so every tag is a value this
  repository chose and can check: the bare version, `vX.Y.Z` as well beside it for
  a legacy tag, and `latest` only when the release is not a prerelease. Each tag is
  validated against Docker's grammar before the build, so an illegal one fails by
  name at that step instead of at buildx.

  `docs/CI-MIGRATION.md`, `docs/DEPLOYMENT.md` and `docs/DEPLOY-RUNBOOK.md` no
  longer promise `nostream@X.Y.Z` as a pinnable image tag, and the runbook now
  names the receiver change that subscribing to `release` events depends on.

- [#969](https://github.com/cameri/nostream/pull/969) [`8ea15fc`](https://github.com/cameri/nostream/commit/8ea15fce0f65916d6c9c1956eb2a3a77eb121a2b) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(website): add the relay peering launch film and home-page section

- [#967](https://github.com/cameri/nostream/pull/967) [`9c736c8`](https://github.com/cameri/nostream/commit/9c736c83d7ea116cd9492c619c7a2f7a156c20ba) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - ci(release): allow the image build to be dispatched for an existing tag

  A published release is immutable, so when the image build fails while publishing
  it, the release cannot be re-published to retry: GitHub refuses the round trip
  with `immutable cannot be changed when release is immutable`. That left [#964](https://github.com/cameri/nostream/issues/964)'s
  release with no image and no way to build one.

  `release.yml` now accepts `workflow_dispatch` with a `tag` input, and refuses a
  tag that is not a relay release, since the event carries no tag of its own. With
  no release flags present the prerelease is read from the version, so a dispatch
  of `nostream@3.8.0-rc.1` still leaves `latest` where it is.

## 3.7.0

### Minor Changes

- [#895](https://github.com/cameri/nostream/pull/895) [`a52cbfd`](https://github.com/cameri/nostream/commit/a52cbfd3149b68327f046ecc78e485746ba5cd58) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Add admin Operations area with mirror and worker heartbeats, NIP-05 verification ops, storage counts, and dashboard view.

- [#920](https://github.com/cameri/nostream/pull/920) [`abd4a1b`](https://github.com/cameri/nostream/commit/abd4a1bf96698b8f829d1d1a3bb86ecc1f405f4d) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Add admin trust and automation: Redis-backed audit log API and UI, signed HTTP webhooks for probe/mirror/SSL events, OpenTelemetry probe and mirror metrics, and redacted diagnostics export.

- [#849](https://github.com/cameri/nostream/pull/849) [`7e504e1`](https://github.com/cameri/nostream/commit/7e504e1a377822d7cfbb199f143b088c8d9db776) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(payments): add the subscription data model and plan settings

- [#909](https://github.com/cameri/nostream/pull/909) [`7b4f627`](https://github.com/cameri/nostream/commit/7b4f6278a1ee500088c9e7b06d4a5af968eec227) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(payments): add the subscription lifecycle, renewal invoices and plan-based write access

- [#924](https://github.com/cameri/nostream/pull/924) [`e417437`](https://github.com/cameri/nostream/commit/e41743788e603b3b549dd80ca381f671690679d6) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - chore: sunset the StaticMirroringWorker

  The static mirroring worker is removed, together with the `mirroring.static` settings and the mirror health table and `/admin/ops/mirrors` route of the admin console. A `mirroring.static` that is still configured is ignored and logs a warning at start-up. To sync events with another relay, use NIP-77 (Negentropy), for example with `strfry sync`.

### Patch Changes

- [#943](https://github.com/cameri/nostream/pull/943) [`17157d5`](https://github.com/cameri/nostream/commit/17157d54513ba0424ccae512b5fdd7eb02bafdc5) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(payments): parse the ISO 8601 `time`/`expiry` returned by LNbits >= 1.0 so paid admissions are confirmed and expired invoices are retired

- [#944](https://github.com/cameri/nostream/pull/944) [`82124b0`](https://github.com/cameri/nostream/commit/82124b02180b3c722e217ed39eb71c324ddec1a9) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(ci): stop building and pushing container images outside a release

  Remove the container publish job from checks.yml so pushes to main no longer publish
  images to GHCR. Container image builds and pushes are now restricted exclusively to
  release.yml on published releases. Update deployment documentation and reference compose
  stacks to target the released image tag (:latest) instead of :main.

## 3.6.2

### Patch Changes

- [#892](https://github.com/cameri/nostream/pull/892) [`ff53a73`](https://github.com/cameri/nostream/commit/ff53a7384974b405bc2ec7b00075702be3482603) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Fix the operator notifications target type dropdown so the select chevron renders once on the right instead of tiling across the field when `console-input` and `form-select` share the same control.

## 3.6.1

### Patch Changes

- [#875](https://github.com/cameri/nostream/pull/875) [`59c5ebf`](https://github.com/cameri/nostream/commit/59c5ebfcf1aaf81b4235d59e0724c27d2a98fa14) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Restyle the admin console to match nostream.dev (dark black-and-pink theme, login spark field) and fix Grafana solo-panel embed URLs so in-dashboard charts load reliably.

## 3.6.0

### Minor Changes

- [#814](https://github.com/cameri/nostream/pull/814) [`d11faf4`](https://github.com/cameri/nostream/commit/d11faf4a077f7871cb4548dc84e758c5df07e752) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Add bounded NIP-66 probe history API and Network Health dashboard timeline

## 3.5.1

### Patch Changes

- [#838](https://github.com/cameri/nostream/pull/838) [`50ffe33`](https://github.com/cameri/nostream/commit/50ffe335780b8144350bd91fbf455e3b911ba808) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(deps): resolve open dependabot security alerts

  Bumps axios to ^1.20.0, stream-json to ^3.7.0 (with the v3 ESM import-shape fix in the event import service) and js-yaml to 4.3.2, and adds pnpm overrides forcing proxy-addr >= 2.0.8, fast-uri >= 3.1.7, brace-expansion >= 1.1.21 <2 / >= 2.1.7 <3 and js-yaml 3.x >= 3.15.2 <4. The hero-animation package stubs its unfixable transitive ip <= 2.0.1 (werift chain, unused at runtime) with @stdlib/utils-noop.

## 3.5.0

### Minor Changes

- [#823](https://github.com/cameri/nostream/pull/823) [`82287d4`](https://github.com/cameri/nostream/commit/82287d41bc7228ee0d68961ce535b5e9b52570d4) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(website): add Astro marketing site with landing film, docs, changelog and community pages

  Adds `website/site` (nostream.dev) and updates the landing hero animation to sync NIP count and branding from the repo. Docs, changelog, version label and NIP list are read from the repository at build time.

- [#830](https://github.com/cameri/nostream/pull/830) [`f0bcdcc`](https://github.com/cameri/nostream/commit/f0bcdcc4f53a7fdf5d71ec3013038dce1a779188) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(nip77): advertise NIP-77 in NIP-11 supported_nips while it is active and expose its settings in the admin console

- [#818](https://github.com/cameri/nostream/pull/818) [`7409006`](https://github.com/cameri/nostream/commit/7409006e612cbe209517aa24992af6439cc66d5c) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(nip77): serve NEG-OPEN, NEG-MSG and NEG-CLOSE negentropy sync for the PostgreSQL event store

## 3.4.1

### Patch Changes

- [#825](https://github.com/cameri/nostream/pull/825) [`48fe9c4`](https://github.com/cameri/nostream/commit/48fe9c46489fb500699675c073a8638da28dfd71) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix(settings): validate `info.relay_url` is a usable absolute URL

  `validateSettings()` now rejects a `relay_url` that is not a valid absolute URL, parses with an empty host (scheme-only strings like `localhost:8008`), or uses a protocol other than `ws`/`wss`/`http`/`https`. Previously an invalid value started cleanly and then broke every HTTP request with `500 TypeError: Invalid URL`, including the Admin Console, leaving the bad setting fixable only by editing the file by hand. Found in [#824](https://github.com/cameri/nostream/issues/824).

## 3.4.0

### Minor Changes

- [#821](https://github.com/cameri/nostream/pull/821) [`36d2a30`](https://github.com/cameri/nostream/commit/36d2a3037e7c765d67582172ff81d7905491f49b) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(nip-01): send the `rate-limited` backoff hint on CLOSED

  When the per-IP message rate limit trips on a `REQ` or `COUNT`, the relay now replies `["CLOSED", <id>, "rate-limited: slow down", "<ms>"]` with the tripped window's period as the backoff, instead of a `NOTICE`. Other message types keep the existing `NOTICE`.

- [#768](https://github.com/cameri/nostream/pull/768) [`8a5600b`](https://github.com/cameri/nostream/commit/8a5600b99a2595b6114816f94c8b80ef9ff49c06) Thanks [@Ferryx349](https://github.com/Ferryx349)! - docs(deploy): add deploy runbook and single-relay recreate script

- [#809](https://github.com/cameri/nostream/pull/809) [`4cf419f`](https://github.com/cameri/nostream/commit/4cf419f9df660f2fb26047ebc3ecf0e29e73fc31) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(nip77): add negentropy set-reconciliation core and a sorted event id query

### Patch Changes

- [#810](https://github.com/cameri/nostream/pull/810) [`0133088`](https://github.com/cameri/nostream/commit/013308804d675d5c05935ee67c986c3906081746) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - docs(readme): document Marmot Protocol MIP support

- [#813](https://github.com/cameri/nostream/pull/813) [`c81407d`](https://github.com/cameri/nostream/commit/c81407db3200ed84d9bfdb764916dbc4016d5ee0) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Reject settings where any rateLimits[].period is not greater than 0

- [#812](https://github.com/cameri/nostream/pull/812) [`7e44de1`](https://github.com/cameri/nostream/commit/7e44de1ad7d1f46ecdcd86dd48899d0745f68b39) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - feat(website): add the nostream 3.3.0 release film

## 3.3.0

### Minor Changes

- [#806](https://github.com/cameri/nostream/pull/806) [`0304b8a`](https://github.com/cameri/nostream/commit/0304b8a55a1e9d6f481432155046f20902499f0d) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(storage): add an `eventStore.backend` setting and build every event repository through one factory

  Defaults to `postgres`, the only backend for now. The backend is read once at startup and passed to every worker.

- [#799](https://github.com/cameri/nostream/pull/799) [`75d2a91`](https://github.com/cameri/nostream/commit/75d2a914c94270ddc155eb51baf4f816867a0fb8) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): add NIP-11 vs probe mismatch warnings on Network Health

  Closes [#798](https://github.com/cameri/nostream/issues/798)

- [#807](https://github.com/cameri/nostream/pull/807) [`f7d4b76`](https://github.com/cameri/nostream/commit/f7d4b76befbf7dc2bfef84a0f6390c9c2e23498e) Thanks [@Ferryx349](https://github.com/Ferryx349)! - NIP-01: include an optional backoff (ms) as the fifth element of `rate-limited` OK messages

- [#796](https://github.com/cameri/nostream/pull/796) [`e861beb`](https://github.com/cameri/nostream/commit/e861bebe691b396861e78fa10af1cee2ca0ec205) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(nip66): add read/write RTT probes, NIP-42 detection, mirror targets, and enriched kind 30166 tags

  Extends the relay monitor with WebSocket read/write probes, optional NIP-42 auth detection, probing of `mirroring.static[]` peers, and richer NIP-66 discovery and monitor announcement events.

  Closes [#794](https://github.com/cameri/nostream/issues/794)

## 3.2.0

### Minor Changes

- [#777](https://github.com/cameri/nostream/pull/777) [`3ea816c`](https://github.com/cameri/nostream/commit/3ea816cce773892f064401ae5d0097ade1bda12e) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(deploy): add HAProxy blue/green compose stack

  Two relays behind HAProxy with `/readyz` health checks and `option redispatch`, plus a rolling recreate script that replaces one relay at a time for zero-downtime image updates. Optional Redis stream fan-out (`RELAY_BROADCAST_FANOUT`) lets both relays share live WebSocket broadcasts while workers keep using cluster `process.send`.

- [#788](https://github.com/cameri/nostream/pull/788) [`ce368e8`](https://github.com/cameri/nostream/commit/ce368e811d634c0fbe1d02de038ffc317ee20841) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat: execute hide action for actionable NIP-56 reports

  Adds `nip56.hideActionableReports` (default `false`): when true, events matching an `actionable`
  report (a trusted-moderator report against a valid target) are excluded from REQ/COUNT results. A
  pubkey-targeted report hides every event from that pubkey; an event-targeted report hides just that
  event. Requires `nip56.enabled` to have any effect. Previously an actionable report was only ever
  recorded, never acted on.

### Patch Changes

- [#740](https://github.com/cameri/nostream/pull/740) [`b68919d`](https://github.com/cameri/nostream/commit/b68919dd9edeed2d458b4288ad091bd80d17934f) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(cli): stop `nostream info` and `nostream invite create` from hanging indefinitely when the database is unreachable

- [#792](https://github.com/cameri/nostream/pull/792) [`29dbed8`](https://github.com/cameri/nostream/commit/29dbed86389887135e9105627a6d6b86de11706e) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - fix: match filters with several tag names and apply limit per filter

## 3.1.0

### Minor Changes

- [#756](https://github.com/cameri/nostream/pull/756) [`570a7cc`](https://github.com/cameri/nostream/commit/570a7ccd0f1d2fd3e6d98d2dba1542d49db455bf) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat: add relay-load-aware adaptive PoW difficulty (NIP-13)

  Adds `limits.event.pow` settings that scale the required proof-of-work difficulty between a
  configured floor and ceiling based on the observed event rate, in place of the existing static
  `eventId.minLeadingZeroBits` value (the static `pubkey.minLeadingZeroBits` check is unaffected and
  still enforced independently). The event rate is tracked per worker process with the same EWMA
  shape already used by the relay's rate limiter. Disabled by default
  (`limits.event.pow.enabled: false`), so existing static PoW configuration is unaffected unless
  explicitly opted in.

- [#641](https://github.com/cameri/nostream/pull/641) [`837540b`](https://github.com/cameri/nostream/commit/837540b1c5e557fd987fdb10af8a99bab953bdc6) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat: add disabled-by-default admin API with password auth, session, and health endpoints

- [#666](https://github.com/cameri/nostream/pull/666) [`44f3bb4`](https://github.com/cameri/nostream/commit/44f3bb4a48d917ca3302ef464f32c52d17b1897e) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat: add admin observability dashboard with Grafana embed and provisioned metrics panels

- [#653](https://github.com/cameri/nostream/pull/653) [`8ab4825`](https://github.com/cameri/nostream/commit/8ab482559fad7b50518984f4159af5b4071de547) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat: add OpenTelemetry metrics bootstrap with OTLP export for Prometheus

- [#661](https://github.com/cameri/nostream/pull/661) [`237b1a4`](https://github.com/cameri/nostream/commit/237b1a4275fde23f842f6a2841218351f3964b60) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat: instrument event and websocket handlers with OpenTelemetry metrics

- [#662](https://github.com/cameri/nostream/pull/662) [`36d95cc`](https://github.com/cameri/nostream/commit/36d95ccd0ec21c1c33e4c75a72c4367756c1ce74) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat: add Prometheus-backed admin metrics SSE endpoint

- [#753](https://github.com/cameri/nostream/pull/753) [`7c2875e`](https://github.com/cameri/nostream/commit/7c2875ed3350343b8bca14a219418a2871cda6fb) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): add GET /admin/network-health endpoint

- [#764](https://github.com/cameri/nostream/pull/764) [`ff43cd3`](https://github.com/cameri/nostream/commit/ff43cd3c72a4db5b970d07232cbfb2ed6536b0c3) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): add Network Health panel to observability dashboard

  Adds a dashboard section that renders the latest NIP-66 probe snapshot with per-target DNS, TLS, WebSocket RTT, and NIP-11 status.

- [#784](https://github.com/cameri/nostream/pull/784) [`c6c4c4f`](https://github.com/cameri/nostream/commit/c6c4c4f64d8b6138f747a64811673850b3aca927) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): add GET/PATCH /admin/notifications API for operator alert config

  Closes [#760](https://github.com/cameri/nostream/issues/760).

- [#787](https://github.com/cameri/nostream/pull/787) [`de7c9df`](https://github.com/cameri/nostream/commit/de7c9df8a68d0f9ef87ecbd68ef868dad0f8c868) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): add notifications console page for operator alerts

  Adds a Notifications view to the admin dashboard for configuring targets and
  event toggles, testing delivery, and browsing the delivery log via the admin API.

  Closes [#761](https://github.com/cameri/nostream/issues/761)

- [#690](https://github.com/cameri/nostream/pull/690) [`f70adf2`](https://github.com/cameri/nostream/commit/f70adf26eac8fb277e5826ea5b25a67ed39fde13) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat: add authenticated admin settings API endpoints

- [#706](https://github.com/cameri/nostream/pull/706) [`841833f`](https://github.com/cameri/nostream/commit/841833faeab7cbcf93c5680fb82d53fae9ce9e5c) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat: add settings editor tab to admin dashboard UI

- [#770](https://github.com/cameri/nostream/pull/770) [`07524eb`](https://github.com/cameri/nostream/commit/07524eb3d0c72b961ba632a6c6b35285fc4d3c1d) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat: add WoT-weighted NIP-56 content reporting

  Accepts and stores kind-1984 report events, weighting each report by the reporter's WoT distance
  from `wot.seedPubkey` (full weight for a direct follow, halving each additional hop, zero for a
  pubkey outside the trust graph). Reports from a `nip56.trustedModerators` pubkey always get maximum
  weight and are flagged actionable, ready for a future management-API surface to act on; every other
  report is stored for manual review only. Disabled by default (`nip56.enabled: false`).

- [#734](https://github.com/cameri/nostream/pull/734) [`fd7f56a`](https://github.com/cameri/nostream/commit/fd7f56a019afcde4627024afef96c1519de21707) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(dvm): dispatch pending DVM jobs to worker processes and publish kind 6000-6999 results back

- [#729](https://github.com/cameri/nostream/pull/729) [`275c30c`](https://github.com/cameri/nostream/commit/275c30c2df72ef89f3fd85158d4a86c862af06f3) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(dvm): trap NIP-90 job request events (kind 5000-5999) and record them via the job repository

- [#727](https://github.com/cameri/nostream/pull/727) [`d00eb42`](https://github.com/cameri/nostream/commit/d00eb42b0d12831622cc507fad6c29dad10ad039) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(dvm): add job persistence migration and repository for DVM job state

- [#737](https://github.com/cameri/nostream/pull/737) [`9f36191`](https://github.com/cameri/nostream/commit/9f361915deaccbb6a5853db6a4f91986cb339216) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(dvm): add NIP-89 handler recommendation/information kinds and verify passive accept-and-serve

- [#721](https://github.com/cameri/nostream/pull/721) [`11ec673`](https://github.com/cameri/nostream/commit/11ec673004eae1f446b4e6a8fe51764d4607b99c) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat(dvm): add worker registry settings and dvm-orchestrator process topology

- [#587](https://github.com/cameri/nostream/pull/587) [`30fa252`](https://github.com/cameri/nostream/commit/30fa252afffa1e79ac704fb616a2833484b0177f) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Add NIP-50 full-text search support with PostgreSQL `tsvector`/`GIN` indexing.

  Clients can now include a `search` field in REQ filter objects to perform full-text
  queries against event content. Results are ranked by relevance (`ts_rank`) instead
  of the usual `created_at` ordering, per the NIP-50 specification.

  Features:

  - New `search` filter field accepted in REQ messages
  - PostgreSQL GIN index on `to_tsvector('simple', event_content)` for fast full-text lookups
  - Configurable text-search language (defaults to `simple`, supports `english`, `spanish`, etc.)
  - Configurable max search query length for abuse prevention
  - NIP-50 listed in NIP-11 relay information document
  - Search can be combined with all existing filter fields (kinds, authors, tags, etc.)

- [#702](https://github.com/cameri/nostream/pull/702) [`e172cce`](https://github.com/cameri/nostream/commit/e172cce3d7a4d025b3ecbc8a199f6ed8c1b0673c) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(nip42): enforce authentication on reads for restricted event kinds (encrypted DMs, gift wraps) across REQ, live broadcasts and COUNT

- [#716](https://github.com/cameri/nostream/pull/716) [`2f5a1c0`](https://github.com/cameri/nostream/commit/2f5a1c0dae975c9ec296ae20ccfd4e103d2de05d) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(nip42): add session tracking with optional TTL and publish-time authRequired (NIP-11 restricted_writes)

- [#732](https://github.com/cameri/nostream/pull/732) [`d413bd6`](https://github.com/cameri/nostream/commit/d413bd61c737dd1d3dd42ca0a9a061f2c75392e3) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Add a CLI to mint NIP-43 invite codes (`nostream invite create`) so operators can issue a claim without SQL. New codes honor `nip43.defaultMaxUses` and `nip43.inviteCodeExpirySeconds`.

- [#650](https://github.com/cameri/nostream/pull/650) [`3461dfe`](https://github.com/cameri/nostream/commit/3461dfee95d6759a8a2a88ee2f3fbe88d1b3b002) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Add NIP-43 invite code foundation: InviteCodeRepository with atomic claimCode, invite_codes migration, and event kind/tag constants.

- [#738](https://github.com/cameri/nostream/pull/738) [`a0853db`](https://github.com/cameri/nostream/commit/a0853db8b9b460339642a5a79e3f12c0c3d36366) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(nip43): issue kind 28935 invite codes on request

  NIP-43 kind 28935 is not an event clients publish — it is a REQ the relay answers by
  minting an invite code on the fly and returning a relay-signed ephemeral event. Nostream
  now serves those subscriptions, completing the membership flow: request a claim, join with
  kind 28934, publish.

  Off by default. It requires `nip43.enabled` and the new `nip43.allowInviteRequests`, a
  NIP-42 authenticated requester, an `info.self` consistent with the relay signing key, and a
  per-pubkey budget under the new `limits.invite.rateLimits` (5/hour by default). This also
  makes the previously inert `nip43.inviteRequestWhitelist` setting take effect. The minted
  event is never persisted and never broadcast: the claim tag is a bearer secret and is sent
  only to the socket that asked for it.

  Two fixes the flow depended on. The relay signs its own events with a key derived from
  `SECRET`, but `info.self` was a hand-edited string that nothing validated — by default it
  was a placeholder that is not a pubkey at all, so any NIP-43 client verifying a relay-signed
  event against `self` would reject it. `info.self` is now optional: when unset or unparseable,
  NIP-11 advertises the derived signing pubkey instead, and `nostream info` prints that pubkey
  so operators can pin it.

  Kind 28935 also sits in the ephemeral range, so a client-published one fell through to
  `EphemeralEventStrategy` and was broadcast to every subscriber — including everyone
  subscribed to kind 28935 waiting for a real invite. Anyone could inject a forged `claim` tag
  into that subscription. It is now rejected with an `OK` false and never broadcast, and
  bypasses the NIP-43 admission gate so that rejection actually reaches non-members, who are
  the ones most likely to publish it by mistake while trying to obtain a code.

  CLI.md and README.md now describe the request flow. CLI.md previously claimed the relay
  "does not yet generate kind 28935 on `REQ`", and never mentioned that `nostream info`
  prints the signing pubkey that CONFIGURATION.md tells operators to pin.

- [#676](https://github.com/cameri/nostream/pull/676) [`0bfa0b5`](https://github.com/cameri/nostream/commit/0bfa0b59b627e5a07c286f769d2ca3d83355bc57) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Add NIP-43 join/leave request event strategies (kinds 28934/28936) with NIP-42 auth enforcement, created_at freshness validation, invite code claiming, and admission management. When `nip43.enabled` is set, publishing is restricted to admitted members even without payments enabled, and NIP-43 is advertised in the NIP-11 document (hidden when disabled). Join/leave update the admission cache so membership changes take effect immediately.

- [#675](https://github.com/cameri/nostream/pull/675) [`5a70839`](https://github.com/cameri/nostream/commit/5a708398608448d517b695c432b3f125260f8794) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(nip66): add shared relay probe engine for DNS, TLS, WebSocket RTT, and NIP-11 checks

- [#741](https://github.com/cameri/nostream/pull/741) [`afa8999`](https://github.com/cameri/nostream/commit/afa89993e34e54b0aee65c18918dfd52896c275a) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(nip66): publish kind 30166 and 10166 relay health events after probe runs

  After each relay monitor probe run, sign and store NIP-66 relay discovery and monitor
  announcement events using the configured monitor identity, bootstrap kind 0/10002 on
  first run, and persist via the existing parameterized replaceable event path.

  Fixes [#696](https://github.com/cameri/nostream/issues/696)

- [#724](https://github.com/cameri/nostream/pull/724) [`d14b1e9`](https://github.com/cameri/nostream/commit/d14b1e99685da10b13bc790e75f80f9da4a59bcc) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(nip66): add RelayMonitorWorker cluster worker and probe scheduler

- [#689](https://github.com/cameri/nostream/pull/689) [`e294a71`](https://github.com/cameri/nostream/commit/e294a715e7bf5e1d595d9c422d5c09be3c31ea03) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Add NIP-66 relay monitor settings foundation with defaults for probe interval, timeouts, targets, monitor identity, and DNS cache TTL.

- [#644](https://github.com/cameri/nostream/pull/644) [`2f6d773`](https://github.com/cameri/nostream/commit/2f6d77354cd150110c850e8d0a2601558742d3a6) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat: reject NIP-70 protected events and reposts embedding them

- [#730](https://github.com/cameri/nostream/pull/730) [`ef4123e`](https://github.com/cameri/nostream/commit/ef4123ea0b84b2f16255782d79e3b69504a8d0e4) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(admin): accept NIP-98 Authorization on protected admin API routes

- [#722](https://github.com/cameri/nostream/pull/722) [`cf5ea4f`](https://github.com/cameri/nostream/commit/cf5ea4f9331282a5fa5b3dee3926c4a4b854f721) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(nip98): add Authorization header event verifier for HTTP auth (kind 27235)

- [#781](https://github.com/cameri/nostream/pull/781) [`8d29f15`](https://github.com/cameri/nostream/commit/8d29f15de9c4dfedd74803c054813999a9879e67) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(admin): operator notification backend with Postgres outbox

  Adds transactional outbox dispatch for operator alerts (HTTP, Discord, Slack, Telegram), delivery log, `admin.notifications` settings, event hooks for admission invoices and settings changes, and admin test/history endpoints. Closes [#759](https://github.com/cameri/nostream/issues/759).

- [#763](https://github.com/cameri/nostream/pull/763) [`358763a`](https://github.com/cameri/nostream/commit/358763a67b7907c62eb2991aad5731a055132f22) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(ops): add /readyz readiness probe for Postgres and Redis

  Adds a public readiness endpoint for zero-downtime deploy workflows. HAProxy (or similar) can use `/readyz` to confirm an instance can serve traffic before cutover, while `/healthz` remains a lightweight liveness check.

- [#672](https://github.com/cameri/nostream/pull/672) [`595c0a6`](https://github.com/cameri/nostream/commit/595c0a625b53f854bbf020a82ec56d986b43bd9d) Thanks [@Ferryx349](https://github.com/Ferryx349)! - refactor: extract shared settings-config module and guided schema for admin settings editor foundation

- [#779](https://github.com/cameri/nostream/pull/779) [`f6ee3e3`](https://github.com/cameri/nostream/commit/f6ee3e344556fda031c3c4ab92a329ada24d32da) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat: wire the WoT graph into adaptive PoW difficulty

  Adds `limits.event.pow.wotThresholds`, letting operators reduce (or bypass) the eventId PoW
  requirement for pubkeys within their configured WoT distance. A direct follow can post instantly
  under load while an unknown pubkey pays the full adaptive difficulty. Disabled by default (no
  thresholds configured); requires `wot.enabled` to have any effect, since a pubkey's distance is
  otherwise always unknown.

- [#745](https://github.com/cameri/nostream/pull/745) [`276fe16`](https://github.com/cameri/nostream/commit/276fe16ede3f2a472989591e35cc8f476abde413) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - feat: add a Web of Trust graph service that tracks NIP-02 follow distance from an operator-configured seed pubkey

  Adds a `WotGraphService` that builds a trust graph rooted at `wot.seedPubkey`, updated in real
  time as kind-3 contact list events are ingested, with configurable depth (`wot.maxDepth`) and a
  minimum-followers threshold for 2+ hop trust (`wot.minimumFollowers`). Exposes `getDistance()` and
  `isTrusted()` for other parts of the relay to query. Disabled by default (`wot.enabled: false`).

- [#773](https://github.com/cameri/nostream/pull/773) [`5577070`](https://github.com/cameri/nostream/commit/5577070b43fb5fe1b9f3695976c0f98972c56875) Thanks [@Ferryx349](https://github.com/Ferryx349)! - feat(shutdown): drain WebSocket clients on SIGTERM

  On SIGTERM, `/readyz` returns 503, new WebSocket connections are rejected, and existing clients receive Nostr CLOSED messages before the socket closes. Drain is bounded by `WS_DRAIN_TIMEOUT_MS` (default 30s).

### Patch Changes

- [#714](https://github.com/cameri/nostream/pull/714) [`df1ed5d`](https://github.com/cameri/nostream/commit/df1ed5de285d1f5527d9323dcaa45bb326695034) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(admin): update aria-expanded and label when mobile menu is toggled

- [#680](https://github.com/cameri/nostream/pull/680) [`f92eabe`](https://github.com/cameri/nostream/commit/f92eabed2daa2e275931180dfdea846d71895aed) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: advertise NIP-13 (Proof of Work) support in `supportedNips`

- [#750](https://github.com/cameri/nostream/pull/750) [`f5c8dc8`](https://github.com/cameri/nostream/commit/f5c8dc8734ab376683424c01ab51822d3179dbe5) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - deploy: run production migrations from the relay image

  Bake `migrations/` and `knexfile.js` into the runtime image and point the
  prod compose migrate service at that image so schema cannot drift from the
  code that ships.

- [#743](https://github.com/cameri/nostream/pull/743) [`f36410a`](https://github.com/cameri/nostream/commit/f36410aadb349d689a0d2740efeeca7dfb30d139) Thanks [@Ferryx349](https://github.com/Ferryx349)! - ci: build and push container image to GHCR after CI passes on main

  Adds a GitHub Actions workflow that publishes `ghcr.io/cameri/nostream:main` and a
  per-commit `sha-*` tag once the CI Checks workflow succeeds for pushes to `main`.

- [#775](https://github.com/cameri/nostream/pull/775) [`59b1e51`](https://github.com/cameri/nostream/commit/59b1e51dfeca8b12a8615df3387ee37041663f04) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - fix: return COUNT results for filters with generic tag queries (`#e`, `#p`, `#g`, `#h`), which projected `event_id` twice and failed with "error: unable to count events"

- [#646](https://github.com/cameri/nostream/pull/646) [`eb64d8a`](https://github.com/cameri/nostream/commit/eb64d8a937a5a55f5bbd39ecabee84c3402c7101) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump js-yaml from 4.1.1 to 4.2.0

- [#647](https://github.com/cameri/nostream/pull/647) [`68da3d4`](https://github.com/cameri/nostream/commit/68da3d43ba30fdd9d6bbae1f53b8e0ba2d66437a) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump ws from 8.20.1 to 8.21.0

- [#705](https://github.com/cameri/nostream/pull/705) [`95a672e`](https://github.com/cameri/nostream/commit/95a672e1976bb00b64e83cdeaf5d9d0477065920) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump axios from 1.16.0 to 1.18.0

- [#751](https://github.com/cameri/nostream/pull/751) [`8509aea`](https://github.com/cameri/nostream/commit/8509aea04581b9f13a927cead38df2db3017f508) Thanks [@Ferryx349](https://github.com/Ferryx349)! - deploy: minimal server bootstrap with optional settings overrides

  Add deploy/bootstrap.sh, document what operators must keep locally vs what
  ships in the image, and stop seeding a full settings.yaml on first boot so
  release defaults merge with optional overrides only.

- [#744](https://github.com/cameri/nostream/pull/744) [`8fa72d6`](https://github.com/cameri/nostream/commit/8fa72d62b4fac19999b27d459b41f99adff36d24) Thanks [@Ferryx349](https://github.com/Ferryx349)! - deploy: add production Docker Compose stack for relay servers

  Adds a minimal prod compose file, migrate image Dockerfile, and server layout docs
  for deployments that pull `ghcr.io/cameri/nostream:main` instead of building on the host.

- [#765](https://github.com/cameri/nostream/pull/765) [`3690bd8`](https://github.com/cameri/nostream/commit/3690bd88951f3d139b36d75f5596ab4c5e7fc1ff) Thanks [@Ferryx349](https://github.com/Ferryx349)! - ci: disable CodeQL workflow

  Removes the CodeQL Advanced GitHub Actions workflow, custom query pack, config,
  and route suppression comments to stop false-positive security alerts on admin
  routes that already use custom auth and rate limiting.

- [#694](https://github.com/cameri/nostream/pull/694) [`7c4b728`](https://github.com/cameri/nostream/commit/7c4b728c99a9a56bfb3b31f18dff3aff2c5551df) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: de-duplicate events returned by generic tag-filter subscriptions

  `EventRepository.findByFilters()` left-joins `event_tags` for generic tag filters
  (`#e`, `#p`, etc.) without deduplicating the result. An event matching more than one
  tag row for the same filter (e.g. `{"#p": ["a", "b"]}` matching an event tagged with
  both) was returned once per matching `event_tags` row, so subscribers received the
  same `EVENT` message multiple times. The query now selects `DISTINCT events.*` for
  tag-filtered queries so each stored event is returned at most once. This also covers
  generic tag filters combined with a NIP-50 `search` term (e.g.
  `{"search": "...", "#p": ["a", "b"]}`), which take the search branch and are now
  de-duplicated as well.

- [#771](https://github.com/cameri/nostream/pull/771) [`b07f9c3`](https://github.com/cameri/nostream/commit/b07f9c30c6346d523ca65bb1a171f93d5363964d) Thanks [@chappie-daemon](https://github.com/chappie-daemon)! - fix: enforce `limits.client.subscription.maxFilterValues` on REQ and COUNT filters

  Filters whose array criteria (`ids`, `authors`, `kinds`, `#<tag>`) hold more than
  `maxFilterValues` values in total are now rejected with `Too many filter values`
  instead of being handed to PostgreSQL as an unbounded `WHERE IN (...)`. The
  limit was previously defined in settings and surfaced in the admin settings
  editor while being read by nothing at all.

  The enforced limit is also advertised in the NIP-11 `limitation` object as
  `max_filter_values`, a non-standard extension since NIP-11 has no field for
  per-filter value counts.

- [#703](https://github.com/cameri/nostream/pull/703) [`7af0387`](https://github.com/cameri/nostream/commit/7af03871e887f92c9d09d2e6620254114edbf120) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - Fix the Content-Security-Policy `connect-src` directive for relays served over plain `ws://`.

  The web app factory derived an HTTP(S) origin from the relay's WebSocket URL but mapped
  `ws:` to the invalid scheme `':'`, which the WHATWG URL API silently ignores. As a result the
  `connect-src` directive kept a `ws://…` entry instead of the intended `http://…` origin for
  local/dev, Tor, or reverse-proxied setups. The `ws:` protocol now correctly maps to `http:`.

  Adds regression test coverage for the protocol mapping (`getWebProtocolForRelay`, extracted from
  `createWebApp` so it can be unit tested directly), since this file previously had no test coverage
  at all.

- [#708](https://github.com/cameri/nostream/pull/708) [`a76d0b5`](https://github.com/cameri/nostream/commit/a76d0b5a939c8d8e86d3a23e91b648e931a25117) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: reject expiration timestamp 0 and millisecond-scale values, and accept safe-integer second-based timestamps up to the Postgres int4 max (2038-01-19T03:14:07Z) in getEventExpiration()

- [#747](https://github.com/cameri/nostream/pull/747) [`14cca60`](https://github.com/cameri/nostream/commit/14cca60789271f7964fd3b455bf7e624990771fa) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix(ci): publish container image after CI passes on main

  Removes the standalone publish workflow and its unsafe workflow_run trigger.
  Image publish now runs as the final job in checks.yml on pushes to main, after
  lint, build, and tests succeed.

- [#735](https://github.com/cameri/nostream/pull/735) [`f0aab15`](https://github.com/cameri/nostream/commit/f0aab15b4d0526bfa346606fc675a3df2f269864) Thanks [@Ferryx349](https://github.com/Ferryx349)! - fix: include event id in expired and rate-limited rejection logs

  Expired and rate-limited event rejections logged `event %s rejected: ...` without
  passing `event.id`, so operators saw a literal `%s` instead of the event id.

- [#715](https://github.com/cameri/nostream/pull/715) [`9361601`](https://github.com/cameri/nostream/commit/93616017344a6b37f2343fb4a6358d7a14fb6cd2) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: abort in-flight streaming queries when a subscription is cancelled

- [#746](https://github.com/cameri/nostream/pull/746) [`7297b96`](https://github.com/cameri/nostream/commit/7297b967015f4c9335e9a461260f1a3f62a5ec04) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - fix(payments): stop stale invoices from wedging payment polling

  A relay could stop clearing payments entirely, needing `delete from invoices` to
  recover. Two things combined to cause it.

  Invoices created without an expiry could never be retired, because the expiry
  check treats a missing date as "not expired", so the maintenance worker left them
  pending forever. The LNURL processor set no expiry on any invoice, making this
  certain there rather than incidental. Invoices now fall back to
  `payments.invoiceExpirySeconds` when the processor reports no expiry of its own,
  and existing pending rows without one are backfilled.

  Separately, each maintenance pass re-read the same oldest page of pending
  invoices, so one page of invoices that never resolve starved every newer one
  indefinitely. The worker now advances through the queue and wraps at the end,
  keeping the same per-pass cost while guaranteeing every pending invoice is
  eventually polled.

- [#786](https://github.com/cameri/nostream/pull/786) [`e87e1af`](https://github.com/cameri/nostream/commit/e87e1af2d81902d9c5b5751cda71be20d34b62d9) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix(nip56): skip targetless report rows, record every p/e target, batch report inserts in one transaction, and warm the WoT graph at boot instead of blocking the first report on a cold-start rebuild

- [#733](https://github.com/cameri/nostream/pull/733) [`9fb1c10`](https://github.com/cameri/nostream/commit/9fb1c1011910ffe61cb28ae0431c3f81fe2b5561) Thanks [@Ferryx349](https://github.com/Ferryx349)! - test(nip66): add integration tests for RelayMonitorWorker snapshot storage

- [#725](https://github.com/cameri/nostream/pull/725) [`849c3f7`](https://github.com/cameri/nostream/commit/849c3f73cbad23a17e7de6b71bf4952000fbe5a9) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(http): build absolute request URL from relay_url

- [#726](https://github.com/cameri/nostream/pull/726) [`3d3848e`](https://github.com/cameri/nostream/commit/3d3848e66768faf272bc4187ff5c0af342f4137b) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat(redis): add setKeyIfNotExists for one-time claims

- [#640](https://github.com/cameri/nostream/pull/640) [`ca23be1`](https://github.com/cameri/nostream/commit/ca23be1dcdd71becfb735f8a832b01176bf5bcc1) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - test: optimize nip05.spec.ts & nip03.spec.ts resource management

  - Lift sinon stub to `before`/`after` in verifyNip05Identifier tests (create once, reset between tests)
  - Extract SSRF guard callback once in `before` instead of per-test `beforeEach`
  - Pre-build shared OTS buffers and attestations at module scope to eliminate redundant Buffer.concat calls
  - Add shared event factory for extractNip05FromEvent tests

- [#686](https://github.com/cameri/nostream/pull/686) [`cb7daf6`](https://github.com/cameri/nostream/commit/cb7daf61b2e4de33b84ec937ebdd739bce45d8cf) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: stop checking additional rate limit windows once a client is already rate-limited

  `isRateLimited()` in `EventMessageHandler` and `WebSocketAdapter` looped through every
  configured rate limit window even after one had already tripped, calling `rateLimiter.hit()`
  (a Redis write) for each remaining window. Both now return as soon as the first exceeded
  window is found, avoiding redundant Redis writes for clients that are already being limited.

- [#684](https://github.com/cameri/nostream/pull/684) [`3648954`](https://github.com/cameri/nostream/commit/3648954659e206cc656e6be69d370bee72faa761) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: await Redis EXISTS call in RedisAdapter.hasKey() so it reflects actual key presence instead of always returning true

- [#711](https://github.com/cameri/nostream/pull/711) [`220949d`](https://github.com/cameri/nostream/commit/220949dde1b0affaea048b0d8004ebc9ea3ef343) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: include the actual error message in replaceable event rejection responses

  `ReplaceableEventStrategy.execute()` sent clients a bare `error: ` command result
  (with no message body) whenever `eventRepository.upsert()` failed for a reason other
  than a duplicate event id. The underlying `error.message` was caught but never
  included in the response, leaving clients with no actionable information about why
  the event was rejected. The command result now includes `error.message`.

- [#682](https://github.com/cameri/nostream/pull/682) [`dc78df5`](https://github.com/cameri/nostream/commit/dc78df5352603842de6692b04cec4f8d3441dace) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: prevent crash in NIP-11 relay information document when payments settings are absent

## 3.0.0

### Major Changes

- [#524](https://github.com/cameri/nostream/pull/524) [`b3effd1`](https://github.com/cameri/nostream/commit/b3effd1c4d55ad8e8ebc25d6a13eeef17bb5e6ba) Thanks [@vikashsiwach](https://github.com/vikashsiwach)! - Use exact pubkey matching for fee-schedule whitelists and event pubkey whitelist/blacklist checks.

- [#574](https://github.com/cameri/nostream/pull/574) [`f1c1118`](https://github.com/cameri/nostream/commit/f1c1118ae9a2a032475239f1529db4f24c13d4af) Thanks [@Mahmoud-s-Khedr](https://github.com/Mahmoud-s-Khedr)! - Add a brand-new unified `nostream` CLI/TUI that replaces the legacy `scripts/*` shell wrappers for lifecycle, setup, info, config, data, and development workflows.

  **Fixes** - fixed some consistnacy issues after the migration from `npm` to `pnpm`

### Minor Changes

- [#522](https://github.com/cameri/nostream/pull/522) [`7edd6c3`](https://github.com/cameri/nostream/commit/7edd6c33aa895e672acf653c5b2a980c2c1e0402) Thanks [@a-khushal](https://github.com/a-khushal)! - added NIP-45 COUNT support with end-to-end handling (validation, handler routing, DB counting, and tests).

- [#629](https://github.com/cameri/nostream/pull/629) [`36f8bad`](https://github.com/cameri/nostream/commit/36f8baddafe001db46e9ce6ab66654058843cd5d) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat: NIP-42 AUTH handler and WebSocket session wiring

- [#534](https://github.com/cameri/nostream/pull/534) [`a07b0f6`](https://github.com/cameri/nostream/commit/a07b0f68c7bd18501067ca3e650684488327f4e1) Thanks [@archief2910](https://github.com/archief2910)! - Add hot-path PostgreSQL indexes for subscription, vanish, retention, and invoice queries; add `db:benchmark` and `db:verify-index-impact` tooling; document index rationale and benchmarking. Closes [#68](https://github.com/cameri/nostream/issues/68).

- [#556](https://github.com/cameri/nostream/pull/556) [`d8f62b4`](https://github.com/cameri/nostream/commit/d8f62b496a8309c0f991fb4881ce0848072f9a49) Thanks [@saniddhyaDubey](https://github.com/saniddhyaDubey)! - perf: added k6 performance tests for connection and message rate limiting

- [#623](https://github.com/cameri/nostream/pull/623) [`54139ed`](https://github.com/cameri/nostream/commit/54139ed490458e9b73647379723e550d8daf7d3e) Thanks [@saniddhyaDubey](https://github.com/saniddhyaDubey)! - new user-facing config field

- [#476](https://github.com/cameri/nostream/pull/476) [`49322a9`](https://github.com/cameri/nostream/commit/49322a9449f59569e054166b1a336321d9218960) Thanks [@saniddhyaDubey](https://github.com/saniddhyaDubey)! - Add EWMA rate limiter with configurable strategy support

- [#602](https://github.com/cameri/nostream/pull/602) [`d3ba328`](https://github.com/cameri/nostream/commit/d3ba32817a3f8c24bc19f10d80058ac95816127f) Thanks [@CKodidela](https://github.com/CKodidela)! - Add relay support for the Marmot Protocol (E2EE group messaging over Nostr).

  Supported MIPs: 00 (KeyPackages), 01 (Group Construction), 02 (Welcome Events), 03 (Group Messages).

  - kind 443 (legacy KeyPackage): stored as a regular event
  - kind 10051 (KeyPackage relay list): stored as a replaceable event
  - kind 30443 (KeyPackage): stored as a parameterized-replaceable event with `d`-tag deduplication
  - kind 444 (Welcome rumor): blocked from direct publishing; must travel inside a kind 1059 gift wrap
  - kind 445 (Group Event): dedicated strategy validates the required `h` tag (nostr_group_id) before storing; `#h` tag subscriptions work via the existing generic tag index
  - NIP-11 relay info now advertises `supported_mips: [0, 1, 2, 3]`

- [#515](https://github.com/cameri/nostream/pull/515) [`5c12f36`](https://github.com/cameri/nostream/commit/5c12f361f44f5cd59982a502f04d8ca10a45f2cd) Thanks [@archief2910](https://github.com/archief2910)! - Add NIP-03 OpenTimestamps support for kind 1040 events: structural `.ots` validation, Bitcoin attestation requirement, digest match to the referenced `e` tag, and relay metadata updates ([#105](https://github.com/cameri/nostream/issues/105)).

- [#589](https://github.com/cameri/nostream/pull/589) [`25d5405`](https://github.com/cameri/nostream/commit/25d5405c7470fb15ea0971dbc7d2830ad0abba3c) Thanks [@CKodidela](https://github.com/CKodidela)! - Add NIP-25 Reactions support for kind 7 and kind 17 events: reaction utility helpers (`isReactionEvent`, `isExternalContentReactionEvent`, `isLikeReaction`, `isDislikeReaction`, `parseReaction`), schema validation enforcing required `e` tag on kind 7 and required `k`/`i` tags on kind 17, unit tests, and integration tests.

- [#585](https://github.com/cameri/nostream/pull/585) [`ce59383`](https://github.com/cameri/nostream/commit/ce59383fd40e1aed27f26292bf91c34470118e96) Thanks [@CKodidela](https://github.com/CKodidela)! - Add NIP-65 Relay List Metadata support for kind 10002 events: relay list utility with `isRelayListEvent` and `parseRelayList` helpers, unit tests, and relay information document updated to advertise NIP-65 ([#577](https://github.com/cameri/nostream/issues/577)).

- [#514](https://github.com/cameri/nostream/pull/514) [`214bef5`](https://github.com/cameri/nostream/commit/214bef5926b8bacbc7833fa4b31951d177c1d768) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Add gzip and xz compression support to event import/export flows.

  - Export supports `--compress`/`-z` with `--format gzip|gz|xz`.
  - Import auto-detects compressed input by extension and magic bytes and decompresses in a stream pipeline.
  - Includes docs updates and unit/integration test coverage for compression paths.

- [#628](https://github.com/cameri/nostream/pull/628) [`ce7b838`](https://github.com/cameri/nostream/commit/ce7b838d48dbad34880cdd3d120f0d8ae364e34f) Thanks [@Ferryx349](https://github.com/Ferryx349)! - refactor(http): remove deprecated network.remote_ip_header fallback and rely on network.remoteIpHeader

- [#539](https://github.com/cameri/nostream/pull/539) [`bdd4f6b`](https://github.com/cameri/nostream/commit/bdd4f6bd402d7962f18f480743cd0b4accb4072e) Thanks [@Justxd22](https://github.com/Justxd22)! - Add NWC (NIP-47) as a payments processor for admission invoices, including configurable invoice expiry and reply timeout handling, compatibility for legacy NWC URI schemes, and docs/env updates.

- [#497](https://github.com/cameri/nostream/pull/497) [`e1a7bfb`](https://github.com/cameri/nostream/commit/e1a7bfb16cd8a1a1625664b649fd3e43b3635808) Thanks [@phoenix-server](https://github.com/phoenix-server)! - Release highlights:

  **Features**

  - NIP-05 verification support ([#463](https://github.com/cameri/nostream/issues/463))
  - NIP-17 & NIP-44 v2 Modern Direct Messages ([#458](https://github.com/cameri/nostream/issues/458))
  - NIP-62 vanish event support ([#418](https://github.com/cameri/nostream/issues/418))
  - Vanish optimization ([#446](https://github.com/cameri/nostream/issues/446))
  - Export events to JSON Lines format ([#451](https://github.com/cameri/nostream/issues/451))
  - Import .jsonl events into events table ([#414](https://github.com/cameri/nostream/issues/414))
  - Opt-in event retention purge ([#359](https://github.com/cameri/nostream/issues/359), [#412](https://github.com/cameri/nostream/issues/412))
  - Wipe events table script ([#450](https://github.com/cameri/nostream/issues/450))
  - Nginx reverse proxy in docker-compose ([#423](https://github.com/cameri/nostream/issues/423))
  - Docker DNS pre-flight check for connectivity verification ([#398](https://github.com/cameri/nostream/issues/398))
  - Strict validation for payment callbacks ([#426](https://github.com/cameri/nostream/issues/426))
  - Real home page with templated pages ([#409](https://github.com/cameri/nostream/issues/409))

  **Bug Fixes**

  - NIP-01 compliance: deterministic event ordering by event_id
  - NIP-01 compliance: correct dedup keys for parametrized replaceable events ([#480](https://github.com/cameri/nostream/issues/480))
  - NIP-01 replaceable event tiebreaker ([#416](https://github.com/cameri/nostream/issues/416))
  - NIP-11 served only on root path instead of relay path ([#399](https://github.com/cameri/nostream/issues/399))
  - Dockerfile: run database migrations in CMD ([#422](https://github.com/cameri/nostream/issues/422))
  - Added expired_at filter to message pipeline ([#403](https://github.com/cameri/nostream/issues/403))
  - Removed unsafe-inline and implemented script nonces for CSP hardening ([#394](https://github.com/cameri/nostream/issues/394))
  - Axios upgraded to fix CVE-2025-62718 ([#466](https://github.com/cameri/nostream/issues/466))

  **Refactors & Chores**

  - Migrated validation from Joi to Zod ([#484](https://github.com/cameri/nostream/issues/484))
  - Migrated linting and formatting to Biome ([#452](https://github.com/cameri/nostream/issues/452))
  - Converted user admission to PostgreSQL stored function ([#428](https://github.com/cameri/nostream/issues/428))
  - Upgraded to Node.js 24 LTS ([#419](https://github.com/cameri/nostream/issues/419))
  - Updated dependencies (express, body-parser, js-yaml, axios)

- [#622](https://github.com/cameri/nostream/pull/622) [`6a0a5fa`](https://github.com/cameri/nostream/commit/6a0a5fa9b1ce5137630862b0d3dba25dc2595bed) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat: add NIP-42 types, schemas and constants

### Patch Changes

- [#555](https://github.com/cameri/nostream/pull/555) [`ddc811d`](https://github.com/cameri/nostream/commit/ddc811d6eec6f662504c4b5d8f8da3bf2f5c6e9e) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Migrate project tooling from npm to pnpm across CI workflows, Docker setup, hooks, and contributor commands.

- [#600](https://github.com/cameri/nostream/pull/600) [`dfa2838`](https://github.com/cameri/nostream/commit/dfa28387b3ae1b9e54d380a58c305836f13effb3) Thanks [@saniddhyaDubey](https://github.com/saniddhyaDubey)! - fix: maxLimit checks added to subscription message handler

- [#572](https://github.com/cameri/nostream/pull/572) [`b718036`](https://github.com/cameri/nostream/commit/b71803634c71e07861f2af8234e596bafd8f5ff0) Thanks [@dependabot](https://github.com/apps/dependabot)! - Bump dev dependency uuid from 8.3.2 to 14.0.0

- [#616](https://github.com/cameri/nostream/pull/616) [`f9f6d64`](https://github.com/cameri/nostream/commit/f9f6d647a8b3eb0c2ff8cbd73fcc0bb9900f3848) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - fix: check payments.enabled in callback route middleware

- [#597](https://github.com/cameri/nostream/pull/597) [`7da1b9a`](https://github.com/cameri/nostream/commit/7da1b9add520204aea9f1c73a911102622156f84) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - refactor: only register OpenNode, LNbits, and Zebedee callback routes when their processor is active

- [#438](https://github.com/cameri/nostream/pull/438) [`f5ba023`](https://github.com/cameri/nostream/commit/f5ba023871859fc4d72da30299e7f00dd72e2295) Thanks [@tharu-jwd](https://github.com/tharu-jwd)! - fix: close dead connections even if they have active subscriptions

- [#546](https://github.com/cameri/nostream/pull/546) [`faa7ed2`](https://github.com/cameri/nostream/commit/faa7ed2ed652fd768c212a0049b95a29f97632d0) Thanks [@Justxd22](https://github.com/Justxd22)! - Fix root HTML negotiation and subpath-aware template links behind trusted proxies.

- [#613](https://github.com/cameri/nostream/pull/613) [`36e5af8`](https://github.com/cameri/nostream/commit/36e5af87ecd6bcf2a9778e29bffd7d7327d417bc) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump axios from 1.15.1 to 1.15.2

- [#617](https://github.com/cameri/nostream/pull/617) [`50822b9`](https://github.com/cameri/nostream/commit/50822b9eece9cf8261d975dd2ff344d0af63a737) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump fast-uri from 3.1.0 to 3.1.2

- [#618](https://github.com/cameri/nostream/pull/618) [`c6368db`](https://github.com/cameri/nostream/commit/c6368db9908575900f935f32a0d45685fa1f4aaf) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump ws from 8.20.0 to 8.20.1

- [#620](https://github.com/cameri/nostream/pull/620) [`dac92b4`](https://github.com/cameri/nostream/commit/dac92b479ba51782e37cf42da2ab12a923c1e52d) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump uuid from 8.3.2 to 14.0.0

- [#630](https://github.com/cameri/nostream/pull/630) [`1295272`](https://github.com/cameri/nostream/commit/1295272c3959a0993cbaffe1fd0f6c7eda8b4a22) Thanks [@dependabot](https://github.com/apps/dependabot)! - chore(deps): bump axios from 1.15.2 to 1.16.0

- [#575](https://github.com/cameri/nostream/pull/575) [`b7324a6`](https://github.com/cameri/nostream/commit/b7324a616530462f1724377baef51c9e32cbc20c) Thanks [@kanishka0411](https://github.com/kanishka0411)! - Expire stale pending invoices when LNbits no longer has the invoice or reports it as unpaid past its expiry time.

- [#592](https://github.com/cameri/nostream/pull/592) [`0119c74`](https://github.com/cameri/nostream/commit/0119c74c9e98bfee335f7dc93e7907e58f457b9f) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Security: override serialize-javascript to >=7.0.3 (CVE RCE, GHSA-5c6j-r48x-rmvq)

- [#553](https://github.com/cameri/nostream/pull/553) [`3c78e61`](https://github.com/cameri/nostream/commit/3c78e6130b1745142b6443f5576ee5e76d61adc9) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Fix replaceable batch upserts to apply NIP-01 tie-breaker semantics when timestamps are equal by comparing event IDs.

- [#583](https://github.com/cameri/nostream/pull/583) [`321a9cc`](https://github.com/cameri/nostream/commit/321a9cc8b253ee70f729ddd71af6a94f9acc692f) Thanks [@kanishka0411](https://github.com/kanishka0411)! - Allow generic tag filters to match empty string tag values.

- [#586](https://github.com/cameri/nostream/pull/586) [`2418209`](https://github.com/cameri/nostream/commit/24182090a32b5337456f312c63d828617e914e64) Thanks [@kanishka0411](https://github.com/kanishka0411)! - Implement geohash wildcard/prefix behavior for `#g` filters (closes [#265](https://github.com/cameri/nostream/issues/265)): a
  criterion ending in `*` matches any event `g` tag whose value starts with the
  prefix before `*`; exact matching (no `*`) is unchanged. Only normal geohash
  prefixes are intended as input. This is a Nostream extension, not part of
  NIP-12.

- [#584](https://github.com/cameri/nostream/pull/584) [`a6d32b1`](https://github.com/cameri/nostream/commit/a6d32b19b5064a811bb8e4eb3e354829d8774dcc) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - Use timingSafeEqual for Nodeless webhook HMAC verification and guard against missing NODELESS_WEBHOOK_SECRET

- [#591](https://github.com/cameri/nostream/pull/591) [`f31be1c`](https://github.com/cameri/nostream/commit/f31be1c652695658a49b9cc45552548c35497efb) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - fix: add husky install fallback for non-dev environments

- [#551](https://github.com/cameri/nostream/pull/551) [`7fc0552`](https://github.com/cameri/nostream/commit/7fc055233e0919c4fed24b489fdc189cb139f208) Thanks [@CKodidela](https://github.com/CKodidela)! - Add unit tests for InvoiceRepository and UserRepository with sinon-stubbed DB client

- [#538](https://github.com/cameri/nostream/pull/538) [`9496685`](https://github.com/cameri/nostream/commit/949668540a5e2d4754f9e9f5d5c2ab76833f6191) Thanks [@saniddhyaDubey](https://github.com/saniddhyaDubey)! - Fix: Restore CONFIGURATION.md with proper settings and remove duplicate changesets created during recovery

- [#557](https://github.com/cameri/nostream/pull/557) [`32a1ec5`](https://github.com/cameri/nostream/commit/32a1ec5b6a64c082a171d1c787c3c551810a71ca) Thanks [@a-khushal](https://github.com/a-khushal)! - update NIP-11 relay info fields and CORS, with test and docs updates

- [#593](https://github.com/cameri/nostream/pull/593) [`f599b1d`](https://github.com/cameri/nostream/commit/f599b1da9af492676a4a3d784b76d39e15976af7) Thanks [@YashIIT0909](https://github.com/YashIIT0909)! - fix: resolve TOCTOU race condition and key collisions in SlidingWindowRateLimiter

- [#511](https://github.com/cameri/nostream/pull/511) [`a38d402`](https://github.com/cameri/nostream/commit/a38d402ba98c3261ae48245ae07e7131398848b1) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - Migrate runtime logging to pino across adapters, services, workers, and controllers, and stabilize CI-related fixes for coverage and integration workflows after rebasing.

- [#552](https://github.com/cameri/nostream/pull/552) [`25f9637`](https://github.com/cameri/nostream/commit/25f9637237b9b0c8f857b3733bbb091167e455ca) Thanks [@vikashsiwach](https://github.com/vikashsiwach)! - Add integration tests for NIP-02 contact lists (Kind 3)

- [#527](https://github.com/cameri/nostream/pull/527) [`4d030c7`](https://github.com/cameri/nostream/commit/4d030c7dde29903d555e353d5822cb5413ffd2dd) Thanks [@kanishka0411](https://github.com/kanishka0411)! - Add NIP-11 integration tests and fix max_filters mapping in relay information document.

- [#547](https://github.com/cameri/nostream/pull/547) [`664168a`](https://github.com/cameri/nostream/commit/664168ab7128616d4fbf3c8ded69b6bf8aa8d879) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - Improve NIP-22 `created_at` limit handling coverage and boundary reliability.

  This adds integration coverage for accepted and rejected events across configured positive and negative `created_at` deltas, and keeps rejection semantics consistent (`rejected`) for out-of-range timestamps.

- [#537](https://github.com/cameri/nostream/pull/537) [`a89a95e`](https://github.com/cameri/nostream/commit/a89a95e474e871b2f778306321e7e111e4c16a23) Thanks [@vikashsiwach](https://github.com/vikashsiwach)! - Add NIP-62 integration tests for Request to Vanish

- [#643](https://github.com/cameri/nostream/pull/643) [`faf55f1`](https://github.com/cameri/nostream/commit/faf55f1def14dd0b07e274bcfb0d25dc705e625f) Thanks [@Anshumancanrock](https://github.com/Anshumancanrock)! - feat: add NIP-70 protected event detection utility

- [#596](https://github.com/cameri/nostream/pull/596) [`250c767`](https://github.com/cameri/nostream/commit/250c7677ee658b677be17a54b8f6600ec317d05d) Thanks [@CKodidela](https://github.com/CKodidela)! - Normalize runCommandWithOutput to return a CommandResult discriminated union instead of rejecting on spawn errors, fixing a crash in `info --json` when Docker is not installed.

- [#625](https://github.com/cameri/nostream/pull/625) [`69d6187`](https://github.com/cameri/nostream/commit/69d6187b195c9e9e2a264eb8dc851c801d4d2994) Thanks [@Ferryx349](https://github.com/Ferryx349)! - Refactor EventRepository query construction to reduce method complexity.

- [#497](https://github.com/cameri/nostream/pull/497) [`e1a7bfb`](https://github.com/cameri/nostream/commit/e1a7bfb16cd8a1a1625664b649fd3e43b3635808) Thanks [@phoenix-server](https://github.com/phoenix-server)! - Replace semantic-release with changesets for explicit PR-level version management. Contributors now add a changeset file per PR; the Changesets Release workflow handles version bumps and GitHub releases.

- [#627](https://github.com/cameri/nostream/pull/627) [`c87dd03`](https://github.com/cameri/nostream/commit/c87dd034744e6395d496dcb7d2095a978f62c8c8) Thanks [@Ferryx349](https://github.com/Ferryx349)! - test(integration): verify response content-type across core HTTP paths

- [#562](https://github.com/cameri/nostream/pull/562) [`de14f3c`](https://github.com/cameri/nostream/commit/de14f3c8ba94e814ed034d041033373e351be744) Thanks [@Priyanshubhartistm](https://github.com/Priyanshubhartistm)! - Add integration test coverage for NIP-04 encrypted direct messages (kind 4).

- [#525](https://github.com/cameri/nostream/pull/525) [`b09e23a`](https://github.com/cameri/nostream/commit/b09e23a6f1a706b9a1eda0059d97c8f8d2224422) Thanks [@kushagra0902](https://github.com/kushagra0902)! - Dedup keys were taking multiple tags, that was not according to NIP-01 behaviour.

- [#568](https://github.com/cameri/nostream/pull/568) [`c0c1c35`](https://github.com/cameri/nostream/commit/c0c1c35b83a802c04362d046b93c9517623c4993) Thanks [@tharu-jwd](https://github.com/tharu-jwd)! - fix: static mirroring silently drops events when mirror has no limits configured

- [#604](https://github.com/cameri/nostream/pull/604) [`40abf66`](https://github.com/cameri/nostream/commit/40abf66db8916484cff22207fd0d626a72ecef59) Thanks [@phoenix-server](https://github.com/phoenix-server)! - Add unit tests for maintenance service factory instantiation and dependency wiring.

- [#493](https://github.com/cameri/nostream/pull/493) [`5bf1a58`](https://github.com/cameri/nostream/commit/5bf1a5802b74924a9c9e607115be9db077587b08) Thanks [@kanishka0411](https://github.com/kanishka0411)! - Fix IP spoofing via unconditional trust of x-forwarded-for header

- [#606](https://github.com/cameri/nostream/pull/606) [`47a9f4e`](https://github.com/cameri/nostream/commit/47a9f4ee42b2c9346ef144820ffd7d1279830e33) Thanks [@phoenix-server](https://github.com/phoenix-server)! - Add unit tests for maintenance-worker-factory with 100% code coverage

- [#545](https://github.com/cameri/nostream/pull/545) [`a9ae0cd`](https://github.com/cameri/nostream/commit/a9ae0cdb46ffa6de8f57dcab0a4ed39cd1793a54) Thanks [@Justxd22](https://github.com/Justxd22)! - Fix Redis cache connection config to skip AUTH when `REDIS_PASSWORD` is unset

- [#548](https://github.com/cameri/nostream/pull/548) [`00240a9`](https://github.com/cameri/nostream/commit/00240a902c4a5f21a6c699e3ed5d60fb00a44565) Thanks [@CKodidela](https://github.com/CKodidela)! - Support uppercase tag filters (#A-Z) in filter schema validation

- [#566](https://github.com/cameri/nostream/pull/566) [`8eee70f`](https://github.com/cameri/nostream/commit/8eee70fa8ac9945197559cbe42447dbbd8aa2f1c) Thanks [@a-khushal](https://github.com/a-khushal)! - add support for NIP-14 subject tags in text notes, with units tests to validate parsing and repository behavior
