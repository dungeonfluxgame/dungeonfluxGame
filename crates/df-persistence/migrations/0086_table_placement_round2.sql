-- Placement directory, round 2 (slice D0; planning/placement-slices/D0-directory.md "Round 2"). Replaces
-- functions of 0084 (a new migration, not an edit: 0084 may be recorded in a database) and repairs its
-- grants. The placement role must exist: the administrator's bootstrap (deploy/db/create-roles.sh)
-- creates it; a superuser migrator creates it here. A migrator that can do neither stops the migration
-- instead of recording it with no grants.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_table_placer') THEN
        IF (SELECT rolsuper FROM pg_roles WHERE rolname = current_user) THEN
            CREATE ROLE df_table_placer NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION
                NOBYPASSRLS;
        ELSE
            RAISE EXCEPTION 'role df_table_placer is missing: run deploy/db/create-roles.sh first'
                USING ERRCODE = 'DF012';
        END IF;
    END IF;
END $$;

-- Abort reasons are a closed set (the Rust client decodes every one).
-- 0084 stored whatever short text the caller gave (and `aborted` for none). Map every value outside
-- the closed set to `host_aborted`, then add the check unvalidated and validate it.
UPDATE df_runtime.table_start_decisions
   SET reason = 'host_aborted'
 WHERE reason IS NOT NULL
   AND reason NOT IN ('not_funded', 'party_changed', 'table_closing', 'host_aborted', 'member_left');
ALTER TABLE df_runtime.table_start_decisions
    ADD CONSTRAINT table_start_decisions_reason_closed CHECK (reason IN ('not_funded',
        'party_changed', 'table_closing', 'host_aborted', 'member_left')) NOT VALID;
ALTER TABLE df_runtime.table_start_decisions VALIDATE CONSTRAINT table_start_decisions_reason_closed;

-- A queue entry whose lobby cannot be asked to reserve again (its command list is full) is skipped
-- by the promotion pass and marked here, so it never stops the entries behind it.
ALTER TABLE df_runtime.table_placement_queue
    ADD COLUMN blocked_reason text CHECK (blocked_reason IN ('funding_list_full'));

-- One lock per campaign, taken first by the hosted entry and by the legacy placement and request,
-- so they serialize even when no owner row exists yet.
CREATE FUNCTION df_runtime.table_campaign_lock(p_tenant_id bytea, p_campaign_id bytea) RETURNS void
LANGUAGE sql VOLATILE
SET search_path = pg_catalog, pg_temp
AS $$
    SELECT pg_advisory_xact_lock(hashtextextended(encode(p_tenant_id || p_campaign_id, 'hex'), 86))
$$;

-- 1, 8. The epoch check (an unexpired lease of this epoch) locks the lease row it validates, until the caller's transaction ends:
-- `table_takeover` (FOR UPDATE on the same row) waits for every writer that passed the check, and a
-- writer that waits behind a takeover re-reads the row and fails. A stale placer cannot commit.
CREATE OR REPLACE FUNCTION df_runtime.table_check_epoch(p_epoch bigint) RETURNS void
LANGUAGE plpgsql VOLATILE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
BEGIN
    PERFORM 1 FROM df_runtime.table_placer_lease l
     WHERE l.epoch = p_epoch AND l.lease_until > clock_timestamp() FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'stale placer epoch' USING ERRCODE = 'DF010';
    END IF;
END $$;

-- 4. Cleanup commands (revert, close) are never refused by the cap; the other commands stop 8
-- short of it, so a session can always be aborted and ended.
CREATE OR REPLACE FUNCTION df_runtime.table_append_command(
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
    IF v_count >= 192 AND p_op NOT IN ('revert_run_funding', 'close_session_funding') THEN
        RAISE EXCEPTION 'session funding command list is full' USING ERRCODE = 'DF011';
    END IF;
    INSERT INTO df_runtime.table_funding_commands
        (session_id, seq, op, grant_id, ttl_seconds, created_at)
    VALUES (p_session_id, v_seq, p_op, p_grant_id, p_ttl_seconds, clock_timestamp());
    RETURN v_seq;
END $$;

-- 2. The legacy `place` takes the campaign lock BEFORE it reads the hosted marker, as the hosted
-- entry takes it before it writes the marker: one of them is first, the other sees its commit,
-- whether or not an owner row exists. `request_placement` does the same.
CREATE OR REPLACE FUNCTION df_runtime.place(
    p_tenant_id bytea, p_campaign_id bytea, p_placement_id bytea, p_worker_id bytea,
    p_token_digest bytea, p_placing_lease_seconds integer)
RETURNS TABLE (out_recovery_epoch bigint, out_claim_seq bigint)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_campaign_lock(p_tenant_id, p_campaign_id);
    IF EXISTS (SELECT 1 FROM df_runtime.table_campaigns t
                WHERE t.tenant_id = p_tenant_id AND t.campaign_id = p_campaign_id) THEN
        RETURN;
    END IF;
    RETURN QUERY SELECT * FROM df_runtime.place_table(
        p_tenant_id, p_campaign_id, p_placement_id, p_worker_id, p_token_digest,
        p_placing_lease_seconds);
END $$;

CREATE OR REPLACE FUNCTION df_runtime.request_placement(p_tenant_id bytea, p_campaign_id bytea)
RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_campaign_lock(p_tenant_id, p_campaign_id);
    IF EXISTS (SELECT 1 FROM df_runtime.table_campaigns t
                WHERE t.tenant_id = p_tenant_id AND t.campaign_id = p_campaign_id) THEN
        RETURN;
    END IF;
    INSERT INTO df_runtime.campaign_owners
        (tenant_id, campaign_id, recovery_epoch, claim_seq, state, lease_until)
    VALUES (p_tenant_id, p_campaign_id, df_runtime.current_recovery_epoch(), 0, 'released',
            '-infinity')
    ON CONFLICT DO NOTHING;
    INSERT INTO df_runtime.placement_requests (tenant_id, campaign_id, requested_at)
    VALUES (p_tenant_id, p_campaign_id, clock_timestamp())
    ON CONFLICT DO NOTHING;
END $$;

-- 5. Capacity is decided before the reservation command is appended.
CREATE OR REPLACE FUNCTION df_runtime.table_enter(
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
    PERFORM df_runtime.table_campaign_lock(v_session.tenant_id, v_session.campaign_id);
    PERFORM 1 FROM campaigns.campaign c
     WHERE c.campaign_id = v_session.campaign_id AND c.tenant_id = v_session.tenant_id
       AND c.status = 'active' FOR SHARE;
    v_refusal := CASE WHEN NOT FOUND THEN 'cancelled' END;
    -- The one lock order: owner, then session, then the rest.
    IF v_refusal IS NULL THEN
        INSERT INTO df_runtime.campaign_owners
            (tenant_id, campaign_id, recovery_epoch, claim_seq, state, lease_until)
        VALUES (v_session.tenant_id, v_session.campaign_id,
                df_runtime.current_recovery_epoch(), 0, 'released', '-infinity')
        ON CONFLICT DO NOTHING;
        SELECT * INTO v_owner FROM df_runtime.campaign_owners o
         WHERE o.tenant_id = v_session.tenant_id AND o.campaign_id = v_session.campaign_id
           FOR UPDATE;
    END IF;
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
    IF v_refusal IS NULL AND NOT EXISTS (SELECT 1 FROM df_runtime.table_placement_queue q
                                          WHERE q.session_id = p_session_id) THEN
        SELECT count(*)::integer INTO v_waiting FROM df_runtime.table_placement_queue;
        IF v_waiting >= p_max_waiting THEN
            v_refusal := 'capacity';
        END IF;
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

-- 7. Promotion re-resolves the campaign's current host (a transfer after entry).
CREATE OR REPLACE FUNCTION df_runtime.table_place(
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
    v_host bytea;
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
        PERFORM 1 FROM df_runtime.campaign_owners o
         WHERE o.tenant_id = v_q.tenant_id AND o.campaign_id = v_q.campaign_id FOR UPDATE;
        SELECT t.phase INTO v_phase FROM df_runtime.table_sessions t
         WHERE t.session_id = v_q.session_id AND t.tenant_id = v_q.tenant_id FOR UPDATE;
        IF v_stale IS NULL AND (v_phase IS NULL OR v_phase NOT IN ('lobby', 'preparing', 'active'))
        THEN
            v_stale := 'cancelled';
        END IF;
        v_host := df_runtime.table_host_account(v_q.campaign_id);
        IF v_stale IS NULL AND v_host IS NULL THEN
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
                        BEGIN
                            PERFORM df_runtime.table_append_command(
                                v_q.session_id, 'open_lobby_reservation', NULL,
                                p_reservation_ttl_seconds);
                            UPDATE df_runtime.table_placement_queue q
                               SET blocked_reason = NULL
                             WHERE q.session_id = v_q.session_id;
                        EXCEPTION WHEN SQLSTATE 'DF011' THEN
                            UPDATE df_runtime.table_placement_queue q
                               SET blocked_reason = 'funding_list_full'
                             WHERE q.session_id = v_q.session_id;
                        END;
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
                                AND (h.account_id = v_host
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
        VALUES (p_placement_id, v_q.tenant_id, v_q.campaign_id, v_q.session_id, v_host,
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
        out_account_id := v_host;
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

-- 8. A repeated claim answers only to the placement token.
CREATE OR REPLACE FUNCTION df_runtime.table_claim(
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
    PERFORM set_config('df.placement_token', p_token, true);
    IF v_row.claimed_claim_seq IS NOT NULL THEN
        IF NOT df_runtime.caller_holds_placement(p_placement_id) THEN
            RETURN;
        END IF;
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

-- 8. A clean release needs the placement token, like the legacy `release_clean`.
DROP FUNCTION df_runtime.table_release_clean(bigint, bytea);
CREATE FUNCTION df_runtime.table_release_clean(p_epoch bigint, p_placement_id bytea, p_token text)
RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    PERFORM set_config('df.placement_token', p_token, true);
    IF NOT df_runtime.caller_holds_placement(p_placement_id) THEN
        RETURN false;
    END IF;
    RETURN df_runtime.table_release_row(p_placement_id, 'clean', true);
END $$;

-- 10. The abort reason is one of a closed list.
CREATE OR REPLACE FUNCTION df_runtime.table_abort_start(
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
    IF p_reason IS NULL OR p_reason NOT IN ('host_aborted', 'member_left', 'party_changed',
                                            'not_funded', 'table_closing') THEN
        RAISE EXCEPTION 'abort reason' USING ERRCODE = '22023';
    END IF;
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
                                            p_reason, true);
    RETURN 'aborted';
END $$;

-- 6. The sweeper appends a close only if none exists once it holds the session lock.
CREATE OR REPLACE FUNCTION df_runtime.table_sweep(p_epoch bigint, p_limit integer)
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
        IF NOT EXISTS (SELECT 1 FROM df_runtime.table_funding_commands c
                        WHERE c.session_id = v_ended.session_id
                          AND c.op = 'close_session_funding') THEN
            PERFORM df_runtime.table_append_command(
                v_ended.session_id, 'close_session_funding', NULL, NULL);
        END IF;
    END LOOP;
    RETURN QUERY
    SELECT DISTINCT c.session_id, 'funding_pending'::text
      FROM df_runtime.table_funding_commands c WHERE c.state = 'pending'
     LIMIT p_limit;
END $$;

-- 3, 11. End and cancel are applied under the fence of a placement that belongs to this very
-- session, tenant and campaign AND that recorded the host's committed outcome (`table_record_ended`);
-- abandonment re-reads presence and the queue under the lock with the caller's window.
DROP FUNCTION df_runtime.table_cancel_lobby(bigint, bytea, bytea);
DROP FUNCTION df_runtime.table_session_end(bigint, bytea, text, bytea);
CREATE FUNCTION df_runtime.table_session_end(
    p_epoch bigint, p_session_id bytea, p_cause text, p_placement_id bytea,
    p_abandon_after_seconds integer)
RETURNS TABLE (out_result text, out_reason text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
DECLARE
    v_session record;
    v_phase text;
    v_progress timestamptz;
    v_decision record;
    v_row df_runtime.table_host_placements%ROWTYPE;
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    IF p_cause NOT IN ('end', 'cancel', 'abandoned')
       OR (p_cause = 'abandoned') <> (p_abandon_after_seconds IS NOT NULL) THEN
        RAISE EXCEPTION 'end cause' USING ERRCODE = '22023';
    END IF;
    SELECT t.tenant_id, t.campaign_id INTO v_session
      FROM df_runtime.table_sessions t WHERE t.session_id = p_session_id;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'refused'::text, 'unknown'::text;
        RETURN;
    END IF;
    IF p_abandon_after_seconds IS NOT NULL AND p_abandon_after_seconds < 1 THEN
        RAISE EXCEPTION 'abandon window' USING ERRCODE = '22023';
    END IF;
    PERFORM pg_advisory_xact_lock(7283410201);
    PERFORM 1 FROM campaigns.campaign c WHERE c.campaign_id = v_session.campaign_id FOR SHARE;
    -- The one lock order: owner, then session, then the rest.
    PERFORM 1 FROM df_runtime.campaign_owners o
     WHERE o.tenant_id = v_session.tenant_id AND o.campaign_id = v_session.campaign_id FOR SHARE;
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
        IF EXISTS (SELECT 1 FROM df_runtime.table_placement_queue q
                    WHERE q.session_id = p_session_id) THEN
            RETURN QUERY SELECT 'refused'::text, 'wake_queued'::text;
            RETURN;
        END IF;
        -- The presence row is locked until commit: a heartbeat in flight waits for this End, or
        -- this End sees its write.
        PERFORM 1 FROM df_runtime.table_session_presence p
         WHERE p.session_id = p_session_id
           AND GREATEST(COALESCE(p.last_phone_seen_at, '-infinity'), p.opened_at)
               <= clock_timestamp() - make_interval(secs => p_abandon_after_seconds)
           FOR UPDATE;
        IF NOT FOUND THEN
            RETURN QUERY SELECT 'refused'::text, 'presence_fresh'::text;
            RETURN;
        END IF;
    ELSE
        SELECT * INTO v_row FROM df_runtime.table_host_placements h
         WHERE h.placement_id = p_placement_id AND h.session_id = p_session_id
           AND h.tenant_id = v_session.tenant_id AND h.campaign_id = v_session.campaign_id
           AND h.state <> 'released';
        IF NOT FOUND OR NOT df_runtime.table_fence_ok(p_placement_id) THEN
            RETURN QUERY SELECT 'refused'::text, 'authority_changed'::text;
            RETURN;
        END IF;
        IF v_row.ended_outcome IS DISTINCT FROM p_cause THEN
            RETURN QUERY SELECT 'refused'::text, 'end_not_committed'::text;
            RETURN;
        END IF;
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

CREATE FUNCTION df_runtime.table_cancel_lobby(
    p_epoch bigint, p_session_id bytea, p_placement_id bytea)
RETURNS TABLE (out_result text, out_reason text)
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
    SELECT e.out_result, e.out_reason
      FROM df_runtime.table_session_end(p_epoch, p_session_id, 'cancel', p_placement_id, NULL) e
$$;

-- 9. Every live placement, in full, so a new placer holding a new epoch can rebuild its loop from
-- the rows alone (2.0).
CREATE FUNCTION df_runtime.table_live(p_epoch bigint)
RETURNS TABLE (out_placement_id bytea, out_session_id bytea, out_tenant_id bytea,
               out_campaign_id bytea, out_account_id bytea, out_slot integer, out_port integer,
               out_control_port integer, out_generation bigint, out_revision text,
               out_root_id text, out_state text, out_desired_process text, out_desired_seq bigint,
               out_intent text, out_intent_id bytea, out_restart_pending boolean, out_claimed_recovery_epoch bigint,
               out_claimed_claim_seq bigint, out_invocation_id text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    RETURN QUERY
    SELECT h.placement_id, h.session_id, h.tenant_id, h.campaign_id, h.account_id, h.slot, h.port,
           h.control_port, h.generation, h.revision, h.root_id, h.state, h.desired_process,
           h.desired_seq, h.intent, h.intent_id, h.restart_pending, h.claimed_recovery_epoch,
           h.claimed_claim_seq, h.invocation_id
      FROM df_runtime.table_host_placements h
     WHERE h.state <> 'released'
     ORDER BY h.requested_at;
END $$;


-- 8. A lapsed placer lease is not renewed; another holder takes it over.
CREATE OR REPLACE FUNCTION df_runtime.table_placer_renew(p_epoch bigint, p_lease_seconds integer)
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
     WHERE epoch = p_epoch AND lease_until > clock_timestamp();
    GET DIAGNOSTICS v_updated = ROW_COUNT;
    RETURN v_updated = 1;
END $$;

-- 6. Lobby reservation renewal. A reservation with less than half its life left is renewed by a
-- phone seen (`table_presence`) or by `ready` (`table_advance`) as one more `open_lobby_reservation`
-- command, which commerce applies like the first (extending the reservation). The directory's own
-- expiry moves only when commerce answers `applied`, so it never outlives the ledger's.
CREATE FUNCTION df_runtime.table_renew_reservation(p_session_id bytea) RETURNS void
LANGUAGE plpgsql VOLATILE
SET search_path = pg_catalog, df_runtime, pg_temp
AS $$
DECLARE
    v_funding df_runtime.table_session_funding%ROWTYPE;
BEGIN
    SELECT * INTO v_funding FROM df_runtime.table_session_funding f WHERE f.session_id = p_session_id;
    IF NOT FOUND OR v_funding.state <> 'reserved' OR v_funding.reservation_ttl_seconds IS NULL
       OR v_funding.reservation_expires_at >= clock_timestamp()
              + make_interval(secs => v_funding.reservation_ttl_seconds / 2) THEN
        RETURN;
    END IF;
    PERFORM 1 FROM df_runtime.table_sessions t
     WHERE t.session_id = p_session_id AND t.phase = 'lobby' FOR UPDATE;
    IF NOT FOUND OR df_runtime.table_funding_pending(p_session_id) THEN
        RETURN;
    END IF;
    BEGIN
        PERFORM df_runtime.table_append_command(
            p_session_id, 'open_lobby_reservation', NULL, v_funding.reservation_ttl_seconds);
    EXCEPTION WHEN SQLSTATE 'DF011' THEN
        NULL;
    END;
END $$;

CREATE OR REPLACE FUNCTION df_runtime.table_presence(
    p_epoch bigint, p_session_id bytea, p_phones boolean)
RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_check_epoch(p_epoch);
    -- The session lock first, as an End takes it before the presence row.
    PERFORM 1 FROM df_runtime.table_sessions t WHERE t.session_id = p_session_id FOR UPDATE;
    INSERT INTO df_runtime.table_session_presence (session_id, opened_at, last_phone_seen_at)
    VALUES (p_session_id, clock_timestamp(), CASE WHEN p_phones THEN clock_timestamp() END)
    ON CONFLICT (session_id) DO UPDATE
       SET last_phone_seen_at = clock_timestamp()
     WHERE p_phones AND (df_runtime.table_session_presence.last_phone_seen_at IS NULL
        OR df_runtime.table_session_presence.last_phone_seen_at
           < clock_timestamp() - interval '1 minute');
    IF p_phones THEN
        PERFORM df_runtime.table_renew_reservation(p_session_id);
    END IF;
END $$;

-- 6. `ready` asks for a renewal; it no longer moves the local expiry by itself.
CREATE OR REPLACE FUNCTION df_runtime.table_advance(p_epoch bigint, p_placement_id bytea, p_to text)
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
        PERFORM df_runtime.table_renew_reservation(v_row.session_id);
    END IF;
    RETURN p_to;
END $$;

-- 6. An applied reservation (a renewal included) never moves a running or closed funding back.
CREATE OR REPLACE FUNCTION df_runtime.table_funding_result(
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
             WHERE f.session_id = p_session_id
               AND f.state IN ('none', 'reserved');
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

-- 4. The view says whether the queue entry is blocked behind a full command list.
DROP FUNCTION df_runtime.table_view(bytea);
CREATE FUNCTION df_runtime.table_view(p_session_id bytea)
RETURNS TABLE (out_placement_id bytea, out_generation bigint, out_state text, out_intent text,
               out_desired_process text, out_restart_pending boolean, out_release_cause text,
               out_ended_outcome text, out_requested_at timestamptz, out_ready_at timestamptz,
               out_released_at timestamptz, out_last_heartbeat_at timestamptz,
               out_last_observed_at timestamptz, out_queue_position integer,
               out_session_phase text, out_funding_state text, out_decision_state text,
               out_decision_reason text, out_last_phone_seen_at timestamptz,
               out_queue_blocked boolean)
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
           p.last_phone_seen_at,
           EXISTS (SELECT 1 FROM df_runtime.table_placement_queue qb
                    WHERE qb.session_id = t.session_id AND qb.blocked_reason IS NOT NULL)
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

-- Ownership and grants. The placer role gets an explicit allowlist; whatever it held before is
-- revoked first, so a function added by prefix or by mistake is never executable by it.
SELECT df_meta.adopt_objects();

DO $$
DECLARE
    v_name text;
BEGIN
    REVOKE ALL ON ALL FUNCTIONS IN SCHEMA df_runtime FROM df_table_placer;
    GRANT USAGE ON SCHEMA df_runtime TO df_table_placer;
    FOREACH v_name IN ARRAY ARRAY['table_takeover', 'table_placer_renew', 'table_worker_register',
        'table_queue_enter', 'table_queue_cancel', 'table_place', 'table_claim', 'table_renew',
        'table_advance', 'table_observe', 'table_set_desired', 'table_begin_intent',
        'table_clear_intent', 'table_record_ended', 'table_release_clean',
        'table_confirm_released', 'table_expired', 'table_replace', 'table_funding_next',
        'table_funding_result', 'table_start', 'table_session_activate', 'table_abort_start',
        'table_check_party', 'table_session_end', 'table_cancel_lobby', 'table_new_links',
        'table_presence', 'table_idle_due', 'table_sweep', 'table_view', 'table_operation',
        'table_reconstruction_deadline', 'table_live']
    LOOP
        EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO df_table_placer',
            (SELECT p.oid::regprocedure::text FROM pg_proc p JOIN pg_namespace n
                 ON n.oid = p.pronamespace
              WHERE n.nspname = 'df_runtime' AND p.proname = v_name));
    END LOOP;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_control') THEN
        GRANT EXECUTE ON FUNCTION df_runtime.table_cutover_record(text, text) TO df_control;
    END IF;
END $$;
