-- Round 8 finance security invariants (M-5, L-4):
-- 1. Return `expires_at_ms` and exclude expired funding lots (`expires_at_ms <= now_ms`) from
--    `finance.lock_flow_admission`'s allocated lot snapshot so expired promotional credit lots
--    cannot remain spendable indefinitely once allocated into an open session.
-- 2. Expose a read-only diagnostic helper `finance.expired_active_promo_lots(bigint)` for the
--    maintenance worker so active expired promotional lots carrying remaining balance are visible
--    to monitoring without bypassing `commit_event` or lot conservation invariants.
-- 3. Remove the non-USD currency bypass in `finance.enforce_closed_loop_balance_caps()` so the
--    `< $2,000` (`<= 1,999,000,000` micro-units) FinCEN closed-loop ceiling applies across all
--    currencies and cannot be evaded via non-USD lots or currency splitting.

CREATE OR REPLACE FUNCTION finance.lock_flow_admission(p_args jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_session bytea := finance.hexbytes(p_args -> 'session');
    v_quote bytea := finance.hexbytes(p_args -> 'quote');
    v_now bigint := NULLIF(p_args ->> 'now_ms', '')::bigint;
    v_epoch bigint;
    v_allocations bytea[];
    v_lots bytea[];
BEGIN
    IF v_now IS NULL THEN
        RAISE EXCEPTION 'an admission lock carries the caller''s clock' USING ERRCODE = 'FN003';
    END IF;
    PERFORM finance.note_locks('session_funding', ARRAY(SELECT encode(session_id, 'hex') FROM finance.session_funding
                                                         WHERE session_id = v_session FOR UPDATE));
    SELECT current_epoch INTO v_epoch FROM finance.session_funding WHERE session_id = v_session;
    IF v_quote IS NOT NULL THEN
        PERFORM finance.note_locks('quote', ARRAY(SELECT encode(quote_id, 'hex') FROM finance.quote
                                                   WHERE quote_id = v_quote FOR UPDATE));
    END IF;
    SELECT array_agg(allocation_id ORDER BY allocation_id) INTO v_allocations
      FROM finance.epoch_share WHERE session_id = v_session AND epoch_seq = v_epoch;
    PERFORM finance.note_locks('allocation', ARRAY(SELECT encode(allocation_id, 'hex') FROM finance.allocation
                                                    WHERE allocation_id = ANY (coalesce(v_allocations, '{}'))
                                                    ORDER BY allocation_id FOR UPDATE));
    SELECT array_agg(DISTINCT lot_id ORDER BY lot_id) INTO v_lots
      FROM finance.allocation_lot WHERE allocation_id = ANY (coalesce(v_allocations, '{}'));
    PERFORM 1 FROM finance.funding_lot WHERE lot_id = ANY (coalesce(v_lots, '{}')) ORDER BY lot_id FOR SHARE;
    RETURN jsonb_build_object(
        'session', (SELECT to_jsonb(s) FROM finance.session_funding s WHERE session_id = v_session),
        'price_version', (SELECT to_jsonb(v) FROM finance.price_version v
                           JOIN finance.session_funding s ON s.price_version_id = v.price_version_id WHERE s.session_id = v_session),
        'tariff', coalesce((SELECT jsonb_agg(to_jsonb(t)) FROM finance.price_version_tariff t
                             JOIN finance.session_funding s ON s.price_version_id = t.price_version_id WHERE s.session_id = v_session), '[]'::jsonb),
        'quote', (SELECT to_jsonb(q) FROM finance.quote q WHERE quote_id = v_quote),
        'epoch_shares', coalesce((SELECT jsonb_agg(to_jsonb(e) ORDER BY e.allocation_id) FROM finance.epoch_share e
                                   WHERE e.session_id = v_session AND e.epoch_seq = v_epoch), '[]'::jsonb),
        'allocations', coalesce((SELECT jsonb_agg(jsonb_build_object('allocation', to_jsonb(a),
                'standing', (SELECT standing FROM finance.payer p WHERE p.account_id = a.payer_account_id),
                'approved_hourly_ceiling', c.approved_hourly_ceiling,
                'approved_session_ceiling', c.approved_session_ceiling,
                'charged_last_hour', (SELECT coalesce(sum(s.charged_micro_dollars), 0)
                    FROM finance.reservation_share s JOIN finance.reservation r USING (reservation_id)
                    JOIN finance.usage_event u ON u.attempt_id = (SELECT pa.attempt_id FROM finance.provider_attempt pa
                                                                    WHERE pa.reservation_id = r.reservation_id)
                    WHERE s.allocation_id = a.allocation_id AND u.settled_at_ms > v_now - 3600000),
                'open_holds', (SELECT coalesce(sum(s.held_micro_dollars - s.charged_micro_dollars - s.released_micro_dollars), 0)
                    FROM finance.reservation_share s JOIN finance.reservation r USING (reservation_id)
                    WHERE s.allocation_id = a.allocation_id AND r.state = 'held'),
                'lots', (SELECT coalesce(jsonb_agg(jsonb_build_object('lot_id', l.lot_id, 'class', l.class, 'state', l.state,
                                'created_at_ms', l.created_at_ms, 'expires_at_ms', l.expires_at_ms,
                                'draw_rank', al.draw_rank,
                                'allocated', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                                               JOIN finance.account_balance b ON b.key_id = k.key_id
                                              WHERE k.allocation_id = a.allocation_id AND k.lot_id = l.lot_id
                                                AND k.code IN (2120, 2220)), 0))
                                ORDER BY al.draw_rank, l.lot_id), '[]'::jsonb)
                           FROM finance.allocation_lot al JOIN finance.funding_lot l ON l.lot_id = al.lot_id
                          WHERE al.allocation_id = a.allocation_id
                            AND (l.expires_at_ms IS NULL OR l.expires_at_ms > v_now)))
                ORDER BY a.allocation_id) FROM finance.allocation a
                JOIN finance.allocation_consent c ON c.allocation_id = a.allocation_id
                    AND c.consent_revision = a.consent_revision
                WHERE a.allocation_id = ANY (coalesce(v_allocations, '{}'))), '[]'::jsonb),
        'open_holds', (SELECT coalesce(sum(retail_maximum_micro_dollars - charged_micro_dollars - released_micro_dollars), 0)
                         FROM finance.reservation WHERE session_id = v_session AND state = 'held'),
        'charged_total', (SELECT charged_total_micro_dollars FROM finance.session_funding WHERE session_id = v_session),
        'charged_last_hour', (SELECT coalesce(sum(retail_micro_dollars), 0) FROM finance.usage_event
                               WHERE session_id = v_session AND settled_at_ms > v_now - 3600000),
        'receipt', (SELECT to_jsonb(r) FROM finance.operation_receipt r WHERE r.namespace = 'admission'
                     AND r.principal = finance.hexbytes(p_args -> 'principal') AND r.operation_id = finance.hexbytes(p_args -> 'operation')));
END $$;

-- Active promotional lots past their expiry timestamp that still carry a non-zero ledger balance.
-- Read by the maintenance worker so expired promotional lots are surfaced for expiry/cleanup
-- while admission and allocation already prevent spending them.
CREATE OR REPLACE FUNCTION finance.expired_active_promo_lots(p_now_ms bigint)
RETURNS TABLE (
    lot_id bytea,
    payer_account_id bytea,
    expires_at_ms bigint,
    remaining_micro_dollars bigint
)
LANGUAGE sql STABLE SET search_path = pg_catalog, finance, pg_temp AS $$
    SELECT l.lot_id,
           l.payer_account_id,
           l.expires_at_ms,
           coalesce(sum(b.natural_micro_dollars), 0)::bigint AS remaining_micro_dollars
      FROM finance.funding_lot l
      LEFT JOIN finance.account_key k ON k.lot_id = l.lot_id
      LEFT JOIN finance.account_balance b ON b.key_id = k.key_id
     WHERE l.class = 'promotional'
       AND l.state = 'active'
       AND l.expires_at_ms IS NOT NULL
       AND l.expires_at_ms <= p_now_ms
     GROUP BY l.lot_id, l.payer_account_id, l.expires_at_ms
    HAVING coalesce(sum(b.natural_micro_dollars), 0) > 0
$$;
REVOKE ALL ON FUNCTION finance.expired_active_promo_lots(bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.expired_active_promo_lots(bigint) TO df_finance, df_finance_definer;

CREATE OR REPLACE FUNCTION finance.enforce_closed_loop_balance_caps() RETURNS trigger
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
            PERFORM pg_advisory_xact_lock(
                hashtextextended('finance.cap.payer:' || encode(v_payer, 'hex'), 0)
            );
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
            PERFORM pg_advisory_xact_lock(
                hashtextextended('finance.cap.session:' || encode(v_session, 'hex'), 0)
            );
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
