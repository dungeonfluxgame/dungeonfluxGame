-- Once the completion of an account's closure has begun (a campaign-side chunk committed, after
-- which its provider users are deleted), the account cannot be reopened, whatever time the login
-- that asks read before it waited for the account row. Set under the account row lock by every
-- completion chunk; reopening checks it under the same lock. Touches only account.
ALTER TABLE account ADD COLUMN closure_completion_started boolean NOT NULL DEFAULT false;
