-- Every write to a users row advances this sequence, so the membership-list publisher can
-- skip re-scanning the users rows when the revision it last read has not moved. Sequence
-- state is non-transactional, so a rolled-back write only costs one extra scan.
CREATE SEQUENCE users_revision_seq;
SELECT nextval('users_revision_seq');

CREATE OR REPLACE FUNCTION bump_users_revision() RETURNS TRIGGER AS $$
BEGIN
    PERFORM nextval('users_revision_seq');
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER users_revision_bump
AFTER INSERT OR UPDATE OR DELETE ON users
FOR EACH ROW EXECUTE FUNCTION bump_users_revision();
