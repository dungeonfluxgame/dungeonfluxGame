-- Database-level FinCEN / Florida Ch. 560 closed-loop balance ceiling invariant.
-- No transaction may commit if it leaves any payer's total customer credit liability across
-- (2110, 2120, 2130, 2140, 2150, 2160, 2210, 2220, 2230, 2500) above $1,999.00
-- (1_999_000_000 micro-dollars), or any session pool across (2120, 2130, 2220, 2230) above
-- $1,999.00 (1_999_000_000 micro-dollars). Checked at COMMIT via a DEFERRABLE INITIALLY DEFERRED
-- constraint trigger so intermediate double-entry legs inside one transaction never false-trigger.

CREATE FUNCTION finance.enforce_closed_loop_balance_caps() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_code smallint;
    v_lot bytea;
    v_allocation bytea;
    v_payer bytea;
    v_session bytea;
    v_total bigint;
    c_hard_cap CONSTANT bigint := 1999000000;
BEGIN
    IF NEW.natural_micro_dollars <= 0 THEN
        RETURN NULL;
    END IF;
    SELECT k.code, k.lot_id, k.allocation_id
      INTO v_code, v_lot, v_allocation
      FROM finance.account_key k
     WHERE k.key_id = NEW.key_id;

    IF v_code IN (2110, 2120, 2130, 2140, 2150, 2160, 2210, 2220, 2230, 2500)
       AND v_lot IS NOT NULL THEN
        SELECT l.payer_account_id
          INTO v_payer
          FROM finance.funding_lot l
         WHERE l.lot_id = v_lot;
        IF v_payer IS NOT NULL THEN
            SELECT coalesce(sum(b.natural_micro_dollars), 0)::bigint
              INTO v_total
              FROM finance.funding_lot l
              JOIN finance.account_key k ON k.lot_id = l.lot_id
              JOIN finance.account_balance b ON b.key_id = k.key_id
             WHERE l.payer_account_id = v_payer
               AND k.code IN (2110, 2120, 2130, 2140, 2150, 2160, 2210, 2220, 2230, 2500);
            IF v_total > c_hard_cap THEN
                RAISE EXCEPTION 'payer closed-loop balance cap exceeded (% > %)',
                    v_total, c_hard_cap
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
    END IF;

    IF v_code IN (2120, 2130, 2220, 2230) AND v_allocation IS NOT NULL THEN
        SELECT a.session_id
          INTO v_session
          FROM finance.allocation a
         WHERE a.allocation_id = v_allocation;
        IF v_session IS NOT NULL THEN
            SELECT coalesce(sum(b.natural_micro_dollars), 0)::bigint
              INTO v_total
              FROM finance.allocation a
              JOIN finance.account_key k ON k.allocation_id = a.allocation_id
              JOIN finance.account_balance b ON b.key_id = k.key_id
             WHERE a.session_id = v_session
               AND k.code IN (2120, 2130, 2220, 2230);
            IF v_total > c_hard_cap THEN
                RAISE EXCEPTION 'session pool closed-loop balance cap exceeded (% > %)',
                    v_total, c_hard_cap
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
    END IF;

    RETURN NULL;
END $$;

REVOKE ALL ON FUNCTION finance.enforce_closed_loop_balance_caps() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.enforce_closed_loop_balance_caps() TO df_finance_definer;

CREATE CONSTRAINT TRIGGER account_balance_closed_loop_cap
    AFTER INSERT OR UPDATE OF natural_micro_dollars ON finance.account_balance
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW
    WHEN (NEW.natural_micro_dollars > 0)
    EXECUTE FUNCTION finance.enforce_closed_loop_balance_caps();
