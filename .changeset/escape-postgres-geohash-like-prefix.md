---
---

fix(storage): escape LIKE metacharacters in Postgres geohash prefix queries

The Postgres event query composer built `#g` wildcard prefixes as `format!("{prefix}%")` and emitted `event_tags.tag_value LIKE $n` without escaping `\`, `%`, or `_`, so a prefix containing those characters over-matched compared to LMDB's `str::starts_with` and `Filter::matches` across event queries, counts, and reconciliation scans. Prefix bounds now escape `\`, `%`, and `_` and emit `LIKE $n ESCAPE E'\\'`, matching LMDB and `Filter::matches` for decoded `event_tags` values (including `_` and `%`, and preventing `\` in a prefix from acting as a `LIKE` escape). A deliberate limit: wire `#g` validation still restricts client prefixes to base32 geohashes, and Postgres's capture-pinned `process_event_tags` trigger (`migrations/20240108130100_add_event_tags_table.sql:23`) writes JSON-escaped text into `event_tags.tag_value` for newly inserted tag values carrying `\`, `"`, or control escapes (affecting exact and prefix queries alike, left unchanged to preserve `tests/fixtures/schema.json` schema parity).
