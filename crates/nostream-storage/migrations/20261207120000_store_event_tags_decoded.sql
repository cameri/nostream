-- `event_tags.tag_value` was written in the JSON-escaped form by the trigger
-- (`trim((tag_element->1)::text, '"')`) while the backfill in
-- `20240108130100_add_event_tags_table.sql` wrote the decoded form (`->>1`), so one table held
-- two spellings and a `#g` prefix could not match a value containing a backslash.
--
-- Writers are excluded for the length of this migration: a transaction still running the old
-- trigger when the stale set is read would commit an escaped row after it, and nothing would
-- rewrite it. `EXCLUSIVE` lets reads through and blocks `INSERT`/`UPDATE`/`DELETE` on `events`,
-- so an event either commits before the lock (and is visible to the rebuild) or resumes after
-- the commit with the replacement body. The lock lasts as long as the scan and rewrite below.
LOCK TABLE events IN EXCLUSIVE MODE;

CREATE OR REPLACE FUNCTION process_event_tags() RETURNS TRIGGER AS $$
    DECLARE
      tag_element jsonb;
      tag_name text;
      tag_value text;
    BEGIN
      DELETE FROM event_tags WHERE event_id = OLD.event_id;

      IF TG_OP = 'INSERT' OR TG_OP = 'UPDATE' THEN
        FOR tag_element IN SELECT jsonb_array_elements(NEW.event_tags)
        LOOP
          tag_name := tag_element->>0;
          tag_value := tag_element->>1;
          IF length(tag_name) = 1 AND tag_value IS NOT NULL AND tag_value <> '' THEN
            INSERT INTO event_tags (event_id, tag_name, tag_value) VALUES (NEW.event_id, tag_name, tag_value);
          END IF;
        END LOOP;
      END IF;

      RETURN NEW;
    END;
    $$ LANGUAGE plpgsql;

-- Rebuild whole events, not individual rows: a tag name can appear twice on one event with
-- different values (`p`), so a row-level rewrite has no unambiguous source row. An event is
-- stale when any of its rows still holds the escaped spelling of one of its own tags.
-- A JSON null value loses its row, as it already did on the backfill path: the old trigger stored
-- the four characters `null` for it (`(tag_element->1)::text`), the decoded form is SQL NULL.
--
DO $$
DECLARE
    stale bytea[];
BEGIN
    SELECT array_agg(DISTINCT event_tags.event_id)
    INTO stale
    FROM event_tags
    JOIN events ON events.event_id = event_tags.event_id
    CROSS JOIN LATERAL jsonb_array_elements(events.event_tags) AS tag_element
    WHERE tag_element->>0 = event_tags.tag_name
      AND trim((tag_element->1)::text, '"') = event_tags.tag_value
      AND (tag_element->>1) IS DISTINCT FROM event_tags.tag_value;

    IF stale IS NULL THEN
        RETURN;
    END IF;

    DELETE FROM event_tags WHERE event_id = ANY (stale);

    INSERT INTO event_tags (event_id, tag_name, tag_value)
    SELECT events.event_id, tag_element->>0, tag_element->>1
    FROM events
    JOIN unnest(stale) AS target(event_id) ON target.event_id = events.event_id
    CROSS JOIN LATERAL jsonb_array_elements(events.event_tags) AS tag_element
    WHERE length(tag_element->>0) = 1
      AND (tag_element->>1) IS NOT NULL
      AND (tag_element->>1) <> '';
END
$$;
