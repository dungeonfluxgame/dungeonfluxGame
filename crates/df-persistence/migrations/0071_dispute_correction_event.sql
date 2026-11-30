-- A dispute's outcome corrected after the loss was booked: the cash that comes back is booked by a
-- compensating `dispute_correction` entry against the loss's own dispute. What the loss took from
-- credit returns to the payer's available credit; what it found consumed returns to the
-- chargeback-loss expense. The lot's charged-back and extinguished totals fall by the same.
INSERT INTO finance.entry_kind (kind, stream_rule, anchor, external_ref_kind, actors, reversible)
    VALUES ('dispute_correction', 'payer', 'dispute', 'processor_dispute', '{system}', false);
INSERT INTO finance.entry_kind_rule (kind, code, side) VALUES
    ('dispute_correction', 1100, 1), ('dispute_correction', 2110, -1), ('dispute_correction', 5500, -1);
INSERT INTO finance.event_kind (event_kind, carries_entries, journaled, allowed_changes, allowed_entries) VALUES
    ('dispute_corrected', true, true, '{funding_lot_dispute_update,key_create}', '{dispute_correction}');
INSERT INTO finance.event_update_cols (event_kind, kind, cols) VALUES
    ('dispute_corrected', 'funding_lot_dispute_update',
        '{state,charged_back_micro_dollars,extinguished_micro_dollars}');
