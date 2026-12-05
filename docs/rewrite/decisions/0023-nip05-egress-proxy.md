# ADR 0023: NIP-05 verification reaches an egress proxy with a pinned address

- **Status:** accepted (job 052, issue #1367)
- **Deciders:** the rewrite team, on the issue's scope and this job's spec
- **Date:** 2026-12-05

## Context

The v3 NIP-05 verifier (`origin/main` at `943fd7a2`, the rewrite's v3 basis — every `v3`
citation in this file is read at that commit) can send its `.well-known/nostr.json` request
through an operator's proxy without letting the proxy resolve the host: the relay resolves the
host itself, checks every address, and asks the proxy only for `CONNECT <address>:443`; TLS then
runs through the tunnel with `servername` set to the host name, so the certificate is checked
against the host and not the address. `origin/main:src/utils/nip05.ts:45-55` selects that path
with `nip05.proxy: pin` and `HTTPS_PROXY`; `origin/main:src/utils/pinned-proxy-agent.ts:51`
builds the tunnel; `origin/main:src/utils/safe-lookup.ts:61-63` refuses a name when any resolved
address is private.

The rewrite had ported neither the behaviour nor the settings key. Its one NIP-05 transport
(`crates/nostream-services/src/http.rs`) built a per-request reqwest client with
`GuardedResolver`, and reqwest's `auto_sys_proxy` is on by default
(`reqwest-0.12.28/src/async_impl/client.rs:309`, `:419`), so `HTTPS_PROXY` in the
deployment routed the verification through the proxy and the proxy resolved the host — the
opposite of what the setting means.

Two structural facts constrain the port.

1. **reqwest cannot pin a CONNECT authority.** Its tunnel writes `dst.host()` — the URI's
   host name — into the CONNECT line (`reqwest-0.12.28/src/connect.rs:811`, `:856`;
   `hyper-util-0.1.21/src/client/legacy/connect/proxy/tunnel.rs:144`, `:166-173`), and
   `ClientBuilder::resolve`/`resolve_to_addrs` only pin DNS, not the tunnel's target.
2. **A direct connection must ignore the environment's proxy.** `no_proxy()` on the
   per-request client (`async_impl/client.rs:1427-1431`) clears what `build` installed from
   the environment.

## Decisions

### D1 — The tunnel is hand-built below reqwest, not a loopback CONNECT shim

Option (a): a new `nostream-services` module opens the proxy socket, writes the CONNECT with
the checked address, runs TLS over that socket with `ServerName` = the host name, and sends
the request through `hyper::client::conn::http1`.
Option (b), rejected: a CONNECT shim listening on loopback, with reqwest pointed at it. It
would put a listener in the relay process on an allocated port, reachable by any local
process unless authenticated, with a start-up failure mode in two composition sites
(`crates/nostreamd/src/main.rs`, `crates/nostreamd/src/mcp_stdio.rs`) — and it would still
hand the host name to the shim, so the pin would rest on the shim's discipline rather than on
a CONNECT line that never contains the name.

Option (a) adds no listener, reuses `is_redirect_target_safe` and v3's texts, and
needs one feature (`hyper`'s `client`) plus crates already resolved in `Cargo.lock`:
`hyper-util` (`TokioIo`), `http-body-util`, `rustls` and `tokio-rustls` (the same `ring`/
webpki stack reqwest already uses), `webpki-roots`, `percent-encoding` and `base64`. No new
package enters the lock, and there is no second TLS implementation.

### D2 — The configuration rides a constructor, not the fetch trait

`Nip05Fetch::get` is `nostream-core`'s contract (`crates/nostream-core/src/nip05.rs:146-156`)
and three test doubles implement it. Widening it would change all three for a configuration
only the one real transport reads. `ReqwestClient::with_nip05_proxy(resolver, proxy)` mirrors
the existing `with_nip05_resolver` (`http.rs:84-95`), and both composition sites have the
settings in scope.

The resolved proxy is stored as `Option<String>` and parsed per fetch, so a bad scheme is a
verification `Error` naming the scheme (`unsupported proxy protocol socks5: for NIP-05`) rather
than a daemon that refuses to boot because `HTTPS_PROXY` is set for other tools. The struct
carries both resolvers by role: `nip05_guarded_resolver` (`GuardedResolver`) for the direct
path, and `nip05_tunnel_resolver` (the undecorated `Arc<dyn Resolve>`) for the tunnel, which
must apply v3's "refuse when **any** address is private" rule rather than the guard's
filter-then-connect.

### D3 — Read once at composition, not per request

v3 re-reads settings and the environment on every request —
`origin/main:src/utils/settings.ts:108-136` (`watchSettings` hot-reloads the file) and
`origin/main:src/utils/nip05.ts:45-55` (`getVerificationAgent` re-reads `HTTPS_PROXY` each
time). This port departs from those lines deliberately: the rewrite loads settings once
(`crates/nostreamd/src/main.rs:121`) and owns no settings watcher
(`crates/nostream-config/src/lib.rs:17-19`), and an environment variable cannot change inside a
running process. `resolve_proxy` is therefore called once per process, at each composition
site, with the same injected lookup the stores use (`|key| std::env::var(key).ok()`).

Consequence, and the documented one: a change to `nip05.proxy` or `HTTPS_PROXY` takes effect
after a restart. `CONFIGURATION.md` says so in both rows.

### D4 — `nip05.proxy: null` is unset, the same as `disabled`

v3's type is optional and its rule is nil-tolerant —
`origin/main:src/utils/settings-config.ts:1430` (`isNil(nip05Proxy) || …`) and
`origin/main:src/@types/settings.ts:449` (`proxy?: Nip05Proxy`) — so `null` is legal in a v3
document. If the rewrite's shape walk reported it as an error, `load` would discard the whole
operator document and run the shipped defaults (`crates/nostream-config/src/load.rs:441-451`),
and a migrated file that writes `proxy:` would change how verification egresses.

The port therefore carves one exception into the shape walk's null rule
(`crates/nostream-config/src/validate.rs:601-607`, "Expected …, got null") for the single path
`nip05.proxy`, on the `admin.passwordHash` precedent (`validate.rs:578-580`): the document
validates, serde maps `null` to `None`, and `resolve_proxy` treats `None` exactly as
`disabled`. The exception is one path and null only: every other leaf keeps its null error, and
a wrong type at this path keeps `Expected string, got number` (the string-only value rule is
silent for a non-string).

### D5 — One redirect is followed, and the direct path's off-by-one is corrected

`MAX_REDIRECTS` is 1 (`crates/nostream-core/src/nip05.rs:132`), matching v3's
`maxRedirects: 1` (`origin/main:src/utils/nip05.ts:21`, `:197`). reqwest's
`attempt.previous()` includes the initial URL (`reqwest-0.12.28/src/redirect.rs:134-137`), so
the direct path's `len() >= max_redirects` refused the **first** hop: the NIP-05 fetch followed
no redirect at all. The tunnel follows one hop, each as a new tunnel — fresh resolution, fresh
pin, fresh TLS name — and the direct path's operator becomes `>` in the same change, so the two
paths agree.

The rule has one owner: the statuses followed, the hop budget and the `too many redirects` text
live in `redirect_decision`, and the refusal and body-cap texts in `refused_redirect` and
`body_over_cap`, next to `is_redirect_target_safe` in `crates/nostream-services/src/http.rs`;
the direct reqwest policy and the tunnel both call them, and a pure test
(`http::tests::nip05_redirect_decision`) pins the boundary. The two transports stay two (D1).

The statuses followed are reqwest's five (301/302/303/307/308) with a `Location`, which is what
the direct path does; a 3xx without `Location`, or any other status, is returned as a status.

### D6 — No connection pooling

v3 keeps one agent per proxy URL alive (`origin/main:src/utils/nip05.ts:36-43`), so
sequential verifications against one origin reuse DNS, TCP and TLS. The port opens one TCP and
TLS connection per hop and closes it after the response. A pool would need per-origin lifetime,
eviction and its own tests, and the load is one GET per verification, batched by maintenance
(`crates/nostream-services/src/workers/maintenance.rs:373-389`). The cost is one extra
handshake per verification. A follow-up issue if measurements make it matter.

## Consequences

A deployment that sets `nip05.proxy: pin` and `HTTPS_PROXY` now reaches the proxy with
`CONNECT <checked address>:<port>` and no host name in the request, and verifies the origin's
certificate against the host name; a certificate for another name, a proxy that refuses or
cannot be reached, a name with any private address, and a setup or request deadline all fail
the verification closed — `CoreError::Fetch`, hence `VerificationOutcome::Error`, so the row
keeps its previous verification and the admin answers 502 (R14). There is no path from a failed
CONNECT back to a direct connection.

A deployment with `disabled` (the default) or no proxy URL now goes direct even when
`HTTPS_PROXY` is set: the per-request client calls `.no_proxy()`, and the request never touches
the proxy. That is a behaviour change for anyone who had been relying on the environment
variable; it is the point of the setting.

The tunnel is bounded like v3's: one 10 s setup deadline around resolve, proxy connect
and the CONNECT reply (v3's two 10 s deadlines, `CONNECT_TIMEOUT_MS` and
`DEFAULT_SETUP_TIMEOUT_MS`, are subsumed by one); an 8 KiB reply-head cap measured without the
terminator; and one `timeout_ms` around TLS, request and body. An `https:` proxy URL wraps the
proxy socket in the same TLS configuration with `ServerName` = the proxy host.

Out of scope: SOCKS proxies, `NO_PROXY`, proxy client certificates and HTTP/2 CONNECT (the
capture supports none of them), and the shared `HttpClient`'s environment-proxy behaviour,
which is not NIP-05's.
