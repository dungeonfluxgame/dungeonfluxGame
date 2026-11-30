-- accounts.claim_trial records a grant on the account. The ledger role must not be able to call
-- it by itself (a committed claim with no ledger row would settle the account for good): only the
-- SECURITY DEFINER trigger on finance.trial_grant reaches it, inside the posting transaction, so
-- the claim and the credit exist together or not at all. Functions and privileges only.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance') THEN
        REVOKE EXECUTE ON FUNCTION claim_trial(bytea, bytea) FROM df_finance;
        REVOKE USAGE ON SCHEMA accounts FROM df_finance;
    END IF;
END $$;
