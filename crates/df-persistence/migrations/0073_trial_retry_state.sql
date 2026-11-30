-- The state of an account's trial retries is durable, so it survives a restart and every replica
-- shows the same status: how many attempts have failed and when the next may start. The trial
-- worker records them; a grant (the claim) or a barred or closed account ends them.
ALTER TABLE account ADD COLUMN trial_failures integer NOT NULL DEFAULT 0;
ALTER TABLE account ADD COLUMN trial_retry_after_ms bigint;
