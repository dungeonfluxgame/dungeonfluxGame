-- A dispute PayPal closed without a decision because a replacement case exists (outcome `NONE`) is
-- recorded as `replaced`: it keeps its hold until a case opened after it is recorded for the same
-- receipt, which then carries the hold and decides it, so the replaced case never holds for good.
ALTER TABLE hosted.checkout_dispute DROP CONSTRAINT IF EXISTS checkout_dispute_state_check;
ALTER TABLE hosted.checkout_dispute ADD CONSTRAINT checkout_dispute_state_check
    CHECK (state IN ('open', 'lost', 'released', 'replaced'));
