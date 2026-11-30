-- Credit kept back after an external refund larger than the available credit (#1974; owner decision
-- 2026-11-30, planning/finance-ledger-research.md 14.4 and 16.14). The company absorbs the part of
-- the refund that available credit cannot cover (`refunds_of_consumed_service`), and a table in
-- play keeps its funded pot. The same event records that absorbed part on the lot as owed
-- hold-back and on one review row per processor refund; the database refuses an external refund
-- that absorbs cash without both (HB7, HB8). Credit that later returns to the lot's available key,
-- by any path, up to the owed amount is booked to `purchased_held_back` instead: its cash already
-- went back to the payer. The database does this itself at the end of every `commit_event`, so no
-- flow can bypass it. Held-back credit leaves only by an operator's resolution through
-- `finance.resolve_account_review` (a separate definer function granted only to
-- `df_finance_operator`), or by a dispute loss; a dispute correction gives it back to held-back.

ALTER TABLE finance.funding_lot
    ADD COLUMN held_back_owed_micro_dollars bigint NOT NULL DEFAULT 0
        CHECK (held_back_owed_micro_dollars >= 0);

INSERT INTO finance.ledger_account (code, name, book, kind, normal_side, balance_enforced, dimensions) VALUES
    (2160, 'purchased_held_back', 'general', 'liability', -1, true, '{payer,lot}');

INSERT INTO finance.entry_reason (code) VALUES ('held_back'), ('held_back_released');

INSERT INTO finance.entry_kind (kind, stream_rule, anchor, external_ref_kind, actors, reversible) VALUES
    ('held_back', 'payer', 'none', 'none', '{system}', false),
    ('held_back_release', 'payer', 'none', 'support_case', '{operator}', false),
    ('held_back_backfill', 'payer', 'none', 'none', '{system}', false);
INSERT INTO finance.entry_kind_rule (kind, code, side) VALUES
    ('held_back', 2110, 1), ('held_back', 2160, -1),
    ('held_back_release', 2160, 1), ('held_back_release', 2110, -1),
    ('held_back_backfill', 2110, 1), ('held_back_backfill', 2160, -1),
    ('dispute_lost', 2160, 1),
    ('dispute_correction', 2160, -1);

-- 0043 rebuilt this list from 0024's and dropped the 'refund_processor_paid' namespace 0025 added,
-- so a paid-refund observation was refused once 0043 had run. Both are allowed again.
ALTER TABLE finance.operation_receipt DROP CONSTRAINT operation_receipt_namespace_check;
ALTER TABLE finance.operation_receipt ADD CONSTRAINT operation_receipt_namespace_check CHECK (
    namespace IN ('admission', 'allocation', 'withdrawal', 'policy_update', 'quote_approval', 'refund',
                  'credit', 'manual_adjustment', 'refund_processor_paid', 'draft_admission'));

-- One flag per processor refund that exceeded the available credit; an operator resolves it. A
-- later increase of the same refund raises its shortfall (and reopens it), never a second row.
CREATE TABLE finance.account_review (
    processor text NOT NULL,
    refund_ref text NOT NULL,
    payer_account_id bytea NOT NULL REFERENCES finance.payer,
    lot_id bytea NOT NULL REFERENCES finance.funding_lot,
    reason text NOT NULL CHECK (reason IN ('external_refund_over_available')),
    shortfall_micro_dollars bigint NOT NULL CHECK (shortfall_micro_dollars > 0),
    resolved_micro_dollars bigint NOT NULL DEFAULT 0
        CHECK (resolved_micro_dollars >= 0 AND resolved_micro_dollars <= shortfall_micro_dollars),
    status text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved')),
    raised_at_ms bigint NOT NULL,
    resolved_at_ms bigint,
    revision bigint NOT NULL DEFAULT 1,
    PRIMARY KEY (processor, refund_ref),
    CHECK ((status = 'resolved') = (resolved_micro_dollars = shortfall_micro_dollars)),
    CHECK ((status = 'resolved') = (resolved_at_ms IS NOT NULL))
);
CREATE INDEX account_review_payer ON finance.account_review (payer_account_id);
CREATE INDEX account_review_lot ON finance.account_review (lot_id);

-- One operator decision on a review row, by the caller's operation id: who decided, under which
-- support case, how much of the shortfall it covers and how much held-back credit it released. A
-- retry of the same operation finds its row and applies nothing again.
CREATE TABLE finance.account_review_resolution (
    operation_id bytea PRIMARY KEY CHECK (octet_length(operation_id) = 16),
    processor text NOT NULL,
    refund_ref text NOT NULL,
    actor_id bytea NOT NULL CHECK (octet_length(actor_id) = 16),
    case_ref text NOT NULL CHECK (btrim(case_ref) <> '' AND octet_length(case_ref) <= 64),
    approver_id bytea CHECK (approver_id IS NULL OR approver_id <> actor_id),
    covered_micro_dollars bigint NOT NULL CHECK (covered_micro_dollars > 0),
    released_micro_dollars bigint NOT NULL
        CHECK (released_micro_dollars >= 0 AND released_micro_dollars <= covered_micro_dollars),
    resolved_at_ms bigint NOT NULL,
    FOREIGN KEY (processor, refund_ref) REFERENCES finance.account_review
);
CREATE INDEX account_review_resolution_review ON finance.account_review_resolution (processor, refund_ref);

-- What the sweep may hold back in one transaction: the credit events of the transaction returned to
-- a lot's available key, and what the sweep already held back of it. Only commit_event writes it.
CREATE TABLE finance.hold_back_mark (
    txid bigint NOT NULL,
    lot_id bytea NOT NULL,
    freed_micro_dollars bigint NOT NULL CHECK (freed_micro_dollars > 0),
    held_micro_dollars bigint NOT NULL DEFAULT 0 CHECK (held_micro_dollars >= 0),
    PRIMARY KEY (txid, lot_id)
);

-- Authority a transaction carries that no event document can claim: written only by
-- `finance.resolve_account_review` (an operator's resolution) and by this migration's backfill,
-- never by commit_event, and no service role may write it. The equations of the events that need
-- an authority require its row.
CREATE TABLE finance.authority_mark (
    txid bigint NOT NULL,
    authority text NOT NULL CHECK (authority IN ('operator_review', 'upgrade_0077')),
    operation_id bytea,
    PRIMARY KEY (txid, authority)
);

-- The operator's role: a member of df_finance that may also resolve reviews. Only the operator
-- login that S2 provisions is granted it (TODO(FIN-11)); the service login never is.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance_operator') THEN
        CREATE ROLE df_finance_operator NOLOGIN IN ROLE df_finance;
    END IF;
END $$;

CREATE TRIGGER account_review_write_guard BEFORE INSERT OR UPDATE OR DELETE ON finance.account_review
    FOR EACH STATEMENT EXECUTE FUNCTION finance.write_guard();
CREATE TRIGGER account_review_resolution_write_guard
    BEFORE INSERT OR UPDATE OR DELETE ON finance.account_review_resolution
    FOR EACH STATEMENT EXECUTE FUNCTION finance.write_guard();
GRANT SELECT ON finance.account_review, finance.account_review_resolution, finance.hold_back_mark
    TO df_finance, df_finance_definer;
GRANT INSERT ON finance.account_review, finance.account_review_resolution TO df_finance_definer;
GRANT UPDATE (shortfall_micro_dollars, resolved_micro_dollars, status, resolved_at_ms, revision)
    ON finance.account_review TO df_finance_definer;
GRANT INSERT, UPDATE, DELETE ON finance.hold_back_mark TO df_finance_definer;
GRANT SELECT, INSERT, DELETE ON finance.authority_mark TO df_finance_definer;
GRANT UPDATE (held_back_owed_micro_dollars, revision) ON finance.funding_lot TO df_finance_definer;

-- Change kinds: the lot's refund bookkeeping also carries what is still owed; the review row; the
-- operator's resolution.
DROP TRIGGER change_kind_append_only ON finance.change_kind;
UPDATE finance.change_kind
   SET updatable_cols = updatable_cols || ARRAY['held_back_owed_micro_dollars'],
       journal_cols = journal_cols || ARRAY['held_back_owed_micro_dollars']
 WHERE kind = 'funding_lot_refund_update';
INSERT INTO finance.change_kind (kind, table_name, op, pk_cols, phase, unjournaled, columns, updatable_cols, journal_cols)
    VALUES
    ('account_review_insert', 'account_review', 'insert', '{processor,refund_ref}', 1, false,
        '{processor,refund_ref,payer_account_id,lot_id,reason,shortfall_micro_dollars,raised_at_ms}', '{}',
        '{processor,refund_ref,payer_account_id,lot_id,reason,shortfall_micro_dollars,raised_at_ms}'),
    ('account_review_update', 'account_review', 'update', '{processor,refund_ref}', 2, false, '{}',
        '{shortfall_micro_dollars,resolved_micro_dollars,status,resolved_at_ms}',
        '{processor,refund_ref,shortfall_micro_dollars,resolved_micro_dollars,status,resolved_at_ms}'),
    ('account_review_resolution_insert', 'account_review_resolution', 'insert', '{operation_id}', 2, false,
        '{operation_id,processor,refund_ref,actor_id,case_ref,approver_id,covered_micro_dollars,released_micro_dollars,resolved_at_ms}',
        '{}',
        '{operation_id,processor,refund_ref,actor_id,case_ref,approver_id,covered_micro_dollars,released_micro_dollars,resolved_at_ms}');
CREATE TRIGGER change_kind_append_only BEFORE UPDATE OR DELETE ON finance.change_kind
    FOR EACH ROW EXECUTE FUNCTION finance.refuse_change();

CREATE OR REPLACE FUNCTION finance.apply_funding_lot_refund_update(p_row jsonb, p_expected bigint) RETURNS bigint
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $body$
DECLARE v_count bigint;
BEGIN
    UPDATE finance.funding_lot t
       SET refunded_micro_dollars = CASE WHEN p_row ? 'refunded_micro_dollars' THEN r.refunded_micro_dollars ELSE t.refunded_micro_dollars END,
           held_back_owed_micro_dollars = CASE WHEN p_row ? 'held_back_owed_micro_dollars' THEN r.held_back_owed_micro_dollars ELSE t.held_back_owed_micro_dollars END,
           revision = t.revision + 1
      FROM jsonb_populate_record(NULL::finance.funding_lot, p_row) r
     WHERE t.lot_id = r.lot_id AND t.revision = p_expected;
    GET DIAGNOSTICS v_count = ROW_COUNT;
    RETURN v_count;
END $body$;

CREATE FUNCTION finance.apply_account_review_insert(p_row jsonb) RETURNS void
LANGUAGE sql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
    INSERT INTO finance.account_review (processor, refund_ref, payer_account_id, lot_id, reason,
                                        shortfall_micro_dollars, raised_at_ms)
    SELECT r.processor, r.refund_ref, r.payer_account_id, r.lot_id, r.reason,
           r.shortfall_micro_dollars, r.raised_at_ms
      FROM jsonb_populate_record(NULL::finance.account_review, p_row) r
$$;
CREATE FUNCTION finance.apply_account_review_update(p_row jsonb, p_expected bigint) RETURNS bigint
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE v_count bigint;
BEGIN
    UPDATE finance.account_review t
       SET shortfall_micro_dollars = CASE WHEN p_row ? 'shortfall_micro_dollars' THEN r.shortfall_micro_dollars ELSE t.shortfall_micro_dollars END,
           resolved_micro_dollars = CASE WHEN p_row ? 'resolved_micro_dollars' THEN r.resolved_micro_dollars ELSE t.resolved_micro_dollars END,
           status = CASE WHEN p_row ? 'status' THEN r.status ELSE t.status END,
           resolved_at_ms = CASE WHEN p_row ? 'resolved_at_ms' THEN r.resolved_at_ms ELSE t.resolved_at_ms END,
           revision = t.revision + 1
      FROM jsonb_populate_record(NULL::finance.account_review, p_row) r
     WHERE t.processor = r.processor AND t.refund_ref = r.refund_ref AND t.revision = p_expected;
    GET DIAGNOSTICS v_count = ROW_COUNT;
    RETURN v_count;
END $$;
CREATE FUNCTION finance.apply_account_review_resolution_insert(p_row jsonb) RETURNS void
LANGUAGE sql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
    INSERT INTO finance.account_review_resolution (operation_id, processor, refund_ref, actor_id, case_ref,
                                                   approver_id, covered_micro_dollars, released_micro_dollars,
                                                   resolved_at_ms)
    SELECT r.operation_id, r.processor, r.refund_ref, r.actor_id, r.case_ref, r.approver_id,
           r.covered_micro_dollars, r.released_micro_dollars, r.resolved_at_ms
      FROM jsonb_populate_record(NULL::finance.account_review_resolution, p_row) r
$$;
-- Keep the generated dispatchers and every existing branch; add the new kinds.
DO $$
DECLARE body text;
BEGIN
    body := pg_get_functiondef('finance.apply_insert(text,jsonb)'::regprocedure);
    EXECUTE replace(body, 'CASE p_kind',
        E'CASE p_kind\n WHEN ''account_review_insert'' THEN PERFORM finance.apply_account_review_insert(p_row);'
        || E'\n WHEN ''account_review_resolution_insert'' THEN PERFORM finance.apply_account_review_resolution_insert(p_row);');
    body := pg_get_functiondef('finance.apply_update(text,jsonb,bigint)'::regprocedure);
    EXECUTE replace(body, 'CASE p_kind',
        E'CASE p_kind\n WHEN ''account_review_update'' THEN RETURN finance.apply_account_review_update(p_row, p_expected);');
END $$;

-- Event kinds. The external refund records the debt and raises (or raises again) its review row;
-- the sweep holds back; an operator resolves through finance.resolve_account_review; the upgrade
-- backfills what older builds left owed.
DROP TRIGGER event_kind_append_only ON finance.event_kind;
UPDATE finance.event_kind
   SET allowed_changes = allowed_changes || ARRAY['account_review_insert', 'account_review_update']
 WHERE event_kind = 'external_refund_applied'
   AND NOT ('account_review_insert' = ANY (allowed_changes));
CREATE TRIGGER event_kind_append_only BEFORE UPDATE OR DELETE ON finance.event_kind
    FOR EACH ROW EXECUTE FUNCTION finance.refuse_change();
INSERT INTO finance.event_kind (event_kind, carries_entries, journaled, allowed_changes, allowed_entries) VALUES
    ('held_back_applied', true, true, '{funding_lot_refund_update,key_create}', '{held_back}'),
    ('held_back_released', true, true,
        '{funding_lot_refund_update,account_review_update,account_review_resolution_insert}', '{held_back_release}'),
    ('account_review_resolved', false, true,
        '{funding_lot_refund_update,account_review_update,account_review_resolution_insert}', '{}'),
    ('held_back_backfilled', true, true,
        '{funding_lot_refund_update,key_create,account_review_insert}', '{held_back_backfill}'),
    ('held_back_owed_backfilled', false, true, '{funding_lot_refund_update,account_review_insert}', '{}');

DROP TRIGGER event_update_cols_append_only ON finance.event_update_cols;
INSERT INTO finance.event_update_cols (event_kind, kind, cols) VALUES
    ('external_refund_applied', 'account_review_update', '{shortfall_micro_dollars,status,resolved_at_ms}'),
    ('held_back_applied', 'funding_lot_refund_update', '{held_back_owed_micro_dollars}'),
    ('held_back_released', 'funding_lot_refund_update', '{held_back_owed_micro_dollars}'),
    ('held_back_released', 'account_review_update', '{resolved_micro_dollars,status,resolved_at_ms}'),
    ('account_review_resolved', 'funding_lot_refund_update', '{held_back_owed_micro_dollars}'),
    ('account_review_resolved', 'account_review_update', '{resolved_micro_dollars,status,resolved_at_ms}'),
    ('held_back_backfilled', 'funding_lot_refund_update', '{held_back_owed_micro_dollars}'),
    ('held_back_owed_backfilled', 'funding_lot_refund_update', '{held_back_owed_micro_dollars}');
UPDATE finance.event_update_cols
   SET cols = cols || ARRAY['held_back_owed_micro_dollars']
 WHERE event_kind = 'external_refund_applied' AND kind = 'funding_lot_refund_update';
CREATE TRIGGER event_update_cols_append_only BEFORE UPDATE OR DELETE ON finance.event_update_cols
    FOR EACH ROW EXECUTE FUNCTION finance.refuse_change();

-- Equations.
-- HB1-HB3: a held_back posting moves one amount between one lot's two keys, is no more than the
--   credit this transaction returned to that lot and not yet held back, and lowers the lot's owed
--   amount by exactly that amount.
-- HB4-HB6: a resolution covers part of one open review row; a release moves held-back credit of the
--   review's own lot to available; the owed amount falls by what the resolution covers beyond the
--   release.
-- HB7-HB8: an external refund that absorbs cash (a `refunds_of_consumed_service` debit) raises the
--   lot's owed hold-back by exactly that debit and raises exactly one review row by it, a new row or
--   the processor refund's own row; a refund that absorbs nothing changes neither.
-- HB9: a resolution carries the operator's resolution row (actor, case, amounts) and the operator
--   authority that only finance.resolve_account_review writes; a release entry names that actor
--   and case.
-- HB10: a backfill runs only inside the upgrade.
CREATE FUNCTION finance.eq_held_back(p jsonb) RETURNS void
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_kind text := p ->> 'event_kind';
    v_lines bigint; v_lots bigint; v_other bigint; v_lot bytea; v_payer bytea;
    v_amount bigint; v_credit bigint; v_lot_payer bytea; v_owed bigint; v_new bigint; v_count bigint;
    v_freed bigint; v_held bigint; v_row jsonb; v_review finance.account_review%ROWTYPE;
    v_resolved bigint; v_status text; v_covered bigint; v_short bigint; v_inserts bigint; v_updates bigint;
    v_insert jsonb; v_update jsonb; v_resolution jsonb; v_lot_row finance.funding_lot%ROWTYPE;
BEGIN
    IF v_kind = 'held_back_applied' THEN
        SELECT count(*), count(DISTINCT e.lot), (array_agg(e.lot))[1], (array_agg(e.payer))[1],
               coalesce(sum(e.amount) FILTER (WHERE e.code = 2110), 0),
               -coalesce(sum(e.amount) FILTER (WHERE e.code = 2160), 0),
               count(*) FILTER (WHERE e.code NOT IN (2110, 2160))
          INTO v_lines, v_lots, v_lot, v_payer, v_amount, v_credit, v_other
          FROM finance.event_lines(p) e WHERE e.entry_kind = 'held_back';
        IF v_lines <> 2 OR v_lots <> 1 OR v_other <> 0 OR v_amount <= 0 OR v_amount <> v_credit THEN
            PERFORM finance.eq_fail('HB1', format('a held-back posting is one amount on one lot (%s lines, %s lots, debit %s credit %s)',
                v_lines, v_lots, v_amount, v_credit));
        END IF;
        SELECT payer_account_id, held_back_owed_micro_dollars INTO v_lot_payer, v_owed
          FROM finance.funding_lot WHERE lot_id = v_lot;
        IF v_lot_payer IS DISTINCT FROM v_payer THEN
            PERFORM finance.eq_fail('HB1', 'a held-back posting names the lot''s own payer');
        END IF;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_row FROM finance.event_changes(p, 'funding_lot_refund_update') c;
        IF v_count <> 1 OR finance.rowbytes(v_row ->> 'lot_id') IS DISTINCT FROM v_lot
           OR v_row ? 'refunded_micro_dollars'
           OR (v_row ->> 'held_back_owed_micro_dollars')::bigint IS DISTINCT FROM v_owed - v_amount THEN
            PERFORM finance.eq_fail('HB2', format('the owed amount must fall by exactly the held-back amount %s (owed %s)', v_amount, v_owed));
        END IF;
        SELECT freed_micro_dollars, held_micro_dollars INTO v_freed, v_held
          FROM finance.hold_back_mark WHERE txid = txid_current() AND lot_id = v_lot;
        IF v_freed IS NULL OR v_amount > v_freed - v_held THEN
            PERFORM finance.eq_fail('HB3', format('held back %s of credit this transaction returned to the lot: freed %s, already held %s',
                v_amount, coalesce(v_freed, 0), coalesce(v_held, 0)));
        END IF;
    END IF;

    IF v_kind = 'external_refund_applied' THEN
        SELECT coalesce(sum(e.amount) FILTER (WHERE e.code = 4190), 0) INTO v_short
          FROM finance.event_lines(p) e WHERE e.entry_kind = 'external_refund';
        SELECT s.lot_id INTO v_lot FROM finance.processor_payment_state s
         WHERE s.processor || '|' || s.payment_ref =
               (SELECT x ->> 'external_ref' FROM jsonb_array_elements(coalesce(p -> 'entries', '[]'::jsonb)) x
                 WHERE x ->> 'kind' = 'external_refund' LIMIT 1);
        SELECT * INTO v_lot_row FROM finance.funding_lot WHERE lot_id = v_lot;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_row FROM finance.event_changes(p, 'funding_lot_refund_update') c;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_inserts, v_insert FROM finance.event_changes(p, 'account_review_insert') c;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_updates, v_update FROM finance.event_changes(p, 'account_review_update') c;
        IF v_short = 0 THEN
            IF (v_count > 0 AND v_row ? 'held_back_owed_micro_dollars') OR v_inserts + v_updates <> 0 THEN
                PERFORM finance.eq_fail('HB7', 'a refund the available credit covers owes no hold-back and raises no review');
            END IF;
        ELSE
            IF v_lot IS NULL OR v_count <> 1 OR finance.rowbytes(v_row ->> 'lot_id') IS DISTINCT FROM v_lot
               OR (v_row ->> 'held_back_owed_micro_dollars')::bigint
                  IS DISTINCT FROM v_lot_row.held_back_owed_micro_dollars + v_short THEN
                PERFORM finance.eq_fail('HB7', format('the lot''s owed hold-back must rise by exactly the absorbed %s (owed %s)',
                    v_short, v_lot_row.held_back_owed_micro_dollars));
            END IF;
            IF v_inserts + v_updates <> 1 THEN
                PERFORM finance.eq_fail('HB8', format('an absorbed refund raises exactly one review row (%s new, %s raised)', v_inserts, v_updates));
            ELSIF v_inserts = 1 THEN
                IF finance.rowbytes(v_insert ->> 'lot_id') IS DISTINCT FROM v_lot
                   OR finance.rowbytes(v_insert ->> 'payer_account_id') IS DISTINCT FROM v_lot_row.payer_account_id
                   OR v_insert ->> 'processor' IS DISTINCT FROM v_lot_row.processor
                   OR (v_insert ->> 'shortfall_micro_dollars')::bigint IS DISTINCT FROM v_short THEN
                    PERFORM finance.eq_fail('HB8', format('the new review row names the lot, its payer and processor and the absorbed %s', v_short));
                END IF;
            ELSE
                SELECT * INTO v_review FROM finance.account_review
                 WHERE processor = v_update ->> 'processor' AND refund_ref = v_update ->> 'refund_ref';
                IF NOT FOUND OR v_review.lot_id <> v_lot
                   OR (v_update ->> 'shortfall_micro_dollars')::bigint
                      IS DISTINCT FROM v_review.shortfall_micro_dollars + v_short
                   OR v_update ->> 'status' IS DISTINCT FROM 'open'
                   OR NOT (v_update ? 'resolved_at_ms') OR jsonb_typeof(v_update -> 'resolved_at_ms') <> 'null' THEN
                    PERFORM finance.eq_fail('HB8', format('the refund''s own review row rises by the absorbed %s and is open again', v_short));
                END IF;
            END IF;
        END IF;
    END IF;

    IF v_kind IN ('held_back_released', 'account_review_resolved') THEN
        SELECT count(*), count(DISTINCT e.lot), (array_agg(e.lot))[1], (array_agg(e.payer))[1],
               coalesce(sum(e.amount) FILTER (WHERE e.code = 2160), 0),
               -coalesce(sum(e.amount) FILTER (WHERE e.code = 2110), 0),
               count(*) FILTER (WHERE e.code NOT IN (2110, 2160))
          INTO v_lines, v_lots, v_lot, v_payer, v_amount, v_credit, v_other
          FROM finance.event_lines(p) e WHERE e.entry_kind = 'held_back_release';
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_row FROM finance.event_changes(p, 'account_review_update') c;
        IF v_count <> 1 THEN
            PERFORM finance.eq_fail('HB4', 'a release resolves exactly one review row');
        END IF;
        SELECT * INTO v_review FROM finance.account_review
         WHERE processor = v_row ->> 'processor' AND refund_ref = v_row ->> 'refund_ref';
        IF NOT FOUND OR v_review.status <> 'open' THEN
            PERFORM finance.eq_fail('HB4', 'the review row exists and is open');
        END IF;
        v_resolved := (v_row ->> 'resolved_micro_dollars')::bigint;
        v_status := v_row ->> 'status';
        v_covered := v_resolved - v_review.resolved_micro_dollars;
        IF v_covered IS NULL OR v_status IS NULL OR v_covered <= 0 OR v_resolved > v_review.shortfall_micro_dollars
           OR (v_status = 'resolved') <> (v_resolved = v_review.shortfall_micro_dollars) THEN
            PERFORM finance.eq_fail('HB4', format('a resolution covers part of the open shortfall (covers %s of %s, resolved %s)',
                v_covered, v_review.shortfall_micro_dollars, v_review.resolved_micro_dollars));
        END IF;
        IF v_amount > 0 THEN
            IF v_lines <> 2 OR v_lots <> 1 OR v_other <> 0 OR v_amount <> v_credit
               OR v_lot IS DISTINCT FROM v_review.lot_id OR v_payer IS DISTINCT FROM v_review.payer_account_id THEN
                PERFORM finance.eq_fail('HB5', 'a release moves one amount on the review''s own lot');
            END IF;
        ELSIF v_lines <> 0 THEN
            PERFORM finance.eq_fail('HB5', 'an empty release carries no lines');
        END IF;
        IF v_amount > v_covered THEN
            PERFORM finance.eq_fail('HB5', 'a release is no more than the resolution covers');
        END IF;
        SELECT held_back_owed_micro_dollars INTO v_owed FROM finance.funding_lot WHERE lot_id = v_review.lot_id;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_row FROM finance.event_changes(p, 'funding_lot_refund_update') c;
        v_new := v_owed - (v_covered - v_amount);
        IF v_count <> 1 OR finance.rowbytes(v_row ->> 'lot_id') IS DISTINCT FROM v_review.lot_id
           OR v_row ? 'refunded_micro_dollars' OR v_new < 0
           OR (v_row ->> 'held_back_owed_micro_dollars')::bigint IS DISTINCT FROM v_new THEN
            PERFORM finance.eq_fail('HB6', format('the owed amount falls by what the resolution covers beyond the release (owed %s covers %s released %s)',
                v_owed, v_covered, v_amount));
        END IF;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_resolution
          FROM finance.event_changes(p, 'account_review_resolution_insert') c;
        IF v_count <> 1
           OR v_resolution ->> 'processor' IS DISTINCT FROM v_review.processor
           OR v_resolution ->> 'refund_ref' IS DISTINCT FROM v_review.refund_ref
           OR (v_resolution ->> 'covered_micro_dollars')::bigint IS DISTINCT FROM v_covered
           OR (v_resolution ->> 'released_micro_dollars')::bigint IS DISTINCT FROM v_amount
           OR finance.rowbytes(v_resolution ->> 'actor_id') IS NULL
           OR coalesce(btrim(v_resolution ->> 'case_ref'), '') = ''
           OR NOT EXISTS (SELECT 1 FROM finance.authority_mark m
                           WHERE m.txid = txid_current() AND m.authority = 'operator_review'
                             AND m.operation_id = finance.rowbytes(v_resolution ->> 'operation_id')) THEN
            PERFORM finance.eq_fail('HB9', 'a resolution is an operator''s, with its actor, case and amounts, made through finance.resolve_account_review');
        END IF;
        IF EXISTS (SELECT 1 FROM jsonb_array_elements(coalesce(p -> 'entries', '[]'::jsonb)) x
                    WHERE x ->> 'kind' = 'held_back_release'
                      AND (finance.hexbytes(x -> 'actor_id') IS DISTINCT FROM finance.rowbytes(v_resolution ->> 'actor_id')
                           OR x ->> 'case_ref' IS DISTINCT FROM v_resolution ->> 'case_ref')) THEN
            PERFORM finance.eq_fail('HB9', 'a release entry names the resolution''s actor and case');
        END IF;
    END IF;

    IF v_kind IN ('held_back_backfilled', 'held_back_owed_backfilled')
       AND NOT EXISTS (SELECT 1 FROM finance.authority_mark m
                        WHERE m.txid = txid_current() AND m.authority = 'upgrade_0077') THEN
        PERFORM finance.eq_fail('HB10', 'a hold-back backfill runs only inside the upgrade');
    END IF;
END $$;
DO $$ DECLARE body text; BEGIN
    body := pg_get_functiondef('finance.check_equations(jsonb)'::regprocedure);
    EXECUTE replace(body, 'PERFORM finance.eq_e1(p);', 'PERFORM finance.eq_held_back(p); PERFORM finance.eq_e1(p);');
END $$;

-- The journal locks of commit_event, in one global order: every row lock of the flow first (payer,
-- payment state, session, quote, allocation, lot, attempt-level rows; 19.1), then the chain heads
-- of the streams, then the balance rows, each set in one sorted statement. A lot whose available key
-- this event credits must be in the flow's lock set (a lot this event creates has no row yet). When
-- such a lot owes a hold-back, the sweep at the end of commit_event will post to its payer's stream
-- and its available and held-back keys: they join the sorted sets here, so the sweep's own posting
-- only re-takes locks this transaction already holds (or creates the held-back key, which no
-- transaction without the lot's lock can touch).
CREATE OR REPLACE FUNCTION finance.lock_event_heads(p_entries jsonb, p_keys jsonb) RETURNS void
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_credited bytea[];
    v_unlocked bytea;
    v_owing bytea[];
    v_payers bytea[];
BEGIN
    SELECT array_agg(c.lot ORDER BY c.lot) INTO v_credited FROM (
        SELECT finance.hexbytes(l.val -> 'lot') AS lot
          FROM jsonb_array_elements(p_entries) AS e(val), jsonb_array_elements(e.val -> 'lines') AS l(val)
         WHERE (l.val ->> 'code')::integer = 2110 AND e.val ->> 'kind' <> 'held_back_release'
         GROUP BY 1 HAVING sum((l.val ->> 'amount')::bigint) < 0) c
     WHERE c.lot IS NOT NULL;
    SELECT f.lot_id INTO v_unlocked FROM finance.funding_lot f
     WHERE f.lot_id = ANY (coalesce(v_credited, '{}'))
       AND NOT EXISTS (SELECT 1 FROM finance.flow_lock fl
                        WHERE fl.txid = txid_current() AND fl.table_name = 'funding_lot' AND fl.pk = encode(f.lot_id, 'hex'))
     LIMIT 1;
    IF v_unlocked IS NOT NULL THEN
        RAISE EXCEPTION 'credit returned to lot % outside the lot''s lock', encode(v_unlocked, 'hex')
            USING ERRCODE = 'FN002';
    END IF;
    SELECT array_agg(f.lot_id ORDER BY f.lot_id), array_agg(DISTINCT f.payer_account_id)
      INTO v_owing, v_payers
      FROM finance.funding_lot f
     WHERE f.lot_id = ANY (coalesce(v_credited, '{}')) AND f.held_back_owed_micro_dollars > 0;

    INSERT INTO finance.ledger_stream (stream_kind, stream_id, last_seq, last_hash)
    SELECT s.kind, s.id, 0, decode(repeat('00', 32), 'hex') FROM (
        SELECT e.val ->> 'stream_kind' AS kind, finance.hexbytes(e.val -> 'stream_id') AS id
          FROM jsonb_array_elements(p_entries) AS e(val)
        UNION SELECT 'payer', p FROM unnest(coalesce(v_payers, '{}')) AS p) s
    ON CONFLICT DO NOTHING;
    PERFORM 1 FROM finance.ledger_stream s
     WHERE (s.stream_kind, s.stream_id) IN (
            SELECT e.val ->> 'stream_kind', finance.hexbytes(e.val -> 'stream_id')
              FROM jsonb_array_elements(p_entries) AS e(val)
            UNION SELECT 'payer', p FROM unnest(coalesce(v_payers, '{}')) AS p)
     ORDER BY s.stream_kind, s.stream_id FOR UPDATE;
    PERFORM 1 FROM finance.account_balance b
     WHERE b.key_id IN (SELECT (v.value)::bigint FROM jsonb_each_text(p_keys) v
                        UNION SELECT k.key_id FROM finance.account_key k
                               WHERE k.lot_id = ANY (coalesce(v_owing, '{}')) AND k.code IN (2110, 2160))
     ORDER BY b.key_id FOR UPDATE;
END $$;

-- The sweep, at the end of every commit_event: credit the transaction returned to the available key
-- of a lot that still owes a hold-back is booked to held-back, up to what is owed and still
-- available. The lot is in the flow's lock set and its stream and keys are already locked
-- (lock_event_heads); the nested posting takes no lock this transaction does not already hold.
CREATE FUNCTION finance.hold_back_sweep(p_cause bytea, p_event_kind text, p_lines jsonb, p_now bigint) RETURNS void
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    r record; v_lot finance.funding_lot%ROWTYPE; v_available bigint; v_freed bigint; v_held bigint; v_take bigint;
    v_event_id bytea; v_entry_id bytea; v_business_key bytea; v_payer_hex text; v_lot_hex text; v_currency text;
BEGIN
    IF p_event_kind IN ('held_back_applied', 'held_back_released', 'account_review_resolved',
                        'held_back_backfilled', 'held_back_owed_backfilled') THEN
        RETURN;
    END IF;
    FOR r IN
        SELECT finance.hexbytes(l.lot) AS lot, -sum(l.amount)::bigint AS credit
          FROM jsonb_to_recordset(p_lines) AS l(entry_kind text, code integer, amount bigint, lot jsonb)
         WHERE l.code = 2110 AND l.entry_kind <> 'held_back_release'
         GROUP BY 1 HAVING -sum(l.amount) > 0 ORDER BY 1
    LOOP
        SELECT * INTO v_lot FROM finance.funding_lot WHERE lot_id = r.lot;
        CONTINUE WHEN NOT FOUND OR v_lot.held_back_owed_micro_dollars = 0;
        -- A nested commit_event clears the transaction's lock set; the lot's row lock stays held.
        PERFORM finance.note_locks('funding_lot', ARRAY[encode(r.lot, 'hex')]);
        INSERT INTO finance.hold_back_mark (txid, lot_id, freed_micro_dollars)
        VALUES (txid_current(), r.lot, r.credit)
        ON CONFLICT (txid, lot_id) DO UPDATE
            SET freed_micro_dollars = finance.hold_back_mark.freed_micro_dollars + EXCLUDED.freed_micro_dollars;
        SELECT freed_micro_dollars, held_micro_dollars INTO v_freed, v_held
          FROM finance.hold_back_mark WHERE txid = txid_current() AND lot_id = r.lot;
        SELECT coalesce(sum(b.natural_micro_dollars), 0) INTO v_available
          FROM finance.account_key k JOIN finance.account_balance b ON b.key_id = k.key_id
         WHERE k.lot_id = r.lot AND k.code = 2110;
        v_take := least(v_freed - v_held, v_lot.held_back_owed_micro_dollars, v_available);
        CONTINUE WHEN v_take <= 0;
        v_event_id := substr(sha256(convert_to('df.held_back.event', 'UTF8') || p_cause || r.lot), 1, 16);
        v_entry_id := substr(sha256(convert_to('df.held_back.entry', 'UTF8') || p_cause || r.lot), 1, 16);
        v_business_key := sha256(convert_to('df.held_back.key', 'UTF8') || p_cause || r.lot);
        v_payer_hex := encode(v_lot.payer_account_id, 'hex');
        v_lot_hex := encode(r.lot, 'hex');
        v_currency := trim(v_lot.currency);
        PERFORM finance.commit_event(jsonb_build_object(
            'event_id', encode(v_event_id, 'hex'), 'event_kind', 'held_back_applied', 'payload_schema', 1,
            'entries', jsonb_build_array(jsonb_build_object(
                'entry_id', encode(v_entry_id, 'hex'), 'kind', 'held_back',
                'business_key', encode(v_business_key, 'hex'),
                'external_ref_kind', 'none', 'external_ref', NULL,
                'stream_kind', 'payer', 'stream_id', v_payer_hex,
                'effective_at_ms', p_now, 'reason', 'held_back',
                'actor_kind', 'system', 'actor_id', NULL, 'approver_id', NULL, 'case_ref', NULL,
                'campaign_id', NULL, 'session_id', NULL, 'attempt_id', NULL, 'reservation_id', NULL,
                'price_version_id', NULL,
                'lines', jsonb_build_array(
                    jsonb_build_object('code', 2110, 'currency', v_currency, 'payer', v_payer_hex, 'lot', v_lot_hex,
                        'allocation', NULL, 'provider', NULL, 'processor', NULL, 'loss_class', NULL,
                        'jurisdiction', NULL, 'promo_source', NULL, 'amount', v_take),
                    jsonb_build_object('code', 2160, 'currency', v_currency, 'payer', v_payer_hex, 'lot', v_lot_hex,
                        'allocation', NULL, 'provider', NULL, 'processor', NULL, 'loss_class', NULL,
                        'jurisdiction', NULL, 'promo_source', NULL, 'amount', -v_take)))),
            'changes', jsonb_build_array(
                jsonb_build_object('kind', 'key_create', 'row', jsonb_build_object(
                    'code', 2160, 'currency', v_currency, 'payer', '\x' || v_payer_hex, 'lot', '\x' || v_lot_hex,
                    'allocation', NULL, 'provider', NULL, 'processor', NULL, 'loss_class', NULL,
                    'jurisdiction', NULL, 'promo_source', NULL)),
                jsonb_build_object('kind', 'funding_lot_refund_update', 'expected_revision', v_lot.revision,
                    'row', jsonb_build_object('lot_id', '\x' || v_lot_hex,
                        'held_back_owed_micro_dollars', v_lot.held_back_owed_micro_dollars - v_take)))));
        UPDATE finance.hold_back_mark SET held_micro_dollars = held_micro_dollars + v_take
         WHERE txid = txid_current() AND lot_id = r.lot;
    END LOOP;
END $$;

DO $$ DECLARE body text; BEGIN
    body := pg_get_functiondef('finance.commit_event(jsonb)'::regprocedure);
    IF position('DELETE FROM finance.flow_lock WHERE txid = v_txid;' IN body) = 0 THEN
        RAISE EXCEPTION 'commit_event no longer ends the way the hold-back sweep expects';
    END IF;
    EXECUTE replace(body, 'DELETE FROM finance.flow_lock WHERE txid = v_txid;',
        'PERFORM finance.hold_back_sweep(v_event_id, v_event_kind, v_lines, v_now); DELETE FROM finance.flow_lock WHERE txid = v_txid;');
    body := pg_get_functiondef('finance.sweep_flow_state()'::regprocedure);
    EXECUTE replace(body, 'RETURN v_removed;',
        'DELETE FROM finance.hold_back_mark WHERE txid <> txid_current() AND pg_xact_status(txid::text::xid8) IS DISTINCT FROM ''in progress''; '
        || 'DELETE FROM finance.authority_mark WHERE txid <> txid_current() AND pg_xact_status(txid::text::xid8) IS DISTINCT FROM ''in progress''; '
        || 'RETURN v_removed;');
END $$;

-- An operator's resolution of one review row: the only way into `held_back_released` and
-- `account_review_resolved`. It records the operator authority for this transaction (HB9) and
-- commits the event, whose resolution row names the actor, the case and the caller's operation id.
-- A retry of an operation that already committed applies nothing and answers `replayed`; the same
-- operation id with another decision is refused.
CREATE FUNCTION finance.resolve_account_review(p_event jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = pg_catalog, finance, pg_temp
SET lock_timeout = '2s' AS $$
DECLARE
    v_row jsonb;
    v_operation bytea;
    v_existing finance.account_review_resolution%ROWTYPE;
    v_out jsonb;
BEGIN
    IF coalesce(p_event ->> 'event_kind', '') NOT IN ('held_back_released', 'account_review_resolved') THEN
        RAISE EXCEPTION 'an operator resolution posts only a review resolution' USING ERRCODE = 'FN003';
    END IF;
    SELECT c -> 'row' INTO v_row FROM finance.event_changes(p_event, 'account_review_resolution_insert') c LIMIT 1;
    v_operation := finance.rowbytes(v_row ->> 'operation_id');
    IF v_operation IS NULL THEN
        RAISE EXCEPTION 'an operator resolution names its operation' USING ERRCODE = 'FN003';
    END IF;
    SELECT * INTO v_existing FROM finance.account_review_resolution WHERE operation_id = v_operation;
    IF FOUND THEN
        IF v_existing.processor IS DISTINCT FROM v_row ->> 'processor'
           OR v_existing.refund_ref IS DISTINCT FROM v_row ->> 'refund_ref'
           OR v_existing.actor_id IS DISTINCT FROM finance.rowbytes(v_row ->> 'actor_id')
           OR v_existing.case_ref IS DISTINCT FROM v_row ->> 'case_ref'
           OR v_existing.covered_micro_dollars IS DISTINCT FROM (v_row ->> 'covered_micro_dollars')::bigint
           OR v_existing.released_micro_dollars IS DISTINCT FROM (v_row ->> 'released_micro_dollars')::bigint THEN
            RAISE EXCEPTION 'operation % already resolved another decision', encode(v_operation, 'hex')
                USING ERRCODE = 'FN003';
        END IF;
        RETURN jsonb_build_object('replayed', true);
    END IF;
    INSERT INTO finance.authority_mark (txid, authority, operation_id)
    VALUES (txid_current(), 'operator_review', v_operation);
    v_out := finance.commit_event(p_event);
    DELETE FROM finance.authority_mark WHERE txid = txid_current() AND authority = 'operator_review';
    RETURN v_out;
END $$;

-- The dispute lock flow, in the global rank order (payer, payment state, allocation, lot, then the
-- lot's refund, dispute and review rows), also reads what the held-back account and the review
-- rows hold, so a loss extinguishes held-back credit and an operator resolves a review under the
-- lot's own locks.
CREATE OR REPLACE FUNCTION finance.lock_flow_dispute(p_args jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_lot bytea := finance.hexbytes(p_args -> 'lot');
    v_payer bytea;
BEGIN
    IF EXISTS (SELECT 1 FROM finance.dispute d
                WHERE d.processor = p_args ->> 'processor' AND d.dispute_ref = p_args ->> 'dispute_ref'
                  AND d.lot_id <> v_lot) THEN
        RETURN jsonb_build_object('missing', true);
    END IF;
    SELECT payer_account_id INTO v_payer FROM finance.funding_lot WHERE lot_id = v_lot;
    IF v_payer IS NULL THEN
        RETURN jsonb_build_object('missing', true);
    END IF;
    PERFORM finance.note_locks('payer', ARRAY(SELECT encode(account_id, 'hex') FROM finance.payer
                                               WHERE account_id = v_payer FOR UPDATE));
    PERFORM finance.note_locks('processor_payment_state', ARRAY(SELECT s.processor || '|' || s.payment_ref
                  FROM finance.processor_payment_state s WHERE s.lot_id = v_lot
                 ORDER BY s.processor, s.payment_ref FOR UPDATE));
    PERFORM finance.note_locks('allocation', ARRAY(SELECT encode(a.allocation_id, 'hex') FROM finance.allocation a
                  JOIN finance.allocation_lot al ON al.allocation_id = a.allocation_id
                 WHERE al.lot_id = v_lot ORDER BY a.allocation_id FOR UPDATE OF a));
    PERFORM finance.note_locks('funding_lot', ARRAY(SELECT encode(lot_id, 'hex') FROM finance.funding_lot
                                                     WHERE lot_id = v_lot FOR UPDATE));
    PERFORM finance.note_locks('refund_lot', ARRAY(SELECT encode(refund_lot_id, 'hex') FROM finance.refund_lot
                                                    WHERE lot_id = v_lot ORDER BY refund_lot_id FOR UPDATE));
    PERFORM finance.note_locks('dispute', ARRAY(SELECT processor || '|' || dispute_ref FROM finance.dispute
                 WHERE processor = p_args ->> 'processor' AND dispute_ref = p_args ->> 'dispute_ref' FOR UPDATE));
    PERFORM finance.note_locks('account_review', ARRAY(SELECT processor || '|' || refund_ref
                  FROM finance.account_review WHERE lot_id = v_lot ORDER BY processor, refund_ref FOR UPDATE));
    IF EXISTS (SELECT 1 FROM finance.dispute d
                WHERE d.processor = p_args ->> 'processor' AND d.dispute_ref = p_args ->> 'dispute_ref'
                  AND d.lot_id <> v_lot) THEN
        RETURN jsonb_build_object('missing', true);
    END IF;
    RETURN jsonb_build_object(
        'lot', (SELECT to_jsonb(l) - 'billing_country' - 'billing_region' FROM finance.funding_lot l WHERE l.lot_id = v_lot),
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
        'allocations', coalesce((SELECT jsonb_agg(jsonb_build_object('allocation', to_jsonb(a),
                    'allocated', coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                                   JOIN finance.account_balance b ON b.key_id = k.key_id
                                  WHERE k.allocation_id = a.allocation_id AND k.lot_id = v_lot AND k.code = 2120), 0))
                    ORDER BY a.allocation_id)
                   FROM finance.allocation a JOIN finance.allocation_lot al ON al.allocation_id = a.allocation_id
                  WHERE al.lot_id = v_lot), '[]'::jsonb),
        'refund_lots', coalesce((SELECT jsonb_agg(to_jsonb(rl) ORDER BY rl.updated_at_ms DESC, rl.refund_lot_id DESC)
                   FROM finance.refund_lot rl WHERE rl.lot_id = v_lot), '[]'::jsonb),
        'dispute', (SELECT to_jsonb(d) FROM finance.dispute d
                     WHERE d.processor = p_args ->> 'processor' AND d.dispute_ref = p_args ->> 'dispute_ref'),
        'payment_state', (SELECT to_jsonb(s) FROM finance.processor_payment_state s
                           JOIN finance.funding_lot l ON l.lot_id = s.lot_id WHERE l.lot_id = v_lot));
END $$;

-- The refund-lot flow in the same rank order: payer, payment state, lot, then the refund rows.
CREATE OR REPLACE FUNCTION finance.lock_flow_refund_lot(p_args jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_refund_lot bytea := finance.hexbytes(p_args -> 'refund_lot');
    v_payer bytea;
    v_lot bytea;
BEGIN
    SELECT r.payer_account_id, rl.lot_id INTO v_payer, v_lot
      FROM finance.refund_lot rl JOIN finance.refund r ON r.refund_id = rl.refund_id
     WHERE rl.refund_lot_id = v_refund_lot;
    IF v_payer IS NULL THEN
        RETURN jsonb_build_object('missing', true);
    END IF;
    PERFORM finance.note_locks('payer', ARRAY(SELECT encode(account_id, 'hex') FROM finance.payer
                                               WHERE account_id = v_payer FOR UPDATE));
    PERFORM finance.note_locks('processor_payment_state', ARRAY(SELECT s.processor || '|' || s.payment_ref
                  FROM finance.processor_payment_state s WHERE s.lot_id = v_lot
                 ORDER BY s.processor, s.payment_ref FOR UPDATE));
    PERFORM finance.note_locks('funding_lot', ARRAY(SELECT encode(lot_id, 'hex') FROM finance.funding_lot
                                                     WHERE lot_id = v_lot FOR UPDATE));
    PERFORM finance.note_locks('refund', ARRAY(SELECT encode(r.refund_id, 'hex') FROM finance.refund r
                  JOIN finance.refund_lot rl ON rl.refund_id = r.refund_id
                 WHERE rl.refund_lot_id = v_refund_lot FOR UPDATE));
    PERFORM finance.note_locks('refund_lot', ARRAY(SELECT encode(refund_lot_id, 'hex') FROM finance.refund_lot
                                                    WHERE refund_lot_id = v_refund_lot FOR UPDATE));
    PERFORM finance.note_locks('refund_outbox', ARRAY(SELECT encode(refund_lot_id, 'hex') FROM finance.refund_outbox
                                                    WHERE refund_lot_id = v_refund_lot FOR UPDATE));
    RETURN jsonb_build_object(
        'refund', (SELECT to_jsonb(r) FROM finance.refund r
                    JOIN finance.refund_lot rl ON rl.refund_id = r.refund_id
                   WHERE rl.refund_lot_id = v_refund_lot),
        'refund_lot', (SELECT to_jsonb(rl) FROM finance.refund_lot rl WHERE rl.refund_lot_id = v_refund_lot),
        'lot', (SELECT to_jsonb(l) - 'billing_country' - 'billing_region' FROM finance.funding_lot l WHERE l.lot_id = v_lot),
        'siblings', coalesce((SELECT jsonb_agg(to_jsonb(s) ORDER BY s.refund_lot_id) FROM finance.refund_lot s
                               WHERE s.refund_id = (SELECT refund_id FROM finance.refund_lot WHERE refund_lot_id = v_refund_lot)), '[]'::jsonb),
        'payment_state', (SELECT to_jsonb(s) FROM finance.processor_payment_state s
                           JOIN finance.funding_lot l ON l.lot_id = s.lot_id WHERE l.lot_id = v_lot),
        'outbox', (SELECT to_jsonb(o) FROM finance.refund_outbox o WHERE o.refund_lot_id = v_refund_lot),
        'paid_observation', (SELECT to_jsonb(r) FROM finance.operation_receipt r
            WHERE r.namespace = 'refund_processor_paid' AND r.principal = v_refund_lot
            ORDER BY r.created_at_ms, r.operation_id LIMIT 1));
END $$;

-- The upgrade: a lot that already carries an unfunded external refund (booked to
-- `refunds_of_consumed_service` by an older build) owes that much hold-back. Credit its table
-- already returned to available after that refund (journal order), and still unspent, is moved to
-- held-back now, as the sweep would have; only the rest stays owed. One review row per such
-- refund entry. Each lot's backfill is its own journaled event (`held_back_backfilled` with a
-- `held_back_backfill` entry, or `held_back_owed_backfilled` when nothing is left to move), so a
-- replay of the journal sees it. A lot that already has a review row is never backfilled again.
-- Only the migration runs it (no role is granted it).
CREATE FUNCTION finance.backfill_held_back() RETURNS bigint
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    r record;
    v_lot finance.funding_lot%ROWTYPE;
    v_returned bigint;
    v_available bigint;
    v_held bigint;
    v_payer_hex text;
    v_lot_hex text;
    v_currency text;
    v_now bigint := finance.now_ms();
    v_changes jsonb;
    v_entries jsonb;
    v_done bigint := 0;
BEGIN
    INSERT INTO finance.authority_mark (txid, authority) VALUES (txid_current(), 'upgrade_0077');
    FOR r IN
        SELECT s.lot_id, sum(jl.amount_micro_dollars)::bigint AS owed, min(e.global_seq) AS first_seq,
               jsonb_agg(jsonb_build_object('entry', encode(e.entry_id, 'hex'), 'micro', jl.amount_micro_dollars)
                         ORDER BY e.global_seq) AS bookings
          FROM finance.journal_entry e
          JOIN finance.journal_line jl ON jl.entry_id = e.entry_id
          JOIN finance.account_key k ON k.key_id = jl.key_id AND k.code = 4190
          JOIN finance.processor_payment_state s ON e.external_ref = s.processor || '|' || s.payment_ref
         WHERE e.kind = 'external_refund' AND jl.amount_micro_dollars > 0
           AND NOT EXISTS (SELECT 1 FROM finance.account_review rv WHERE rv.lot_id = s.lot_id)
         GROUP BY s.lot_id ORDER BY s.lot_id
    LOOP
        SELECT * INTO v_lot FROM finance.funding_lot WHERE lot_id = r.lot_id FOR UPDATE;
        CONTINUE WHEN v_lot.held_back_owed_micro_dollars <> 0 OR v_lot.processor IS NULL;
        PERFORM finance.note_locks('funding_lot', ARRAY[encode(r.lot_id, 'hex')]);
        SELECT coalesce(-sum(jl.amount_micro_dollars), 0)::bigint INTO v_returned
          FROM finance.journal_line jl
          JOIN finance.account_key k ON k.key_id = jl.key_id AND k.code = 2110 AND k.lot_id = r.lot_id
          JOIN finance.journal_entry e ON e.entry_id = jl.entry_id
         WHERE e.global_seq > r.first_seq AND jl.amount_micro_dollars < 0;
        SELECT coalesce(sum(b.natural_micro_dollars), 0)::bigint INTO v_available
          FROM finance.account_key k JOIN finance.account_balance b ON b.key_id = k.key_id
         WHERE k.lot_id = r.lot_id AND k.code = 2110;
        v_held := greatest(least(r.owed, v_returned, v_available), 0);
        v_payer_hex := encode(v_lot.payer_account_id, 'hex');
        v_lot_hex := encode(r.lot_id, 'hex');
        v_currency := trim(v_lot.currency);
        v_changes := jsonb_build_array(jsonb_build_object('kind', 'funding_lot_refund_update',
            'expected_revision', v_lot.revision,
            'row', jsonb_build_object('lot_id', '\x' || v_lot_hex, 'held_back_owed_micro_dollars', r.owed - v_held)))
            || coalesce((SELECT jsonb_agg(jsonb_build_object('kind', 'account_review_insert', 'row', jsonb_build_object(
                    'processor', v_lot.processor, 'refund_ref', 'legacy:' || (b ->> 'entry'),
                    'payer_account_id', '\x' || v_payer_hex, 'lot_id', '\x' || v_lot_hex,
                    'reason', 'external_refund_over_available',
                    'shortfall_micro_dollars', (b ->> 'micro')::bigint, 'raised_at_ms', v_now)))
                   FROM jsonb_array_elements(r.bookings) b), '[]'::jsonb);
        v_entries := '[]'::jsonb;
        IF v_held > 0 THEN
            v_changes := v_changes || jsonb_build_array(jsonb_build_object('kind', 'key_create', 'row', jsonb_build_object(
                'code', 2160, 'currency', v_currency, 'payer', '\x' || v_payer_hex, 'lot', '\x' || v_lot_hex,
                'allocation', NULL, 'provider', NULL, 'processor', NULL, 'loss_class', NULL,
                'jurisdiction', NULL, 'promo_source', NULL)));
            v_entries := jsonb_build_array(jsonb_build_object(
                'entry_id', encode(substr(sha256(convert_to('df.held_back.backfill.entry', 'UTF8') || r.lot_id), 1, 16), 'hex'),
                'kind', 'held_back_backfill',
                'business_key', encode(sha256(convert_to('df.held_back.backfill.key', 'UTF8') || r.lot_id), 'hex'),
                'external_ref_kind', 'none', 'external_ref', NULL,
                'stream_kind', 'payer', 'stream_id', v_payer_hex,
                'effective_at_ms', v_now, 'reason', 'held_back',
                'actor_kind', 'system', 'actor_id', NULL, 'approver_id', NULL, 'case_ref', NULL,
                'campaign_id', NULL, 'session_id', NULL, 'attempt_id', NULL, 'reservation_id', NULL,
                'price_version_id', NULL,
                'lines', jsonb_build_array(
                    jsonb_build_object('code', 2110, 'currency', v_currency, 'payer', v_payer_hex, 'lot', v_lot_hex,
                        'allocation', NULL, 'provider', NULL, 'processor', NULL, 'loss_class', NULL,
                        'jurisdiction', NULL, 'promo_source', NULL, 'amount', v_held),
                    jsonb_build_object('code', 2160, 'currency', v_currency, 'payer', v_payer_hex, 'lot', v_lot_hex,
                        'allocation', NULL, 'provider', NULL, 'processor', NULL, 'loss_class', NULL,
                        'jurisdiction', NULL, 'promo_source', NULL, 'amount', -v_held))));
        END IF;
        PERFORM finance.commit_event(jsonb_build_object(
            'event_id', encode(substr(sha256(convert_to('df.held_back.backfill.event', 'UTF8') || r.lot_id), 1, 16), 'hex'),
            'event_kind', CASE WHEN v_held > 0 THEN 'held_back_backfilled' ELSE 'held_back_owed_backfilled' END,
            'payload_schema', 1, 'entries', v_entries, 'changes', v_changes));
        v_done := v_done + 1;
    END LOOP;
    DELETE FROM finance.authority_mark WHERE txid = txid_current() AND authority = 'upgrade_0077';
    RETURN v_done;
END $$;

REVOKE EXECUTE ON FUNCTION finance.hold_back_sweep(bytea, text, jsonb, bigint),
    finance.eq_held_back(jsonb), finance.apply_account_review_insert(jsonb),
    finance.apply_account_review_update(jsonb, bigint), finance.apply_account_review_resolution_insert(jsonb),
    finance.resolve_account_review(jsonb), finance.backfill_held_back() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.hold_back_sweep(bytea, text, jsonb, bigint),
    finance.eq_held_back(jsonb), finance.apply_account_review_insert(jsonb),
    finance.apply_account_review_update(jsonb, bigint), finance.apply_account_review_resolution_insert(jsonb)
    TO df_finance_definer;
ALTER FUNCTION finance.resolve_account_review(jsonb) OWNER TO df_finance_definer;
GRANT EXECUTE ON FUNCTION finance.resolve_account_review(jsonb) TO df_finance_operator;

SELECT finance.backfill_held_back();
