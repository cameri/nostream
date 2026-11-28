---
'nostream': patch
---

fix(subscriptions): stop an aborted REQ from stranding its database connection

A REQ aborted before its query was running (a CLOSE, a closed socket or a rate-limit refusal that lands while the read waits for a pooled connection) destroyed knex's stream too early. Before knex held a connection the release threw the `__knexUid` TypeError the web worker logs as "Unable to acquire connection"; before pg had submitted the queued query the cursor close was a no-op, so pg ran it afterwards and the connection sat `active` in `ClientRead` for good. Each one cost a connection until the pool was full and every REQ on that worker hung. The read is now aborted through a wrapper that ends the subscription at once and closes the cursor only when that is safe, and a REQ aborted before its query starts no longer starts one.
