---
---

fix(nostreamd): keep an INFO line that follows a filter-disabled `log` check (#1426)

The rmcp cap was a per-layer filter, and `tracing-subscriber` records a per-layer filter's answer in a thread-local that only the next dispatched event clears. sqlx asks `log::log_enabled!(target: "sqlx::query", Debug)` after every statement, `try_init`'s `LogTracer` turns that into an `enabled` call the filter refuses, and the next INFO line on that thread — its callsite interest already cached — read the stale `false` and was dropped, which is how every Postgres start lost `the acceptor is listening`. The cap is now a global filter chained onto the `EnvFilter` and carrying its max-level hint, so every emitting layer sits above it.
