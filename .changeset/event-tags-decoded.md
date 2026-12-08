---
---

storage: store `event_tags.tag_value` decoded on both write paths (#1430)

The `process_event_tags()` trigger wrote `trim((tag_element->1)::text, '"')`, the JSON-escaped text, while the backfill in the same migration wrote `->>1`, the decoded text, so `event_tags` held two spellings of the same value. Postgres answers a `#g` prefix from `tag_value LIKE <prefix>%`, so an event whose tag contained a backslash matched or not depending on which path wrote its row. The trigger now stores the decoded form, and the events the old trigger wrote are rebuilt from `events.event_tags`, the table's only source of truth. Events are rebuilt whole because a tag name can appear twice on one event with different values, so a row-level rewrite has no unambiguous source row.
The migration holds `LOCK TABLE events IN EXCLUSIVE MODE` while it reads and rebuilds, so an event write cannot commit an escaped row after the stale set is taken; event writes wait for the duration of the scan and rewrite, reads are unaffected.

