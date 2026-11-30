-- Two account-side fences, both new tables or functions only (no change to a table another
-- migration locks, so this one cannot deadlock with live traffic).
--
-- 1. identity_deletion_claim: retention deletes a provider user outside the database, so the
--    database records that deletion has begun. Account closure claims the (provider, subject)
--    before it deletes the provider user, after checking no other account holds the link; the
--    live write paths (a provider link, a provider sign-up) refuse a claimed subject. Both sides
--    take the same advisory lock first, so a link and a claim of one subject are serialized and
--    one of them sees the other. The claim is removed when the link is dropped after a successful
--    deletion, and stays (blocking new links) while the deletion is retried.
CREATE TABLE identity_deletion_claim (
    provider text NOT NULL,
    subject text NOT NULL,
    account_id bytea NOT NULL,
    claimed_at_ms bigint NOT NULL,
    PRIMARY KEY (provider, subject)
);
GRANT SELECT, INSERT, DELETE ON identity_deletion_claim TO df_accounts;

-- 2. trial_claim_holds: the ledger's trigger on finance.trial_grant asserts, read-only, that the
--    account's claim (accounts.claim_trial, run once by the grant's own transaction) is in place
--    for this key. Admission is decided once, by claim_trial; the trigger only refuses a plan that
--    skipped it.
CREATE FUNCTION trial_claim_holds(p_account_id bytea, p_key bytea) RETURNS boolean
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, accounts, pg_temp
AS $$
    SELECT EXISTS (SELECT 1 FROM accounts.account
                   WHERE account_id = p_account_id AND trial_granted_key = p_key
                     AND email_verified_at_ms IS NOT NULL)
$$;
REVOKE ALL ON FUNCTION trial_claim_holds(bytea, bytea) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance') THEN
        GRANT USAGE ON SCHEMA accounts TO df_finance;
        GRANT EXECUTE ON FUNCTION trial_claim_holds(bytea, bytea) TO df_finance;
    END IF;
END $$;
