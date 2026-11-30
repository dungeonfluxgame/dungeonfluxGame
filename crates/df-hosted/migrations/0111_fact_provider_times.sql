-- Provider time on every fact, so an older or replayed delivery never overwrites a newer outcome:
-- the provider's own update time orders a dispute's stages, and a refund's creation time against a
-- dispute's opening says whether a refund resolved that dispute (the same money) or not.
ALTER TABLE hosted.checkout_dispute ADD COLUMN IF NOT EXISTS provider_time text;
ALTER TABLE hosted.checkout_dispute ADD COLUMN IF NOT EXISTS opened_time text;
ALTER TABLE hosted.checkout_refund ADD COLUMN IF NOT EXISTS provider_time text;
