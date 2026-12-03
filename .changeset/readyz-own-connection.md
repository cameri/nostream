---
---

fix(readyz): probe Postgres on a connection the readiness check owns

`pingDatabase()` took a connection from the master pool, whose `max` is 3. Three
queries that never completed held every slot, so the readiness ping waited for an
acquire (up to 60s) behind a 3s race that neither cancelled nor released anything:
`/readyz` answered `database: {ok:false}` against a database that answered a fresh
client in milliseconds, until the process was restarted.

The ping now opens its own client from the master connection config, bounded by
`ADMIN_DEPENDENCY_PING_TIMEOUT_MS` for connect, query and statement, and destroys
that connection when the timeout fires instead of leaving it open. `/readyz` itself
is unchanged: same endpoint, same JSON, same 200/503.
