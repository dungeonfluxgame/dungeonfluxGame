-- The generation sequence of migration 72 started at 1 on a database that had already applied
-- migration 67, whose claims carry generations from its column default. Move the sequence above
-- every generation that exists, so a takeover or a fresh claim can never repeat one a delayed
-- completion still holds. Touches only identity_deletion_claim's sequence.
SELECT setval('accounts.identity_claim_generation',
              GREATEST((SELECT coalesce(max(generation), 0) FROM identity_deletion_claim),
                       (SELECT last_value FROM identity_claim_generation)) + 1,
              false);
