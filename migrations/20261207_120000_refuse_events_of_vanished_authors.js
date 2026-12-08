// A request to vanish deletes the events its author has and sets users.is_vanished. The check of that flag and the
// insert of an event are separate statements, so an event that passed the check could be inserted after the deletion
// and stay. The check is repeated here, in the insert itself, under a shared lock on the author's users row: the vanish
// takes the same row to set the flag, so an insert either commits before the flag is set (and the deletion that follows
// removes it) or runs after it and is refused. Kind 62, the request itself, is the one event a vanished author may
// still store.
exports.up = async function (knex) {
  await knex.raw(`
    CREATE OR REPLACE FUNCTION refuse_event_of_vanished_author() RETURNS TRIGGER AS $$
    DECLARE
      author_vanished boolean;
    BEGIN
      IF NEW.event_kind = 62 THEN
        RETURN NEW;
      END IF;

      -- FOR SHARE locks the row whatever the flag says, which is what makes the flag change wait for this insert.
      SELECT is_vanished INTO author_vanished FROM users WHERE pubkey = NEW.event_pubkey FOR SHARE;

      IF author_vanished IS TRUE THEN
        RETURN NULL;
      END IF;

      RETURN NEW;
    END;
    $$ LANGUAGE plpgsql;
  `)

  await knex.raw(`
    CREATE TRIGGER refuse_event_of_vanished_author
    BEFORE INSERT ON events
    FOR EACH ROW EXECUTE PROCEDURE refuse_event_of_vanished_author();
  `)
}

exports.down = async function (knex) {
  await knex.raw('DROP TRIGGER IF EXISTS refuse_event_of_vanished_author ON events')
  await knex.raw('DROP FUNCTION IF EXISTS refuse_event_of_vanished_author()')
}
