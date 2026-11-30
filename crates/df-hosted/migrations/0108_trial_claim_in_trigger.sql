-- The trial_grant trigger is the one place admission is decided: it runs accounts.claim_trial in
-- the posting transaction, so every writer (this release, a previous one, a hand-built plan) is
-- admitted or refused by the same rule at the moment of commit, and the account's claim and the
-- ledger rows commit or roll back together. A refusal raises FN007, which the ledger service
-- reports as an account refusal. Replaces the body from 0102.
CREATE OR REPLACE FUNCTION finance.require_account_claim() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
    IF NEW.email_grant_key IS NOT NULL
       AND NOT accounts.claim_trial(NEW.account_id, NEW.email_grant_key) THEN
        RAISE EXCEPTION 'trial grant refused: the account is not eligible'
            USING ERRCODE = 'FN007';
    END IF;
    RETURN NEW;
END
$$;
