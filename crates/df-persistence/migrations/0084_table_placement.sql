-- The durable directory of which table runs where (planning/hosted-placement.md 1.3, 1.4, 2.4, 2.5,
-- slice D0; planning/placement-slices/D0-directory.md). One row per hosted placement, the queue,
-- the per-session funding command list, the Start decisions, the host-side owner fence and the
-- placer takeover. Schema `df_runtime`, forced row security, no table privilege to any login: the
-- portal reaches all of it through the `table_*` definer functions, which are granted to the
-- NOLOGIN role `df_table_placer` and to nobody else. Applied after 0083 (hosted list order).
--
-- Names that are not in the design document are listed in the design note under "Added by D0".

-- The role. A superuser migrator creates it; a production migrator cannot, so the administrator's
-- bootstrap (deploy/db/create-roles.sh) does and the grants below find it.
DO $$
BEGIN
    IF (SELECT rolsuper FROM pg_roles WHERE rolname = current_user)
       AND NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_table_placer') THEN
        CREATE ROLE df_table_placer NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION
            NOBYPASSRLS;
    END IF;
END $$;

-- One holder of the placement loop at a time. The epoch rises at every takeover; every `table_*`
-- function that changes state takes the caller's epoch and raises DF010 for any other.
CREATE TABLE df_runtime.table_placer_lease (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    holder text NOT NULL CHECK (char_length(holder) BETWEEN 1 AND 64),
    epoch bigint NOT NULL CHECK (epoch >= 0),
    lease_until timestamptz NOT NULL
);

-- Campaigns the hosted placement owns (1.4). `erased_generation` is raised by the retention flow;
-- a campaign with one is refused at the queue (and so after a restore too).
CREATE TABLE df_runtime.table_campaigns (
    tenant_id bytea NOT NULL CHECK (octet_length(tenant_id) = 16),
    campaign_id bytea NOT NULL CHECK (octet_length(campaign_id) = 16),
    erased_generation bigint NOT NULL DEFAULT 0 CHECK (erased_generation >= 0),
    hosted_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, campaign_id)
);

-- Positive evidence, per table machine, that the legacy runner is not installed there and that no
-- legacy owner was live when it was recorded (finding 11). Written only by `table_cutover_record`.
CREATE TABLE df_runtime.table_cutover (
    machine text PRIMARY KEY CHECK (char_length(machine) BETWEEN 1 AND 64),
    recorded_at timestamptz NOT NULL,
    evidence text NOT NULL CHECK (char_length(evidence) BETWEEN 1 AND 256)
);

CREATE TABLE df_runtime.table_host_placements (
    placement_id bytea PRIMARY KEY REFERENCES df_runtime.placements,
    tenant_id bytea NOT NULL CHECK (octet_length(tenant_id) = 16),
    campaign_id bytea NOT NULL CHECK (octet_length(campaign_id) = 16),
    session_id bytea NOT NULL CHECK (octet_length(session_id) = 16),
    account_id bytea NOT NULL CHECK (octet_length(account_id) = 16),
    worker_id bytea NOT NULL REFERENCES df_runtime.workers,
    slot integer NOT NULL CHECK (slot >= 0),
    port integer NOT NULL CHECK (port BETWEEN 1 AND 65535),
    control_port integer NOT NULL CHECK (control_port BETWEEN 1 AND 65535),
    generation bigint NOT NULL CHECK (generation >= 1),
    placer_epoch bigint NOT NULL CHECK (placer_epoch >= 1),
    revision text NOT NULL CHECK (char_length(revision) BETWEEN 1 AND 64),
    desired_process text NOT NULL DEFAULT 'run' CHECK (desired_process IN ('run', 'stop')),
    desired_seq bigint NOT NULL DEFAULT 1 CHECK (desired_seq >= 1),
    state text NOT NULL DEFAULT 'placing' CHECK (state IN ('placing', 'routing', 'ready',
        'draining', 'releasing', 'released')),
    intent text NOT NULL DEFAULT 'none' CHECK (intent IN ('none', 'idle', 'restart', 'end',
        'abandon', 'cancel')),
    intent_id bytea CHECK (octet_length(intent_id) = 16),
    restart_pending boolean NOT NULL DEFAULT false,
    root_id text NOT NULL CHECK (char_length(root_id) BETWEEN 1 AND 32),
    invocation_id text CHECK (char_length(invocation_id) BETWEEN 1 AND 64),
    requested_at timestamptz NOT NULL,
    ready_at timestamptz,
    released_at timestamptz,
    release_cause text CHECK (release_cause IN ('clean', 'lease_expired', 'restart_forced',
        'capacity_full', 'cancelled', 'program_missing', 'not_production', 'spawn_failed',
        'seed_failed', 'descriptor_rejected', 'provider_key_missing', 'no_engine', 'no_adventure',
        'pack_invalid', 'store_fault', 'fence_lost', 'store_locked', 'bind_failed',
        'store_unavailable', 'start_deadline', 'exited_early', 'route_unconfirmed',
        'query_failed', 'unknown')),
    ended_outcome text CHECK (ended_outcome IN ('idle', 'restart', 'end', 'cancel')),
    claimed_recovery_epoch bigint CHECK (claimed_recovery_epoch >= 1),
    claimed_claim_seq bigint CHECK (claimed_claim_seq >= 1),
    last_heartbeat_at timestamptz,
    last_observed_at timestamptz,
    UNIQUE (session_id, generation),
    CHECK ((intent = 'none') = (intent_id IS NULL)),
    CHECK ((state = 'released') = (released_at IS NOT NULL)),
    CHECK ((state = 'released') = (release_cause IS NOT NULL)),
    CHECK ((claimed_recovery_epoch IS NULL) = (claimed_claim_seq IS NULL))
);
-- One placed table per worker slot, per campaign and per host account (owner Q3, Q6, 1.3).
CREATE UNIQUE INDEX table_host_placements_one_slot
    ON df_runtime.table_host_placements (worker_id, slot) WHERE state <> 'released';
CREATE UNIQUE INDEX table_host_placements_one_campaign
    ON df_runtime.table_host_placements (campaign_id) WHERE state <> 'released';
CREATE UNIQUE INDEX table_host_placements_one_account
    ON df_runtime.table_host_placements (account_id) WHERE state <> 'released';
CREATE INDEX table_host_placements_live ON df_runtime.table_host_placements (state)
    WHERE state <> 'released';
CREATE INDEX table_host_placements_unclean ON df_runtime.table_host_placements
    (session_id, released_at) WHERE release_cause <> 'clean';

-- Per session, so a sleeping or never-ready session has them.
CREATE TABLE df_runtime.table_session_presence (
    session_id bytea PRIMARY KEY CHECK (octet_length(session_id) = 16),
    last_phone_seen_at timestamptz,
    opened_at timestamptz NOT NULL
);

CREATE TABLE df_runtime.table_session_links (
    session_id bytea PRIMARY KEY CHECK (octet_length(session_id) = 16),
    link_generation bigint NOT NULL DEFAULT 1 CHECK (link_generation >= 1),
    join_epoch bigint NOT NULL DEFAULT 1 CHECK (join_epoch >= 1),
    applied_generation bigint NOT NULL DEFAULT 0 CHECK (applied_generation >= 0),
    applied_join_epoch bigint NOT NULL DEFAULT 0 CHECK (applied_join_epoch >= 0),
    root_id text NOT NULL CHECK (char_length(root_id) BETWEEN 1 AND 32)
);

CREATE TABLE df_runtime.table_session_funding (
    session_id bytea PRIMARY KEY CHECK (octet_length(session_id) = 16),
    state text NOT NULL DEFAULT 'none' CHECK (state IN ('none', 'reserved', 'running', 'closed')),
    reservation_ttl_seconds integer CHECK (reservation_ttl_seconds BETWEEN 1 AND 604800),
    reservation_expires_at timestamptz
);

-- The ordered per-session command list (2.5). Only the lowest pending command is sent.
CREATE TABLE df_runtime.table_funding_commands (
    session_id bytea NOT NULL CHECK (octet_length(session_id) = 16),
    seq bigint NOT NULL CHECK (seq >= 1),
    op text NOT NULL CHECK (op IN ('open_lobby_reservation', 'open_run_funding',
        'revert_run_funding', 'close_session_funding')),
    grant_id bytea CHECK (octet_length(grant_id) = 16),
    ttl_seconds integer CHECK (ttl_seconds BETWEEN 1 AND 604800),
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'applied', 'refused')),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    refusal text CHECK (char_length(refusal) <= 64),
    created_at timestamptz NOT NULL,
    resolved_at timestamptz,
    PRIMARY KEY (session_id, seq),
    CHECK ((state = 'pending') = (resolved_at IS NULL)),
    CHECK ((op = 'open_run_funding') = (grant_id IS NOT NULL))
);
CREATE INDEX table_funding_commands_pending ON df_runtime.table_funding_commands (session_id, seq)
    WHERE state = 'pending';

-- The first recorded cause of a session's end wins (6.3).
CREATE TABLE df_runtime.table_session_ends (
    session_id bytea PRIMARY KEY CHECK (octet_length(session_id) = 16),
    cause text NOT NULL CHECK (cause IN ('end', 'cancel', 'abandoned')),
    ended_at timestamptz NOT NULL
);

-- The single owner of OperationId replay: one row per (session, operation), updated in place when
-- a queued operation resolves.
CREATE TABLE df_runtime.table_operations (
    session_id bytea NOT NULL CHECK (octet_length(session_id) = 16),
    operation_id bytea NOT NULL CHECK (octet_length(operation_id) = 16),
    result text NOT NULL CHECK (result IN ('queued', 'placed', 'refused')),
    cause text CHECK (cause IN ('capacity', 'not_funded', 'cancelled', 'not_manager',
        'cutover_missing', 'legacy_owner_live', 'erased', 'account_busy')),
    placement_id bytea CHECK (octet_length(placement_id) = 16),
    created_at timestamptz NOT NULL,
    resolved_at timestamptz,
    PRIMARY KEY (session_id, operation_id),
    CHECK ((result = 'refused') = (cause IS NOT NULL)),
    CHECK ((result = 'placed') = (placement_id IS NOT NULL))
);

CREATE TABLE df_runtime.table_placement_queue (
    queue_seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    session_id bytea NOT NULL UNIQUE CHECK (octet_length(session_id) = 16),
    tenant_id bytea NOT NULL CHECK (octet_length(tenant_id) = 16),
    campaign_id bytea NOT NULL CHECK (octet_length(campaign_id) = 16),
    account_id bytea NOT NULL CHECK (octet_length(account_id) = 16),
    manager_member bytea NOT NULL CHECK (octet_length(manager_member) = 16),
    entered_at timestamptz NOT NULL
);
CREATE INDEX table_placement_queue_account ON df_runtime.table_placement_queue (account_id);

-- A Start request's durable decision. Identity is `grant_id`; a replay is the same (session,
-- outbox_id); a new outbox id after an abort opens `attempt + 1`.
CREATE TABLE df_runtime.table_start_decisions (
    session_id bytea NOT NULL CHECK (octet_length(session_id) = 16),
    attempt integer NOT NULL CHECK (attempt >= 1),
    bound_placement bytea NOT NULL CHECK (octet_length(bound_placement) = 16),
    outbox_id bytea NOT NULL CHECK (octet_length(outbox_id) = 16),
    prepared_digest bytea NOT NULL CHECK (octet_length(prepared_digest) = 32),
    grant_id bytea NOT NULL UNIQUE CHECK (octet_length(grant_id) = 16),
    roster bytea[] NOT NULL CHECK (cardinality(roster) >= 1),
    party_digest bytea NOT NULL CHECK (octet_length(party_digest) = 32),
    state text NOT NULL CHECK (state IN ('granting', 'granted', 'activated', 'aborted')),
    reason text CHECK (char_length(reason) <= 32),
    created_at timestamptz NOT NULL,
    PRIMARY KEY (session_id, attempt),
    UNIQUE (session_id, outbox_id),
    CHECK ((state = 'aborted') = (reason IS NOT NULL))
);
CREATE UNIQUE INDEX table_start_decisions_one_live ON df_runtime.table_start_decisions (session_id)
    WHERE state <> 'aborted';

DO $$
DECLARE
    v_table text;
BEGIN
    FOREACH v_table IN ARRAY ARRAY['table_placer_lease', 'table_campaigns', 'table_cutover',
        'table_host_placements', 'table_session_presence', 'table_session_links',
        'table_session_funding', 'table_funding_commands', 'table_session_ends',
        'table_operations', 'table_placement_queue', 'table_start_decisions']
    LOOP
        EXECUTE format('ALTER TABLE df_runtime.%I ENABLE ROW LEVEL SECURITY', v_table);
        EXECUTE format('ALTER TABLE df_runtime.%I FORCE ROW LEVEL SECURITY', v_table);
        EXECUTE format('CREATE POLICY definer_all ON df_runtime.%I FOR ALL TO df_runtime_definer '
            'USING (true) WITH CHECK (true)', v_table);
    END LOOP;
END $$;

-- What the definer functions read and write outside the directory (no other role gains anything):
-- the campaign and account rows that decide who may manage and who sits, the lobby freeze, and
-- the durable start record. Absent schemas (a database without the campaigns store) are skipped.
DO $$
BEGIN
    IF to_regclass('accounts.account') IS NOT NULL AND to_regclass('campaigns.campaign') IS NOT NULL
       AND to_regclass('campaigns.campaign_member') IS NOT NULL
       AND to_regclass('campaigns.lobby_member') IS NOT NULL THEN
        GRANT USAGE ON SCHEMA accounts, campaigns TO df_runtime_definer;
        GRANT SELECT ON accounts.account, campaigns.campaign, campaigns.campaign_member
            TO df_runtime_definer;
        GRANT SELECT ON campaigns.lobby_member TO df_runtime_definer;
        GRANT UPDATE (frozen_at_ms) ON campaigns.lobby_member TO df_runtime_definer;
    END IF;
    IF to_regclass('hosted.session_start') IS NOT NULL THEN
        GRANT USAGE ON SCHEMA hosted TO df_runtime_definer;
        GRANT SELECT, INSERT, DELETE ON hosted.session_start TO df_runtime_definer;
    END IF;
END $$;

-- ---------------------------------------------------------------------------------------------
-- Internal helpers: owned by the definer, executable by nobody else.

CREATE FUNCTION df_runtime.table_check_epoch(p_epoch bigint) RETURNS void
LANGUAGE plpgsql STABLE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM df_runtime.table_placer_lease l WHERE l.epoch = p_epoch) THEN
        RAISE EXCEPTION 'stale placer epoch' USING ERRCODE = 'DF010';
    END IF;
END $$;

-- Whether the hosted play-history record (`hosted.session_start`, a hosted migration) exists and
-- this definer may write it; a database without it (the persistence test harness) skips the record.
CREATE FUNCTION df_runtime.table_has_start_record() RETURNS boolean
LANGUAGE plpgsql STABLE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                    WHERE n.nspname = 'hosted' AND c.relname = 'session_start') THEN
        RETURN false;
    END IF;
    RETURN has_schema_privilege('hosted', 'USAGE')
        AND has_table_privilege('hosted.session_start', 'INSERT');
END $$;

-- A span in seconds: at least one second and at most a week (the limits of the table config).
CREATE FUNCTION df_runtime.table_require_span(p_seconds integer, p_label text) RETURNS void
LANGUAGE plpgsql IMMUTABLE
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
    IF p_seconds IS NULL OR p_seconds NOT BETWEEN 1 AND 604800 THEN
        RAISE EXCEPTION '% must be between 1 second and a week', p_label USING ERRCODE = '22023';
    END IF;
END $$;

-- The worker row of a table machine: `table-<machine>`, with an id derived from the machine name.
CREATE FUNCTION df_runtime.table_worker_id(p_machine text) RETURNS bytea
LANGUAGE sql IMMUTABLE
SET search_path = pg_catalog, pg_temp
AS $$ SELECT decode(md5('df-table-worker:' || p_machine), 'hex') $$;

-- The account of a member who can manage the campaign's table now (the host, or a co-host with the
-- start delegation, bit 2 of `delegations`), or NULL.
CREATE FUNCTION df_runtime.table_can_manage(p_member bytea, p_campaign bytea) RETURNS bytea
LANGUAGE sql STABLE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
    SELECT m.account_id
      FROM campaigns.campaign_member m
      JOIN accounts.account a ON a.account_id = m.account_id
     WHERE m.member_id = p_member AND m.campaign_id = p_campaign AND m.status = 'active'
       AND a.status = 'active'
       AND (m.role = 'host' OR (m.role = 'co_host' AND (m.delegations & 2) <> 0))
$$;

CREATE FUNCTION df_runtime.table_host_account(p_campaign bytea) RETURNS bytea
LANGUAGE sql STABLE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
    SELECT m.account_id FROM campaigns.campaign_member m
     WHERE m.campaign_id = p_campaign AND m.role = 'host' AND m.status = 'active'
$$;

-- 1-based place in the queue (1 is next to be placed), 0 when the session is not queued.
CREATE FUNCTION df_runtime.table_queue_position(p_session_id bytea) RETURNS integer
LANGUAGE sql STABLE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
    SELECT COALESCE((SELECT count(*)::integer FROM df_runtime.table_placement_queue q
                      WHERE q.queue_seq <= (SELECT m.queue_seq
                                              FROM df_runtime.table_placement_queue m
                                             WHERE m.session_id = p_session_id)), 0)
$$;

CREATE FUNCTION df_runtime.table_intent_rank(p_intent text) RETURNS integer
LANGUAGE sql IMMUTABLE
SET search_path = pg_catalog, pg_temp
AS $$
    SELECT CASE p_intent WHEN 'none' THEN 0 WHEN 'idle' THEN 1 WHEN 'restart' THEN 2
        WHEN 'abandon' THEN 3 WHEN 'cancel' THEN 4 WHEN 'end' THEN 5 END
$$;

CREATE FUNCTION df_runtime.table_funding_pending(p_session_id bytea) RETURNS boolean
LANGUAGE sql STABLE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
    SELECT EXISTS (SELECT 1 FROM df_runtime.table_funding_commands c
                    WHERE c.session_id = p_session_id AND c.state = 'pending')
$$;

-- Appends to the session's command list. The caller holds the session row lock, so the sequence
-- has no gap and no duplicate. At most 200 commands per session.
CREATE FUNCTION df_runtime.table_append_command(
    p_session_id bytea, p_op text, p_grant_id bytea, p_ttl_seconds integer) RETURNS bigint
LANGUAGE plpgsql VOLATILE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
DECLARE
    v_seq bigint;
    v_count bigint;
BEGIN
    SELECT COALESCE(max(c.seq), 0) + 1, count(*) INTO v_seq, v_count
      FROM df_runtime.table_funding_commands c WHERE c.session_id = p_session_id;
    IF v_count >= 200 THEN
        RAISE EXCEPTION 'session funding command list is full' USING ERRCODE = 'DF011';
    END IF;
    INSERT INTO df_runtime.table_funding_commands
        (session_id, seq, op, grant_id, ttl_seconds, created_at)
    VALUES (p_session_id, v_seq, p_op, p_grant_id, p_ttl_seconds, clock_timestamp());
    RETURN v_seq;
END $$;

-- Resolves every queued operation of the session and removes its queue entry.
CREATE FUNCTION df_runtime.table_resolve_queue(p_session_id bytea, p_cause text) RETURNS void
LANGUAGE sql VOLATILE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
    WITH gone AS (DELETE FROM df_runtime.table_placement_queue q
                   WHERE q.session_id = p_session_id RETURNING 1)
    UPDATE df_runtime.table_operations o
       SET result = 'refused', cause = p_cause, resolved_at = clock_timestamp()
     WHERE o.session_id = p_session_id AND o.result = 'queued'
$$;

-- The three-part fence of a claimed row. False for an unclaimed, released or superseded one.
CREATE FUNCTION df_runtime.table_fence_ok(p_placement_id bytea) RETURNS boolean
LANGUAGE sql VOLATILE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
    SELECT COALESCE((SELECT df_runtime.fence_current(h.tenant_id, h.campaign_id,
                                h.claimed_recovery_epoch, h.claimed_claim_seq, h.placement_id,
                                'game')
                       FROM df_runtime.table_host_placements h
                      WHERE h.placement_id = p_placement_id AND h.state <> 'released'
                        AND h.claimed_claim_seq IS NOT NULL), false)
$$;

-- True when every roster member is still an active seated member of the campaign and the host
-- account is still the campaign's host.
CREATE FUNCTION df_runtime.table_party_valid(
    p_campaign bytea, p_roster bytea[], p_host_account bytea) RETURNS boolean
LANGUAGE sql STABLE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
    SELECT df_runtime.table_host_account(p_campaign) IS NOT DISTINCT FROM p_host_account
       AND (SELECT count(*) FROM campaigns.campaign_member m
              JOIN accounts.account a ON a.account_id = m.account_id
             WHERE m.member_id = ANY (p_roster) AND m.campaign_id = p_campaign
               AND m.status = 'active' AND m.holds_seat AND a.status = 'active')
           = cardinality(p_roster)
$$;

-- The legacy `place` is now a wrapper: it refuses a campaign the hosted placement owns and
-- otherwise behaves as before. The body is `place_table`, which only the table functions call.
CREATE FUNCTION df_runtime.place_table(
    p_tenant_id bytea, p_campaign_id bytea, p_placement_id bytea, p_worker_id bytea,
    p_token_digest bytea, p_placing_lease_seconds integer)
RETURNS TABLE (out_recovery_epoch bigint, out_claim_seq bigint)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_owner df_runtime.campaign_owners%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.require_seconds(p_placing_lease_seconds, 'placing lease');
    SELECT * INTO v_owner FROM df_runtime.campaign_owners o
     WHERE o.tenant_id = p_tenant_id AND o.campaign_id = p_campaign_id FOR UPDATE;
    IF NOT FOUND OR NOT df_meta.is_serving() THEN
        RETURN;
    END IF;
    IF NOT (v_owner.state = 'released'
            OR (v_owner.state = 'placing' AND v_owner.placement_lease_until <= clock_timestamp())
            OR (v_owner.state IN ('serving', 'draining')
                AND v_owner.lease_until <= clock_timestamp())) THEN
        RETURN;
    END IF;
    IF EXISTS (SELECT 1 FROM df_runtime.import_jobs j
                WHERE j.tenant_id = p_tenant_id AND j.campaign_id = p_campaign_id
                  AND j.expires_at > clock_timestamp()) THEN
        RETURN;
    END IF;
    PERFORM df_runtime.close_open_segments(
        p_tenant_id, p_campaign_id, v_owner.last_progress_at, 'owner_lost');
    UPDATE df_runtime.campaign_owners o
       SET state = 'placing', placement_id = p_placement_id, worker_id = p_worker_id,
           placement_lease_until = clock_timestamp()
               + make_interval(secs => p_placing_lease_seconds),
           released_cleanly = (o.state = 'released' AND o.released_cleanly)
     WHERE o.tenant_id = p_tenant_id AND o.campaign_id = p_campaign_id;
    UPDATE df_runtime.placements
       SET ended_at = clock_timestamp(), end_reason = 'superseded'
     WHERE tenant_id = p_tenant_id AND campaign_id = p_campaign_id AND ended_at IS NULL;
    UPDATE df_runtime.placement_secrets SET is_current = false
     WHERE tenant_id = p_tenant_id AND campaign_id = p_campaign_id AND is_current;
    INSERT INTO df_runtime.placements (placement_id, tenant_id, campaign_id, worker_id, created_at)
    VALUES (p_placement_id, p_tenant_id, p_campaign_id, p_worker_id, clock_timestamp());
    INSERT INTO df_runtime.placement_secrets
        (placement_id, tenant_id, campaign_id, token_digest, recovery_epoch, claim_seq,
         is_current, lease_until)
    VALUES (p_placement_id, p_tenant_id, p_campaign_id, p_token_digest, v_owner.recovery_epoch,
            v_owner.claim_seq, true,
            clock_timestamp() + make_interval(secs => p_placing_lease_seconds));
    DELETE FROM df_runtime.placement_requests
     WHERE tenant_id = p_tenant_id AND campaign_id = p_campaign_id;
    out_recovery_epoch := v_owner.recovery_epoch;
    out_claim_seq := v_owner.claim_seq;
    RETURN NEXT;
END $$;

CREATE OR REPLACE FUNCTION df_runtime.place(
    p_tenant_id bytea, p_campaign_id bytea, p_placement_id bytea, p_worker_id bytea,
    p_token_digest bytea, p_placing_lease_seconds integer)
RETURNS TABLE (out_recovery_epoch bigint, out_claim_seq bigint)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    IF EXISTS (SELECT 1 FROM df_runtime.table_campaigns t
                WHERE t.tenant_id = p_tenant_id AND t.campaign_id = p_campaign_id) THEN
        RETURN;
    END IF;
    RETURN QUERY SELECT * FROM df_runtime.place_table(
        p_tenant_id, p_campaign_id, p_placement_id, p_worker_id, p_token_digest,
        p_placing_lease_seconds);
END $$;

-- The legacy request now takes the owner row lock (so it orders with the hosted entry, which marks
-- the campaign under the same lock) and records nothing for a campaign the hosted placement owns.
CREATE OR REPLACE FUNCTION df_runtime.request_placement(p_tenant_id bytea, p_campaign_id bytea)
RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    INSERT INTO df_runtime.campaign_owners
        (tenant_id, campaign_id, recovery_epoch, claim_seq, state, lease_until)
    VALUES (p_tenant_id, p_campaign_id, df_runtime.current_recovery_epoch(), 0, 'released',
            '-infinity')
    ON CONFLICT DO NOTHING;
    PERFORM 1 FROM df_runtime.campaign_owners o
     WHERE o.tenant_id = p_tenant_id AND o.campaign_id = p_campaign_id FOR UPDATE;
    IF EXISTS (SELECT 1 FROM df_runtime.table_campaigns t
                WHERE t.tenant_id = p_tenant_id AND t.campaign_id = p_campaign_id) THEN
        RETURN;
    END IF;
    INSERT INTO df_runtime.placement_requests (tenant_id, campaign_id, requested_at)
    VALUES (p_tenant_id, p_campaign_id, clock_timestamp())
    ON CONFLICT DO NOTHING;
END $$;

-- ---------------------------------------------------------------------------------------------
-- The placer: takeover, workers, cutover evidence.

-- Takes the placement loop for `p_holder`. Another live holder keeps it (no row). The holder
-- itself, or any holder once the lease lapsed, gets the next epoch, and every non-released row is
-- re-stamped with it in this same transaction (2.0).
CREATE FUNCTION df_runtime.table_takeover(p_holder text, p_lease_seconds integer)
RETURNS TABLE (out_epoch bigint, out_restamped integer)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_lease df_runtime.table_placer_lease%ROWTYPE;
    v_epoch bigint;
    v_restamped integer;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.require_seconds(p_lease_seconds, 'placer lease');
    IF p_holder IS NULL OR char_length(p_holder) NOT BETWEEN 1 AND 64 THEN
        RAISE EXCEPTION 'placer holder name' USING ERRCODE = '22023';
    END IF;
    INSERT INTO df_runtime.table_placer_lease (singleton, holder, epoch, lease_until)
    VALUES (true, p_holder, 0, '-infinity')
    ON CONFLICT DO NOTHING;
    SELECT * INTO v_lease FROM df_runtime.table_placer_lease FOR UPDATE;
    IF v_lease.holder <> p_holder AND v_lease.lease_until > clock_timestamp() THEN
        RETURN;
    END IF;
    v_epoch := v_lease.epoch + 1;
    UPDATE df_runtime.table_placer_lease
       SET holder = p_holder, epoch = v_epoch,
           lease_until = clock_timestamp() + make_interval(secs => p_lease_seconds);
    UPDATE df_runtime.table_host_placements SET placer_epoch = v_epoch WHERE state <> 'released';
    GET DIAGNOSTICS v_restamped = ROW_COUNT;
    out_epoch := v_epoch;
    out_restamped := v_restamped;
    RETURN NEXT;
END $$;

-- Keeps the placer lease of the current epoch alive; false for any other epoch.
CREATE FUNCTION df_runtime.table_placer_renew(p_epoch bigint, p_lease_seconds integer)
RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_updated bigint;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.require_seconds(p_lease_seconds, 'placer lease');
    UPDATE df_runtime.table_placer_lease
       SET lease_until = clock_timestamp() + make_interval(secs => p_lease_seconds)
     WHERE epoch = p_epoch;
    GET DIAGNOSTICS v_updated = ROW_COUNT;
    RETURN v_updated = 1;
END $$;

-- The worker row `table-<machine>`; slots_total is the machine's `max_table_hosts`.
CREATE FUNCTION df_runtime.table_worker_register(
    p_epoch bigint, p_machine text, p_slots_total integer) RETURNS bytea
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_machine IS NULL OR char_length(p_machine) NOT BETWEEN 1 AND 56 THEN
        RAISE EXCEPTION 'machine name' USING ERRCODE = '22023';
    END IF;
    PERFORM df_runtime.worker_heartbeat(
        df_runtime.table_worker_id(p_machine), 'table-' || p_machine, p_slots_total);
    RETURN df_runtime.table_worker_id(p_machine);
END $$;

-- The deploy fact behind `df-hosted admin table-cutover` (1.4, finding 11): the legacy runner is
-- not installed on `p_machine` (the operator's statement, kept as evidence) and no campaign has a
-- legacy owner with an unexpired lease now (checked here, so the evidence cannot be recorded over
-- one; a crashed owner's expired lease does not block it, `legacy_grace` covers that). Returns the
-- number of live legacy owners; the row is written only when it is 0.
CREATE FUNCTION df_runtime.table_cutover_record(p_machine text, p_evidence text) RETURNS integer
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_live integer;
BEGIN
    PERFORM df_runtime.require_service();
    IF p_machine IS NULL OR char_length(p_machine) NOT BETWEEN 1 AND 56
       OR p_evidence IS NULL OR char_length(p_evidence) NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'cutover evidence' USING ERRCODE = '22023';
    END IF;
    SELECT count(*)::integer INTO v_live
      FROM df_runtime.campaign_owners o
     WHERE o.state <> 'released'
       AND GREATEST(o.lease_until, COALESCE(o.placement_lease_until, '-infinity'))
           > clock_timestamp()
       AND NOT EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                        WHERE h.campaign_id = o.campaign_id AND h.state <> 'released');
    IF v_live = 0 THEN
        INSERT INTO df_runtime.table_cutover (machine, recorded_at, evidence)
        VALUES (p_machine, clock_timestamp(), p_evidence)
        ON CONFLICT (machine) DO UPDATE
           SET recorded_at = EXCLUDED.recorded_at, evidence = EXCLUDED.evidence;
    END IF;
    RETURN v_live;
END $$;

-- ---------------------------------------------------------------------------------------------
-- The queue and placement (1.3, 2.1).

-- Everything `table_queue_enter` and `table_replace` share. Takes the queue lock first, then the
-- one lock order: campaign, session, owner. Never granted.
CREATE FUNCTION df_runtime.table_enter(
    p_session_id bytea, p_operation_id bytea, p_manager_member bytea, p_max_waiting integer,
    p_legacy_grace_seconds integer, p_reservation_ttl_seconds integer)
RETURNS TABLE (out_result text, out_cause text, out_position integer, out_placement_id bytea)
LANGUAGE plpgsql VOLATILE
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_known record;
    v_session record;
    v_phase text;
    v_manager_account bytea;
    v_host bytea;
    v_owner df_runtime.campaign_owners%ROWTYPE;
    v_live_row bytea;
    v_funding df_runtime.table_session_funding%ROWTYPE;
    v_refusal text;
    v_waiting integer;
BEGIN
    PERFORM df_runtime.table_require_span(p_legacy_grace_seconds, 'legacy grace');
    PERFORM df_runtime.table_require_span(p_reservation_ttl_seconds, 'reservation ttl');
    IF p_max_waiting IS NULL OR p_max_waiting < 1 THEN
        RAISE EXCEPTION 'queue bound' USING ERRCODE = '22023';
    END IF;
    PERFORM pg_advisory_xact_lock(7283410201);
    SELECT o.result, o.cause, o.placement_id INTO v_known
      FROM df_runtime.table_operations o
     WHERE o.session_id = p_session_id AND o.operation_id = p_operation_id;
    IF FOUND THEN
        RETURN QUERY SELECT v_known.result, v_known.cause,
            df_runtime.table_queue_position(p_session_id), v_known.placement_id;
        RETURN;
    END IF;
    SELECT t.tenant_id, t.campaign_id INTO v_session
      FROM df_runtime.table_sessions t WHERE t.session_id = p_session_id;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'refused'::text, 'cancelled'::text, 0, NULL::bytea;
        RETURN;
    END IF;
    PERFORM 1 FROM campaigns.campaign c
     WHERE c.campaign_id = v_session.campaign_id AND c.tenant_id = v_session.tenant_id
       AND c.status = 'active' FOR SHARE;
    v_refusal := CASE WHEN NOT FOUND THEN 'cancelled' END;
    SELECT t.phase INTO v_phase FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.tenant_id = v_session.tenant_id FOR UPDATE;
    IF v_refusal IS NULL AND v_phase NOT IN ('lobby', 'preparing', 'active') THEN
        v_refusal := 'cancelled';
    END IF;
    IF v_refusal IS NULL AND NOT EXISTS (SELECT 1 FROM df_runtime.table_cutover) THEN
        v_refusal := 'cutover_missing';
    END IF;
    IF v_refusal IS NULL AND EXISTS (
        SELECT 1 FROM df_runtime.table_campaigns t
         WHERE t.tenant_id = v_session.tenant_id AND t.campaign_id = v_session.campaign_id
           AND t.erased_generation > 0) THEN
        v_refusal := 'erased';
    END IF;
    IF v_refusal IS NULL THEN
        v_manager_account := df_runtime.table_can_manage(p_manager_member, v_session.campaign_id);
        v_host := df_runtime.table_host_account(v_session.campaign_id);
        IF v_manager_account IS NULL OR v_host IS NULL THEN
            v_refusal := 'not_manager';
        END IF;
    END IF;
    IF v_refusal IS NULL THEN
        INSERT INTO df_runtime.campaign_owners
            (tenant_id, campaign_id, recovery_epoch, claim_seq, state, lease_until)
        VALUES (v_session.tenant_id, v_session.campaign_id,
                df_runtime.current_recovery_epoch(), 0, 'released', '-infinity')
        ON CONFLICT DO NOTHING;
        SELECT * INTO v_owner FROM df_runtime.campaign_owners o
         WHERE o.tenant_id = v_session.tenant_id AND o.campaign_id = v_session.campaign_id
           FOR UPDATE;
        -- The table already placed for this session: opening it again is not a new placement.
        SELECT h.placement_id INTO v_live_row FROM df_runtime.table_host_placements h
         WHERE h.session_id = p_session_id AND h.state <> 'released';
        IF v_live_row IS NOT NULL THEN
            INSERT INTO df_runtime.table_operations
                (session_id, operation_id, result, placement_id, created_at, resolved_at)
            VALUES (p_session_id, p_operation_id, 'placed', v_live_row, clock_timestamp(),
                    clock_timestamp());
            RETURN QUERY SELECT 'placed'::text, NULL::text, 0, v_live_row;
            RETURN;
        END IF;
        -- Directory exclusion (1.4): a campaign with a live owner the hosted placement did not
        -- place is the legacy runner's until its lease has been expired for the grace.
        IF v_owner.state <> 'released' AND GREATEST(v_owner.lease_until,
               COALESCE(v_owner.placement_lease_until, '-infinity'))
               + make_interval(secs => p_legacy_grace_seconds) > clock_timestamp() THEN
            v_refusal := 'legacy_owner_live';
        END IF;
    END IF;
    IF v_refusal IS NULL AND (
        EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                 WHERE h.account_id = v_host AND h.state <> 'released')
        OR EXISTS (SELECT 1 FROM df_runtime.table_placement_queue q
                    WHERE q.account_id = v_host AND q.session_id <> p_session_id)) THEN
        v_refusal := 'account_busy';
    END IF;
    IF v_refusal IS NULL THEN
        INSERT INTO df_runtime.table_session_funding (session_id) VALUES (p_session_id)
        ON CONFLICT DO NOTHING;
        SELECT * INTO v_funding FROM df_runtime.table_session_funding f
         WHERE f.session_id = p_session_id FOR UPDATE;
        IF v_phase = 'lobby' THEN
            IF NOT COALESCE(v_funding.state = 'reserved'
                            AND v_funding.reservation_expires_at > clock_timestamp(), false)
               AND NOT df_runtime.table_funding_pending(p_session_id) THEN
                PERFORM df_runtime.table_append_command(
                    p_session_id, 'open_lobby_reservation', NULL, p_reservation_ttl_seconds);
            END IF;
        ELSIF v_phase = 'preparing' AND v_funding.state <> 'running' AND NOT EXISTS (
            SELECT 1 FROM df_runtime.table_start_decisions d
             WHERE d.session_id = p_session_id AND d.state = 'granting') THEN
            v_refusal := 'not_funded';
        END IF;
    END IF;
    IF v_refusal IS NULL AND NOT EXISTS (SELECT 1 FROM df_runtime.table_placement_queue q
                                          WHERE q.session_id = p_session_id) THEN
        SELECT count(*)::integer INTO v_waiting FROM df_runtime.table_placement_queue;
        IF v_waiting >= p_max_waiting THEN
            v_refusal := 'capacity';
        END IF;
    END IF;
    IF v_refusal IS NOT NULL THEN
        INSERT INTO df_runtime.table_operations
            (session_id, operation_id, result, cause, created_at, resolved_at)
        VALUES (p_session_id, p_operation_id, 'refused', v_refusal, clock_timestamp(),
                clock_timestamp());
        RETURN QUERY SELECT 'refused'::text, v_refusal, 0, NULL::bytea;
        RETURN;
    END IF;
    INSERT INTO df_runtime.table_campaigns (tenant_id, campaign_id, hosted_at)
    VALUES (v_session.tenant_id, v_session.campaign_id, clock_timestamp())
    ON CONFLICT DO NOTHING;
    DELETE FROM df_runtime.placement_requests r
     WHERE r.tenant_id = v_session.tenant_id AND r.campaign_id = v_session.campaign_id;
    INSERT INTO df_runtime.table_placement_queue
        (session_id, tenant_id, campaign_id, account_id, manager_member, entered_at)
    VALUES (p_session_id, v_session.tenant_id, v_session.campaign_id, v_host, p_manager_member,
            clock_timestamp())
    ON CONFLICT (session_id) DO NOTHING;
    INSERT INTO df_runtime.table_session_presence (session_id, opened_at)
    VALUES (p_session_id, clock_timestamp())
    ON CONFLICT DO NOTHING;
    INSERT INTO df_runtime.table_operations (session_id, operation_id, result, created_at)
    VALUES (p_session_id, p_operation_id, 'queued', clock_timestamp());
    RETURN QUERY SELECT 'queued'::text, NULL::text,
        df_runtime.table_queue_position(p_session_id), NULL::bytea;
END $$;

-- Stage 0 entry (2.1): queue the session's table, idempotent on `p_operation_id`. For a `lobby`
-- session the lobby-reservation command is appended in this same transaction. Results: `queued`
-- with the 1-based position, `placed` (the table already stands), or `refused` with the cause.
CREATE FUNCTION df_runtime.table_queue_enter(
    p_epoch bigint, p_session_id bytea, p_operation_id bytea, p_manager_member bytea,
    p_max_waiting integer, p_legacy_grace_seconds integer, p_reservation_ttl_seconds integer)
RETURNS TABLE (out_result text, out_cause text, out_position integer, out_placement_id bytea)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    RETURN QUERY SELECT * FROM df_runtime.table_enter(
        p_session_id, p_operation_id, p_manager_member, p_max_waiting, p_legacy_grace_seconds,
        p_reservation_ttl_seconds);
END $$;

-- Withdraws a session from the queue; every queued operation of it ends `cancelled`.
CREATE FUNCTION df_runtime.table_queue_cancel(p_epoch bigint, p_session_id bytea) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_queued boolean;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    PERFORM pg_advisory_xact_lock(7283410201);
    v_queued := EXISTS (SELECT 1 FROM df_runtime.table_placement_queue q
                         WHERE q.session_id = p_session_id);
    PERFORM df_runtime.table_resolve_queue(p_session_id, 'cancelled');
    RETURN v_queued;
END $$;

-- Promotes the first queue entry that may be placed into the lowest free slot of `p_machine`, in
-- one transaction: it settles stale entries on the way (a closed session or campaign, a manager
-- who can no longer manage, a refused funding, a wait past `p_wait_limit_seconds`), skips an entry
-- whose funding command is still pending or whose host account or campaign already has a table,
-- then `place_table`, the row and every queued operation of the session resolved `placed`. No
-- row when nothing can be placed now (no free slot, or nothing eligible).
CREATE FUNCTION df_runtime.table_place(
    p_epoch bigint, p_machine text, p_max_slots integer, p_base_port integer,
    p_control_base_port integer, p_placement_id bytea, p_token_digest bytea,
    p_placing_lease_seconds integer, p_revision text, p_root_id text,
    p_wait_limit_seconds integer, p_reservation_ttl_seconds integer)
RETURNS TABLE (out_session_id bytea, out_placement_id bytea, out_tenant_id bytea,
               out_campaign_id bytea, out_account_id bytea, out_slot integer, out_port integer,
               out_control_port integer, out_generation bigint, out_recovery_epoch bigint,
               out_claim_seq bigint)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_worker bytea;
    v_slot integer;
    v_q df_runtime.table_placement_queue%ROWTYPE;
    v_phase text;
    v_stale text;
    v_wait boolean;
    v_funding df_runtime.table_session_funding%ROWTYPE;
    v_placed record;
    v_generation bigint;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    PERFORM df_runtime.table_require_span(p_wait_limit_seconds, 'placement wait limit');
    PERFORM df_runtime.table_require_span(p_reservation_ttl_seconds, 'reservation ttl');
    IF p_max_slots IS NULL OR p_max_slots < 1 OR p_base_port IS NULL OR p_control_base_port IS NULL
       OR p_base_port + p_max_slots > 65535 OR p_control_base_port + p_max_slots > 65535
       OR p_token_digest IS NULL OR octet_length(p_token_digest) <> 32
       OR p_placement_id IS NULL OR octet_length(p_placement_id) <> 16 THEN
        RAISE EXCEPTION 'placement parameters' USING ERRCODE = '22023';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM df_runtime.table_cutover c WHERE c.machine = p_machine) THEN
        RAISE EXCEPTION 'no legacy-runner exit evidence for this machine' USING ERRCODE = 'DF012';
    END IF;
    v_worker := df_runtime.table_worker_id(p_machine);
    IF NOT EXISTS (SELECT 1 FROM df_runtime.workers w WHERE w.worker_id = v_worker) THEN
        RAISE EXCEPTION 'worker not registered' USING ERRCODE = 'DF012';
    END IF;
    PERFORM pg_advisory_xact_lock(7283410201);
    FOR v_q IN SELECT * FROM df_runtime.table_placement_queue ORDER BY queue_seq LOOP
        v_stale := NULL;
        v_wait := false;
        PERFORM 1 FROM campaigns.campaign c
         WHERE c.campaign_id = v_q.campaign_id AND c.tenant_id = v_q.tenant_id
           AND c.status = 'active' FOR SHARE;
        IF NOT FOUND THEN
            v_stale := 'cancelled';
        END IF;
        SELECT t.phase INTO v_phase FROM df_runtime.table_sessions t
         WHERE t.session_id = v_q.session_id AND t.tenant_id = v_q.tenant_id FOR UPDATE;
        IF v_stale IS NULL AND (v_phase IS NULL OR v_phase NOT IN ('lobby', 'preparing', 'active'))
        THEN
            v_stale := 'cancelled';
        END IF;
        IF v_stale IS NULL AND df_runtime.table_can_manage(v_q.manager_member, v_q.campaign_id)
                               IS NULL THEN
            v_stale := 'not_manager';
        END IF;
        IF v_stale IS NULL AND v_q.entered_at
               + make_interval(secs => p_wait_limit_seconds) <= clock_timestamp() THEN
            v_stale := 'capacity';
        END IF;
        IF v_stale IS NULL THEN
            SELECT * INTO v_funding FROM df_runtime.table_session_funding f
             WHERE f.session_id = v_q.session_id FOR UPDATE;
            IF v_phase = 'lobby' THEN
                IF NOT COALESCE(v_funding.state = 'reserved'
                                AND v_funding.reservation_expires_at > clock_timestamp(),
                                false) THEN
                    v_wait := true;
                    IF NOT df_runtime.table_funding_pending(v_q.session_id) THEN
                        PERFORM df_runtime.table_append_command(
                            v_q.session_id, 'open_lobby_reservation', NULL,
                            p_reservation_ttl_seconds);
                    END IF;
                ELSIF df_runtime.table_funding_pending(v_q.session_id) THEN
                    v_wait := true;
                END IF;
            ELSIF v_phase = 'preparing' THEN
                IF v_funding.state <> 'running' AND NOT EXISTS (
                    SELECT 1 FROM df_runtime.table_start_decisions d
                     WHERE d.session_id = v_q.session_id AND d.state = 'granting') THEN
                    IF df_runtime.table_funding_pending(v_q.session_id) THEN
                        v_wait := true;
                    ELSE
                        v_stale := 'not_funded';
                    END IF;
                END IF;
            ELSIF df_runtime.table_funding_pending(v_q.session_id) THEN
                v_wait := true;
            END IF;
        END IF;
        IF v_stale IS NOT NULL THEN
            PERFORM df_runtime.table_resolve_queue(v_q.session_id, v_stale);
            CONTINUE;
        END IF;
        IF v_wait OR EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                              WHERE h.state <> 'released'
                                AND (h.account_id = v_q.account_id
                                     OR h.campaign_id = v_q.campaign_id)) THEN
            CONTINUE;
        END IF;
        SELECT min(n.n) INTO v_slot FROM generate_series(0, p_max_slots - 1) AS n (n)
         WHERE NOT EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                            WHERE h.worker_id = v_worker AND h.slot = n.n
                              AND h.state <> 'released');
        IF v_slot IS NULL THEN
            RETURN;
        END IF;
        SELECT * INTO v_placed FROM df_runtime.place_table(
            v_q.tenant_id, v_q.campaign_id, p_placement_id, v_worker, p_token_digest,
            p_placing_lease_seconds);
        IF NOT FOUND THEN
            CONTINUE;
        END IF;
        SELECT COALESCE(max(h.generation), 0) + 1 INTO v_generation
          FROM df_runtime.table_host_placements h WHERE h.session_id = v_q.session_id;
        INSERT INTO df_runtime.table_host_placements
            (placement_id, tenant_id, campaign_id, session_id, account_id, worker_id, slot, port,
             control_port, generation, placer_epoch, revision, root_id, requested_at)
        VALUES (p_placement_id, v_q.tenant_id, v_q.campaign_id, v_q.session_id, v_q.account_id,
                v_worker, v_slot, p_base_port + v_slot, p_control_base_port + v_slot,
                v_generation, p_epoch, p_revision, p_root_id, clock_timestamp());
        INSERT INTO df_runtime.table_session_links (session_id, root_id)
        VALUES (v_q.session_id, p_root_id)
        ON CONFLICT DO NOTHING;
        DELETE FROM df_runtime.table_placement_queue q WHERE q.session_id = v_q.session_id;
        UPDATE df_runtime.table_operations o
           SET result = 'placed', placement_id = p_placement_id, resolved_at = clock_timestamp()
         WHERE o.session_id = v_q.session_id AND o.result = 'queued';
        out_session_id := v_q.session_id;
        out_placement_id := p_placement_id;
        out_tenant_id := v_q.tenant_id;
        out_campaign_id := v_q.campaign_id;
        out_account_id := v_q.account_id;
        out_slot := v_slot;
        out_port := p_base_port + v_slot;
        out_control_port := p_control_base_port + v_slot;
        out_generation := v_generation;
        out_recovery_epoch := v_placed.out_recovery_epoch;
        out_claim_seq := v_placed.out_claim_seq;
        RETURN NEXT;
        RETURN;
    END LOOP;
END $$;

-- ---------------------------------------------------------------------------------------------
-- A placed table: claim, renew, state, intent, release (2.0, 2.1, 6.5).

-- The owner claim, idempotent per placement: a repeat after a committed claim returns the stored
-- fence while the owner lease is unexpired (the host asks again when its fence reply was lost);
-- once the lease lapsed there is no fence to return. The token is the placement token the placer
-- derived (its digest was stored by `place_table`).
CREATE FUNCTION df_runtime.table_claim(
    p_epoch bigint, p_placement_id bytea, p_token text, p_lease_seconds integer,
    p_new_reconstruction_id bytea)
RETURNS TABLE (out_recovery_epoch bigint, out_claim_seq bigint, out_lease_until timestamptz,
               out_money_state text, out_reconstruction_id bytea, out_replayed boolean)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
    v_owner df_runtime.campaign_owners%ROWTYPE;
    v_claimed record;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id AND h.state <> 'released' FOR UPDATE;
    IF NOT FOUND OR v_row.desired_process <> 'run' THEN
        RETURN;
    END IF;
    IF v_row.claimed_claim_seq IS NOT NULL THEN
        SELECT * INTO v_owner FROM df_runtime.campaign_owners o
         WHERE o.tenant_id = v_row.tenant_id AND o.campaign_id = v_row.campaign_id;
        IF FOUND AND v_owner.state IN ('serving', 'draining')
           AND v_owner.placement_id = p_placement_id
           AND v_owner.recovery_epoch = v_row.claimed_recovery_epoch
           AND v_owner.claim_seq = v_row.claimed_claim_seq
           AND v_owner.lease_until > clock_timestamp() THEN
            out_recovery_epoch := v_owner.recovery_epoch;
            out_claim_seq := v_owner.claim_seq;
            out_lease_until := v_owner.lease_until;
            out_money_state := v_owner.money_state;
            out_reconstruction_id := v_owner.reconstruction_id;
            out_replayed := true;
            RETURN NEXT;
        END IF;
        RETURN;
    END IF;
    PERFORM set_config('df.placement_token', p_token, true);
    SELECT * INTO v_claimed FROM df_runtime.claim(
        v_row.tenant_id, v_row.campaign_id, p_placement_id, NULL, p_lease_seconds,
        p_new_reconstruction_id);
    IF NOT FOUND THEN
        RETURN;
    END IF;
    UPDATE df_runtime.table_host_placements
       SET claimed_recovery_epoch = v_claimed.out_recovery_epoch,
           claimed_claim_seq = v_claimed.out_claim_seq
     WHERE placement_id = p_placement_id;
    out_recovery_epoch := v_claimed.out_recovery_epoch;
    out_claim_seq := v_claimed.out_claim_seq;
    out_lease_until := v_claimed.out_lease_until;
    out_money_state := v_claimed.out_money_state;
    out_reconstruction_id := v_claimed.out_reconstruction_id;
    out_replayed := false;
    RETURN NEXT;
END $$;

-- The lease renewal of a placed table. It never opens or rolls a meter segment and never moves
-- the progress mark (1.4, owner Q8): an idle table charges nothing.
CREATE FUNCTION df_runtime.table_renew(
    p_epoch bigint, p_placement_id bytea, p_token text, p_lease_seconds integer)
RETURNS timestamptz
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
    v_renewed record;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id AND h.state <> 'released' FOR UPDATE;
    IF NOT FOUND OR v_row.claimed_claim_seq IS NULL THEN
        RETURN NULL;
    END IF;
    PERFORM set_config('df.placement_token', p_token, true);
    SELECT * INTO v_renewed FROM df_runtime.renew(
        v_row.tenant_id, v_row.campaign_id, v_row.claimed_recovery_epoch, v_row.claimed_claim_seq,
        p_placement_id, p_lease_seconds, false, false, 0);
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;
    UPDATE df_runtime.table_host_placements
       SET last_heartbeat_at = clock_timestamp() WHERE placement_id = p_placement_id;
    RETURN v_renewed.out_lease_until;
END $$;

-- Moves the row along placing -> routing -> ready -> draining -> releasing (`released` only
-- through the release functions). A repeat of the current state is a no-op; a move that is not an
-- edge, or a row that is not claimed when it must be, changes nothing and returns NULL. `ready`
-- stamps `ready_at` and renews the lobby reservation's life.
CREATE FUNCTION df_runtime.table_advance(p_epoch bigint, p_placement_id bytea, p_to text)
RETURNS text
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id FOR UPDATE;
    IF NOT FOUND OR v_row.state = 'released' OR p_to NOT IN ('routing', 'ready', 'draining',
                                                             'releasing') THEN
        RETURN NULL;
    END IF;
    IF v_row.state = p_to THEN
        RETURN p_to;
    END IF;
    IF NOT ((v_row.state = 'placing' AND p_to IN ('routing', 'releasing'))
         OR (v_row.state = 'routing' AND p_to IN ('ready', 'draining', 'releasing'))
         OR (v_row.state = 'ready' AND p_to IN ('draining', 'releasing'))
         OR (v_row.state = 'draining' AND p_to IN ('ready', 'releasing'))) THEN
        RETURN NULL;
    END IF;
    IF p_to IN ('routing', 'ready') AND v_row.claimed_claim_seq IS NULL THEN
        RETURN NULL;
    END IF;
    UPDATE df_runtime.table_host_placements
       SET state = p_to, ready_at = CASE WHEN p_to = 'ready' THEN COALESCE(ready_at,
               clock_timestamp()) ELSE ready_at END
     WHERE placement_id = p_placement_id;
    IF p_to = 'ready' THEN
        UPDATE df_runtime.table_session_funding f
           SET reservation_expires_at = clock_timestamp()
               + make_interval(secs => f.reservation_ttl_seconds)
         WHERE f.session_id = v_row.session_id AND f.state = 'reserved';
    END IF;
    RETURN p_to;
END $$;

-- What the loop saw of the unit and the host: the invocation id, when it looked, and (for a
-- heartbeat) that the host spoke.
CREATE FUNCTION df_runtime.table_observe(
    p_epoch bigint, p_placement_id bytea, p_invocation_id text, p_heartbeat boolean) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_updated bigint;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    UPDATE df_runtime.table_host_placements
       SET last_observed_at = clock_timestamp(),
           invocation_id = COALESCE(p_invocation_id, invocation_id),
           last_heartbeat_at = CASE WHEN p_heartbeat THEN clock_timestamp()
                                    ELSE last_heartbeat_at END
     WHERE placement_id = p_placement_id AND state <> 'released';
    GET DIAGNOSTICS v_updated = ROW_COUNT;
    RETURN v_updated = 1;
END $$;

-- The process the loop wants (`run` or `stop`); `desired_seq` rises when it changes, so a request
-- id is `(placement_id, kind, desired_seq)`.
CREATE FUNCTION df_runtime.table_set_desired(p_epoch bigint, p_placement_id bytea, p_desired text)
RETURNS bigint
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_seq bigint;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_desired NOT IN ('run', 'stop') THEN
        RAISE EXCEPTION 'desired process' USING ERRCODE = '22023';
    END IF;
    UPDATE df_runtime.table_host_placements
       SET desired_process = p_desired,
           desired_seq = CASE WHEN desired_process = p_desired THEN desired_seq
                              ELSE desired_seq + 1 END
     WHERE placement_id = p_placement_id AND state <> 'released'
    RETURNING desired_seq INTO v_seq;
    RETURN v_seq;
END $$;

-- The durable intent, a compare-and-set with priority end > cancel > abandon > restart > idle
-- (6.5). A higher intent replaces a lower one; the same intent with the same id is a replay;
-- anything else is refused. `cancel` is refused (`start_in_progress`) while a Start decision is
-- live. `restart` also sets `restart_pending`.
CREATE FUNCTION df_runtime.table_begin_intent(
    p_epoch bigint, p_placement_id bytea, p_intent text, p_intent_id bytea)
RETURNS TABLE (out_applied boolean, out_intent text, out_intent_id bytea, out_refusal text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_intent NOT IN ('idle', 'restart', 'end', 'abandon', 'cancel')
       OR p_intent_id IS NULL OR octet_length(p_intent_id) <> 16 THEN
        RAISE EXCEPTION 'intent' USING ERRCODE = '22023';
    END IF;
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id FOR UPDATE;
    IF NOT FOUND OR v_row.state = 'released' THEN
        RETURN;
    END IF;
    PERFORM 1 FROM df_runtime.table_sessions t
     WHERE t.session_id = v_row.session_id AND t.tenant_id = v_row.tenant_id FOR UPDATE;
    IF v_row.intent = p_intent AND v_row.intent_id = p_intent_id THEN
        RETURN QUERY SELECT true, v_row.intent, v_row.intent_id, NULL::text;
        RETURN;
    END IF;
    IF p_intent = 'cancel' AND EXISTS (
        SELECT 1 FROM df_runtime.table_start_decisions d
         WHERE d.session_id = v_row.session_id AND d.state <> 'aborted') THEN
        RETURN QUERY SELECT false, v_row.intent, v_row.intent_id, 'start_in_progress'::text;
        RETURN;
    END IF;
    IF df_runtime.table_intent_rank(p_intent) <= df_runtime.table_intent_rank(v_row.intent) THEN
        RETURN QUERY SELECT false, v_row.intent, v_row.intent_id, 'lower_priority'::text;
        RETURN;
    END IF;
    UPDATE df_runtime.table_host_placements
       SET intent = p_intent, intent_id = p_intent_id,
           restart_pending = restart_pending OR p_intent = 'restart'
     WHERE placement_id = p_placement_id;
    RETURN QUERY SELECT true, p_intent, p_intent_id, NULL::text;
END $$;

-- Drops an intent the host did not act on (a drain that timed out, 6.2); only the same id clears.
CREATE FUNCTION df_runtime.table_clear_intent(p_epoch bigint, p_placement_id bytea, p_intent_id bytea)
RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_updated bigint;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    UPDATE df_runtime.table_host_placements
       SET intent = 'none', intent_id = NULL, restart_pending = false
     WHERE placement_id = p_placement_id AND state <> 'released' AND intent_id = p_intent_id
       AND ended_outcome IS NULL;
    GET DIAGNOSTICS v_updated = ROW_COUNT;
    RETURN v_updated = 1;
END $$;

-- The host's committed `ended{intent_id, outcome}`: what it committed, whatever the intent reads
-- now. The first outcome wins; the same outcome again is a replay; another is refused. The row
-- becomes `releasing`.
CREATE FUNCTION df_runtime.table_record_ended(
    p_epoch bigint, p_placement_id bytea, p_outcome text) RETURNS text
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_outcome NOT IN ('idle', 'restart', 'end', 'cancel') THEN
        RAISE EXCEPTION 'ended outcome' USING ERRCODE = '22023';
    END IF;
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id FOR UPDATE;
    IF NOT FOUND OR v_row.state = 'released' THEN
        RETURN 'refused';
    END IF;
    IF v_row.ended_outcome = p_outcome THEN
        RETURN 'replayed';
    END IF;
    IF v_row.ended_outcome IS NOT NULL THEN
        RETURN 'refused';
    END IF;
    UPDATE df_runtime.table_host_placements
       SET ended_outcome = p_outcome, state = 'releasing' WHERE placement_id = p_placement_id;
    RETURN 'recorded';
END $$;

-- Releases the row and the owner: internal. `p_cleanly` closes the owner clean; otherwise the
-- owner is left to reconstruct at the next claim. The slot, port, campaign and account are free
-- again when this returns.
CREATE FUNCTION df_runtime.table_release_row(
    p_placement_id bytea, p_cause text, p_cleanly boolean) RETURNS boolean
LANGUAGE plpgsql VOLATILE
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
    v_owner df_runtime.campaign_owners%ROWTYPE;
    v_released boolean;
BEGIN
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id AND h.state <> 'released' FOR UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    SELECT * INTO v_owner FROM df_runtime.campaign_owners o
     WHERE o.tenant_id = v_row.tenant_id AND o.campaign_id = v_row.campaign_id FOR UPDATE;
    IF FOUND AND v_owner.placement_id IS NOT DISTINCT FROM p_placement_id THEN
        v_released := df_runtime.release_owner(
            v_row.tenant_id, v_row.campaign_id,
            COALESCE(v_row.claimed_recovery_epoch, v_owner.recovery_epoch),
            COALESCE(v_row.claimed_claim_seq, v_owner.claim_seq), p_placement_id, p_cleanly,
            NOT p_cleanly);
        IF NOT v_released AND p_cleanly THEN
            RETURN false;
        END IF;
    ELSIF p_cleanly THEN
        RETURN false;
    END IF;
    UPDATE df_runtime.table_host_placements
       SET state = 'released', released_at = clock_timestamp(), release_cause = p_cause,
           desired_process = 'stop',
           desired_seq = CASE WHEN desired_process = 'stop' THEN desired_seq
                              ELSE desired_seq + 1 END
     WHERE placement_id = p_placement_id;
    RETURN true;
END $$;

-- A drained path's release: the owner is released cleanly (`release_owner(.., true, false)`), so
-- the next claim needs no money reconstruction. False when the owner no longer holds the fence.
CREATE FUNCTION df_runtime.table_release_clean(p_epoch bigint, p_placement_id bytea) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    RETURN df_runtime.table_release_row(p_placement_id, 'clean', true);
END $$;

-- The row's release on an observed `gone` (2.4): the slot is free only here. `p_cause` is one of
-- the closed causes; the owner is released unclean, so the next claim reconstructs. Idempotent.
CREATE FUNCTION df_runtime.table_confirm_released(
    p_epoch bigint, p_placement_id bytea, p_cause text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_cause IS NULL OR p_cause = 'clean' THEN
        RAISE EXCEPTION 'release cause' USING ERRCODE = '22023';
    END IF;
    RETURN df_runtime.table_release_row(p_placement_id, p_cause, false);
END $$;

-- Rows whose owner lease has lapsed while they are not released: a `placing` row whose placing
-- lease ended, a claimed row whose lease ended. The loop stops these, waits for `gone`, calls
-- `table_confirm_released(.., 'lease_expired')` and re-places.
CREATE FUNCTION df_runtime.table_expired(p_epoch bigint)
RETURNS TABLE (out_placement_id bytea, out_session_id bytea, out_state text, out_owner_state text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    RETURN QUERY
    SELECT h.placement_id, h.session_id, h.state, o.state
      FROM df_runtime.table_host_placements h
      JOIN df_runtime.campaign_owners o
        ON o.tenant_id = h.tenant_id AND o.campaign_id = h.campaign_id
     WHERE h.state <> 'released'
       AND ((o.placement_id = h.placement_id AND o.state = 'placing'
             AND o.placement_lease_until <= clock_timestamp())
            OR (o.placement_id = h.placement_id AND o.state IN ('serving', 'draining')
                AND o.lease_until <= clock_timestamp())
            OR o.placement_id IS DISTINCT FROM h.placement_id)
     ORDER BY h.requested_at;
END $$;

-- Re-places a released table for the session's real open phase (a crash, an expired lease, a
-- restart): the same queue and the same checks, the campaign's host as the manager. Refused
-- (`budget`) when the session already had more than `p_budget` unclean releases in the window
-- (the page then shows `Stopped{Crashed}`); refused (`not_released`) while a row is unreleased.
CREATE FUNCTION df_runtime.table_replace(
    p_epoch bigint, p_session_id bytea, p_operation_id bytea, p_budget integer,
    p_window_seconds integer, p_max_waiting integer, p_legacy_grace_seconds integer,
    p_reservation_ttl_seconds integer)
RETURNS TABLE (out_result text, out_cause text, out_position integer, out_placement_id bytea,
               out_refusal text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_campaign bytea;
    v_manager bytea;
    v_unclean integer;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    PERFORM df_runtime.table_require_span(p_window_seconds, 'restart window');
    IF EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                WHERE h.session_id = p_session_id AND h.state <> 'released') THEN
        RETURN QUERY SELECT NULL::text, NULL::text, 0, NULL::bytea, 'not_released'::text;
        RETURN;
    END IF;
    SELECT count(*)::integer INTO v_unclean FROM df_runtime.table_host_placements h
     WHERE h.session_id = p_session_id AND h.release_cause <> 'clean'
       AND h.released_at > clock_timestamp() - make_interval(secs => p_window_seconds);
    IF v_unclean > p_budget THEN
        RETURN QUERY SELECT NULL::text, NULL::text, 0, NULL::bytea, 'budget'::text;
        RETURN;
    END IF;
    SELECT t.campaign_id INTO v_campaign FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id;
    SELECT m.member_id INTO v_manager FROM campaigns.campaign_member m
     WHERE m.campaign_id = v_campaign AND m.role = 'host' AND m.status = 'active';
    IF v_manager IS NULL THEN
        RETURN QUERY SELECT 'refused'::text, 'cancelled'::text, 0, NULL::bytea, NULL::text;
        RETURN;
    END IF;
    RETURN QUERY SELECT e.out_result, e.out_cause, e.out_position, e.out_placement_id,
                        NULL::text
      FROM df_runtime.table_enter(p_session_id, p_operation_id, v_manager, p_max_waiting,
                                  p_legacy_grace_seconds, p_reservation_ttl_seconds) e;
END $$;

-- ---------------------------------------------------------------------------------------------
-- Funding commands (2.5). Commerce executes them; these functions only order and record them.

-- The lowest pending command of the session: the only one the executor may send.
CREATE FUNCTION df_runtime.table_funding_next(p_epoch bigint, p_session_id bytea)
RETURNS TABLE (out_seq bigint, out_op text, out_grant_id bytea, out_ttl_seconds integer,
               out_attempts integer)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    RETURN QUERY
    SELECT c.seq, c.op, c.grant_id, c.ttl_seconds, c.attempts
      FROM df_runtime.table_funding_commands c
     WHERE c.session_id = p_session_id AND c.state = 'pending'
     ORDER BY c.seq LIMIT 1;
END $$;

-- Aborts a live Start decision (compare-and-set: only `granting` or `granted`): the session goes
-- back to `lobby`, the party is unfrozen, the durable start record is dropped, and (when funding
-- may have opened) a revert command is appended after whatever is pending. False when the
-- decision is not live. The caller holds the session row lock.
CREATE FUNCTION df_runtime.table_abort_internal(
    p_session_id bytea, p_grant_id bytea, p_reason text, p_revert boolean) RETURNS boolean
LANGUAGE plpgsql VOLATILE
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_decision df_runtime.table_start_decisions%ROWTYPE;
BEGIN
    UPDATE df_runtime.table_start_decisions d
       SET state = 'aborted', reason = p_reason
     WHERE d.session_id = p_session_id AND d.grant_id = p_grant_id
       AND d.state IN ('granting', 'granted')
    RETURNING * INTO v_decision;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    UPDATE df_runtime.table_sessions t SET phase = 'lobby'
     WHERE t.session_id = p_session_id AND t.phase = 'preparing';
    UPDATE campaigns.lobby_member l SET frozen_at_ms = NULL
     WHERE l.session_id = p_session_id AND l.member_id = ANY (v_decision.roster);
    IF df_runtime.table_has_start_record() THEN
        EXECUTE 'DELETE FROM hosted.session_start WHERE session_id = $1' USING p_session_id;
    END IF;
    IF p_revert THEN
        PERFORM df_runtime.table_append_command(p_session_id, 'revert_run_funding', NULL, NULL);
    END IF;
    RETURN true;
END $$;

-- Records commerce's answer for command `p_seq`. Results: `applied`, `refused` (terminal for the
-- two open commands: a refused lobby reservation ends the queue entry `not_funded`, a refused run
-- funding aborts the Start), `retry` (a refused revert or close is never definitive: attempts
-- rise, the command stays pending), `replayed` (the same answer again), `conflict` (a different
-- answer to a settled command), `out_of_order` (a lower command is still pending) or `unknown`.
-- An applied `open_run_funding` turns the `granting` decision into `granted` in this transaction;
-- a late success after an abort changes no decision.
CREATE FUNCTION df_runtime.table_funding_result(
    p_epoch bigint, p_session_id bytea, p_seq bigint, p_result text, p_refusal text) RETURNS text
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_session record;
    v_command df_runtime.table_funding_commands%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_result NOT IN ('applied', 'refused') THEN
        RAISE EXCEPTION 'funding result' USING ERRCODE = '22023';
    END IF;
    PERFORM pg_advisory_xact_lock(7283410201);
    SELECT t.tenant_id, t.campaign_id INTO v_session
      FROM df_runtime.table_sessions t WHERE t.session_id = p_session_id;
    IF NOT FOUND THEN
        RETURN 'unknown';
    END IF;
    PERFORM 1 FROM campaigns.campaign c WHERE c.campaign_id = v_session.campaign_id FOR SHARE;
    PERFORM 1 FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.tenant_id = v_session.tenant_id FOR UPDATE;
    SELECT * INTO v_command FROM df_runtime.table_funding_commands c
     WHERE c.session_id = p_session_id AND c.seq = p_seq FOR UPDATE;
    IF NOT FOUND THEN
        RETURN 'unknown';
    END IF;
    IF v_command.state <> 'pending' THEN
        RETURN CASE WHEN v_command.state = p_result THEN 'replayed' ELSE 'conflict' END;
    END IF;
    IF EXISTS (SELECT 1 FROM df_runtime.table_funding_commands c
                WHERE c.session_id = p_session_id AND c.state = 'pending' AND c.seq < p_seq) THEN
        RETURN 'out_of_order';
    END IF;
    IF p_result = 'refused' AND v_command.op IN ('revert_run_funding', 'close_session_funding')
    THEN
        UPDATE df_runtime.table_funding_commands c
           SET attempts = c.attempts + 1, refusal = left(p_refusal, 64)
         WHERE c.session_id = p_session_id AND c.seq = p_seq;
        RETURN 'retry';
    END IF;
    UPDATE df_runtime.table_funding_commands c
       SET state = p_result, resolved_at = clock_timestamp(), attempts = c.attempts + 1,
           refusal = CASE WHEN p_result = 'refused' THEN left(p_refusal, 64) END
     WHERE c.session_id = p_session_id AND c.seq = p_seq;
    IF p_result = 'applied' THEN
        IF v_command.op = 'open_lobby_reservation' THEN
            UPDATE df_runtime.table_session_funding f
               SET state = 'reserved', reservation_ttl_seconds = v_command.ttl_seconds,
                   reservation_expires_at = clock_timestamp()
                       + make_interval(secs => v_command.ttl_seconds)
             WHERE f.session_id = p_session_id;
        ELSIF v_command.op = 'open_run_funding' THEN
            UPDATE df_runtime.table_session_funding f SET state = 'running'
             WHERE f.session_id = p_session_id;
            UPDATE df_runtime.table_start_decisions d SET state = 'granted'
             WHERE d.session_id = p_session_id AND d.grant_id = v_command.grant_id
               AND d.state = 'granting';
        ELSIF v_command.op = 'revert_run_funding' THEN
            UPDATE df_runtime.table_session_funding f
               SET state = 'reserved',
                   reservation_ttl_seconds = COALESCE(f.reservation_ttl_seconds, 86400),
                   reservation_expires_at = clock_timestamp()
                       + make_interval(secs => COALESCE(f.reservation_ttl_seconds, 86400))
             WHERE f.session_id = p_session_id;
        ELSE
            UPDATE df_runtime.table_session_funding f SET state = 'closed'
             WHERE f.session_id = p_session_id;
        END IF;
    ELSIF v_command.op = 'open_lobby_reservation' THEN
        PERFORM df_runtime.table_resolve_queue(p_session_id, 'not_funded');
    ELSE
        PERFORM df_runtime.table_abort_internal(p_session_id, v_command.grant_id, 'not_funded',
                                                false);
    END IF;
    RETURN p_result;
END $$;

-- ---------------------------------------------------------------------------------------------
-- Stage 1: Start, activation, abort (2.5, 2.6).

-- The portal's answer to `start_requested`. `p_present_members` are the campaign member ids of the
-- seats present at the table (the party freeze: only these must be active seated members; absent
-- signed-in members neither block nor join). One transaction: blockers, the freeze, the session
-- `lobby -> preparing`, the durable decision and the `open_run_funding` command. Results:
-- `pending` (the funding command is not applied yet; ask again with the same outbox id),
-- `granted` (with the roster) or `refused` with a reason key. A replay of the same (session,
-- outbox id) returns the stored result; the same id with another digest is refused. The reasons
-- are the wire `StartReasonKey`s plus `not_lobby` and `start_in_progress`.
CREATE FUNCTION df_runtime.table_start(
    p_epoch bigint, p_placement_id bytea, p_session_id bytea, p_outbox_id bytea,
    p_prepared_digest bytea, p_present_members bytea[], p_grant_id bytea)
RETURNS TABLE (out_result text, out_reason text, out_grant_id bytea, out_attempt integer,
               out_roster bytea[])
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
    v_roster bytea[];
    v_phase text;
    v_decision df_runtime.table_start_decisions%ROWTYPE;
    v_funding df_runtime.table_session_funding%ROWTYPE;
    v_attempt integer;
    v_now_ms bigint;
    v_players bytea[];
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_outbox_id IS NULL OR octet_length(p_outbox_id) <> 16 OR p_grant_id IS NULL
       OR octet_length(p_grant_id) <> 16 OR p_prepared_digest IS NULL
       OR octet_length(p_prepared_digest) <> 32 OR p_present_members IS NULL THEN
        RAISE EXCEPTION 'start request' USING ERRCODE = '22023';
    END IF;
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id AND h.session_id = p_session_id
       AND h.state <> 'released' FOR UPDATE;
    IF NOT FOUND OR NOT df_runtime.table_fence_ok(p_placement_id) THEN
        RETURN QUERY SELECT 'refused'::text, 'authority_changed'::text, NULL::bytea, 0,
                            NULL::bytea[];
        RETURN;
    END IF;
    SELECT COALESCE(array_agg(DISTINCT m.member ORDER BY m.member), ARRAY[]::bytea[])
      INTO v_roster FROM unnest(p_present_members) AS m (member);
    -- The lock order: accounts in id order, the campaign, the session.
    PERFORM 1 FROM accounts.account a
     WHERE a.account_id IN (SELECT m.account_id FROM campaigns.campaign_member m
                             WHERE m.member_id = ANY (v_roster) AND m.campaign_id = v_row.campaign_id)
     ORDER BY a.account_id FOR SHARE;
    PERFORM 1 FROM campaigns.campaign c
     WHERE c.campaign_id = v_row.campaign_id AND c.status = 'active' FOR SHARE;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'refused'::text, 'table_closing'::text, NULL::bytea, 0, NULL::bytea[];
        RETURN;
    END IF;
    SELECT t.phase INTO v_phase FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.tenant_id = v_row.tenant_id FOR UPDATE;
    SELECT * INTO v_decision FROM df_runtime.table_start_decisions d
     WHERE d.session_id = p_session_id AND d.outbox_id = p_outbox_id;
    IF FOUND THEN
        IF v_decision.prepared_digest <> p_prepared_digest THEN
            RETURN QUERY SELECT 'refused'::text, 'prepared_stale'::text, NULL::bytea, 0,
                                NULL::bytea[];
        ELSIF v_decision.state = 'granting' THEN
            RETURN QUERY SELECT 'pending'::text, NULL::text, v_decision.grant_id,
                                v_decision.attempt, v_decision.roster;
        ELSIF v_decision.state = 'aborted' THEN
            RETURN QUERY SELECT 'refused'::text, v_decision.reason, v_decision.grant_id,
                                v_decision.attempt, NULL::bytea[];
        ELSE
            RETURN QUERY SELECT 'granted'::text, NULL::text, v_decision.grant_id,
                                v_decision.attempt, v_decision.roster;
        END IF;
        RETURN;
    END IF;
    IF EXISTS (SELECT 1 FROM df_runtime.table_start_decisions d
                WHERE d.session_id = p_session_id AND d.state <> 'aborted') THEN
        RETURN QUERY SELECT 'refused'::text, 'start_in_progress'::text, NULL::bytea, 0,
                            NULL::bytea[];
        RETURN;
    END IF;
    IF v_phase IS DISTINCT FROM 'lobby' THEN
        RETURN QUERY SELECT 'refused'::text, 'not_lobby'::text, NULL::bytea, 0, NULL::bytea[];
        RETURN;
    END IF;
    IF v_row.intent IN ('cancel', 'end') THEN
        RETURN QUERY SELECT 'refused'::text, 'table_closing'::text, NULL::bytea, 0, NULL::bytea[];
        RETURN;
    END IF;
    IF df_runtime.table_funding_pending(p_session_id) THEN
        RETURN QUERY SELECT 'refused'::text, 'funding_busy'::text, NULL::bytea, 0, NULL::bytea[];
        RETURN;
    END IF;
    SELECT * INTO v_funding FROM df_runtime.table_session_funding f
     WHERE f.session_id = p_session_id FOR UPDATE;
    IF NOT FOUND OR v_funding.state <> 'reserved'
       OR v_funding.reservation_expires_at <= clock_timestamp() THEN
        RETURN QUERY SELECT 'refused'::text, 'not_funded'::text, NULL::bytea, 0, NULL::bytea[];
        RETURN;
    END IF;
    IF df_runtime.table_host_account(v_row.campaign_id) IS DISTINCT FROM v_row.account_id THEN
        RETURN QUERY SELECT 'refused'::text, 'authority_changed'::text, NULL::bytea, 0,
                            NULL::bytea[];
        RETURN;
    END IF;
    IF cardinality(v_roster) = 0
       OR NOT df_runtime.table_party_valid(v_row.campaign_id, v_roster, v_row.account_id) THEN
        RETURN QUERY SELECT 'refused'::text, 'party_changed'::text, NULL::bytea, 0, NULL::bytea[];
        RETURN;
    END IF;
    SELECT COALESCE(max(d.attempt), 0) + 1 INTO v_attempt
      FROM df_runtime.table_start_decisions d WHERE d.session_id = p_session_id;
    INSERT INTO df_runtime.table_start_decisions
        (session_id, attempt, bound_placement, outbox_id, prepared_digest, grant_id, roster,
         party_digest, state, created_at)
    VALUES (p_session_id, v_attempt, p_placement_id, p_outbox_id, p_prepared_digest, p_grant_id,
            v_roster,
            sha256(convert_to(array_to_string(
                ARRAY(SELECT encode(r.member, 'hex') FROM unnest(v_roster) AS r (member)
                       ORDER BY 1), ','), 'UTF8')),
            'granting', clock_timestamp());
    v_now_ms := (extract(epoch FROM clock_timestamp()) * 1000)::bigint;
    UPDATE campaigns.lobby_member l SET frozen_at_ms = v_now_ms
     WHERE l.session_id = p_session_id AND l.member_id = ANY (v_roster) AND l.frozen_at_ms IS NULL;
    UPDATE df_runtime.table_sessions t SET phase = 'preparing'
     WHERE t.session_id = p_session_id AND t.tenant_id = v_row.tenant_id;
    PERFORM df_runtime.table_append_command(p_session_id, 'open_run_funding', p_grant_id, NULL);
    IF df_runtime.table_has_start_record() THEN
        SELECT array_agg(m.account_id ORDER BY m.account_id) INTO v_players
          FROM campaigns.campaign_member m WHERE m.member_id = ANY (v_roster);
        EXECUTE 'INSERT INTO hosted.session_start (session_id, campaign_id, started_at_ms, players) '
                'VALUES ($1, $2, $3, $4) ON CONFLICT (session_id) DO NOTHING'
           USING p_session_id, v_row.campaign_id, v_now_ms, v_players;
    END IF;
    RETURN QUERY SELECT 'pending'::text, NULL::text, p_grant_id, v_attempt, v_roster;
END $$;

-- `activated{grant_id}` (finding 7): checks the owner fence, that the decision is `granted`, and
-- validates the party again in this same transaction (member rows locked), so a membership change
-- cannot slip between the check and the phase write. Sets `phase = 'active'` and the decision
-- `activated`. Results: `activated`, `replayed`, or `refused` with `funding_busy` (the decision is
-- still `granting`), `authority_changed`, `party_changed` (the Start is aborted), `not_granted`.
CREATE FUNCTION df_runtime.table_session_activate(
    p_epoch bigint, p_placement_id bytea, p_session_id bytea, p_grant_id bytea)
RETURNS TABLE (out_result text, out_reason text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
    v_decision df_runtime.table_start_decisions%ROWTYPE;
    v_phase text;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id AND h.session_id = p_session_id
       AND h.state <> 'released' FOR UPDATE;
    IF NOT FOUND OR NOT df_runtime.table_fence_ok(p_placement_id) THEN
        RETURN QUERY SELECT 'refused'::text, 'authority_changed'::text;
        RETURN;
    END IF;
    SELECT * INTO v_decision FROM df_runtime.table_start_decisions d
     WHERE d.session_id = p_session_id AND d.grant_id = p_grant_id;
    IF NOT FOUND OR v_decision.state = 'aborted' THEN
        RETURN QUERY SELECT 'refused'::text, 'not_granted'::text;
        RETURN;
    END IF;
    IF v_decision.state = 'activated' THEN
        RETURN QUERY SELECT 'replayed'::text, NULL::text;
        RETURN;
    END IF;
    IF v_decision.state = 'granting' THEN
        RETURN QUERY SELECT 'refused'::text, 'funding_busy'::text;
        RETURN;
    END IF;
    PERFORM 1 FROM accounts.account a
     WHERE a.account_id IN (SELECT m.account_id FROM campaigns.campaign_member m
                             WHERE m.member_id = ANY (v_decision.roster))
     ORDER BY a.account_id FOR SHARE;
    PERFORM 1 FROM campaigns.campaign_member m
     WHERE m.member_id = ANY (v_decision.roster) OR (m.campaign_id = v_row.campaign_id
                                                      AND m.role = 'host' AND m.status = 'active')
     ORDER BY m.member_id FOR SHARE;
    SELECT t.phase INTO v_phase FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.tenant_id = v_row.tenant_id FOR UPDATE;
    IF v_phase IS DISTINCT FROM 'preparing' THEN
        RETURN QUERY SELECT 'refused'::text, 'not_granted'::text;
        RETURN;
    END IF;
    IF NOT df_runtime.table_party_valid(v_row.campaign_id, v_decision.roster, v_row.account_id)
    THEN
        PERFORM df_runtime.table_abort_internal(p_session_id, p_grant_id, 'party_changed', true);
        RETURN QUERY SELECT 'refused'::text, 'party_changed'::text;
        RETURN;
    END IF;
    UPDATE df_runtime.table_sessions t SET phase = 'active'
     WHERE t.session_id = p_session_id AND t.tenant_id = v_row.tenant_id;
    UPDATE df_runtime.table_start_decisions d SET state = 'activated'
     WHERE d.session_id = p_session_id AND d.grant_id = p_grant_id;
    RETURN QUERY SELECT 'activated'::text, NULL::text;
END $$;

-- `start_aborted{grant_id}`: the compare-and-set of the abort (only while `granting` or
-- `granted`), appending a revert command behind anything pending. Results: `aborted`, `replayed`
-- (already aborted), `refused` (the Start was activated, or the grant is unknown).
CREATE FUNCTION df_runtime.table_abort_start(
    p_epoch bigint, p_placement_id bytea, p_session_id bytea, p_grant_id bytea, p_reason text)
RETURNS text
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_row df_runtime.table_host_placements%ROWTYPE;
    v_decision df_runtime.table_start_decisions%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    SELECT * INTO v_row FROM df_runtime.table_host_placements h
     WHERE h.placement_id = p_placement_id AND h.session_id = p_session_id
       AND h.state <> 'released' FOR UPDATE;
    IF NOT FOUND OR NOT df_runtime.table_fence_ok(p_placement_id) THEN
        RETURN 'refused';
    END IF;
    PERFORM 1 FROM campaigns.campaign c WHERE c.campaign_id = v_row.campaign_id FOR SHARE;
    PERFORM 1 FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.tenant_id = v_row.tenant_id FOR UPDATE;
    SELECT * INTO v_decision FROM df_runtime.table_start_decisions d
     WHERE d.session_id = p_session_id AND d.grant_id = p_grant_id;
    IF NOT FOUND OR v_decision.state = 'activated' THEN
        RETURN 'refused';
    END IF;
    IF v_decision.state = 'aborted' THEN
        RETURN 'replayed';
    END IF;
    PERFORM df_runtime.table_abort_internal(p_session_id, p_grant_id,
                                            COALESCE(left(p_reason, 32), 'aborted'), true);
    RETURN 'aborted';
END $$;

-- The loop's check of a live decision against the party (finding 7): a roster member who is no
-- longer an active seated member, or a host change, aborts it (`party_changed`) and the host asks
-- again. Results: `none` (no live decision), `ok`, `aborted`.
CREATE FUNCTION df_runtime.table_check_party(p_epoch bigint, p_session_id bytea) RETURNS text
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_session record;
    v_decision df_runtime.table_start_decisions%ROWTYPE;
    v_host bytea;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    SELECT t.tenant_id, t.campaign_id INTO v_session
      FROM df_runtime.table_sessions t WHERE t.session_id = p_session_id;
    IF NOT FOUND THEN
        RETURN 'none';
    END IF;
    PERFORM 1 FROM campaigns.campaign c WHERE c.campaign_id = v_session.campaign_id FOR SHARE;
    PERFORM 1 FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.tenant_id = v_session.tenant_id FOR UPDATE;
    SELECT * INTO v_decision FROM df_runtime.table_start_decisions d
     WHERE d.session_id = p_session_id AND d.state IN ('granting', 'granted');
    IF NOT FOUND THEN
        RETURN 'none';
    END IF;
    SELECT h.account_id INTO v_host FROM df_runtime.table_host_placements h
     WHERE h.session_id = p_session_id ORDER BY h.generation DESC LIMIT 1;
    IF df_runtime.table_party_valid(v_session.campaign_id, v_decision.roster, v_host) THEN
        RETURN 'ok';
    END IF;
    PERFORM df_runtime.table_abort_internal(p_session_id, v_decision.grant_id, 'party_changed',
                                            true);
    RETURN 'aborted';
END $$;

-- ---------------------------------------------------------------------------------------------
-- End, cancel, abandon (6.3, 6.5).

-- Ends the session once, the first cause winning. `end` and `cancel` are applied under the
-- current owner fence of `p_placement_id` (the host's own report); `abandoned` only for a table
-- with no live row and no committed End. `cancel` is lobby-only and refused while a Start
-- decision is live. Live `granting`/`granted` decisions are aborted without a revert (the close
-- command follows). One transaction: the phase, the end cause, the meter segments closed, the
-- queue entry withdrawn and the `close_session_funding` command appended. Results: `ended`,
-- `replayed`, `refused` with `authority_changed`, `table_live`, `not_lobby`, `start_in_progress`,
-- `end_committed` (an abandon over a committed End).
CREATE FUNCTION df_runtime.table_session_end(
    p_epoch bigint, p_session_id bytea, p_cause text, p_placement_id bytea)
RETURNS TABLE (out_result text, out_reason text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_session record;
    v_phase text;
    v_progress timestamptz;
    v_decision record;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_cause NOT IN ('end', 'cancel', 'abandoned') THEN
        RAISE EXCEPTION 'end cause' USING ERRCODE = '22023';
    END IF;
    SELECT t.tenant_id, t.campaign_id INTO v_session
      FROM df_runtime.table_sessions t WHERE t.session_id = p_session_id;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'refused'::text, 'unknown'::text;
        RETURN;
    END IF;
    PERFORM pg_advisory_xact_lock(7283410201);
    PERFORM 1 FROM campaigns.campaign c WHERE c.campaign_id = v_session.campaign_id FOR SHARE;
    SELECT t.phase INTO v_phase FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.tenant_id = v_session.tenant_id FOR UPDATE;
    IF v_phase = 'ended' THEN
        RETURN QUERY SELECT 'replayed'::text, NULL::text;
        RETURN;
    END IF;
    IF p_cause = 'abandoned' THEN
        IF EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                    WHERE h.session_id = p_session_id AND h.state <> 'released') THEN
            RETURN QUERY SELECT 'refused'::text, 'table_live'::text;
            RETURN;
        END IF;
        IF EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                    WHERE h.session_id = p_session_id AND h.ended_outcome IN ('end', 'cancel')) THEN
            RETURN QUERY SELECT 'refused'::text, 'end_committed'::text;
            RETURN;
        END IF;
    ELSIF NOT df_runtime.table_fence_ok(p_placement_id) THEN
        RETURN QUERY SELECT 'refused'::text, 'authority_changed'::text;
        RETURN;
    END IF;
    IF p_cause = 'cancel' THEN
        IF EXISTS (SELECT 1 FROM df_runtime.table_start_decisions d
                    WHERE d.session_id = p_session_id AND d.state <> 'aborted') THEN
            RETURN QUERY SELECT 'refused'::text, 'start_in_progress'::text;
            RETURN;
        END IF;
        IF v_phase <> 'lobby' THEN
            RETURN QUERY SELECT 'refused'::text, 'not_lobby'::text;
            RETURN;
        END IF;
    END IF;
    FOR v_decision IN SELECT d.grant_id FROM df_runtime.table_start_decisions d
                       WHERE d.session_id = p_session_id AND d.state IN ('granting', 'granted')
    LOOP
        PERFORM df_runtime.table_abort_internal(p_session_id, v_decision.grant_id,
                                                'table_closing', false);
    END LOOP;
    SELECT o.last_progress_at INTO v_progress FROM df_runtime.campaign_owners o
     WHERE o.tenant_id = v_session.tenant_id AND o.campaign_id = v_session.campaign_id;
    PERFORM df_runtime.close_open_segments(
        v_session.tenant_id, v_session.campaign_id, v_progress, 'release');
    UPDATE df_runtime.table_sessions t SET phase = 'ended', ended_at = clock_timestamp()
     WHERE t.session_id = p_session_id AND t.tenant_id = v_session.tenant_id;
    INSERT INTO df_runtime.table_session_ends (session_id, cause, ended_at)
    VALUES (p_session_id, p_cause, clock_timestamp())
    ON CONFLICT DO NOTHING;
    PERFORM df_runtime.table_resolve_queue(p_session_id, 'cancelled');
    INSERT INTO df_runtime.table_session_funding (session_id) VALUES (p_session_id)
    ON CONFLICT DO NOTHING;
    IF NOT EXISTS (SELECT 1 FROM df_runtime.table_funding_commands c
                    WHERE c.session_id = p_session_id AND c.op = 'close_session_funding') THEN
        PERFORM df_runtime.table_append_command(p_session_id, 'close_session_funding', NULL, NULL);
    END IF;
    RETURN QUERY SELECT 'ended'::text, NULL::text;
END $$;

-- The lobby cancel of a placed table (`cancel` intent); the same function with the cause fixed.
CREATE FUNCTION df_runtime.table_cancel_lobby(
    p_epoch bigint, p_session_id bytea, p_placement_id bytea)
RETURNS TABLE (out_result text, out_reason text)
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
    SELECT e.out_result, e.out_reason
      FROM df_runtime.table_session_end(p_epoch, p_session_id, 'cancel', p_placement_id) e
$$;

-- ---------------------------------------------------------------------------------------------
-- Links, presence, idle, sweep, reads.

-- Rotates a session's access: `link` raises the link generation (the TV and every seat grant of
-- the old one stop working), `join` raises only the guest invite epoch.
CREATE FUNCTION df_runtime.table_new_links(p_epoch bigint, p_session_id bytea, p_kind text)
RETURNS TABLE (out_link_generation bigint, out_join_epoch bigint)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_kind NOT IN ('link', 'join') THEN
        RAISE EXCEPTION 'link kind' USING ERRCODE = '22023';
    END IF;
    RETURN QUERY
    UPDATE df_runtime.table_session_links l
       SET link_generation = l.link_generation + (p_kind = 'link')::integer,
           join_epoch = l.join_epoch + (p_kind = 'join')::integer
     WHERE l.session_id = p_session_id
    RETURNING l.link_generation, l.join_epoch;
END $$;

-- What the host's heartbeat said about phones, coalesced to a minute. `opened_at` is set once.
CREATE FUNCTION df_runtime.table_presence(p_epoch bigint, p_session_id bytea, p_phones boolean)
RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    INSERT INTO df_runtime.table_session_presence (session_id, opened_at, last_phone_seen_at)
    VALUES (p_session_id, clock_timestamp(), CASE WHEN p_phones THEN clock_timestamp() END)
    ON CONFLICT (session_id) DO UPDATE
       SET last_phone_seen_at = clock_timestamp()
     WHERE p_phones AND (df_runtime.table_session_presence.last_phone_seen_at IS NULL
        OR df_runtime.table_session_presence.last_phone_seen_at
           < clock_timestamp() - interval '1 minute');
END $$;

-- The tables the idle and abandon clocks say are due (6.1, 6.2, 6.3), read against the database
-- clock; the loop acts. `idle`: a `ready` row with no intent, `ready_at` older than the wake
-- grace, and no phone seen (nor `ready_at`) within the idle window. `abandon`: an open session
-- with no live row, not queued, no committed End, whose last phone (or opening) is older than the
-- abandon window. `end_pending` is the durable End obligation: a committed `end` or `cancel`
-- outcome whose session is not ended yet, whatever happened to the row since.
CREATE FUNCTION df_runtime.table_idle_due(
    p_epoch bigint, p_wake_grace_seconds integer, p_idle_after_seconds integer,
    p_abandon_after_seconds integer)
RETURNS TABLE (out_session_id bytea, out_placement_id bytea, out_kind text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    PERFORM df_runtime.require_seconds(p_wake_grace_seconds, 'wake grace');
    IF p_idle_after_seconds < 1 OR p_abandon_after_seconds < 1 THEN
        RAISE EXCEPTION 'idle windows' USING ERRCODE = '22023';
    END IF;
    RETURN QUERY
    SELECT h.session_id, h.placement_id, 'idle'::text
      FROM df_runtime.table_host_placements h
      LEFT JOIN df_runtime.table_session_presence p ON p.session_id = h.session_id
     WHERE h.state = 'ready' AND h.intent = 'none'
       AND h.ready_at <= clock_timestamp() - make_interval(secs => p_wake_grace_seconds)
       AND GREATEST(COALESCE(p.last_phone_seen_at, '-infinity'), h.ready_at)
           <= clock_timestamp() - make_interval(secs => p_idle_after_seconds);
    RETURN QUERY
    SELECT t.session_id, NULL::bytea, 'abandon'::text
      FROM df_runtime.table_sessions t
      JOIN df_runtime.table_session_presence p ON p.session_id = t.session_id
     WHERE t.phase IN ('lobby', 'preparing', 'active')
       AND NOT EXISTS (SELECT 1 FROM df_runtime.table_host_placements h
                        WHERE h.session_id = t.session_id
                          AND (h.state <> 'released' OR h.ended_outcome IN ('end', 'cancel')))
       AND NOT EXISTS (SELECT 1 FROM df_runtime.table_placement_queue q
                        WHERE q.session_id = t.session_id)
       AND GREATEST(COALESCE(p.last_phone_seen_at, '-infinity'), p.opened_at)
           <= clock_timestamp() - make_interval(secs => p_abandon_after_seconds);
    RETURN QUERY
    SELECT h.session_id, h.placement_id, 'end_pending'::text
      FROM df_runtime.table_host_placements h
      JOIN df_runtime.table_sessions t ON t.session_id = h.session_id
     WHERE (h.ended_outcome IN ('end', 'cancel') OR h.intent = 'end') AND t.phase <> 'ended';
END $$;

-- The sweeper (2.5): sessions with an unapplied funding command (`funding_pending`), and ended
-- sessions whose funding is not closed, for which the missing close command is appended here
-- (`funding_unclosed`, repair of anything that bypassed the end).
CREATE FUNCTION df_runtime.table_sweep(p_epoch bigint, p_limit integer)
RETURNS TABLE (out_session_id bytea, out_reason text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_ended record;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    FOR v_ended IN
        SELECT t.session_id, t.tenant_id FROM df_runtime.table_sessions t
          LEFT JOIN df_runtime.table_session_funding f ON f.session_id = t.session_id
         WHERE t.phase = 'ended' AND f.state IS NOT NULL AND f.state <> 'closed'
           AND NOT EXISTS (SELECT 1 FROM df_runtime.table_funding_commands c
                            WHERE c.session_id = t.session_id AND c.op = 'close_session_funding')
         LIMIT p_limit
    LOOP
        PERFORM 1 FROM df_runtime.table_sessions t
         WHERE t.session_id = v_ended.session_id AND t.tenant_id = v_ended.tenant_id FOR UPDATE;
        PERFORM df_runtime.table_append_command(
            v_ended.session_id, 'close_session_funding', NULL, NULL);
    END LOOP;
    RETURN QUERY
    SELECT DISTINCT c.session_id, 'funding_pending'::text
      FROM df_runtime.table_funding_commands c WHERE c.state = 'pending'
     LIMIT p_limit;
END $$;

-- The facts the session page and the loop read for a session's newest table, in one call.
CREATE FUNCTION df_runtime.table_view(p_session_id bytea)
RETURNS TABLE (out_placement_id bytea, out_generation bigint, out_state text, out_intent text,
               out_desired_process text, out_restart_pending boolean, out_release_cause text,
               out_ended_outcome text, out_requested_at timestamptz, out_ready_at timestamptz,
               out_released_at timestamptz, out_last_heartbeat_at timestamptz,
               out_last_observed_at timestamptz, out_queue_position integer,
               out_session_phase text, out_funding_state text, out_decision_state text,
               out_decision_reason text, out_last_phone_seen_at timestamptz)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    RETURN QUERY
    SELECT h.placement_id, h.generation, h.state, h.intent, h.desired_process,
           h.restart_pending, h.release_cause, h.ended_outcome, h.requested_at, h.ready_at,
           h.released_at, h.last_heartbeat_at, h.last_observed_at,
           df_runtime.table_queue_position(t.session_id), t.phase, f.state, d.state, d.reason,
           p.last_phone_seen_at
      FROM df_runtime.table_sessions t
      LEFT JOIN LATERAL (SELECT * FROM df_runtime.table_host_placements h2
                          WHERE h2.session_id = t.session_id
                          ORDER BY h2.generation DESC LIMIT 1) h ON true
      LEFT JOIN df_runtime.table_session_funding f ON f.session_id = t.session_id
      LEFT JOIN LATERAL (SELECT * FROM df_runtime.table_start_decisions d2
                          WHERE d2.session_id = t.session_id
                          ORDER BY d2.attempt DESC LIMIT 1) d ON true
      LEFT JOIN df_runtime.table_session_presence p ON p.session_id = t.session_id
     WHERE t.session_id = p_session_id;
END $$;

-- What became of an operation id (the replay owner).
CREATE FUNCTION df_runtime.table_operation(p_session_id bytea, p_operation_id bytea)
RETURNS TABLE (out_result text, out_cause text, out_placement_id bytea, out_position integer)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
    SELECT o.result, o.cause, o.placement_id, df_runtime.table_queue_position(o.session_id)
      FROM df_runtime.table_operations o
     WHERE o.session_id = p_session_id AND o.operation_id = p_operation_id
$$;

-- `reconstructing -> frozen` for the owner of this placement (the runtime's only way to move the
-- money state), run for the placement's token.
CREATE FUNCTION df_runtime.table_reconstruction_deadline(
    p_epoch bigint, p_placement_id bytea, p_token text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_owner df_runtime.campaign_owners%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    SELECT o.* INTO v_owner FROM df_runtime.campaign_owners o
      JOIN df_runtime.table_host_placements h
        ON h.tenant_id = o.tenant_id AND h.campaign_id = o.campaign_id
     WHERE h.placement_id = p_placement_id AND h.state <> 'released'
       AND o.placement_id = p_placement_id;
    IF NOT FOUND OR v_owner.reconstruction_id IS NULL THEN
        RETURN false;
    END IF;
    PERFORM set_config('df.placement_token', p_token, true);
    RETURN df_runtime.record_reconstruction_deadline(
        v_owner.tenant_id, v_owner.campaign_id, v_owner.reconstruction_id);
END $$;

-- ---------------------------------------------------------------------------------------------
-- Ownership and grants. Everything belongs to the definer; `df_table_placer` may execute the
-- placer-facing functions and nothing else; the cutover evidence is the operator's (`df_control`).

SELECT df_meta.adopt_objects();

DO $$
DECLARE
    v_function record;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_table_placer') THEN
        GRANT USAGE ON SCHEMA df_runtime TO df_table_placer;
        FOR v_function IN
            SELECT p.oid::regprocedure::text AS name
              FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
             WHERE n.nspname = 'df_runtime' AND p.proname LIKE 'table\_%'
               AND p.proname NOT IN ('table_check_epoch', 'table_worker_id', 'table_can_manage',
                   'table_host_account', 'table_queue_position', 'table_intent_rank',
                   'table_funding_pending', 'table_append_command', 'table_resolve_queue',
                   'table_fence_ok', 'table_party_valid', 'table_enter', 'table_release_row', 'table_require_span', 'table_has_start_record',
                   'table_abort_internal', 'table_cutover_record')
        LOOP
            EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO df_table_placer', v_function.name);
        END LOOP;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_control') THEN
        GRANT EXECUTE ON FUNCTION df_runtime.table_cutover_record(text, text) TO df_control;
    END IF;
END $$;
