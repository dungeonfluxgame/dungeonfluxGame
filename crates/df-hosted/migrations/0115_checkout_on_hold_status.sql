-- Terminal BalanceCapExceeded settlements flag `on_hold = true` with `paid = false` (and
-- `expired = true` on Stripe / `closed = true` on PayPal) so the receipt leaves `replayable`
-- without granting credit. Compute `status = 'on_hold'` whenever `on_hold` is true, before
-- `paid`, `expired`, `cancelled`, or `pending`.
ALTER TABLE hosted.stripe_checkout DROP COLUMN IF EXISTS status;
ALTER TABLE hosted.stripe_checkout ADD COLUMN status text GENERATED ALWAYS AS (
    CASE WHEN on_hold THEN 'on_hold'
         WHEN paid THEN 'paid'
         WHEN taken_back THEN 'failed'
         WHEN expired THEN 'expired'
         ELSE 'pending' END) STORED;

ALTER TABLE hosted.paypal_checkout DROP COLUMN IF EXISTS status;
ALTER TABLE hosted.paypal_checkout ADD COLUMN status text GENERATED ALWAYS AS (
    CASE WHEN on_hold THEN 'on_hold'
         WHEN paid THEN 'paid'
         WHEN capture_marker IS NOT NULL THEN 'failed'
         WHEN cancelled THEN 'cancelled'
         ELSE 'pending' END) STORED;
