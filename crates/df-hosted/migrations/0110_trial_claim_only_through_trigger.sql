-- The ledger role reaches the account store's trial claim only through the SECURITY DEFINER
-- trigger on finance.trial_grant (migration 108), never by calling it. A database that an
-- earlier build of this series granted the claim to directly (a grant migration 102 no longer
-- makes) loses it here; the account store's migration 68 revokes the same when it runs later.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance')
       AND to_regprocedure('accounts.claim_trial(bytea,bytea)') IS NOT NULL THEN
        REVOKE EXECUTE ON FUNCTION accounts.claim_trial(bytea, bytea) FROM df_finance;
        REVOKE USAGE ON SCHEMA accounts FROM df_finance;
    END IF;
END $$;
