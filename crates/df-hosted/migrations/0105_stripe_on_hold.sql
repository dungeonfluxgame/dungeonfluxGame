-- True while a card dispute holds the purchased credit; cleared when the dispute closes.
ALTER TABLE hosted.stripe_checkout ADD COLUMN IF NOT EXISTS on_hold boolean NOT NULL DEFAULT false;
