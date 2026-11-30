-- One provider identity per account and provider, enforced by the database so two concurrent
-- sign-ins (or two service instances) cannot both link an identity for the same pair
-- (planning/account-service-research.md 5.1).
--
-- This migration touches only identity_link (see migration 56 for why), and holds writers off it
-- until the index exists.
LOCK TABLE identity_link IN SHARE ROW EXCLUSIVE MODE;

-- Databases made before this migration may already hold several subjects for one account and
-- provider. The earliest link (smallest linked_at_ms, then smallest subject) stays; the others
-- are moved to identity_link_reconciled, so nothing is lost silently, and the count is reported.
-- Provider deletion at account closure covers these rows too, and the retention pass deletes an
-- account's rows with the rest of its personal data.
CREATE TABLE identity_link_reconciled (
    provider text NOT NULL,
    subject text NOT NULL,
    account_id bytea NOT NULL,
    linked_at_ms bigint NOT NULL,
    PRIMARY KEY (provider, subject)
);

WITH ranked AS (
    SELECT provider, subject, account_id, linked_at_ms,
           row_number() OVER (PARTITION BY account_id, provider
                              ORDER BY linked_at_ms, subject) AS position
    FROM identity_link
), removed AS (
    DELETE FROM identity_link l USING ranked r
    WHERE r.position > 1 AND l.provider = r.provider AND l.subject = r.subject
    RETURNING l.provider, l.subject, l.account_id, l.linked_at_ms
)
INSERT INTO identity_link_reconciled SELECT * FROM removed;

DO $$
DECLARE
    v_moved bigint;
BEGIN
    SELECT count(*) INTO v_moved FROM identity_link_reconciled;
    IF v_moved > 0 THEN
        RAISE NOTICE 'accounts migration 57 moved % duplicate identity links to identity_link_reconciled', v_moved;
    END IF;
END $$;

CREATE UNIQUE INDEX identity_link_account_provider ON identity_link (account_id, provider);
GRANT SELECT, DELETE ON identity_link_reconciled TO df_accounts;
