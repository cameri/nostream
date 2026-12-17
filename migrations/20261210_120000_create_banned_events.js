// Events a relay manager banned over NIP-86. The table is what the message handler checks before it accepts an event.
// The trigger repeats the check in the insert itself, so the paths that do not go through the handler (event import,
// NIP-77 and peering sync) refuse a banned event as well.
exports.up = async function (knex) {
  await knex.schema.createTable('banned_events', (table) => {
    table.binary('event_id').primary()
    table.text('reason').nullable()
    table.timestamp('banned_at', { useTz: true }).notNullable().defaultTo(knex.fn.now())
  })

  await knex.raw(`
    CREATE OR REPLACE FUNCTION refuse_banned_event() RETURNS TRIGGER AS $$
    BEGIN
      IF EXISTS (SELECT 1 FROM banned_events WHERE event_id = NEW.event_id) THEN
        RETURN NULL;
      END IF;

      RETURN NEW;
    END;
    $$ LANGUAGE plpgsql;
  `)

  await knex.raw(`
    CREATE TRIGGER refuse_banned_event
    BEFORE INSERT ON events
    FOR EACH ROW EXECUTE PROCEDURE refuse_banned_event();
  `)
}

exports.down = async function (knex) {
  await knex.raw('DROP TRIGGER IF EXISTS refuse_banned_event ON events')
  await knex.raw('DROP FUNCTION IF EXISTS refuse_banned_event()')
  await knex.schema.dropTable('banned_events')
}
