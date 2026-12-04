---
---

web: set Helmet's security header defaults on the admin surface

The admin console sends the eleven headers v3's Helmet defaults sent — HSTS, `nosniff`,
`SAMEORIGIN`, `no-referrer` and the rest — on every response the admin router produces,
including its 404s. The Prometheus scrape and the WebSocket 101 stay outside the layer.
