-- Round 9 of #1358. Touches only identity_deletion_claim.
--
-- Claim generations come from one sequence, so no two claims of one subject (a fresh claim after
-- a release, a takeover after a lease) ever share a generation and a delayed completion can only
-- match the claim it was issued for. A confirmed claim (the provider user is deleted) is kept as a
-- tombstone with no owner, which keeps a login that was already holding the deleted subject from
-- persisting it; confirmed_at_ms dates it for the retention sweep. An unconfirmed claim is never
-- swept: its provider user may still exist.
CREATE SEQUENCE identity_claim_generation;
GRANT USAGE ON SEQUENCE identity_claim_generation TO df_accounts;
ALTER TABLE identity_deletion_claim
    ALTER COLUMN generation SET DEFAULT nextval('accounts.identity_claim_generation');
ALTER TABLE identity_deletion_claim ADD COLUMN confirmed_at_ms bigint;
