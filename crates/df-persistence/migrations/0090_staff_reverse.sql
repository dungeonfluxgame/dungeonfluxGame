-- Admin controls phase C, reverse (`planning/admin-controls.md` section 13).
-- A staff closure records its operation on the account row until the account reopens: a reverse
-- of that closure reopens only an account still closing under it (a holder's own closure records
-- none). Cleared when the account reopens.
ALTER TABLE accounts.account ADD COLUMN closing_operation_id bytea
    CHECK (octet_length(closing_operation_id) = 16);

-- A reverse's audit row names the row it reverses (shown as "reverses #N"; read to refuse a
-- second reverse before its code). Not unique: the pins in the account store let only one
-- reverse apply, and a refused attempt keeps its own row. Code 23 (`ReverseAction`) is retired:
-- a reverse's row carries the inverse's own action code.
ALTER TABLE accounts.operator_audit ADD COLUMN reverses bigint
    REFERENCES accounts.operator_audit(audit_id);
CREATE INDEX operator_audit_reverses ON accounts.operator_audit(reverses)
    WHERE reverses IS NOT NULL;
