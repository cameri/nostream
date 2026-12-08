---
---

fix(admin): bound the login verification wait (#1188)

A login that cannot get one of the four verification permits within
`LOGIN_VERIFICATION_WAIT` (3 s) is now refused `503 {"error":"Service unavailable"}` instead of
queueing behind a burst without bound; a login that gets a permit verifies exactly as before.
The bound is exercised through the new `AdminStateConfig.login_verifier` seam, which production
passes `None` to, and `crates/nostream-admin/tests/login_pool.rs` pins the refusal, an honest
burst, and the `ADMIN_PASSWORD` override answering while every permit is held. Job 064; ADR 0028
amends ADR 0014 D15.
