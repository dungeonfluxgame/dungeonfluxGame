-- One durable settlement boundary per receipt. Every refund and dispute of either processor is
-- recorded as a fact keyed by the processor's own id (so a replay, a reordering or a race lands on
-- the same state), and the ledger is reconciled to those facts under the receipt row lock.

-- The cross-processor claim row also counts a receipt toward the account's creation window, so
-- admission needs no knowledge of which processors exist. Receipts older than the claim rows are
-- backfilled with their own creation time.
ALTER TABLE hosted.checkout_provider
    ADD COLUMN IF NOT EXISTS created_at timestamptz NOT NULL DEFAULT clock_timestamp();
ALTER TABLE hosted.checkout_provider DROP CONSTRAINT IF EXISTS checkout_provider_provider_check;
INSERT INTO hosted.checkout_provider(account_id, request_id, provider, amount_cents, created_at)
    SELECT account_id, request_id, 'stripe', amount_cents, created_at FROM hosted.stripe_checkout
    ON CONFLICT (account_id, request_id) DO NOTHING;
INSERT INTO hosted.checkout_provider(account_id, request_id, provider, amount_cents, created_at)
    SELECT account_id, request_id, 'paypal', amount_cents, created_at FROM hosted.paypal_checkout
    ON CONFLICT (account_id, request_id) DO NOTHING;
CREATE INDEX IF NOT EXISTS checkout_provider_window
    ON hosted.checkout_provider (account_id, created_at);

-- A dispute of one receipt. `state` moves from open to lost or released once and never back; a
-- close delivered before its open is stored final (`opened` false) and the late open changes
-- nothing. `released` covers every closure that leaves the money with the seller.
CREATE TABLE IF NOT EXISTS hosted.checkout_dispute (
    processor text NOT NULL CHECK (octet_length(processor) BETWEEN 1 AND 32),
    dispute_id text NOT NULL CHECK (octet_length(dispute_id) BETWEEN 1 AND 255),
    operation_id bytea NOT NULL CHECK (octet_length(operation_id) = 16),
    amount_cents bigint NOT NULL CHECK (amount_cents >= 0),
    state text NOT NULL CHECK (state IN ('open', 'lost', 'released')),
    opened boolean NOT NULL,
    PRIMARY KEY (processor, dispute_id)
);
CREATE INDEX IF NOT EXISTS checkout_dispute_receipt ON hosted.checkout_dispute (operation_id);

-- A refund of one receipt. Stripe reports the charge's cumulative total (one row, raised only);
-- PayPal reports each refund (one row per refund id), so the receipt's total is the sum.
CREATE TABLE IF NOT EXISTS hosted.checkout_refund (
    processor text NOT NULL CHECK (octet_length(processor) BETWEEN 1 AND 32),
    refund_id text NOT NULL CHECK (octet_length(refund_id) BETWEEN 1 AND 255),
    operation_id bytea NOT NULL CHECK (octet_length(operation_id) = 16),
    amount_cents bigint NOT NULL CHECK (amount_cents >= 0),
    PRIMARY KEY (processor, refund_id)
);
CREATE INDEX IF NOT EXISTS checkout_refund_receipt ON hosted.checkout_refund (operation_id);

-- Refunds and disputes an earlier build held in hosted.stripe_reversal (delivered before their
-- purchase was linked to its payment intent) are kept, not dropped: the receipt drains them into
-- facts when its purchase links (`drain_pending_reversals`). New events never wait there.

-- Holds, losses and write-offs an earlier build recorded only in the ledger become facts of their
-- receipts, so the fact set is complete and a later event cannot undo them. A ledger dispute is a
-- processor dispute unless it is a refund write-off (`refund-<payment>:<n>`), which is a refund.
INSERT INTO hosted.checkout_dispute(processor, dispute_id, operation_id, amount_cents, state, opened)
    SELECT CASE WHEN l.processor LIKE 'stripe%' THEN 'stripe' ELSE 'paypal' END,
           d.dispute_ref, decode(l.payment_ref, 'hex'), (d.disputed_micro_dollars / 10000),
           CASE d.status WHEN 'open' THEN 'open' WHEN 'lost' THEN 'lost' ELSE 'released' END, true
      FROM finance.dispute d JOIN finance.funding_lot l ON l.lot_id = d.lot_id
     WHERE l.processor IN ('stripe', 'stripe_test', 'paypal', 'paypal_sandbox')
       AND d.dispute_ref NOT LIKE 'refund-%' AND d.dispute_ref NOT LIKE 'refund:%'
       AND d.dispute_ref NOT LIKE 'hold:%' AND d.dispute_ref NOT LIKE 'loss:%'
       AND l.payment_ref ~ '^[0-9a-f]{32}$'
       AND (EXISTS (SELECT 1 FROM hosted.stripe_checkout c WHERE c.operation_id = decode(l.payment_ref, 'hex'))
         OR EXISTS (SELECT 1 FROM hosted.paypal_checkout c WHERE c.operation_id = decode(l.payment_ref, 'hex')))
    ON CONFLICT (processor, dispute_id) DO NOTHING;
INSERT INTO hosted.checkout_refund(processor, refund_id, operation_id, amount_cents)
    SELECT CASE WHEN l.processor LIKE 'stripe%' THEN 'stripe' ELSE 'paypal' END,
           'ledger:' || d.dispute_ref, decode(l.payment_ref, 'hex'), (d.disputed_micro_dollars / 10000)
      FROM finance.dispute d JOIN finance.funding_lot l ON l.lot_id = d.lot_id
     WHERE l.processor IN ('stripe', 'stripe_test', 'paypal', 'paypal_sandbox')
       AND d.dispute_ref LIKE 'refund-%' AND d.status = 'lost'
       AND l.payment_ref ~ '^[0-9a-f]{32}$'
       AND (EXISTS (SELECT 1 FROM hosted.stripe_checkout c WHERE c.operation_id = decode(l.payment_ref, 'hex'))
         OR EXISTS (SELECT 1 FROM hosted.paypal_checkout c WHERE c.operation_id = decode(l.payment_ref, 'hex')))
    ON CONFLICT (processor, refund_id) DO NOTHING;

ALTER TABLE hosted.paypal_checkout ADD COLUMN IF NOT EXISTS on_hold boolean NOT NULL DEFAULT false;
ALTER TABLE hosted.paypal_event DROP CONSTRAINT IF EXISTS paypal_event_event_kind_check;

-- The production fence lives in the database, where an older binary, a second process or a direct
-- posting cannot go around it. The mark row always exists; a test-mode receipt or ledger posting
-- takes it FOR SHARE in its own transaction, and marking a ledger production updates it first, so
-- the mark waits for every in-flight test write and every later one is refused.
INSERT INTO hosted.ledger_environment(only_row, is_production) VALUES (true, false)
    ON CONFLICT (only_row) DO NOTHING;

CREATE OR REPLACE FUNCTION hosted.refuse_test_money() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
    IF (SELECT is_production FROM hosted.ledger_environment WHERE only_row FOR SHARE) THEN
        RAISE EXCEPTION 'test money refused: this ledger is marked production'
            USING ERRCODE = 'DF001';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS refuse_test_money ON hosted.stripe_checkout;
CREATE TRIGGER refuse_test_money BEFORE INSERT ON hosted.stripe_checkout
    FOR EACH ROW WHEN (NEW.is_test_mode) EXECUTE FUNCTION hosted.refuse_test_money();
DROP TRIGGER IF EXISTS refuse_test_money ON hosted.paypal_checkout;
CREATE TRIGGER refuse_test_money BEFORE INSERT ON hosted.paypal_checkout
    FOR EACH ROW WHEN (NEW.is_test_mode) EXECUTE FUNCTION hosted.refuse_test_money();
DROP TRIGGER IF EXISTS refuse_test_money ON finance.funding_lot;
CREATE TRIGGER refuse_test_money BEFORE INSERT ON finance.funding_lot
    FOR EACH ROW WHEN (NEW.processor IN ('development', 'stripe_test', 'paypal_sandbox'))
    EXECUTE FUNCTION hosted.refuse_test_money();

-- The ledger role reads the mark; granted again here because a database that already recorded
-- 0104 never reruns it, and the ledger roles may be created afterwards.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance') THEN
        GRANT USAGE ON SCHEMA hosted TO df_finance;
        GRANT SELECT ON hosted.ledger_environment TO df_finance;
    END IF;
END $$;
