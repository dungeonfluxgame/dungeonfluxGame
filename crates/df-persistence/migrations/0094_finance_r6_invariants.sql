-- Round 6 finance allocation invariants (M2, M3):
-- 1. Filter expired funding lots (`expires_at_ms <= now_ms`) and wrong-currency lots
--    (`currency <> session.currency`) out of `finance.lock_flow_allocate`'s drawable lot snapshot.
-- 2. Allow `allocation_made` (`allocation_update`) to reactivate a previously withdrawn,
--    departed, or consent-incompatible allocation to `status = 'active'` on fresh consent, while
--    enforcing in `finance.eq_e7` that no allocation event can debit funds into a closing,
--    closed, or still-non-active allocation.

CREATE OR REPLACE FUNCTION finance.lock_flow_allocate(p_args jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_payer bytea := finance.hexbytes(p_args -> 'payer');
    v_session bytea := finance.hexbytes(p_args -> 'session');
    v_now bigint := (p_args ->> 'now_ms')::bigint;
    v_session_currency char(3);
BEGIN
    PERFORM finance.note_locks('payer', ARRAY(SELECT encode(account_id, 'hex') FROM finance.payer
                                               WHERE account_id = v_payer FOR UPDATE));
    PERFORM finance.note_locks('session_funding', ARRAY(SELECT encode(session_id, 'hex') FROM finance.session_funding
                                                         WHERE session_id = v_session FOR UPDATE));
    SELECT currency INTO v_session_currency FROM finance.session_funding WHERE session_id = v_session;
    PERFORM finance.note_locks('allocation', ARRAY(SELECT encode(allocation_id, 'hex') FROM finance.allocation
                                                    WHERE session_id = v_session AND payer_account_id = v_payer
                                                    ORDER BY allocation_id FOR UPDATE));
    PERFORM finance.note_locks('funding_lot', ARRAY(SELECT encode(lot_id, 'hex') FROM finance.funding_lot
                                                     WHERE payer_account_id = v_payer ORDER BY lot_id FOR UPDATE));
    RETURN jsonb_build_object(
        'payer', (SELECT to_jsonb(p) FROM finance.payer p WHERE account_id = v_payer),
        'session', (SELECT to_jsonb(s) FROM finance.session_funding s WHERE session_id = v_session),
        'allocation', (SELECT to_jsonb(a) FROM finance.allocation a WHERE session_id = v_session AND payer_account_id = v_payer),
        'allocation_lots', coalesce((SELECT jsonb_agg(al.lot_id) FROM finance.allocation_lot al
                                      JOIN finance.allocation a ON a.allocation_id = al.allocation_id
                                     WHERE a.session_id = v_session AND a.payer_account_id = v_payer), '[]'::jsonb),
        'session_allocations', coalesce((SELECT jsonb_agg(to_jsonb(a)) FROM finance.allocation a WHERE a.session_id = v_session), '[]'::jsonb),
        'lots', coalesce((SELECT jsonb_agg(jsonb_build_object('lot', to_jsonb(l) - 'billing_country' - 'billing_region',
                    'available', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                                   JOIN finance.account_balance b ON b.key_id = k.key_id
                                  WHERE k.lot_id = l.lot_id AND k.code IN (2110, 2210)), 0),
                    'allocated', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                                   JOIN finance.account_balance b ON b.key_id = k.key_id
                                   JOIN finance.allocation a ON a.allocation_id = k.allocation_id
                                  WHERE k.lot_id = l.lot_id AND k.code IN (2120, 2220)
                                    AND a.session_id = v_session), 0))
                    ORDER BY l.class DESC, l.created_at_ms, l.lot_id)
                   FROM finance.funding_lot l
                  WHERE l.payer_account_id = v_payer
                    AND (v_session_currency IS NULL OR l.currency = v_session_currency)
                    AND (v_now IS NULL OR l.expires_at_ms IS NULL OR l.expires_at_ms > v_now)), '[]'::jsonb));
END $$;

DROP TRIGGER event_update_cols_append_only ON finance.event_update_cols;
UPDATE finance.event_update_cols
   SET cols = '{authorized_micro_dollars,drawn_micro_dollars,consent_revision,status}'
 WHERE event_kind = 'allocation_made'
   AND kind = 'allocation_update';
CREATE TRIGGER event_update_cols_append_only BEFORE UPDATE OR DELETE ON finance.event_update_cols
    FOR EACH ROW EXECUTE FUNCTION finance.refuse_change();

CREATE OR REPLACE FUNCTION finance.eq_e7(p jsonb) RETURNS void
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_credit bigint; v_debit bigint; v_drawn bigint; v_returned bigint;
    v_status text; v_allocation bytea; v_old_authorized bigint; v_old_returned bigint;
    v_new_returned bigint;
    v_allocated bigint; v_change_count integer;
BEGIN
    IF finance.event_has_kind(p, ARRAY['allocation']) THEN
        IF EXISTS (
            SELECT 1
              FROM finance.event_changes(p, 'allocation_update') c
              JOIN finance.allocation a
                ON a.allocation_id = finance.rowbytes((c -> 'row' ->> 'allocation_id'))
             WHERE a.status IN ('closing', 'closed')
                OR (c -> 'row' ? 'status' AND (c -> 'row' ->> 'status') IS DISTINCT FROM 'active')
                OR (a.status <> 'active' AND (c -> 'row' ->> 'status') IS DISTINCT FROM 'active')
        ) THEN
            PERFORM finance.eq_fail(
                'E7',
                'allocation cannot debit funds into a closing, closed, or non-active allocation'
            );
        END IF;
        SELECT -coalesce(sum(amount) FILTER (WHERE code IN (2120, 2220)), 0),
               coalesce(sum(amount) FILTER (WHERE code IN (2110, 2210)), 0)
          INTO v_credit, v_debit FROM finance.event_lines(p) WHERE entry_kind = 'allocation';
        -- An inserted allocation is already in place (phase 1: its keys reference it), so its old
        -- drawn amount is zero by definition; an updated one is compared with the stored row.
        SELECT coalesce((SELECT sum((c -> 'row' ->> 'drawn_micro_dollars')::bigint)
                           FROM finance.event_changes(p, 'allocation_insert') c), 0)
             + coalesce((SELECT sum((c -> 'row' ->> 'drawn_micro_dollars')::bigint - a.drawn_micro_dollars)
                           FROM finance.event_changes(p, 'allocation_update') c
                           JOIN finance.allocation a ON a.allocation_id = finance.rowbytes((c -> 'row' ->> 'allocation_id'))), 0)
          INTO v_drawn;
        IF v_credit <> v_drawn OR v_debit <> v_drawn THEN
            PERFORM finance.eq_fail('E7', format('allocated %s from available %s, drawn change %s', v_credit, v_debit, v_drawn));
        END IF;
    END IF;
    IF finance.event_has_kind(p, ARRAY['allocation_release']) THEN
        SELECT coalesce(sum(amount) FILTER (WHERE code IN (2120, 2220)), 0) INTO v_debit
          FROM finance.event_lines(p) WHERE entry_kind = 'allocation_release';
        SELECT coalesce(sum((c -> 'row' ->> 'returned_micro_dollars')::bigint
                  - (SELECT a.returned_micro_dollars FROM finance.allocation a
                      WHERE a.allocation_id = finance.rowbytes((c -> 'row' ->> 'allocation_id')))), 0)
          INTO v_returned FROM finance.event_changes(p, 'allocation_update') c;
        IF v_debit <> v_returned THEN
            PERFORM finance.eq_fail('E7', format('released %s, returned change %s', v_debit, v_returned));
        END IF;
        IF EXISTS (SELECT 1 FROM finance.event_changes(p, 'operation_receipt_insert') c
                    WHERE c -> 'row' ->> 'namespace' = 'withdrawal') THEN
            SELECT count(*) INTO v_change_count FROM finance.event_changes(p, 'allocation_update');
            IF v_change_count <> 1 THEN
                PERFORM finance.eq_fail('E7', 'a withdrawal must close exactly one allocation');
            END IF;
            SELECT c -> 'row' ->> 'status', finance.rowbytes(c -> 'row' ->> 'allocation_id'),
                   (c -> 'row' ->> 'authorized_micro_dollars')::bigint,
                   (c -> 'row' ->> 'returned_micro_dollars')::bigint
              INTO v_status, v_allocation, v_credit, v_new_returned
              FROM finance.event_changes(p, 'allocation_update') c WHERE c -> 'row' ? 'status';
            IF v_status <> 'withdrawn' THEN
                PERFORM finance.eq_fail('E7', 'a withdrawal must mark its allocation withdrawn');
            END IF;
            SELECT authorized_micro_dollars, returned_micro_dollars
              INTO v_old_authorized, v_old_returned FROM finance.allocation WHERE allocation_id = v_allocation;
            SELECT coalesce(sum(b.natural_micro_dollars), 0) INTO v_allocated
              FROM finance.account_key k JOIN finance.account_balance b USING (key_id)
             WHERE k.allocation_id = v_allocation AND k.code IN (2120, 2220);
            IF v_allocated <> 0 OR v_credit <> v_old_authorized - (v_new_returned - v_old_returned) THEN
                PERFORM finance.eq_fail('E7', 'a withdrawal must return all free funds and reduce authorization by that amount');
            END IF;
        END IF;
    END IF;
END $$;
