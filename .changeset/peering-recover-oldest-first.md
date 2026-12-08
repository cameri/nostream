---
'nostream': patch
---

fix(peering): reconcile the oldest stuck peer invoices first

`recover()` now pages through every stale `PAYING` peer invoice oldest-first using `(payment_activity_at, payment_hash)` keyset pagination, instead of reading a single newest-first page of 100. A backlog larger than one page can no longer hide its oldest rows, so their budget reservations are released and the admin console stops showing them as permanently stuck.
