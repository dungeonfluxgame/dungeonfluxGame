-- Admin controls (`planning/admin-controls.md` sections 2 to 4): the new capability and audit
-- codes, a late retry may still consume its action proof, the suspension rows and the redactable
-- reason store. Touches only the accounts schema's operator tables and adds two tables.

-- Drops the one CHECK of `relation` whose definition mentions `needle` (the names Postgres chose
-- for the unnamed checks of 0035 are not relied on).
CREATE FUNCTION pg_temp.drop_check(relation regclass, needle text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    found_name text;
BEGIN
    SELECT conname INTO STRICT found_name FROM pg_constraint
        WHERE conrelid = relation AND contype = 'c'
        AND pg_get_constraintdef(oid) LIKE '%' || needle || '%';
    EXECUTE format('ALTER TABLE %s DROP CONSTRAINT %I', relation, found_name);
END;
$$;

SELECT pg_temp.drop_check('accounts.operator_grant', 'capabilities');
ALTER TABLE accounts.operator_grant ADD CONSTRAINT operator_grant_capabilities_check
    CHECK (cardinality(capabilities) BETWEEN 1 AND 17
        AND capabilities <@ ARRAY[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17]::smallint[]
        AND array_position(capabilities, NULL) IS NULL);

SELECT pg_temp.drop_check('accounts.operator_audit', 'action');
ALTER TABLE accounts.operator_audit ADD CONSTRAINT operator_audit_action_check
    CHECK (action BETWEEN 1 AND 32);

SELECT pg_temp.drop_check('accounts.operator_action_proof', 'action');
ALTER TABLE accounts.operator_action_proof ADD CONSTRAINT operator_action_proof_action_check
    CHECK (action BETWEEN 1 AND 32);

-- A retry after a crash between an action's effect and its audit may consume the proof late.
SELECT pg_temp.drop_check('accounts.operator_action_proof', 'consumed_at_ms');
ALTER TABLE accounts.operator_action_proof ADD CONSTRAINT operator_action_proof_consumed_check
    CHECK (consumed_at_ms IS NULL OR consumed_at_ms >= verified_at_ms);
CREATE UNIQUE INDEX operator_action_proof_operation ON accounts.operator_action_proof(operation_id);

-- One open row per account; the operation ids make suspend and unsuspend idempotent. The reason
-- is in `operator_reason` under the same operation id.
CREATE TABLE accounts.account_suspension (
    suspension_id bigserial PRIMARY KEY,
    account_id bytea NOT NULL CHECK (octet_length(account_id) = 16),
    operation_id bytea NOT NULL UNIQUE CHECK (octet_length(operation_id) = 16),
    suspended_at_ms bigint NOT NULL CHECK (suspended_at_ms >= 0),
    suspended_by bytea NOT NULL CHECK (octet_length(suspended_by) = 16),
    ended_at_ms bigint,
    ended_by bytea CHECK (octet_length(ended_by) = 16),
    end_operation_id bytea UNIQUE CHECK (octet_length(end_operation_id) = 16),
    CHECK ((ended_at_ms IS NULL) = (ended_by IS NULL)
        AND (ended_by IS NULL) = (end_operation_id IS NULL)),
    CHECK (ended_at_ms IS NULL OR ended_at_ms >= suspended_at_ms)
);
CREATE UNIQUE INDEX account_suspension_open ON accounts.account_suspension(account_id)
    WHERE ended_at_ms IS NULL;

-- Staff reasons for actions on customer accounts, kept apart from the append-only audit so a
-- deletion can redact them.
CREATE TABLE accounts.operator_reason (
    operation_id bytea PRIMARY KEY CHECK (octet_length(operation_id) = 16),
    target_account bytea NOT NULL CHECK (octet_length(target_account) = 16),
    reason text NOT NULL CHECK (char_length(btrim(reason)) BETWEEN 1 AND 500),
    recorded_at_ms bigint NOT NULL CHECK (recorded_at_ms >= 0),
    redacted_at_ms bigint CHECK (redacted_at_ms IS NULL OR redacted_at_ms >= recorded_at_ms)
);
CREATE INDEX operator_reason_target ON accounts.operator_reason(target_account);

GRANT SELECT, INSERT, UPDATE ON accounts.account_suspension, accounts.operator_reason TO df_accounts;
GRANT USAGE, SELECT ON SEQUENCE accounts.account_suspension_suspension_id_seq TO df_accounts;
