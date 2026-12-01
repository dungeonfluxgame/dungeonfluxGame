-- Admin controls phase B (`planning/admin-controls.md` section 7, decision 4): when a suspended
-- account's data is purged, only the keyed digest of its verified address and two dates are kept
-- (no account id, name or reason), so a banned person signing straight back up is flagged for
-- staff review; a sign-up is never refused by this automatically (GDPR Art. 22). Kept for the
-- retention period, then purged; found and erased by address on a data-subject request.
CREATE TABLE accounts.suspension_tombstone (
    email_digest bytea PRIMARY KEY CHECK (octet_length(email_digest) = 32),
    suspended_at_ms bigint NOT NULL CHECK (suspended_at_ms >= 0),
    deleted_at_ms bigint NOT NULL CHECK (deleted_at_ms >= suspended_at_ms)
);

-- An account whose verified address matched a suspension tombstone, waiting for a staff review.
-- `flagged_at_ms` is the database clock at verification; clearing records who and under which
-- staff operation.
CREATE TABLE accounts.signup_review (
    account_id bytea PRIMARY KEY CHECK (octet_length(account_id) = 16),
    flagged_at_ms bigint NOT NULL CHECK (flagged_at_ms >= 0),
    cleared_at_ms bigint,
    cleared_by bytea CHECK (octet_length(cleared_by) = 16),
    clear_operation_id bytea UNIQUE CHECK (octet_length(clear_operation_id) = 16),
    CHECK ((cleared_at_ms IS NULL) = (cleared_by IS NULL)
        AND (cleared_by IS NULL) = (clear_operation_id IS NULL))
);

-- Two staff actions: clearing a sign-up flag (33) and erasing a suspension record (34).
ALTER TABLE accounts.operator_audit DROP CONSTRAINT operator_audit_action_check;
ALTER TABLE accounts.operator_audit ADD CONSTRAINT operator_audit_action_check
    CHECK (action BETWEEN 1 AND 34);
ALTER TABLE accounts.operator_action_proof DROP CONSTRAINT operator_action_proof_action_check;
ALTER TABLE accounts.operator_action_proof ADD CONSTRAINT operator_action_proof_action_check
    CHECK (action BETWEEN 1 AND 34);

GRANT SELECT, INSERT, UPDATE, DELETE ON accounts.suspension_tombstone TO df_accounts;
GRANT SELECT, INSERT, UPDATE ON accounts.signup_review TO df_accounts;
