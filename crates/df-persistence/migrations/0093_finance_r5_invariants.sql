-- Round 5 finance & trial security invariants (R5-08, R5-09, R5-10):
-- 1. Enforce cash-out ceiling on funding lots (`refunded + charged_back <= original`).
-- 2. Serialize `finance.enforce_closed_loop_balance_caps()` with per-payer and per-session
--    transaction-scoped advisory locks and filter sums to `currency = 'USD'` so READ COMMITTED
--    concurrent transactions cannot race past the $1,999.00 FinCEN closed-loop ceiling.
-- 3. Include `account_balance_closed_loop_cap` in `finance.commit_event`'s explicit
--    `SET CONSTRAINTS ... DEFERRED` list.
-- 4. Acquire `finance.payer:<hex>` advisory locks in `finance.lock_flow_credit` (in deterministic
--    payer-id order) and `finance.lock_flow_dispute` so they serialize with hosted checkout
--    `processor::lookup`.
-- 5. Refuse `accounts.claim_trial` for any account with an active open row in
--    `accounts.account_suspension` (guarded by table existence so finance-only stub schemas keep
--    their stub).

ALTER TABLE finance.funding_lot
    ADD CONSTRAINT funding_lot_cash_out_ceiling
    CHECK (refunded_micro_dollars + charged_back_micro_dollars <= original_micro_dollars);

CREATE OR REPLACE FUNCTION finance.enforce_closed_loop_balance_caps() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_code smallint;
    v_currency char(3);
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
    SELECT k.code, k.currency, k.lot_id, k.allocation_id
      INTO v_code, v_currency, v_lot, v_allocation
      FROM finance.account_key k
     WHERE k.key_id = NEW.key_id;

    IF v_currency IS DISTINCT FROM 'USD' THEN
        RETURN NULL;
    END IF;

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
               AND k.currency = 'USD'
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
               AND k.currency = 'USD'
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

DO $$ DECLARE body text; BEGIN
    body := pg_get_functiondef('finance.commit_event(jsonb)'::regprocedure);
    IF position('account_balance_closed_loop_cap' IN body) = 0 THEN
        IF position('funding_lot_open_shares DEFERRED;' IN body) = 0 THEN
            RAISE EXCEPTION 'commit_event no longer defers constraints the way 0024 left it';
        END IF;
        body := replace(
            body,
            'funding_lot_open_shares DEFERRED;',
            'funding_lot_open_shares, account_balance_closed_loop_cap DEFERRED;'
        );
        EXECUTE body;
    END IF;
END $$;

CREATE OR REPLACE FUNCTION finance.lock_flow_credit(p_args jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_usage bytea := finance.hexbytes(p_args -> 'usage_event');
    v_attempt bytea;
    v_reservation bytea;
    v_payers bytea[];
    v_payer bytea;
    v_lots bytea[];
BEGIN
    SELECT attempt_id INTO v_attempt FROM finance.usage_event WHERE usage_event_id = v_usage;
    SELECT reservation_id INTO v_reservation FROM finance.provider_attempt WHERE attempt_id = v_attempt;
    SELECT array_agg(DISTINCT a.payer_account_id ORDER BY a.payer_account_id),
           array_agg(DISTINCT s.lot_id ORDER BY s.lot_id)
      INTO v_payers, v_lots
      FROM finance.reservation_share s
      JOIN finance.allocation a ON a.allocation_id = s.allocation_id
     WHERE s.reservation_id = v_reservation;
    IF v_payers IS NOT NULL THEN
        FOREACH v_payer IN ARRAY v_payers LOOP
            PERFORM pg_advisory_xact_lock(
                hashtextextended('finance.payer:' || encode(v_payer, 'hex'), 0)
            );
        END LOOP;
    END IF;
    PERFORM finance.note_locks('payer', ARRAY(SELECT encode(account_id, 'hex') FROM finance.payer
                                               WHERE account_id = ANY (coalesce(v_payers, '{}'))
                                               ORDER BY account_id FOR UPDATE));
    PERFORM finance.note_locks('funding_lot', ARRAY(SELECT encode(lot_id, 'hex')
                                                     FROM finance.funding_lot
                                                    WHERE lot_id = ANY (coalesce(v_lots, '{}'))
                                                    ORDER BY lot_id FOR UPDATE));
    PERFORM finance.note_locks('usage_event', ARRAY(SELECT encode(usage_event_id, 'hex')
                                                     FROM finance.usage_event
                                                    WHERE usage_event_id = v_usage FOR UPDATE));
    PERFORM finance.note_locks('reservation_share', ARRAY(
        SELECT encode(reservation_id, 'hex') || '|' || encode(allocation_id, 'hex')
               || '|' || encode(lot_id, 'hex')
          FROM finance.reservation_share
         WHERE reservation_id = v_reservation
         ORDER BY allocation_id, lot_id FOR UPDATE));
    RETURN jsonb_build_object(
        'session', (SELECT to_jsonb(s) FROM finance.session_funding s
                     JOIN finance.usage_event u ON u.session_id = s.session_id
                    WHERE u.usage_event_id = v_usage),
        'usage_event', (SELECT to_jsonb(u) FROM finance.usage_event u
                         WHERE usage_event_id = v_usage),
        'attempt', (SELECT to_jsonb(a) - 'provider_request_ref' FROM finance.provider_attempt a
                     WHERE attempt_id = v_attempt),
        'shares', coalesce((SELECT jsonb_agg(jsonb_build_object(
                    'share', to_jsonb(s), 'payer', a.payer_account_id,
                    'allocation_status', a.status) ORDER BY s.allocation_id, s.lot_id)
                    FROM finance.reservation_share s
                    JOIN finance.allocation a ON a.allocation_id = s.allocation_id
                   WHERE s.reservation_id = v_reservation), '[]'::jsonb),
        'lots', coalesce((SELECT jsonb_agg(to_jsonb(l) - 'billing_country' - 'billing_region'
                    ORDER BY l.lot_id)
                   FROM finance.funding_lot l
                  WHERE lot_id = ANY (coalesce(v_lots, '{}'))), '[]'::jsonb));
END $$;

CREATE OR REPLACE FUNCTION finance.lock_flow_dispute(p_args jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_lot bytea := finance.hexbytes(p_args -> 'lot');
    v_payer bytea;
BEGIN
    IF EXISTS (SELECT 1 FROM finance.dispute d
                WHERE d.processor = p_args ->> 'processor'
                  AND d.dispute_ref = p_args ->> 'dispute_ref'
                  AND d.lot_id <> v_lot) THEN
        RETURN jsonb_build_object('missing', true);
    END IF;
    SELECT payer_account_id INTO v_payer FROM finance.funding_lot WHERE lot_id = v_lot;
    IF v_payer IS NULL THEN
        RETURN jsonb_build_object('missing', true);
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtextextended('finance.payer:' || encode(v_payer, 'hex'), 0)
    );
    PERFORM finance.note_locks('payer', ARRAY(SELECT encode(account_id, 'hex') FROM finance.payer
                                               WHERE account_id = v_payer FOR UPDATE));
    PERFORM finance.note_locks('processor_payment_state', ARRAY(
        SELECT s.processor || '|' || s.payment_ref
          FROM finance.processor_payment_state s WHERE s.lot_id = v_lot
         ORDER BY s.processor, s.payment_ref FOR UPDATE));
    PERFORM finance.note_locks('allocation', ARRAY(
        SELECT encode(a.allocation_id, 'hex') FROM finance.allocation a
          JOIN finance.allocation_lot al ON al.allocation_id = a.allocation_id
         WHERE al.lot_id = v_lot ORDER BY a.allocation_id FOR UPDATE OF a));
    PERFORM finance.note_locks('funding_lot', ARRAY(SELECT encode(lot_id, 'hex')
                                                     FROM finance.funding_lot
                                                    WHERE lot_id = v_lot FOR UPDATE));
    PERFORM finance.note_locks('refund_lot', ARRAY(SELECT encode(refund_lot_id, 'hex')
                                                    FROM finance.refund_lot
                                                   WHERE lot_id = v_lot
                                                   ORDER BY refund_lot_id FOR UPDATE));
    PERFORM finance.note_locks('dispute', ARRAY(
        SELECT processor || '|' || dispute_ref FROM finance.dispute
         WHERE processor = p_args ->> 'processor'
           AND dispute_ref = p_args ->> 'dispute_ref' FOR UPDATE));
    PERFORM finance.note_locks('account_review', ARRAY(
        SELECT processor || '|' || refund_ref FROM finance.account_review
         WHERE lot_id = v_lot ORDER BY processor, refund_ref FOR UPDATE));
    IF EXISTS (SELECT 1 FROM finance.dispute d
                WHERE d.processor = p_args ->> 'processor'
                  AND d.dispute_ref = p_args ->> 'dispute_ref'
                  AND d.lot_id <> v_lot) THEN
        RETURN jsonb_build_object('missing', true);
    END IF;
    RETURN jsonb_build_object(
        'lot', (SELECT to_jsonb(l) - 'billing_country' - 'billing_region'
                  FROM finance.funding_lot l WHERE l.lot_id = v_lot),
        'available', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                        JOIN finance.account_balance b ON b.key_id = k.key_id
                       WHERE k.lot_id = v_lot AND k.code = 2110), 0),
        'frozen', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                        JOIN finance.account_balance b ON b.key_id = k.key_id
                       WHERE k.lot_id = v_lot AND k.code = 2140), 0),
        'held_back', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                        JOIN finance.account_balance b ON b.key_id = k.key_id
                       WHERE k.lot_id = v_lot AND k.code = 2160), 0),
        'reviews', coalesce((SELECT jsonb_agg(to_jsonb(rv) ORDER BY rv.processor, rv.refund_ref)
                   FROM finance.account_review rv WHERE rv.lot_id = v_lot), '[]'::jsonb),
        'dispute_settlements', coalesce((SELECT jsonb_agg(jsonb_build_object(
                    'processor', rv.processor,
                    'refund_ref', rv.refund_ref,
                    'micro_dollars', finance.review_settled_by(
                        rv.processor, rv.refund_ref, p_args ->> 'dispute_ref'))
                    ORDER BY rv.processor, rv.refund_ref)
                   FROM finance.account_review rv WHERE rv.lot_id = v_lot
                    AND finance.review_settled_by(
                        rv.processor, rv.refund_ref, p_args ->> 'dispute_ref') > 0),
                   '[]'::jsonb),
        'allocations', coalesce((SELECT jsonb_agg(jsonb_build_object(
                    'allocation', to_jsonb(a),
                    'allocated', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                                   JOIN finance.account_balance b ON b.key_id = k.key_id
                                  WHERE k.allocation_id = a.allocation_id
                                    AND k.lot_id = v_lot AND k.code = 2120), 0))
                    ORDER BY a.allocation_id)
                   FROM finance.allocation a
                   JOIN finance.allocation_lot al ON al.allocation_id = a.allocation_id
                  WHERE al.lot_id = v_lot), '[]'::jsonb),
        'refund_lots', coalesce((SELECT jsonb_agg(to_jsonb(rl)
                    ORDER BY rl.updated_at_ms DESC, rl.refund_lot_id DESC)
                   FROM finance.refund_lot rl WHERE rl.lot_id = v_lot), '[]'::jsonb),
        'dispute', (SELECT to_jsonb(d) FROM finance.dispute d
                     WHERE d.processor = p_args ->> 'processor'
                       AND d.dispute_ref = p_args ->> 'dispute_ref'),
        'payment_state', (SELECT to_jsonb(s) FROM finance.processor_payment_state s
                           JOIN finance.funding_lot l ON l.lot_id = s.lot_id
                          WHERE l.lot_id = v_lot));
END $$;

DO $$
BEGIN
    IF to_regclass('accounts.account') IS NOT NULL
       AND to_regclass('accounts.account_suspension') IS NOT NULL THEN
        CREATE OR REPLACE FUNCTION accounts.claim_trial(
            p_account_id bytea,
            p_key bytea
        ) RETURNS boolean
            LANGUAGE plpgsql VOLATILE SECURITY DEFINER
            SET search_path = pg_catalog, accounts, pg_temp
        AS $fn$
        BEGIN
            UPDATE accounts.account a
               SET trial_granted_key = p_key, trial_due = false
             WHERE a.account_id = p_account_id
               AND a.status = 'active'
               AND a.email_verified_at_ms IS NOT NULL
               AND NOT a.trial_barred
               AND a.verified_email_key = p_key
               AND a.verified_key_address IS NOT DISTINCT FROM a.email_normalized
               AND (a.trial_granted_key IS NULL OR a.trial_granted_key = p_key)
               AND NOT EXISTS (
                   SELECT 1
                     FROM accounts.account_suspension s
                    WHERE s.account_id = a.account_id
                      AND s.ended_at_ms IS NULL
               );
            RETURN FOUND;
        END
        $fn$;
    END IF;
END $$;
