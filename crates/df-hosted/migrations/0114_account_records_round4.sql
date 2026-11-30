-- Export preparation backoff and operation-keyed downloads. Added after 0113 shipped, so databases
-- already at 0113 receive these columns too.

-- A preparation that fails waits longer each time, so a job that cannot be prepared never keeps
-- the others from being tried.
ALTER TABLE hosted.data_export_request
    ADD COLUMN prepare_failures integer NOT NULL DEFAULT 0 CHECK (prepare_failures >= 0),
    ADD COLUMN next_prepare_at_ms bigint NOT NULL DEFAULT 0 CHECK (next_prepare_at_ms >= 0);

-- A download is reserved under the operation id of its request; a repeat of that id is served
-- again (at most a few times) without spending another slot.
ALTER TABLE hosted.data_action
    ADD COLUMN operation_id bytea CHECK (operation_id IS NULL OR octet_length(operation_id) = 16),
    ADD COLUMN replays integer NOT NULL DEFAULT 0 CHECK (replays >= 0),
    -- Set once the copy was delivered; a reservation not confirmed within the build deadline is
    -- given back by the next admission.
    ADD COLUMN confirmed_at_ms bigint CHECK (confirmed_at_ms >= 0),
    ADD CONSTRAINT data_action_operation_only_downloads
        CHECK (kind = 'download' OR operation_id IS NULL);
CREATE UNIQUE INDEX data_action_operation ON hosted.data_action (account_id, operation_id)
    WHERE operation_id IS NOT NULL;

-- Table-pace operations are recorded as campaign operation receipts now (migration 0082 of the
-- campaign store), so the separate table is gone.
DROP TABLE IF EXISTS hosted.pace_operation;
