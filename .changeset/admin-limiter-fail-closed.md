---
---

fix(admin): refuse the admin request when its rate limiter store fails (#1190)

`AdminState::hit_rate_limit` answered a limiter error as "not limited", so an unavailable store admitted the request and the handler answered it — a `401` for `GET /admin/session` without a session — where the wire refuses the same error at both of its levels. The error arm now refuses, and so does a slot with no limiter: both answer the admin's one refusal channel, `429 {"error":"Too many requests"}`, and log through the existing `admin rate limiter unavailable` warning. The limiter is injectable through `AdminStateConfig.limiter`; production passes `None`, so `RateLimiter::from_settings` still builds the store `limits.rateLimiter.strategy` selects, and `a_failing_store_refuses_the_admin_request` drives `nostream_relay::testing::FailingLimiter` through that seam. Recorded in ADR 0027 (D21–D23), which amends 0014 D14.
