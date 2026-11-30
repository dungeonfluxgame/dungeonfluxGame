-- A refund the processor already paid, observed by the ledger (16.14): debits the refunded amount
-- from the lot's available credit against the processor clearing account and records it on the
-- lot (`refunded_micro_dollars`). It never moves allocated or reserved credit.
INSERT INTO finance.event_kind (event_kind, carries_entries, journaled, allowed_changes, allowed_entries) VALUES
    ('external_refund_applied', true, true,
        '{funding_lot_refund_update,key_create}', '{external_refund}');
INSERT INTO finance.event_update_cols (event_kind, kind, cols) VALUES
    ('external_refund_applied', 'funding_lot_refund_update', '{refunded_micro_dollars}');
