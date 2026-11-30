-- The account page's own records: the customer's optional email choices. Transactional mail is always sent and has
-- no row. A row exists only once the customer has saved a choice; no row means the defaults the
-- account service shows. The row goes with the account when the account is deleted.
CREATE TABLE hosted.email_preference (
    account_id bytea PRIMARY KEY CHECK (octet_length(account_id) = 16)
        REFERENCES accounts.account (account_id) ON DELETE CASCADE,
    product_news boolean NOT NULL,
    session_reminders boolean NOT NULL,
    updated_at_ms bigint NOT NULL CHECK (updated_at_ms >= 0)
);

-- A customer's request for a copy of their data: at most one live job per account (the primary
-- key), so of two requests at once exactly one creates it. The copy itself is assembled when it is
-- downloaded, after the password is checked again, and is never stored; "prepared" means the
-- sections the account's own records supply were read successfully, and only then is the job ready.
CREATE TABLE hosted.data_export_request (
    account_id bytea PRIMARY KEY CHECK (octet_length(account_id) = 16)
        REFERENCES accounts.account (account_id) ON DELETE CASCADE,
    operation_id bytea NOT NULL CHECK (octet_length(operation_id) = 16),
    requested_at_ms bigint NOT NULL CHECK (requested_at_ms >= 0),
    prepared_at_ms bigint CHECK (prepared_at_ms >= requested_at_ms)
);

-- The email-choice operations already applied, with the choice each carried, so an older retry of
-- a save can never undo a newer choice: an operation applies once and a repeat only reports it.
CREATE TABLE hosted.email_preference_operation (
    account_id bytea NOT NULL CHECK (octet_length(account_id) = 16)
        REFERENCES accounts.account (account_id) ON DELETE CASCADE,
    operation_id bytea NOT NULL CHECK (octet_length(operation_id) = 16),
    product_news boolean NOT NULL,
    session_reminders boolean NOT NULL,
    applied_at_ms bigint NOT NULL CHECK (applied_at_ms >= 0),
    PRIMARY KEY (account_id, operation_id)
);

-- The durable record of a session that started: when, in which campaign and who sat at it. It is
-- written in the transaction that freezes the lobby and never changes, so removing a member from
-- the campaign later (which clears lobby rows) cannot change the play history.
CREATE TABLE hosted.session_start (
    session_id bytea PRIMARY KEY CHECK (octet_length(session_id) = 16),
    campaign_id bytea NOT NULL CHECK (octet_length(campaign_id) = 16),
    started_at_ms bigint NOT NULL CHECK (started_at_ms >= 0),
    players bytea[] NOT NULL CHECK (cardinality(players) >= 1)
);
CREATE INDEX session_start_players ON hosted.session_start USING gin (players);

-- Sessions that started before this record existed: the lobby rows frozen at their start.
INSERT INTO hosted.session_start (session_id, campaign_id, started_at_ms, players)
SELECT lm.session_id, lm.campaign_id, min(lm.frozen_at_ms),
       array_agg(DISTINCT m.account_id)
  FROM campaigns.lobby_member lm
  JOIN campaigns.campaign_member m ON m.member_id = lm.member_id
 WHERE lm.frozen_at_ms IS NOT NULL
 GROUP BY lm.session_id, lm.campaign_id
ON CONFLICT DO NOTHING;

-- The data actions (a request for a copy, a download of it) the account has taken, counted in the
-- quota's window. A request records its action in the transaction that inserts its job, so a job
-- never exists without its spend, and a refused request records neither.
CREATE TABLE hosted.data_action (
    action_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id bytea NOT NULL CHECK (octet_length(account_id) = 16)
        REFERENCES accounts.account (account_id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('request', 'download')),
    at_ms bigint NOT NULL CHECK (at_ms >= 0)
);
CREATE INDEX data_action_account ON hosted.data_action (account_id, at_ms);

-- The table-pace changes a host made, by operation id, so a retry of a change that was applied
-- (or superseded by a later one) never applies the old choice over a newer one. `seq` orders the
-- changes of a campaign; `started` is a change not yet marked applied.
CREATE TABLE hosted.pace_operation (
    seq bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    account_id bytea NOT NULL CHECK (octet_length(account_id) = 16)
        REFERENCES accounts.account (account_id) ON DELETE CASCADE,
    operation_id bytea NOT NULL CHECK (octet_length(operation_id) = 16),
    campaign_id bytea NOT NULL CHECK (octet_length(campaign_id) = 16),
    preset text NOT NULL CHECK (preset IN ('story', 'immersive', 'cinematic', 'custom')),
    custom_hourly_micro_dollars bigint CHECK (custom_hourly_micro_dollars > 0),
    state text NOT NULL CHECK (state IN ('started', 'applied')),
    at_ms bigint NOT NULL CHECK (at_ms >= 0),
    PRIMARY KEY (account_id, operation_id)
);
CREATE INDEX pace_operation_campaign ON hosted.pace_operation (campaign_id, seq);
