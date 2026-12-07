# ADR 0027: The admin limiter fails closed, behind an injectable seam

- **Status:** accepted (job 063, issue #1190)
- **Deciders:** the rewrite team, on this job's spec
- **Date:** 2026-12-07

## Context

ADR 0014 D14 put the admin's rate limiting on the tree's shared limiter and recorded why the
slot took the concrete `RateLimiter`: "the trait alone admits any implementor (the test double
implements it), so a private store could still have been written beside it. Taking the concrete
shared limiter is what makes the store's own refusal rule the only reachable one"
(`0014-admin-http-surface.md:236-240`).

Two facts that record could not see:

1. **The error arm failed open.** `AdminState::hit_rate_limit`
   (`crates/nostream-admin/src/state.rs:561-586` at the base of this job) matched
   `limiter.hit(...)` with `Err(error) => { warn; false }` — not limited — so a store error
   admitted the request and the handler answered it (a `401` for `GET /admin/session` without a
   session). The wire refuses the same error at both of its levels: the connection level
   returns `true` under "Fail closed: an unavailable store must not admit an unlimited client"
   (`crates/nostream-relay/src/relay.rs:410-418`), and the event level refuses with a reason
   frame (`crates/nostream-relay/src/handlers/event.rs:96-103`). Issue #1190 asked the admin to
   match.
2. **The arm was untestable.** `LimiterSlot` holds the concrete `RateLimiter` and builds it
   itself inside `hit_rate_limit` (`state.rs:161-163`, `:568-574`), so no test can inject a
   store whose `hit` errors — the fail-open policy was latent, reachable in production only
   through a poisoned mutex.

The wire already solved the second problem: `RateLimits` holds its four limiters as
`Arc<dyn Limiter>` and exposes `RateLimits::with_limiter(limiter, settings)`
(`crates/nostream-relay/src/limits.rs:516-525`, `:548-563`), which is how its own failing-store
test drives `nostream_relay::testing::FailingLimiter`
(`crates/nostream-relay/tests/limits.rs:1116-1171`).

## Decisions

### D21 — A limiter error refuses the admin request

`hit_rate_limit` returns `true` (limited) on `Err`, keeping the `tracing::warn!` with the
wire's refusing shape. The refusal rides the admin's one existing channel: the guard's
`too_many_requests()` answers `429 {"error":"Too many requests"}`
(`crates/nostream-admin/src/controllers/admin_rate_limit_middleware.rs:20-22`). No new status,
body, or error variant is added — the admin's guard is `bool`-shaped
(`is_rate_limited -> bool`, `crates/nostream-admin/src/utils/rate_limit.rs:32`), so a distinct
"rate limiter unavailable" body like the wire's event level would be a new surface, and #1190
asks for the wire's *posture*, which at the connection level is the ordinary refusal channel
too. The latent `None` arm — a slot with no limiter, `state.rs:576-578` at the base — refuses
the same way rather than answering.

### D22 — The seam: an injectable limiter on `AdminStateConfig`

`AdminStateConfig` gains `pub limiter: Option<Arc<dyn Limiter>>` and `LimiterSlot.limiter`
becomes `Option<Arc<dyn Limiter>>`; `AdminState::with_random` seeds the slot from the config,
and the strategy-compare-and-rebuild block keeps building
`RateLimiter::from_settings(settings, clock)` behind the trait when the slot is empty or the
strategy changed, comparing `limiter.strategy()` exactly as before so the live switch D14
recorded still switches. Production passes `None` everywhere — the daemon's `compose`
(`crates/nostreamd/src/admin_http.rs:71-86`) and the MCP test harness
(`crates/nostream-mcp/tests/common/mod.rs:256-274`) — so the limiter the admin runs is still
exactly what `limits.rateLimiter.strategy` selects. A test passes
`Some(Arc::new(FailingLimiter))` through the admin harness's `Fixture`
(`crates/nostream-admin/tests/common/mod.rs:60-84`), the same field shape every other seam on
that struct takes. The field is public because the admin's integration tests are an external
crate; nothing is `#[cfg(test)]`-gated, matching the wire's ungated `with_limiter`.

### D23 — Why D14 is amended, and what of it holds

D14's lesson was aimed at a **third store written beside the shared one** — the private
`HashMap<key, VecDeque<instant>>` of the first cut. The trait in the slot reopens the *type*
the slot holds, not that door: production's only path is still `from_settings`, the injected
limiter is a test double over the same trait the wire injects through, and no admin code writes
a store of its own. What D14 said about the trait ("the trait alone admits any implementor") is
true, and it is why the amendment is recorded rather than quietly contradicted: the implementor
the seam admits is now deliberate, chosen for the error path D14 had no way to test. **Amended by #1190** — `0014-admin-http-surface.md` D14 gains the pointer sentence in the same change;
D14's refusal-rule and strategy-switch sentences are untouched and still hold.

## Consequences

An admin request whose limiter store errors is refused with `429 Too many requests` rather than
answered — the wire's connection-level posture, at the cost that a genuine store outage reads
to an operator like client backoff (the wire's event level carries a distinct reason; the
admin's `bool` guard does not, and that is D21's recorded trade). The flip changes posture, not
observed production behaviour: the concrete limiters return `Err` only on a poisoned mutex, so
the policy was latent — which is exactly why the seam exists. The oracle
`a_failing_store_refuses_the_admin_request` (`crates/nostream-admin/tests/rate_limit.rs`)
injects `FailingLimiter` and pins the refusal; the existing trip, scope, whitelist and
strategy-switch tests pin everything the seam must not move.
