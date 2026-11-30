-- Round 7 of #1358 and #1346: the address a stored grant key was made for. This migration touches
-- only `account` (and functions): the identity fence is migration 67, in its own transaction, so
-- no migration holds the account and identity_link locks together (see migration 56).
--
-- verified_key_address is the normalized address the stored verified_email_key was made for.
-- claim_trial refuses unless it still equals the account's address, so a previous release that
-- changes the address without the key can never have a trial posted for the old address, and the
-- trial worker finds such accounts by comparing the two columns. Purge clears it with the address.
ALTER TABLE account ADD COLUMN verified_key_address text;
UPDATE account SET verified_key_address = email_normalized WHERE verified_email_key IS NOT NULL;

CREATE OR REPLACE FUNCTION claim_trial(p_account_id bytea, p_key bytea) RETURNS boolean
    LANGUAGE plpgsql VOLATILE SECURITY DEFINER
    SET search_path = pg_catalog, accounts, pg_temp
AS $$
BEGIN
    UPDATE accounts.account SET trial_granted_key = p_key, trial_due = false
    WHERE account_id = p_account_id AND status = 'active' AND email_verified_at_ms IS NOT NULL
      AND NOT trial_barred AND verified_email_key = p_key
      AND verified_key_address IS NOT DISTINCT FROM email_normalized
      AND (trial_granted_key IS NULL OR trial_granted_key = p_key);
    RETURN FOUND;
END
$$;

-- The read-only assertion of migration 60 is replaced by the claim inside the posting
-- transaction (hosted migration 108).
DROP FUNCTION trial_claim_holds(bytea, bytea);
