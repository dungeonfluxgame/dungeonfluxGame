-- Refund hold-back, round 4 (#1974; planning/finance-ledger-research.md 14.4). On top of 0077:
--   * one balance per lot (HB13): the open part of the lot's external-refund reviews equals its
--     held-back credit (2160) plus what it still owes. A dispute loss that extinguishes held-back
--     credit settles as much of the open reviews in the same posting (the system, reason
--     `dispute_lost`), and a correction that gives held-back credit back reopens as much (reason
--     `dispute_corrected`), so no review is left open with nothing behind it (HB11);
--   * a correction never blocks a payment: cash a loss's own parts cannot account for is booked as
--     a recovered loss and raises a `dispute_correction_unbooked` review an operator resolves (HB12);
--   * HB8 binds the review row to the refund the entry books: the row's refund id must be the one
--     the entry's own booking key names;
--   * rollback safety: an older build posts an absorbed refund without the owed amount and the
--     review row. That posting is accepted, and the database raises the owed amount and the
--     payment's `legacy:<payment>` review row itself in the same transaction;
--   * an operator's replay is the same decision only when the refund, the amounts, the actor, the
--     case and the approver all match.
-- Round 5 (#1974): the system's resolution rows name the dispute (`dispute_ref`), and a correction
-- reopens only what the same dispute settled on the same review, never an operator's resolution or
-- another dispute's settlement. A payment an older build booked has one review, `legacy:<payment>`:
-- 0077 raised one row per booking on the databases that ran it first; this migration merges them.
-- Before HB13 is installed, every lot whose reviews do not balance (held-back credit an earlier
-- build consumed in a dispute loss without settling a review) is repaired by a journaled
-- `held_back_reviews_repaired` event; after it, an older build's dispute posting that moves 2160
-- without moving reviews is repaired the same way in its own transaction.

-- The same standing grant a fresh database gets in 0020 (round 5): a database that applied 0020
-- before that line had a superuser migrator, and from here on it matches a fresh one, so a later
-- non-superuser migrator may give the definer its functions on either.
GRANT CREATE ON SCHEMA finance TO df_finance_definer;

ALTER TABLE finance.account_review DROP CONSTRAINT account_review_reason_check;
ALTER TABLE finance.account_review ADD CONSTRAINT account_review_reason_check
    CHECK (reason IN ('external_refund_over_available', 'dispute_correction_unbooked'));

-- A resolution is an operator's decision, or the system's settlement or reopening of a review that
-- a dispute loss or its correction moved.
ALTER TABLE finance.account_review_resolution
    ADD COLUMN actor_kind text NOT NULL DEFAULT 'operator' CHECK (actor_kind IN ('operator', 'system')),
    ADD COLUMN reason text NOT NULL DEFAULT 'operator_decision'
        CHECK (reason IN ('operator_decision', 'dispute_lost', 'dispute_corrected', 'review_merged',
                          'ledger_repair')),
    -- The dispute whose loss settled (or whose correction reopened) the review.
    ADD COLUMN dispute_ref text,
    ALTER COLUMN actor_id DROP NOT NULL,
    ALTER COLUMN case_ref DROP NOT NULL,
    ADD CONSTRAINT account_review_resolution_actor CHECK (
        (actor_kind = 'operator' AND reason = 'operator_decision'
            AND actor_id IS NOT NULL AND case_ref IS NOT NULL AND dispute_ref IS NULL)
        OR (actor_kind = 'system' AND reason <> 'operator_decision' AND actor_id IS NULL
            AND case_ref IS NULL AND approver_id IS NULL AND released_micro_dollars = 0
            AND (dispute_ref IS NOT NULL) = (reason IN ('dispute_lost', 'dispute_corrected'))));
CREATE INDEX account_review_resolution_dispute
    ON finance.account_review_resolution (processor, refund_ref, dispute_ref);

ALTER TABLE finance.authority_mark DROP CONSTRAINT authority_mark_authority_check;
ALTER TABLE finance.authority_mark ADD CONSTRAINT authority_mark_authority_check
    CHECK (authority IN ('operator_review', 'upgrade_0077', 'legacy_refund', 'upgrade_0080',
                         'legacy_dispute'));

DROP TRIGGER change_kind_append_only ON finance.change_kind;
UPDATE finance.change_kind
   SET columns = columns || ARRAY['actor_kind', 'reason', 'dispute_ref'],
       journal_cols = journal_cols || ARRAY['actor_kind', 'reason', 'dispute_ref']
 WHERE kind = 'account_review_resolution_insert';
CREATE TRIGGER change_kind_append_only BEFORE UPDATE OR DELETE ON finance.change_kind
    FOR EACH ROW EXECUTE FUNCTION finance.refuse_change();

CREATE OR REPLACE FUNCTION finance.apply_account_review_resolution_insert(p_row jsonb) RETURNS void
LANGUAGE sql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
    INSERT INTO finance.account_review_resolution (operation_id, processor, refund_ref, actor_kind, reason,
                                                   dispute_ref, actor_id, case_ref, approver_id,
                                                   covered_micro_dollars, released_micro_dollars, resolved_at_ms)
    SELECT r.operation_id, r.processor, r.refund_ref, coalesce(r.actor_kind, 'operator'),
           coalesce(r.reason, 'operator_decision'), r.dispute_ref, r.actor_id, r.case_ref, r.approver_id,
           r.covered_micro_dollars, r.released_micro_dollars, r.resolved_at_ms
      FROM jsonb_populate_record(NULL::finance.account_review_resolution, p_row) r
$$;

-- Cash a corrected dispute gives back that its loss's parts do not account for: its own entry, to
-- the chargeback-loss expense, apart from the correction (it changes none of the lot's counters).
INSERT INTO finance.entry_kind (kind, stream_rule, anchor, external_ref_kind, actors, reversible)
    VALUES ('dispute_recovery', 'payer', 'none', 'processor_dispute', '{system}', false);
INSERT INTO finance.entry_kind_rule (kind, code, side) VALUES
    ('dispute_recovery', 1100, 1), ('dispute_recovery', 5500, -1);

DROP TRIGGER event_kind_append_only ON finance.event_kind;
UPDATE finance.event_kind
   SET allowed_entries = allowed_entries || ARRAY['dispute_recovery']
 WHERE event_kind = 'dispute_corrected';
UPDATE finance.event_kind
   SET allowed_changes = allowed_changes || ARRAY['account_review_update', 'account_review_resolution_insert']
 WHERE event_kind = 'dispute_closed';
UPDATE finance.event_kind
   SET allowed_changes = allowed_changes
       || ARRAY['account_review_insert', 'account_review_update', 'account_review_resolution_insert']
 WHERE event_kind = 'dispute_corrected';
UPDATE finance.event_kind
   SET allowed_changes = allowed_changes || ARRAY['account_review_update']
 WHERE event_kind = 'held_back_owed_backfilled';
INSERT INTO finance.event_kind (event_kind, carries_entries, journaled, allowed_changes, allowed_entries) VALUES
    ('held_back_reviews_repaired', false, true,
        '{account_review_insert,account_review_update,account_review_resolution_insert}', '{}');
CREATE TRIGGER event_kind_append_only BEFORE UPDATE OR DELETE ON finance.event_kind
    FOR EACH ROW EXECUTE FUNCTION finance.refuse_change();

DROP TRIGGER event_update_cols_append_only ON finance.event_update_cols;
INSERT INTO finance.event_update_cols (event_kind, kind, cols) VALUES
    ('dispute_closed', 'account_review_update', '{resolved_micro_dollars,status,resolved_at_ms}'),
    ('dispute_corrected', 'account_review_update',
        '{shortfall_micro_dollars,resolved_micro_dollars,status,resolved_at_ms}'),
    ('held_back_owed_backfilled', 'account_review_update', '{shortfall_micro_dollars,status,resolved_at_ms}'),
    ('held_back_reviews_repaired', 'account_review_update',
        '{shortfall_micro_dollars,resolved_micro_dollars,status,resolved_at_ms}');
CREATE TRIGGER event_update_cols_append_only BEFORE UPDATE OR DELETE ON finance.event_update_cols
    FOR EACH ROW EXECUTE FUNCTION finance.refuse_change();

-- What one dispute settled on a review and its corrections have not reopened.
CREATE FUNCTION finance.review_settled_by(p_processor text, p_refund_ref text, p_dispute text) RETURNS bigint
LANGUAGE sql STABLE SET search_path = pg_catalog, finance, pg_temp AS $$
    SELECT coalesce(sum(CASE WHEN reason = 'dispute_lost' THEN covered_micro_dollars
                             ELSE -covered_micro_dollars END), 0)::bigint
      FROM finance.account_review_resolution
     WHERE processor = p_processor AND refund_ref = p_refund_ref AND dispute_ref = p_dispute
       AND actor_kind = 'system' AND reason IN ('dispute_lost', 'dispute_corrected')
$$;

-- The changes that settle `p_amount` of a lot's open external-refund reviews (newest key first) or
-- reopen it (`p_amount` < 0: only what `p_dispute` settled, newest key first), as the system, with
-- one resolution row per review: reason `dispute_lost` / `dispute_corrected` when a dispute is
-- named, `ledger_repair` when none is. Returns the changes and what could not be settled or
-- reopened.
CREATE FUNCTION finance.review_moves(p_cause bytea, p_lot bytea, p_dispute text, p_amount bigint,
                                     p_tag text, OUT changes jsonb, OUT left_over bigint)
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    rv finance.account_review%ROWTYPE;
    v_take bigint;
    v_resolved bigint;
    v_reason text;
    v_now bigint := finance.now_ms();
BEGIN
    changes := '[]'::jsonb;
    left_over := abs(p_amount);
    v_reason := CASE WHEN p_dispute IS NULL THEN 'ledger_repair'
                     WHEN p_amount > 0 THEN 'dispute_lost' ELSE 'dispute_corrected' END;
    FOR rv IN SELECT * FROM finance.account_review
               WHERE lot_id = p_lot AND reason = 'external_refund_over_available'
               ORDER BY processor DESC, refund_ref DESC LOOP
        EXIT WHEN left_over = 0;
        IF p_amount > 0 THEN
            v_take := least(left_over, rv.shortfall_micro_dollars - rv.resolved_micro_dollars);
        ELSE
            v_take := least(left_over, rv.resolved_micro_dollars,
                            greatest(finance.review_settled_by(rv.processor, rv.refund_ref, p_dispute), 0));
        END IF;
        CONTINUE WHEN v_take <= 0;
        left_over := left_over - v_take;
        v_resolved := rv.resolved_micro_dollars + sign(p_amount)::bigint * v_take;
        PERFORM finance.note_locks('account_review', ARRAY[rv.processor || '|' || rv.refund_ref]);
        changes := changes || jsonb_build_array(
            jsonb_build_object('kind', 'account_review_update', 'expected_revision', rv.revision,
                'row', jsonb_build_object('processor', rv.processor, 'refund_ref', rv.refund_ref,
                    'resolved_micro_dollars', v_resolved,
                    'status', CASE WHEN v_resolved = rv.shortfall_micro_dollars THEN 'resolved' ELSE 'open' END,
                    'resolved_at_ms', CASE WHEN v_resolved = rv.shortfall_micro_dollars THEN v_now END)),
            jsonb_build_object('kind', 'account_review_resolution_insert', 'row', jsonb_build_object(
                'operation_id', '\x' || encode(substr(sha256(convert_to('df.review.repair.' || p_tag, 'UTF8')
                    || p_cause || convert_to(rv.processor || '|' || rv.refund_ref, 'UTF8')), 1, 16), 'hex'),
                'processor', rv.processor, 'refund_ref', rv.refund_ref, 'actor_kind', 'system',
                'reason', v_reason, 'dispute_ref', CASE WHEN v_reason = 'ledger_repair' THEN NULL ELSE p_dispute END,
                'actor_id', NULL, 'case_ref', NULL, 'approver_id', NULL,
                'covered_micro_dollars', v_take, 'released_micro_dollars', 0, 'resolved_at_ms', v_now)));
    END LOOP;
END $$;

-- Makes a lot's external-refund reviews balance its held-back credit plus what it owes (HB13) with
-- one journaled `held_back_reviews_repaired` event, under the authority `p_authority`. Too much open
-- is settled: for `p_dispute` when one is named, else for the lot's dispute losses that consumed
-- held-back credit (newest first, journal order), and what none accounts for as a ledger repair.
-- Too little open reopens what `p_dispute` settled; what nothing settled is raised as the lot's
-- `repair:<lot>` review, which an operator resolves. The lot and its review rows are this
-- transaction's (the dispute flow, or the migration).
CREATE FUNCTION finance.repair_review_balance(p_cause bytea, p_lot bytea, p_dispute text, p_authority text)
RETURNS void
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_lot finance.funding_lot%ROWTYPE;
    v_open bigint;
    v_held bigint;
    v_diff bigint;
    v_changes jsonb := '[]'::jsonb;
    v_moves record;
    v_left bigint;
    v_want bigint;
    d record;
    v_ref text;
    v_review finance.account_review%ROWTYPE;
BEGIN
    SELECT * INTO v_lot FROM finance.funding_lot WHERE lot_id = p_lot;
    SELECT coalesce(sum(shortfall_micro_dollars - resolved_micro_dollars), 0)::bigint INTO v_open
      FROM finance.account_review WHERE lot_id = p_lot AND reason = 'external_refund_over_available';
    SELECT coalesce(sum(b.natural_micro_dollars), 0)::bigint INTO v_held
      FROM finance.account_key k JOIN finance.account_balance b ON b.key_id = k.key_id
     WHERE k.lot_id = p_lot AND k.code = 2160;
    v_diff := v_open - v_held - v_lot.held_back_owed_micro_dollars;
    IF v_diff = 0 THEN
        RETURN;
    END IF;
    v_left := abs(v_diff);
    IF v_diff > 0 AND p_dispute IS NOT NULL THEN
        SELECT * INTO v_moves FROM finance.review_moves(p_cause, p_lot, p_dispute, v_left, 'named');
        v_changes := v_changes || v_moves.changes;
        v_left := v_moves.left_over;
    ELSIF v_diff > 0 THEN
        FOR d IN SELECT split_part(e.external_ref, '|', 2) AS dispute_ref, sum(jl.amount_micro_dollars)::bigint AS taken
                   FROM finance.journal_entry e
                   JOIN finance.journal_line jl ON jl.entry_id = e.entry_id
                   JOIN finance.account_key k ON k.key_id = jl.key_id AND k.code = 2160 AND k.lot_id = p_lot
                  WHERE e.kind = 'dispute_lost' AND jl.amount_micro_dollars > 0
                  GROUP BY 1 ORDER BY max(e.global_seq) DESC LOOP
            EXIT WHEN v_left = 0;
            -- Settle what this dispute took and has not yet settled, by this dispute's name.
            v_want := greatest(least(v_left, d.taken - coalesce(
                (SELECT sum(finance.review_settled_by(rv.processor, rv.refund_ref, d.dispute_ref))
                   FROM finance.account_review rv WHERE rv.lot_id = p_lot), 0)), 0);
            CONTINUE WHEN v_want = 0;
            SELECT * INTO v_moves FROM finance.review_moves(p_cause, p_lot, d.dispute_ref, v_want,
                'loss:' || d.dispute_ref);
            v_changes := v_changes || v_moves.changes;
            v_left := v_left - (v_want - v_moves.left_over);
        END LOOP;
    END IF;
    IF v_left > 0 AND v_diff > 0 THEN
        SELECT * INTO v_moves FROM finance.review_moves(p_cause, p_lot, NULL, v_left, 'repair');
        v_changes := v_changes || v_moves.changes;
        v_left := v_moves.left_over;
    END IF;
    IF v_diff < 0 AND p_dispute IS NOT NULL THEN
        SELECT * INTO v_moves FROM finance.review_moves(p_cause, p_lot, p_dispute, -v_left, 'named');
        v_changes := v_changes || v_moves.changes;
        v_left := v_moves.left_over;
    END IF;
    IF v_diff < 0 AND v_left > 0 THEN
        v_ref := 'repair:' || encode(p_lot, 'hex');
        SELECT * INTO v_review FROM finance.account_review WHERE processor = v_lot.processor AND refund_ref = v_ref;
        IF FOUND THEN
            PERFORM finance.note_locks('account_review', ARRAY[v_review.processor || '|' || v_review.refund_ref]);
            v_changes := v_changes || jsonb_build_array(jsonb_build_object('kind', 'account_review_update',
                'expected_revision', v_review.revision,
                'row', jsonb_build_object('processor', v_review.processor, 'refund_ref', v_ref,
                    'shortfall_micro_dollars', v_review.shortfall_micro_dollars + v_left,
                    'status', 'open', 'resolved_at_ms', NULL)));
        ELSE
            v_changes := v_changes || jsonb_build_array(jsonb_build_object('kind', 'account_review_insert',
                'row', jsonb_build_object('processor', v_lot.processor, 'refund_ref', v_ref,
                    'payer_account_id', '\x' || encode(v_lot.payer_account_id, 'hex'),
                    'lot_id', '\x' || encode(p_lot, 'hex'), 'reason', 'external_refund_over_available',
                    'shortfall_micro_dollars', v_left, 'raised_at_ms', finance.now_ms())));
        END IF;
        v_left := 0;
    END IF;
    IF v_left > 0 THEN
        RAISE EXCEPTION 'lot % reviews cannot be repaired: % left over', encode(p_lot, 'hex'), v_left;
    END IF;
    INSERT INTO finance.authority_mark (txid, authority) VALUES (txid_current(), p_authority)
        ON CONFLICT DO NOTHING;
    PERFORM finance.commit_event(jsonb_build_object(
        'event_id', encode(substr(sha256(convert_to('df.review.repair.event', 'UTF8') || p_cause || p_lot), 1, 16), 'hex'),
        'event_kind', 'held_back_reviews_repaired', 'payload_schema', 1, 'entries', '[]'::jsonb,
        'changes', v_changes));
    DELETE FROM finance.authority_mark WHERE txid = txid_current() AND authority = p_authority;
END $$;

-- 0077 raised one `legacy:<entry>` review per older-build booking on the databases that ran it
-- first. Each payment keeps one: `legacy:<payment>` carries what those rows left open, and they
-- are closed by the system (reason `review_merged`), in one journaled event per lot.
CREATE FUNCTION finance.merge_legacy_reviews(p_lot bytea) RETURNS void
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_lot finance.funding_lot%ROWTYPE;
    v_payment text;
    rv finance.account_review%ROWTYPE;
    v_open bigint := 0;
    v_changes jsonb := '[]'::jsonb;
    v_now bigint := finance.now_ms();
BEGIN
    INSERT INTO finance.authority_mark (txid, authority) VALUES (txid_current(), 'upgrade_0080')
        ON CONFLICT DO NOTHING;
    SELECT * INTO v_lot FROM finance.funding_lot WHERE lot_id = p_lot FOR UPDATE;
    SELECT payment_ref INTO v_payment FROM finance.processor_payment_state WHERE lot_id = p_lot LIMIT 1;
    FOR rv IN SELECT * FROM finance.account_review
               WHERE lot_id = p_lot AND refund_ref ~ '^legacy:[0-9a-f]{32}$'
                 AND refund_ref <> 'legacy:' || v_payment FOR UPDATE LOOP
        PERFORM finance.note_locks('account_review', ARRAY[rv.processor || '|' || rv.refund_ref]);
        v_open := v_open + rv.shortfall_micro_dollars - rv.resolved_micro_dollars;
        CONTINUE WHEN rv.status = 'resolved';
        v_changes := v_changes || jsonb_build_array(
            jsonb_build_object('kind', 'account_review_update', 'expected_revision', rv.revision,
                'row', jsonb_build_object('processor', rv.processor, 'refund_ref', rv.refund_ref,
                    'resolved_micro_dollars', rv.shortfall_micro_dollars, 'status', 'resolved',
                    'resolved_at_ms', v_now)),
            jsonb_build_object('kind', 'account_review_resolution_insert', 'row', jsonb_build_object(
                'operation_id', '\x' || encode(substr(sha256(convert_to('df.review.merge|' || rv.processor
                    || '|' || rv.refund_ref, 'UTF8')), 1, 16), 'hex'),
                'processor', rv.processor, 'refund_ref', rv.refund_ref, 'actor_kind', 'system',
                'reason', 'review_merged', 'dispute_ref', NULL, 'actor_id', NULL, 'case_ref', NULL,
                'approver_id', NULL, 'covered_micro_dollars', rv.shortfall_micro_dollars - rv.resolved_micro_dollars,
                'released_micro_dollars', 0, 'resolved_at_ms', v_now)));
    END LOOP;
    IF v_changes = '[]'::jsonb THEN
        DELETE FROM finance.authority_mark WHERE txid = txid_current() AND authority = 'upgrade_0080';
        RETURN;
    END IF;
    SELECT * INTO rv FROM finance.account_review
     WHERE processor = v_lot.processor AND refund_ref = 'legacy:' || v_payment FOR UPDATE;
    IF FOUND THEN
        PERFORM finance.note_locks('account_review', ARRAY[rv.processor || '|' || rv.refund_ref]);
        v_changes := v_changes || jsonb_build_array(jsonb_build_object('kind', 'account_review_update',
            'expected_revision', rv.revision,
            'row', jsonb_build_object('processor', rv.processor, 'refund_ref', rv.refund_ref,
                'shortfall_micro_dollars', rv.shortfall_micro_dollars + v_open,
                'status', 'open', 'resolved_at_ms', NULL)));
    ELSE
        v_changes := v_changes || jsonb_build_array(jsonb_build_object('kind', 'account_review_insert',
            'row', jsonb_build_object('processor', v_lot.processor, 'refund_ref', 'legacy:' || v_payment,
                'payer_account_id', '\x' || encode(v_lot.payer_account_id, 'hex'),
                'lot_id', '\x' || encode(p_lot, 'hex'), 'reason', 'external_refund_over_available',
                'shortfall_micro_dollars', v_open, 'raised_at_ms', v_now)));
    END IF;
    PERFORM finance.note_locks('funding_lot', ARRAY[encode(p_lot, 'hex')]);
    PERFORM finance.commit_event(jsonb_build_object(
        'event_id', encode(substr(sha256(convert_to('df.review.merge.event', 'UTF8') || p_lot), 1, 16), 'hex'),
        'event_kind', 'held_back_reviews_repaired', 'payload_schema', 1, 'entries', '[]'::jsonb,
        'changes', v_changes));
    DELETE FROM finance.authority_mark WHERE txid = txid_current() AND authority = 'upgrade_0080';
END $$;

-- The upgrade, before HB13 is installed: merge the per-booking legacy rows, then repair every lot
-- whose reviews do not balance, each as its own journaled event.
DO $$
DECLARE
    v_lot bytea;
BEGIN
    INSERT INTO finance.authority_mark (txid, authority) VALUES (txid_current(), 'upgrade_0080');
    FOR v_lot IN SELECT DISTINCT lot_id FROM finance.account_review
                  WHERE refund_ref ~ '^legacy:[0-9a-f]{32}$' ORDER BY lot_id LOOP
        PERFORM finance.merge_legacy_reviews(v_lot);
    END LOOP;
    FOR v_lot IN SELECT l.lot_id FROM finance.funding_lot l
                  WHERE l.held_back_owed_micro_dollars > 0
                     OR EXISTS (SELECT 1 FROM finance.account_review rv WHERE rv.lot_id = l.lot_id)
                     OR EXISTS (SELECT 1 FROM finance.account_key k WHERE k.lot_id = l.lot_id AND k.code = 2160)
                  ORDER BY l.lot_id FOR UPDATE LOOP
        PERFORM finance.repair_review_balance(substr(sha256(convert_to('df.upgrade.0080', 'UTF8')), 1, 16),
                                              v_lot, NULL, 'upgrade_0080');
        -- repair_review_balance removes the mark it used; the loop's next lot sets it again.
        INSERT INTO finance.authority_mark (txid, authority) VALUES (txid_current(), 'upgrade_0080')
            ON CONFLICT DO NOTHING;
    END LOOP;
    DELETE FROM finance.authority_mark WHERE txid = txid_current() AND authority = 'upgrade_0080';
END $$;

-- An older build's dispute posting that moved held-back credit without moving the reviews (a loss
-- that consumed 2160, a correction that gave it back) is repaired in its own transaction, by the
-- dispute's name, under the authority `legacy_dispute`.
CREATE FUNCTION finance.repair_legacy_dispute(p_cause bytea, p_event jsonb, p_lines jsonb) RETURNS void
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_lot bytea;
    v_dispute text;
BEGIN
    IF p_event ->> 'event_kind' NOT IN ('dispute_closed', 'dispute_corrected')
       OR EXISTS (SELECT 1 FROM finance.event_changes(p_event, 'account_review_update'))
       OR EXISTS (SELECT 1 FROM finance.event_changes(p_event, 'account_review_insert')) THEN
        RETURN;
    END IF;
    SELECT finance.hexbytes(l.lot) INTO v_lot
      FROM jsonb_to_recordset(p_lines) AS l(code integer, lot jsonb) WHERE l.code = 2160 LIMIT 1;
    IF v_lot IS NULL THEN
        RETURN;
    END IF;
    SELECT split_part(x ->> 'external_ref', '|', 2) INTO v_dispute
      FROM jsonb_array_elements(p_event -> 'entries') x
     WHERE x ->> 'kind' IN ('dispute_lost', 'dispute_correction', 'dispute_recovery') LIMIT 1;
    PERFORM finance.note_locks('funding_lot', ARRAY[encode(v_lot, 'hex')]);
    PERFORM finance.repair_review_balance(p_cause, v_lot, v_dispute, 'legacy_dispute');
END $$;

-- The business key the next booking of processor refund `p_refund_ref` must carry: the refund itself
-- for its first booking, `<refund_ref>:+<cash booked before>` after (df_commerce
-- `external_refund::booking_key`, the same length-prefixed SHA-256). `p_except` is the entry being
-- checked, which is already posted when the equations run.
CREATE FUNCTION finance.external_refund_booking_key(p_processor text, p_refund_ref text, p_except bytea)
RETURNS bytea
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_booked bigint := 0;
    v_key bytea;
    v_cash bigint;
BEGIN
    LOOP
        v_key := sha256(finance.enc_text('external_refund') || finance.enc_text(p_processor)
            || finance.enc_text(CASE WHEN v_booked = 0 THEN p_refund_ref ELSE p_refund_ref || ':+' || v_booked END));
        SELECT coalesce(sum(abs(l.amount_micro_dollars)), 0)::bigint INTO v_cash
          FROM finance.journal_entry e
          JOIN finance.journal_line l ON l.entry_id = e.entry_id
          JOIN finance.account_key k ON k.key_id = l.key_id
         WHERE e.kind = 'external_refund' AND e.business_key = v_key AND k.code = 1100
           AND e.entry_id IS DISTINCT FROM p_except;
        IF v_cash = 0 THEN
            RETURN v_key;
        END IF;
        v_booked := v_booked + v_cash;
    END LOOP;
END $$;

-- Equations HB1-HB12 (0077's, extended). HB7-HB8 apply to an absorbed refund posted in the current
-- format (it carries the owed amount or a review row); a posting in an older build's format carries
-- neither and is completed by finance.legacy_refund_backfill.
CREATE OR REPLACE FUNCTION finance.eq_held_back(p jsonb) RETURNS void
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_kind text := p ->> 'event_kind';
    v_lines bigint; v_lots bigint; v_other bigint; v_lot bytea; v_payer bytea;
    v_amount bigint; v_credit bigint; v_lot_payer bytea; v_owed bigint; v_new bigint; v_count bigint;
    v_freed bigint; v_held bigint; v_row jsonb; v_review finance.account_review%ROWTYPE;
    v_resolved bigint; v_status text; v_covered bigint; v_short bigint; v_inserts bigint; v_updates bigint;
    v_insert jsonb; v_update jsonb; v_resolution jsonb; v_lot_row finance.funding_lot%ROWTYPE;
    v_entry jsonb; v_new_format boolean; v_delta bigint; v_system bigint := 0; v_unbooked bigint := 0;
    v_recovered bigint; v_dispute text;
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
        SELECT x INTO v_entry FROM jsonb_array_elements(coalesce(p -> 'entries', '[]'::jsonb)) x
         WHERE x ->> 'kind' = 'external_refund' LIMIT 1;
        SELECT s.lot_id INTO v_lot FROM finance.processor_payment_state s
         WHERE s.processor || '|' || s.payment_ref = v_entry ->> 'external_ref';
        SELECT * INTO v_lot_row FROM finance.funding_lot WHERE lot_id = v_lot;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_row FROM finance.event_changes(p, 'funding_lot_refund_update') c;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_inserts, v_insert FROM finance.event_changes(p, 'account_review_insert') c;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_updates, v_update FROM finance.event_changes(p, 'account_review_update') c;
        v_new_format := v_inserts + v_updates > 0 OR (v_count > 0 AND v_row ? 'held_back_owed_micro_dollars');
        IF v_short = 0 THEN
            IF v_new_format THEN
                PERFORM finance.eq_fail('HB7', 'a refund the available credit covers owes no hold-back and raises no review');
            END IF;
        ELSIF v_new_format THEN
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
                   OR v_insert ->> 'reason' IS DISTINCT FROM 'external_refund_over_available'
                   OR (v_insert ->> 'shortfall_micro_dollars')::bigint IS DISTINCT FROM v_short THEN
                    PERFORM finance.eq_fail('HB8', format('the new review row names the lot, its payer and processor and the absorbed %s', v_short));
                END IF;
            ELSE
                SELECT * INTO v_review FROM finance.account_review
                 WHERE processor = v_update ->> 'processor' AND refund_ref = v_update ->> 'refund_ref';
                IF NOT FOUND OR v_review.lot_id <> v_lot OR v_review.reason <> 'external_refund_over_available'
                   OR (v_update ->> 'shortfall_micro_dollars')::bigint
                      IS DISTINCT FROM v_review.shortfall_micro_dollars + v_short
                   OR v_update ->> 'status' IS DISTINCT FROM 'open'
                   OR NOT (v_update ? 'resolved_at_ms') OR jsonb_typeof(v_update -> 'resolved_at_ms') <> 'null' THEN
                    PERFORM finance.eq_fail('HB8', format('the refund''s own review row rises by the absorbed %s and is open again', v_short));
                END IF;
            END IF;
            -- A payment an older build booked has one review, `legacy:<payment>`: its bookings name
            -- no refund, so no refund id can be bound to it.
            IF NOT (v_updates = 1 AND v_update ->> 'refund_ref' = 'legacy:'
                        || (SELECT payment_ref FROM finance.processor_payment_state WHERE lot_id = v_lot LIMIT 1))
               AND finance.external_refund_booking_key(v_lot_row.processor,
                   coalesce(v_insert ->> 'refund_ref', v_update ->> 'refund_ref'), finance.hexbytes(v_entry -> 'entry_id'))
               IS DISTINCT FROM finance.hexbytes(v_entry -> 'business_key') THEN
                PERFORM finance.eq_fail('HB8', 'the review row is the booked refund''s own: the entry''s booking key names another refund');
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
               OR v_lot IS DISTINCT FROM v_review.lot_id OR v_payer IS DISTINCT FROM v_review.payer_account_id
               OR v_review.reason <> 'external_refund_over_available' THEN
                PERFORM finance.eq_fail('HB5', 'a release moves one amount on the review''s own lot');
            END IF;
        ELSIF v_lines <> 0 THEN
            PERFORM finance.eq_fail('HB5', 'an empty release carries no lines');
        END IF;
        IF v_amount > v_covered THEN
            PERFORM finance.eq_fail('HB5', 'a release is no more than the resolution covers');
        END IF;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_row FROM finance.event_changes(p, 'funding_lot_refund_update') c;
        IF v_review.reason = 'dispute_correction_unbooked' THEN
            -- A correction review holds nothing back: it leaves the owed amount alone.
            IF v_count <> 0 THEN
                PERFORM finance.eq_fail('HB6', 'a correction review''s resolution owes nothing');
            END IF;
        ELSE
            SELECT held_back_owed_micro_dollars INTO v_owed FROM finance.funding_lot WHERE lot_id = v_review.lot_id;
            v_new := v_owed - (v_covered - v_amount);
            IF v_count <> 1 OR finance.rowbytes(v_row ->> 'lot_id') IS DISTINCT FROM v_review.lot_id
               OR v_row ? 'refunded_micro_dollars' OR v_new < 0
               OR (v_row ->> 'held_back_owed_micro_dollars')::bigint IS DISTINCT FROM v_new THEN
                PERFORM finance.eq_fail('HB6', format('the owed amount falls by what the resolution covers beyond the release (owed %s covers %s released %s)',
                    v_owed, v_covered, v_amount));
            END IF;
        END IF;
        SELECT count(*), (array_agg(c -> 'row'))[1] INTO v_count, v_resolution
          FROM finance.event_changes(p, 'account_review_resolution_insert') c;
        IF v_count <> 1
           OR v_resolution ->> 'processor' IS DISTINCT FROM v_review.processor
           OR v_resolution ->> 'refund_ref' IS DISTINCT FROM v_review.refund_ref
           OR v_resolution ->> 'actor_kind' IS DISTINCT FROM 'operator'
           OR v_resolution ->> 'reason' IS DISTINCT FROM 'operator_decision'
           OR coalesce(v_resolution ->> 'dispute_ref', '') <> ''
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

    -- HB11: a dispute loss settles, and its correction reopens, external-refund reviews of the
    -- dispute's own lot, each with one resolution row of the system for exactly that amount.
    -- HB12: only a correction raises a `dispute_correction_unbooked` review, by no more than the
    -- cash it books as a recovered loss.
    IF v_kind IN ('dispute_closed', 'dispute_corrected') THEN
        SELECT finance.rowbytes(c -> 'row' ->> 'lot_id') INTO v_lot
          FROM finance.event_changes(p, 'funding_lot_dispute_update') c LIMIT 1;
        SELECT * INTO v_lot_row FROM finance.funding_lot WHERE lot_id = v_lot;
        SELECT split_part(x ->> 'external_ref', '|', 2) INTO v_dispute
          FROM jsonb_array_elements(coalesce(p -> 'entries', '[]'::jsonb)) x
         WHERE x ->> 'kind' IN ('dispute_lost', 'dispute_correction', 'dispute_recovery') LIMIT 1;
        FOR v_row IN SELECT c -> 'row' FROM finance.event_changes(p, 'account_review_update') c LOOP
            SELECT * INTO v_review FROM finance.account_review
             WHERE processor = v_row ->> 'processor' AND refund_ref = v_row ->> 'refund_ref';
            IF NOT FOUND OR v_review.lot_id IS DISTINCT FROM v_lot THEN
                PERFORM finance.eq_fail('HB11', 'a dispute moves only reviews of its own lot');
            END IF;
            IF v_review.reason = 'dispute_correction_unbooked' THEN
                v_delta := (v_row ->> 'shortfall_micro_dollars')::bigint - v_review.shortfall_micro_dollars;
                IF v_kind <> 'dispute_corrected' OR v_delta IS NULL OR v_delta <= 0
                   OR v_row ? 'resolved_micro_dollars' OR v_row ->> 'status' IS DISTINCT FROM 'open'
                   OR NOT (v_row ? 'resolved_at_ms') OR jsonb_typeof(v_row -> 'resolved_at_ms') <> 'null' THEN
                    PERFORM finance.eq_fail('HB12', 'a correction raises its unbooked review and opens it');
                END IF;
                v_unbooked := v_unbooked + v_delta;
                CONTINUE;
            END IF;
            IF v_row ? 'shortfall_micro_dollars' THEN
                -- Held-back credit a correction gives back that no settlement of its dispute stood for.
                v_delta := (v_row ->> 'shortfall_micro_dollars')::bigint - v_review.shortfall_micro_dollars;
                IF v_kind <> 'dispute_corrected' OR v_review.refund_ref IS DISTINCT FROM v_dispute || ':held_back'
                   OR v_delta IS NULL OR v_delta <= 0 OR v_row ? 'resolved_micro_dollars'
                   OR v_row ->> 'status' IS DISTINCT FROM 'open' THEN
                    PERFORM finance.eq_fail('HB12', 'only a correction raises its own held-back review');
                END IF;
                CONTINUE;
            END IF;
            v_resolved := (v_row ->> 'resolved_micro_dollars')::bigint;
            v_status := v_row ->> 'status';
            v_delta := CASE WHEN v_kind = 'dispute_closed' THEN v_resolved - v_review.resolved_micro_dollars
                            ELSE v_review.resolved_micro_dollars - v_resolved END;
            IF v_row ? 'shortfall_micro_dollars' OR v_delta IS NULL OR v_delta <= 0 OR v_status IS NULL
               OR v_resolved < 0 OR v_resolved > v_review.shortfall_micro_dollars
               OR (v_status = 'resolved') <> (v_resolved = v_review.shortfall_micro_dollars)
               OR (v_status = 'resolved') <> (jsonb_typeof(v_row -> 'resolved_at_ms') = 'number')
               OR (v_kind = 'dispute_corrected'
                   AND v_delta > finance.review_settled_by(v_review.processor, v_review.refund_ref, v_dispute)) THEN
                PERFORM finance.eq_fail('HB11', format('a dispute settles part of a review, or reopens only what it settled there (%s of %s, resolved %s)',
                    v_delta, v_review.shortfall_micro_dollars, v_review.resolved_micro_dollars));
            END IF;
            IF NOT EXISTS (SELECT 1 FROM finance.event_changes(p, 'account_review_resolution_insert') c
                            WHERE c -> 'row' ->> 'processor' = v_review.processor
                              AND c -> 'row' ->> 'refund_ref' = v_review.refund_ref
                              AND c -> 'row' ->> 'actor_kind' = 'system'
                              AND c -> 'row' ->> 'reason' = CASE WHEN v_kind = 'dispute_closed'
                                                                 THEN 'dispute_lost' ELSE 'dispute_corrected' END
                              AND c -> 'row' ->> 'dispute_ref' = v_dispute
                              AND (c -> 'row' ->> 'covered_micro_dollars')::bigint = v_delta
                              AND (c -> 'row' ->> 'released_micro_dollars')::bigint = 0) THEN
                PERFORM finance.eq_fail('HB11', 'a review a dispute moves carries the system''s resolution row for that amount');
            END IF;
            v_system := v_system + 1;
        END LOOP;
        IF (SELECT count(*) FROM finance.event_changes(p, 'account_review_resolution_insert')) <> v_system THEN
            PERFORM finance.eq_fail('HB11', 'one resolution row of the system per review a dispute moves');
        END IF;
        FOR v_insert IN SELECT c -> 'row' FROM finance.event_changes(p, 'account_review_insert') c LOOP
            IF v_kind <> 'dispute_corrected'
               OR finance.rowbytes(v_insert ->> 'lot_id') IS DISTINCT FROM v_lot
               OR finance.rowbytes(v_insert ->> 'payer_account_id') IS DISTINCT FROM v_lot_row.payer_account_id
               OR NOT ((v_insert ->> 'reason' = 'dispute_correction_unbooked' AND v_insert ->> 'refund_ref' = v_dispute)
                       OR (v_insert ->> 'reason' = 'external_refund_over_available'
                           AND v_insert ->> 'refund_ref' = v_dispute || ':held_back')) THEN
                PERFORM finance.eq_fail('HB12', 'only a correction raises a review, its unbooked or held-back one on its own lot');
            END IF;
            IF v_insert ->> 'reason' = 'dispute_correction_unbooked' THEN
                v_unbooked := v_unbooked + (v_insert ->> 'shortfall_micro_dollars')::bigint;
            END IF;
        END LOOP;
        IF v_unbooked > 0 THEN
            SELECT -coalesce(sum(e.amount) FILTER (WHERE e.code = 5500), 0) INTO v_recovered
              FROM finance.event_lines(p) e WHERE e.entry_kind = 'dispute_recovery';
            IF v_unbooked > v_recovered THEN
                PERFORM finance.eq_fail('HB12', format('an unbooked review (%s) is no more than the recovered loss (%s)',
                    v_unbooked, v_recovered));
            END IF;
        END IF;
    END IF;

    IF v_kind IN ('held_back_backfilled', 'held_back_owed_backfilled')
       AND NOT EXISTS (SELECT 1 FROM finance.authority_mark m
                        WHERE m.txid = txid_current() AND m.authority IN ('upgrade_0077', 'legacy_refund')) THEN
        PERFORM finance.eq_fail('HB10', 'a hold-back backfill runs only inside the upgrade or for an older build''s refund');
    END IF;
    IF v_kind = 'held_back_reviews_repaired'
       AND NOT EXISTS (SELECT 1 FROM finance.authority_mark m
                        WHERE m.txid = txid_current() AND m.authority IN ('upgrade_0080', 'legacy_dispute')) THEN
        PERFORM finance.eq_fail('HB10', 'a review repair runs only inside the upgrade or for an older build''s dispute');
    END IF;
END $$;

-- An absorbed refund an older build posted (no owed amount, no review row) is completed in the same
-- transaction: the lot's owed amount and the payment's `legacy:<payment>` review row rise by the
-- absorbed cash, in a `held_back_owed_backfilled` event, so the hold-back and HB13 hold for it too.
CREATE FUNCTION finance.legacy_refund_backfill(p_cause bytea, p_event jsonb, p_lines jsonb) RETURNS void
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_short bigint;
    v_state finance.processor_payment_state%ROWTYPE;
    v_lot finance.funding_lot%ROWTYPE;
    v_review finance.account_review%ROWTYPE;
    v_exists boolean;
    v_ref text;
    v_lot_hex text;
    v_review_change jsonb;
BEGIN
    IF p_event ->> 'event_kind' IS DISTINCT FROM 'external_refund_applied'
       OR EXISTS (SELECT 1 FROM finance.event_changes(p_event, 'account_review_insert'))
       OR EXISTS (SELECT 1 FROM finance.event_changes(p_event, 'account_review_update'))
       OR EXISTS (SELECT 1 FROM finance.event_changes(p_event, 'funding_lot_refund_update') c
                   WHERE c -> 'row' ? 'held_back_owed_micro_dollars') THEN
        RETURN;
    END IF;
    SELECT coalesce(sum(l.amount), 0)::bigint INTO v_short
      FROM jsonb_to_recordset(p_lines) AS l(entry_kind text, code integer, amount bigint)
     WHERE l.entry_kind = 'external_refund' AND l.code = 4190;
    IF v_short <= 0 THEN
        RETURN;
    END IF;
    SELECT s.* INTO v_state FROM finance.processor_payment_state s
     WHERE s.processor || '|' || s.payment_ref =
           (SELECT x ->> 'external_ref' FROM jsonb_array_elements(p_event -> 'entries') x
             WHERE x ->> 'kind' = 'external_refund' LIMIT 1);
    -- The refund's flow holds the lot and its review rows (finance.lock_flow_dispute).
    SELECT * INTO v_lot FROM finance.funding_lot WHERE lot_id = v_state.lot_id;
    v_ref := 'legacy:' || v_state.payment_ref;
    SELECT * INTO v_review FROM finance.account_review WHERE processor = v_lot.processor AND refund_ref = v_ref;
    v_exists := FOUND;
    v_lot_hex := encode(v_lot.lot_id, 'hex');
    PERFORM finance.note_locks('funding_lot', ARRAY[v_lot_hex]);
    IF v_exists THEN
        PERFORM finance.note_locks('account_review', ARRAY[v_review.processor || '|' || v_review.refund_ref]);
        v_review_change := jsonb_build_object('kind', 'account_review_update', 'expected_revision', v_review.revision,
            'row', jsonb_build_object('processor', v_review.processor, 'refund_ref', v_review.refund_ref,
                'shortfall_micro_dollars', v_review.shortfall_micro_dollars + v_short,
                'status', 'open', 'resolved_at_ms', NULL));
    ELSE
        v_review_change := jsonb_build_object('kind', 'account_review_insert', 'row', jsonb_build_object(
            'processor', v_lot.processor, 'refund_ref', v_ref,
            'payer_account_id', '\x' || encode(v_lot.payer_account_id, 'hex'), 'lot_id', '\x' || v_lot_hex,
            'reason', 'external_refund_over_available', 'shortfall_micro_dollars', v_short,
            'raised_at_ms', finance.now_ms()));
    END IF;
    INSERT INTO finance.authority_mark (txid, authority) VALUES (txid_current(), 'legacy_refund');
    PERFORM finance.commit_event(jsonb_build_object(
        'event_id', encode(substr(sha256(convert_to('df.held_back.legacy.event', 'UTF8') || p_cause), 1, 16), 'hex'),
        'event_kind', 'held_back_owed_backfilled', 'payload_schema', 1, 'entries', '[]'::jsonb,
        'changes', jsonb_build_array(
            jsonb_build_object('kind', 'funding_lot_refund_update', 'expected_revision', v_lot.revision,
                'row', jsonb_build_object('lot_id', '\x' || v_lot_hex,
                    'held_back_owed_micro_dollars', v_lot.held_back_owed_micro_dollars + v_short)),
            v_review_change)));
    DELETE FROM finance.authority_mark WHERE txid = txid_current() AND authority = 'legacy_refund';
END $$;

-- HB13, after every posting (and after the hold-back sweep): for each lot the event touched through
-- its held-back key, its owed amount or a review row, the open part of the lot's external-refund
-- reviews equals its held-back credit plus what it still owes.
CREATE FUNCTION finance.check_hold_back_balance(p_event jsonb, p_lines jsonb) RETURNS void
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    r record;
BEGIN
    FOR r IN
        WITH touched AS (
            SELECT finance.hexbytes(l.lot) AS lot
              FROM jsonb_to_recordset(p_lines) AS l(code integer, lot jsonb) WHERE l.code = 2160
            UNION SELECT finance.rowbytes(c -> 'row' ->> 'lot_id')
              FROM finance.event_changes(p_event, 'funding_lot_refund_update') c
            UNION SELECT finance.rowbytes(c -> 'row' ->> 'lot_id')
              FROM finance.event_changes(p_event, 'account_review_insert') c
            UNION SELECT rv.lot_id FROM finance.event_changes(p_event, 'account_review_update') c
              JOIN finance.account_review rv ON rv.processor = c -> 'row' ->> 'processor'
                                            AND rv.refund_ref = c -> 'row' ->> 'refund_ref')
        SELECT l.lot_id, l.held_back_owed_micro_dollars AS owed,
               coalesce((SELECT b.natural_micro_dollars FROM finance.account_key k
                           JOIN finance.account_balance b ON b.key_id = k.key_id
                          WHERE k.lot_id = l.lot_id AND k.code = 2160), 0) AS held,
               coalesce((SELECT sum(rv.shortfall_micro_dollars - rv.resolved_micro_dollars)
                           FROM finance.account_review rv
                          WHERE rv.lot_id = l.lot_id AND rv.reason = 'external_refund_over_available'), 0) AS open
          FROM finance.funding_lot l WHERE l.lot_id IN (SELECT lot FROM touched)
    LOOP
        IF r.open <> r.held + r.owed THEN
            PERFORM finance.eq_fail('HB13', format('lot %s: open reviews %s must equal held-back %s plus owed %s',
                encode(r.lot_id, 'hex'), r.open, r.held, r.owed));
        END IF;
    END LOOP;
END $$;

DO $$ DECLARE body text; BEGIN
    body := pg_get_functiondef('finance.commit_event(jsonb)'::regprocedure);
    IF position('PERFORM finance.hold_back_sweep(v_event_id, v_event_kind, v_lines, v_now);' IN body) = 0 THEN
        RAISE EXCEPTION 'commit_event no longer calls the hold-back sweep the way 0077 left it';
    END IF;
    EXECUTE replace(body, 'PERFORM finance.hold_back_sweep(v_event_id, v_event_kind, v_lines, v_now);',
        'PERFORM finance.legacy_refund_backfill(v_event_id, p_event, v_lines); '
        || 'PERFORM finance.hold_back_sweep(v_event_id, v_event_kind, v_lines, v_now); '
        || 'PERFORM finance.repair_legacy_dispute(v_event_id, p_event, v_lines); '
        || 'PERFORM finance.check_hold_back_balance(p_event, v_lines);');
END $$;

-- The dispute lock flow (0077's, unchanged in its locks) also reads what the named dispute settled
-- on each review and its corrections have not reopened (`dispute_settlements`): the most a
-- correction of that dispute reopens there.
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
        'dispute_settlements', coalesce((SELECT jsonb_agg(jsonb_build_object('processor', rv.processor,
                    'refund_ref', rv.refund_ref,
                    'micro_dollars', finance.review_settled_by(rv.processor, rv.refund_ref, p_args ->> 'dispute_ref'))
                    ORDER BY rv.processor, rv.refund_ref)
                   FROM finance.account_review rv WHERE rv.lot_id = v_lot
                    AND finance.review_settled_by(rv.processor, rv.refund_ref, p_args ->> 'dispute_ref') > 0),
                   '[]'::jsonb),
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

-- The operator's resolution compares a replay's whole decision: refund, amounts, actor, case and
-- approver. Any difference is refused.
CREATE OR REPLACE FUNCTION finance.resolve_account_review(p_event jsonb) RETURNS jsonb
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
        IF v_existing.actor_kind IS DISTINCT FROM 'operator'
           OR v_existing.processor IS DISTINCT FROM v_row ->> 'processor'
           OR v_existing.refund_ref IS DISTINCT FROM v_row ->> 'refund_ref'
           OR v_existing.actor_id IS DISTINCT FROM finance.rowbytes(v_row ->> 'actor_id')
           OR v_existing.case_ref IS DISTINCT FROM v_row ->> 'case_ref'
           OR v_existing.approver_id IS DISTINCT FROM finance.rowbytes(v_row ->> 'approver_id')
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

REVOKE EXECUTE ON FUNCTION finance.external_refund_booking_key(text, text, bytea),
    finance.legacy_refund_backfill(bytea, jsonb, jsonb), finance.check_hold_back_balance(jsonb, jsonb),
    finance.review_settled_by(text, text, text), finance.review_moves(bytea, bytea, text, bigint, text),
    finance.repair_review_balance(bytea, bytea, text, text), finance.merge_legacy_reviews(bytea),
    finance.repair_legacy_dispute(bytea, jsonb, jsonb)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.external_refund_booking_key(text, text, bytea),
    finance.legacy_refund_backfill(bytea, jsonb, jsonb), finance.check_hold_back_balance(jsonb, jsonb),
    finance.review_settled_by(text, text, text), finance.review_moves(bytea, bytea, text, bigint, text),
    finance.repair_review_balance(bytea, bytea, text, text), finance.repair_legacy_dispute(bytea, jsonb, jsonb)
    TO df_finance_definer;
