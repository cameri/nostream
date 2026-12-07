# ADR 0028: The login verification wait is bounded

- **Status:** accepted (job 064, issue #1188)
- **Deciders:** the rewrite team, on this job's spec
- **Date:** 2026-12-07

## Context

ADR 0014 D15 moved login verification onto the blocking pool behind a `Semaphore` of
`MAX_CONCURRENT_LOGIN_VERIFICATIONS` (4) — and said nothing about how long a login may *wait*
for one. At the base of this job (`1455acc3`), `AdminState::verify_admin_password`
(`crates/nostream-admin/src/state.rs:744-750`) is `acquire_owned().await` with no timeout, so a
burst of unauthenticated `POST /admin/login` attempts holds all four permits and every later
login queues behind it: issue #1188 measured the fifth of five concurrent verifications at
5.21 s in the release profile where the first four took 3.31–3.46 s, and one address's ten
attempts are enough to hold the whole pool. The per-address login limiter
(10 per 900,000 ms, `resources/default-settings.yaml:295-298`) does not bound this — the pool
is global across addresses, and a single address is allowed ten attempts. The capture had no
pool and no bound at all (`src/admin/password-admin-auth-provider.ts:26-55` answers only
`400`/`401`/`200`/`500`), so the unbounded queue is a rewrite addition, and the issue's
"capture's error shape" has no captured instance to copy: the only shape the capture and the
tree share on this surface is the `{"error":"<message>"}` JSON body `error_message` renders
(`crates/nostream-admin/src/controllers/with_admin_controller_request_handler.rs:45-47`).

One verification costs ~1.5 s in the test profile (job 064's recon, per-test timestamps over
a builder run), 1.77 s in the dev profile (D15's own figure) and 3.31–3.46 s in release (the
issue's figure) — one scrypt at Node's parameters (N=16384, r=8, p=1, 64-byte key,
`crates/nostream-admin/src/utils/password.rs:23-26`), unchanged by this record.

## Decisions

### D24 — The wait is bounded at three seconds

`LOGIN_VERIFICATION_WAIT: Duration = Duration::from_secs(3)`, named in
`crates/nostream-admin/src/state.rs` beside `MAX_CONCURRENT_LOGIN_VERIFICATIONS`. The permit
acquisition is wrapped in `tokio::time::timeout(LOGIN_VERIFICATION_WAIT, ...)`; a login whose
wait elapses answers through D25's refusal, and a login that gets a permit verifies exactly
as D15 recorded — the permit still covers the whole `spawn_blocking` verification, the pool
stays 4, the scrypt parameters stay Node's.

Three seconds caps the wait, not an attempt: it sits below one release-profile verification
(3.31–3.46 s) and above one dev (1.77 s) verification, about two test-profile (1.5 s) ones;
it is the longest wait a login may spend queued, not the cost of an attempt. What
that buys: an honest five-burst still completes in the dev and test profiles (the fifth queues
roughly one attempt for the first finisher's permit), and in the release profile the fifth may
be refused at the bound — the recorded trade, because the alternative is the base's unbounded
queue, and a refused retry lands on the permit the first finisher has just freed. Either way,
an operator's sign-in during a burst is *answered* within three seconds instead of queueing
behind a burst that can be as deep as the attacker cares to make it.

### D25 — The refusal is `503 {"error":"Service unavailable"}`

The refusal rides `error_message(StatusCode::SERVICE_UNAVAILABLE, "Service unavailable")`
(`with_admin_controller_request_handler.rs:45-47`). `503`, not `429`, because the two mean
different things on this surface: the `429` the login limiter answers
(`crates/nostream-admin/src/controllers/admin_rate_limit_middleware.rs:19-21`, capture parity
in `src/handlers/request-handlers/admin-rate-limit-middleware.ts:9-11`) says *this client asked
too often*, while a login refused because the process's verification capacity is busy says the
opposite — the server is the constrained party, which is `503`'s meaning. The body is new (the
capture never had this case), in the tree's `{"error":"<message>"}` shape, with a message
distinct from `"Too many requests"` so an operator can tell a capacity refusal from a rate
trip apart in one line of output. No `Retry-After` and no log line: the limiter's own refusal
logs nothing per hit, and the answer is client-visible.

### D26 — The verifier seam: `AdminStateConfig.login_verifier`

`AdminStateConfig` gains `pub login_verifier: Option<LoginVerifier>`, where
`pub type LoginVerifier = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>` mirrors
`verify_admin_password_hash(password, stored) -> bool`
(`crates/nostream-admin/src/utils/password.rs:42`). The field is public and ungated — the
admin's integration tests are an external crate — the same shape the limiter seam took (ADR
0027's `AdminStateConfig.limiter`, written with job 063). `AdminState` resolves it once at
construction: the injected verifier, or the production `verify_admin_password_hash` when
`None`, so the pooled call site calls exactly one function inside `spawn_blocking`.
Production passes `None` at every construction site (the daemon's `compose`, the admin and
MCP test harnesses), and the admin harness's `Fixture` gains `login_verifier` to thread a
double in.

To carry the third state, `verify_admin_password` returns
`LoginVerification::{Verified, Failed, Unavailable}`: `Failed` — mismatch, malformed hash,
panicked task, closed semaphore — keeps today's `401` arm; `Unavailable` is the elapsed wait,
and the handler answers it with D25's `503`. The `ADMIN_PASSWORD` override path stays a
synchronous byte compare before the pool is ever consulted (D15's own decision, unchanged).

## Consequences

A login that cannot get a verification permit within three seconds answers
`503 {"error":"Service unavailable"}` instead of queueing indefinitely; an honest burst still
signs in wherever a permit frees inside the bound. The oracle
`crates/nostream-admin/tests/login_pool.rs` pins both arms: a blocking double holds four
permits and exactly one of five concurrent logins is refused at the bound (that login's
latency is the test's assertion), and a fast double lets an honest five-burst sign in with no
refusal. The seam costs one public field and one type alias, used only by tests in production
terms (`None` everywhere). **Amended by #1188** — `0014-admin-http-surface.md` D15 gains the
pointer paragraph in the same change; everything D15 decided about the verification itself —
the offload, the pool size, the override-first order — holds.
