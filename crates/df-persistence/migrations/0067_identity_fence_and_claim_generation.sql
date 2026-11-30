-- The deletion fence of #1358, round 8. Touches only identity_link and
-- identity_deletion_claim (migration 63 holds the account side), each migration in its own
-- transaction so none holds both the account and identity_link locks (see migration 56).
--
-- 1. A BEFORE INSERT trigger on identity_link takes the per-subject advisory lock the claim path
--    takes and refuses a subject that has a deletion claim, for every writer, a previous release
--    included; the lock is held to the end of the inserting transaction, so a claim and a link of
--    one subject are serialized and whichever runs second sees the other.
-- 2. A claim may belong to nobody (a provider user no account records), carries a generation that
--    is bumped when the same claimant takes it over after its lease (so a worker that was taken
--    over cannot complete or release its successor's claim), and takeover updates the row, so the
--    service role needs UPDATE on it.
ALTER TABLE identity_deletion_claim ALTER COLUMN account_id DROP NOT NULL;
ALTER TABLE identity_deletion_claim ADD COLUMN IF NOT EXISTS generation bigint NOT NULL DEFAULT 1;
GRANT UPDATE ON identity_deletion_claim TO df_accounts;

CREATE OR REPLACE FUNCTION identity_link_refuses_claimed_subject() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path = pg_catalog, accounts, pg_temp
AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.provider || ':' || NEW.subject, 0));
    IF EXISTS (SELECT 1 FROM accounts.identity_deletion_claim
               WHERE provider = NEW.provider AND subject = NEW.subject) THEN
        RAISE EXCEPTION 'identity subject is being deleted at its provider'
            USING ERRCODE = 'check_violation', CONSTRAINT = 'identity_subject_being_deleted';
    END IF;
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION identity_link_refuses_claimed_subject() FROM PUBLIC;
DROP TRIGGER IF EXISTS identity_link_not_claimed ON identity_link;
CREATE TRIGGER identity_link_not_claimed BEFORE INSERT ON identity_link
    FOR EACH ROW EXECUTE FUNCTION identity_link_refuses_claimed_subject();
