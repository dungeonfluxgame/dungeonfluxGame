-- One row marks a ledger as production. A production host records it after checking the ledger
-- holds no test-mode money; from then on no process posts test, sandbox or development money to it.
CREATE TABLE IF NOT EXISTS hosted.ledger_environment (
    only_row boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    is_production boolean NOT NULL
);

-- The ledger role reads the mark under the fence lock before it posts test money. A role that cannot
-- read it would see the failure as production and refuse every posting, so it is granted here when
-- the role exists (the ledger roles may be created afterwards, as for the trial claim).
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance') THEN
        GRANT USAGE ON SCHEMA hosted TO df_finance;
        GRANT SELECT ON hosted.ledger_environment TO df_finance;
    END IF;
END $$;

-- Refunds and disputes Stripe delivered before the purchase they concern was linked to its payment
-- intent (webhooks may arrive out of order). They are kept until that purchase lands, then applied.
CREATE TABLE IF NOT EXISTS hosted.stripe_reversal (
    event_id text PRIMARY KEY CHECK (octet_length(event_id) BETWEEN 1 AND 255),
    payment_intent text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('refunded', 'dispute_created', 'dispute_closed')),
    object text NOT NULL,
    received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    applied boolean NOT NULL DEFAULT false
);
CREATE INDEX IF NOT EXISTS stripe_reversal_pending
    ON hosted.stripe_reversal (payment_intent, received_at) WHERE NOT applied;

-- When the recovery sweep last tried an approved PayPal order, so old stuck orders rotate.
ALTER TABLE hosted.paypal_checkout ADD COLUMN IF NOT EXISTS last_swept_at timestamptz;
