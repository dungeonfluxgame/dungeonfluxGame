-- The payment intent a paid Stripe checkout settled under, so a later refund or dispute event
-- (which names the charge and its intent, not the checkout session) finds its receipt.
ALTER TABLE hosted.stripe_checkout ADD COLUMN IF NOT EXISTS payment_intent text;
-- Set once a refund or dispute wrote the purchase off; a replayed paid event must not reopen it.
ALTER TABLE hosted.stripe_checkout ADD COLUMN IF NOT EXISTS taken_back boolean NOT NULL DEFAULT false;
CREATE INDEX IF NOT EXISTS stripe_checkout_payment_intent
    ON hosted.stripe_checkout (payment_intent) WHERE payment_intent IS NOT NULL;
