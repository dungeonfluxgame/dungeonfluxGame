-- The account side of "one trial per verified address, even after deletion" (decision 19).
--
-- Lock order: this migration touches only `account` (and reads the ledger); the identity_link
-- change is migration 57, in its own transaction. A live signup takes account then identity_link,
-- a live provider link takes identity_link then account; a migration that held both would
-- deadlock with one of them.

-- The email grant key is the value the finance ledger records when it grants a trial (an HMAC of
-- the normalized address under the service key). verified_email_key is the key of the account's
-- current verified address; trial_granted_key is the key the account's trial was granted under,
-- written in the grant's own transaction by claim_trial. trial_barred is sticky: set when the
-- account got a verified address whose key had already received a trial, so moving to another
-- address cannot undo it.
ALTER TABLE account ADD COLUMN verified_email_key bytea
    CHECK (octet_length(verified_email_key) = 32);
ALTER TABLE account ADD COLUMN trial_granted_key bytea
    CHECK (octet_length(trial_granted_key) = 32);
ALTER TABLE account ADD COLUMN trial_barred boolean NOT NULL DEFAULT false;
-- Set in the transaction that gives the account a verified address, cleared by claim_trial or
-- by the trial worker once it has an answer: the durable "grant this account its trial" step.
ALTER TABLE account ADD COLUMN trial_due boolean NOT NULL DEFAULT false;
CREATE INDEX account_trial_due ON account (account_id) WHERE trial_due;

-- The grant key of every deleted account that received a trial. The address itself is gone.
CREATE TABLE email_tombstone (
    email_digest bytea PRIMARY KEY CHECK (octet_length(email_digest) = 32),
    recorded_at_ms bigint NOT NULL
);
GRANT SELECT, INSERT ON email_tombstone TO df_accounts;

-- Reads of the ledger, for databases that have one. A release that predates claim_trial can
-- still post trial grants after this migration, so grants are read from the ledger when they
-- matter (purge, verification), not copied once. Without a ledger (accounts-only deployments and
-- tests) there is nothing to read.
CREATE FUNCTION ledger_grant_key(p_account_id bytea) RETURNS bytea
    LANGUAGE plpgsql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, accounts, pg_temp
AS $$
DECLARE
    v_key bytea;
BEGIN
    IF to_regclass('finance.trial_grant') IS NULL THEN
        RETURN NULL;
    END IF;
    EXECUTE 'SELECT email_grant_key FROM finance.trial_grant WHERE account_id = $1'
        INTO v_key USING p_account_id;
    RETURN v_key;
END
$$;

CREATE FUNCTION ledger_key_granted_to_another(p_key bytea, p_account_id bytea) RETURNS boolean
    LANGUAGE plpgsql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, accounts, pg_temp
AS $$
DECLARE
    v_found boolean;
BEGIN
    IF to_regclass('finance.trial_grant') IS NULL THEN
        RETURN false;
    END IF;
    EXECUTE 'SELECT EXISTS (SELECT 1 FROM finance.trial_grant '
         || 'WHERE email_grant_key = $1 AND account_id <> $2)'
        INTO v_found USING p_key, p_account_id;
    RETURN v_found;
END
$$;

REVOKE ALL ON FUNCTION ledger_grant_key(bytea), ledger_key_granted_to_another(bytea, bytea)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION ledger_grant_key(bytea), ledger_key_granted_to_another(bytea, bytea)
    TO df_accounts;

-- Grants already in the ledger: record them on their accounts, and keep the key of every closed
-- account's grant.
UPDATE account SET trial_granted_key = ledger_grant_key(account_id)
WHERE trial_granted_key IS NULL AND ledger_grant_key(account_id) IS NOT NULL;
INSERT INTO email_tombstone (email_digest, recorded_at_ms)
SELECT trial_granted_key, created_at_ms FROM account
WHERE status = 'closed' AND trial_granted_key IS NOT NULL
ON CONFLICT DO NOTHING;

-- Trial admission, called by the ledger inside the grant's own transaction: the account is
-- locked and checked (active, verified at exactly this address, not barred) and the grant key is
-- recorded on it, or the grant is refused and the ledger rolls back. The ledger role holds
-- nothing else here.
CREATE FUNCTION claim_trial(p_account_id bytea, p_key bytea) RETURNS boolean
    LANGUAGE plpgsql VOLATILE SECURITY DEFINER
    SET search_path = pg_catalog, accounts, pg_temp
AS $$
BEGIN
    UPDATE accounts.account SET trial_granted_key = p_key, trial_due = false
    WHERE account_id = p_account_id AND status = 'active' AND email_verified_at_ms IS NOT NULL
      AND NOT trial_barred AND verified_email_key = p_key
      AND (trial_granted_key IS NULL OR trial_granted_key = p_key);
    RETURN FOUND;
END
$$;

REVOKE ALL ON FUNCTION claim_trial(bytea, bytea) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance') THEN
        GRANT USAGE ON SCHEMA accounts TO df_finance;
        GRANT EXECUTE ON FUNCTION claim_trial(bytea, bytea) TO df_finance;
    END IF;
END $$;
