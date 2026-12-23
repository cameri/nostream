---
---

refactor(storage): share the Postgres users column list between users.rs and migration.rs

`postgres/migration.rs` carried its own copy of `USER_COLUMNS` alongside `postgres/users.rs`'s `find_by_pubkey` select list, allowing the two descriptions of `users` to drift. `USER_COLUMNS` is now defined once in `postgres/users.rs` and imported by `postgres/migration.rs`, which appends `tos_accepted_at` as the one column omitted by `repositories::User`. A deliberate limit: single-column reads such as `get_balance_by_pubkey` keep their narrow projections rather than loading the full row.
