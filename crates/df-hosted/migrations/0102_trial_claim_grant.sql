-- The posting boundary: every trial_grant row, whichever plan inserts it, needs the account's
-- claim in the same transaction. The service role can only reach trial_grant through
-- finance.commit_event, so no caller-built plan posts a trial without it. A row without an
-- email key (evidence waiting to be rebuilt) carries no address to claim. If the accounts schema
-- is missing the claim call fails, which refuses the grant.
CREATE FUNCTION finance.require_account_claim() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
    IF NEW.email_grant_key IS NOT NULL
       AND NOT accounts.claim_trial(NEW.account_id, NEW.email_grant_key) THEN
        RAISE EXCEPTION 'trial grant refused: the account is not eligible'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION finance.require_account_claim() FROM PUBLIC;
CREATE TRIGGER trial_grant_requires_account_claim BEFORE INSERT ON finance.trial_grant
    FOR EACH ROW EXECUTE FUNCTION finance.require_account_claim();
