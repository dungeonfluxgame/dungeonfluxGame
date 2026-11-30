-- Recovery for every unsettled PayPal receipt, and a production fence the runtime role cannot undo.

-- PayPal said the order was voided: the receipt is final and leaves the recovery sweep for good.
-- Everything else stays sweepable: an approval seen (capture_started_at) is never cleared, so a
-- cancellation that raced an approval cannot hide the order from the sweep.
ALTER TABLE hosted.paypal_checkout ADD COLUMN IF NOT EXISTS closed boolean NOT NULL DEFAULT false;
CREATE INDEX IF NOT EXISTS paypal_checkout_unsettled
    ON hosted.paypal_checkout (last_swept_at NULLS FIRST, created_at)
    WHERE NOT paid AND NOT closed AND capture_marker IS NULL AND paypal_order_id IS NOT NULL;

-- Stripe receipts the processor told us were never paid: a session that expired. The recovery
-- sweep also rotates through unsettled receipts by when it last asked.
ALTER TABLE hosted.stripe_checkout ADD COLUMN IF NOT EXISTS expired boolean NOT NULL DEFAULT false;
ALTER TABLE hosted.stripe_checkout ADD COLUMN IF NOT EXISTS last_swept_at timestamptz;

-- A lot is test money when its ledger key says so, whichever processor it names (`development`,
-- or any key ending `_test` or `_sandbox`), or when the receipt of the payment it came from was
-- taken in test mode: an older build posted sandbox money under the live keys, and the receipt is
-- the record of the mode. A processor added later needs no change here.
CREATE OR REPLACE FUNCTION hosted.refuse_test_lot() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
    v_operation bytea := CASE WHEN NEW.payment_ref ~ '^[0-9a-f]{32}$'
                              THEN decode(NEW.payment_ref, 'hex') END;
    v_is_test boolean;
    v_known boolean;
BEGIN
    SELECT coalesce(bool_or(is_test_mode), false), count(*) > 0 INTO v_is_test, v_known FROM (
        SELECT is_test_mode FROM hosted.stripe_checkout WHERE operation_id = v_operation
        UNION ALL
        SELECT is_test_mode FROM hosted.paypal_checkout WHERE operation_id = v_operation) receipt;
    -- Production takes a payment only when its mode is on record. A live key with no receipt
    -- behind it is not known to be live (an older build posted sandbox money under the live keys),
    -- so it is refused there rather than admitted on trust.
    IF NEW.processor = 'development' OR NEW.processor ~ '_(test|sandbox)$' OR v_is_test
       OR (NEW.processor IN ('stripe', 'paypal') AND NOT v_known)
    THEN
        IF (SELECT is_production FROM hosted.ledger_environment WHERE only_row FOR SHARE) THEN
            RAISE EXCEPTION 'test money refused: this ledger is marked production'
                USING ERRCODE = 'DF001';
        END IF;
    END IF;
    RETURN NEW;
END
$$;
DROP TRIGGER IF EXISTS refuse_test_money ON finance.funding_lot;
CREATE TRIGGER refuse_test_money BEFORE INSERT ON finance.funding_lot
    FOR EACH ROW EXECUTE FUNCTION hosted.refuse_test_lot();

-- The mark is one way and changes only through `hosted.mark_ledger_production()`. The runtime role
-- holds table privileges on every hosted table, so the table itself refuses any write that is not
-- made by the table's owner (which is what the definer function runs as) and any step back from
-- production, and refuses deletion outright. The runtime role is not the owner, so it can neither
-- write the row nor disable the trigger.
CREATE OR REPLACE FUNCTION hosted.guard_ledger_environment() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'the ledger environment mark cannot be deleted' USING ERRCODE = 'DF002';
    END IF;
    IF current_user <> (SELECT pg_get_userbyid(relowner) FROM pg_class
                         WHERE oid = 'hosted.ledger_environment'::regclass) THEN
        RAISE EXCEPTION 'the ledger environment mark is written only by hosted.mark_ledger_production()'
            USING ERRCODE = 'DF002';
    END IF;
    IF TG_OP = 'UPDATE' AND OLD.is_production AND NOT NEW.is_production THEN
        RAISE EXCEPTION 'a production ledger cannot be marked otherwise' USING ERRCODE = 'DF002';
    END IF;
    RETURN NEW;
END
$$;
DROP TRIGGER IF EXISTS guard_ledger_environment ON hosted.ledger_environment;
CREATE TRIGGER guard_ledger_environment BEFORE INSERT OR UPDATE OR DELETE ON hosted.ledger_environment
    FOR EACH ROW EXECUTE FUNCTION hosted.guard_ledger_environment();

-- Marks the ledger production, and refuses (the whole call) when it holds test money. The mark is
-- written first: its row lock waits for every in-flight test write and refuses every later one.
CREATE OR REPLACE FUNCTION hosted.mark_ledger_production() RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
    INSERT INTO hosted.ledger_environment(only_row, is_production) VALUES (true, true)
        ON CONFLICT (only_row) DO UPDATE SET is_production = true;
    IF EXISTS (SELECT 1 FROM hosted.stripe_checkout WHERE is_test_mode)
       OR EXISTS (SELECT 1 FROM hosted.paypal_checkout WHERE is_test_mode)
       OR EXISTS (SELECT 1 FROM finance.funding_lot l
                   WHERE l.processor = 'development' OR l.processor ~ '_(test|sandbox)$'
                      OR (l.processor IN ('stripe', 'paypal')
                          AND (l.payment_ref !~ '^[0-9a-f]{32}$'
                               OR NOT EXISTS (SELECT 1 FROM hosted.stripe_checkout c
                                               WHERE c.operation_id = decode(CASE WHEN l.payment_ref ~ '^[0-9a-f]{32}$' THEN l.payment_ref END, 'hex'))
                                  AND NOT EXISTS (SELECT 1 FROM hosted.paypal_checkout c
                                                   WHERE c.operation_id = decode(CASE WHEN l.payment_ref ~ '^[0-9a-f]{32}$' THEN l.payment_ref END, 'hex')))))
       OR EXISTS (SELECT 1 FROM finance.funding_lot l
                   JOIN hosted.stripe_checkout c ON c.operation_id = decode(CASE WHEN l.payment_ref ~ '^[0-9a-f]{32}$' THEN l.payment_ref END, 'hex')
                  WHERE l.payment_ref ~ '^[0-9a-f]{32}$' AND c.is_test_mode)
       OR EXISTS (SELECT 1 FROM finance.funding_lot l
                   JOIN hosted.paypal_checkout c ON c.operation_id = decode(CASE WHEN l.payment_ref ~ '^[0-9a-f]{32}$' THEN l.payment_ref END, 'hex')
                  WHERE l.payment_ref ~ '^[0-9a-f]{32}$' AND c.is_test_mode) THEN
        RAISE EXCEPTION 'test money is in this ledger' USING ERRCODE = 'DF001';
    END IF;
END
$$;

-- Every processor's receipt table answers the same question the same way: what a customer is
-- shown. The status is computed by the table itself, so replaying and reporting a receipt reads
-- one column from whichever processors this build knows, configured or not.
ALTER TABLE hosted.stripe_checkout ADD COLUMN IF NOT EXISTS status text GENERATED ALWAYS AS (
    CASE WHEN paid AND on_hold THEN 'on_hold' WHEN paid THEN 'paid' WHEN taken_back THEN 'failed'
         WHEN expired THEN 'expired' ELSE 'pending' END) STORED;
ALTER TABLE hosted.paypal_checkout ADD COLUMN IF NOT EXISTS status text GENERATED ALWAYS AS (
    CASE WHEN paid AND on_hold THEN 'on_hold' WHEN paid THEN 'paid'
         WHEN capture_marker IS NOT NULL THEN 'failed' WHEN cancelled THEN 'cancelled'
         ELSE 'pending' END) STORED;

-- The development checkout's receipts, in the same shape and read the same way as a processor's:
-- one receipt per (account, request), its claim in hosted.checkout_provider, admitted against the
-- same per-account window. It is empty on any host that does not run the development profile.
CREATE TABLE IF NOT EXISTS hosted.development_receipt (
    operation_id bytea PRIMARY KEY CHECK (octet_length(operation_id) = 16),
    account_id bytea NOT NULL CHECK (octet_length(account_id) = 16),
    request_id bytea NOT NULL CHECK (octet_length(request_id) = 16),
    amount_cents integer NOT NULL CHECK (amount_cents > 0),
    is_test_mode boolean NOT NULL DEFAULT true,
    redirect_url text,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    paid boolean NOT NULL DEFAULT false,
    status text GENERATED ALWAYS AS (CASE WHEN paid THEN 'paid' ELSE 'pending' END) STORED,
    UNIQUE (account_id, request_id)
);

-- Whether the payment page this receipt issued can still be used. A receipt past its end (paid,
-- taken back, expired, voided) is never replayed to the browser: the customer starts again.
ALTER TABLE hosted.stripe_checkout ADD COLUMN IF NOT EXISTS replayable boolean GENERATED ALWAYS AS (
    NOT paid AND NOT taken_back AND NOT expired) STORED;
ALTER TABLE hosted.paypal_checkout ADD COLUMN IF NOT EXISTS replayable boolean GENERATED ALWAYS AS (
    NOT paid AND NOT closed AND capture_marker IS NULL) STORED;
ALTER TABLE hosted.development_receipt ADD COLUMN IF NOT EXISTS replayable boolean GENERATED ALWAYS AS (
    NOT paid) STORED;
