-- Live tables, admin controls phase D1 (planning/live-tables.md 2.1-2.5): the operator reads of the
-- placement directory, and `intent_at`, when the standing intent was set. Every read takes no
-- epoch, changes nothing and returns no secret: no token digest, key root, port, control port,
-- fence or invocation id. Applied after 0086 (hosted list order).

-- 1. When the standing intent was set. Kept with the intent: a release keeps both, as it keeps the
-- intent; `table_begin_intent` sets it with every intent it stores, `table_clear_intent` clears it.
ALTER TABLE df_runtime.table_host_placements ADD COLUMN intent_at timestamptz;
UPDATE df_runtime.table_host_placements SET intent_at = requested_at WHERE intent <> 'none';
ALTER TABLE df_runtime.table_host_placements
    ADD CONSTRAINT table_host_placements_intent_at CHECK ((intent = 'none') = (intent_at IS NULL));

CREATE OR REPLACE FUNCTION df_runtime.table_begin_intent(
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
       SET intent = p_intent, intent_id = p_intent_id, intent_at = clock_timestamp(),
           restart_pending = restart_pending OR p_intent = 'restart'
     WHERE placement_id = p_placement_id;
    RETURN QUERY SELECT true, p_intent, p_intent_id, NULL::text;
END $$;

CREATE OR REPLACE FUNCTION df_runtime.table_clear_intent(
    p_epoch bigint, p_placement_id bytea, p_intent_id bytea)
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
       SET intent = 'none', intent_id = NULL, intent_at = NULL, restart_pending = false
     WHERE placement_id = p_placement_id AND state <> 'released' AND intent_id = p_intent_id
       AND ended_outcome IS NULL;
    GET DIAGNOSTICS v_updated = ROW_COUNT;
    RETURN v_updated = 1;
END $$;

-- 2. The fleet header (2.1), over all rows: the placer lease, the table machines' slots and the
-- queue. A table machine is a worker named `table-<machine>` (`table_worker_register`).
CREATE FUNCTION df_runtime.table_operator_fleet()
RETURNS TABLE (out_now timestamptz, out_placer_holder text, out_placer_lease_until timestamptz,
               out_machines text[], out_slots_used integer[], out_slots_total integer[],
               out_queue_length integer, out_queue_oldest_at timestamptz,
               out_queue_blocked integer)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    RETURN QUERY
    SELECT clock_timestamp(), l.holder, l.lease_until,
           COALESCE(m.names, ARRAY[]::text[]), COALESCE(m.used, ARRAY[]::integer[]),
           COALESCE(m.total, ARRAY[]::integer[]), q.length, q.oldest, q.blocked
      FROM (SELECT 1) AS one
      LEFT JOIN df_runtime.table_placer_lease l ON true
      LEFT JOIN LATERAL (
          SELECT array_agg(substr(w.name, 7) ORDER BY w.name) AS names,
                 array_agg((SELECT count(*)::integer FROM df_runtime.table_host_placements h
                             WHERE h.worker_id = w.worker_id AND h.state <> 'released')
                           ORDER BY w.name) AS used,
                 array_agg(w.slots_total ORDER BY w.name) AS total
            FROM df_runtime.workers w
           WHERE w.name LIKE 'table-%') m ON true
      CROSS JOIN LATERAL (
          SELECT count(*)::integer AS length, min(q2.entered_at) AS oldest,
                 (count(*) FILTER (WHERE q2.blocked_reason IS NOT NULL))::integer AS blocked
            FROM df_runtime.table_placement_queue q2) q;
END $$;

-- 3. The list (2.2) and, with `p_session`, one session whatever its state (the exact search and
-- the detail's summary, 2.3). Listed: open sessions with a live row, a queue entry, or a newest
-- row released with a crash cause (no time window). Bounded by `p_limit`; the caller asks for one
-- more than it shows to learn that the set was truncated. Stalest first, so a truncated list keeps
-- the tables most likely to need attention.
CREATE FUNCTION df_runtime.table_operator_tables(
    p_session_id bytea, p_limit integer, p_window_seconds integer)
RETURNS TABLE (out_now timestamptz, out_session_id bytea, out_tenant_id bytea,
               out_campaign_id bytea, out_account_id bytea, out_phase text, out_funding_state text,
               out_placement_id bytea, out_generation bigint, out_state text, out_intent text,
               out_intent_at timestamptz, out_restart_pending boolean, out_machine text,
               out_slot integer, out_revision text, out_requested_at timestamptz,
               out_ready_at timestamptz, out_released_at timestamptz, out_release_cause text,
               out_ended_outcome text, out_last_heartbeat_at timestamptz,
               out_queue_position integer, out_queue_entered_at timestamptz,
               out_queue_blocked text, out_last_phone_seen_at timestamptz,
               out_unclean_in_window integer, out_funding_pending integer,
               out_funding_pending_since timestamptz, out_funding_attempts integer,
               out_decision_state text, out_decision_attempt integer, out_decision_reason text,
               out_roster_size integer, out_end_cause text, out_ended_at timestamptz)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    PERFORM df_runtime.table_require_span(p_window_seconds, 'restart window');
    IF p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 1001
       OR (p_session_id IS NOT NULL AND octet_length(p_session_id) <> 16) THEN
        RAISE EXCEPTION 'operator read' USING ERRCODE = '22023';
    END IF;
    RETURN QUERY
    SELECT clock_timestamp(), t.session_id, t.tenant_id, t.campaign_id,
           COALESCE(h.account_id, q.account_id, df_runtime.table_host_account(t.campaign_id)),
           t.phase, f.state, h.placement_id, h.generation, h.state, h.intent, h.intent_at,
           h.restart_pending, substr(w.name, 7), h.slot, h.revision, h.requested_at, h.ready_at,
           h.released_at, h.release_cause, h.ended_outcome, h.last_heartbeat_at,
           df_runtime.table_queue_position(t.session_id), q.entered_at, q.blocked_reason,
           p.last_phone_seen_at,
           (SELECT count(*)::integer FROM df_runtime.table_host_placements u
             WHERE u.session_id = t.session_id AND u.release_cause <> 'clean'
               AND u.released_at > clock_timestamp() - make_interval(secs => p_window_seconds)),
           c.pending, c.since, c.attempts, d.state, d.attempt, d.reason, cardinality(d.roster),
           e.cause, e.ended_at
      FROM df_runtime.table_sessions t
      LEFT JOIN LATERAL (SELECT * FROM df_runtime.table_host_placements h2
                          WHERE h2.session_id = t.session_id
                          ORDER BY h2.generation DESC LIMIT 1) h ON true
      LEFT JOIN df_runtime.workers w ON w.worker_id = h.worker_id
      LEFT JOIN df_runtime.table_placement_queue q ON q.session_id = t.session_id
      LEFT JOIN df_runtime.table_session_funding f ON f.session_id = t.session_id
      LEFT JOIN df_runtime.table_session_presence p ON p.session_id = t.session_id
      LEFT JOIN LATERAL (SELECT count(*)::integer AS pending, min(c2.created_at) AS since,
                                COALESCE(max(c2.attempts), 0) AS attempts
                           FROM df_runtime.table_funding_commands c2
                          WHERE c2.session_id = t.session_id AND c2.state = 'pending') c ON true
      LEFT JOIN LATERAL (SELECT * FROM df_runtime.table_start_decisions d2
                          WHERE d2.session_id = t.session_id
                          ORDER BY d2.attempt DESC LIMIT 1) d ON true
      LEFT JOIN df_runtime.table_session_ends e ON e.session_id = t.session_id
     WHERE (p_session_id IS NOT NULL AND t.session_id = p_session_id)
        OR (p_session_id IS NULL AND t.phase <> 'ended'
            AND ((h.placement_id IS NOT NULL AND h.state <> 'released')
                 OR q.session_id IS NOT NULL
                 OR (h.state = 'released' AND h.release_cause <> 'clean')))
     ORDER BY COALESCE(h.last_heartbeat_at, h.released_at, h.requested_at, q.entered_at,
                       t.created_at), t.session_id
     LIMIT p_limit;
END $$;

-- 4. The detail's history (2.3): the session's placement rows, newest first (at most 50).
CREATE FUNCTION df_runtime.table_operator_placements(p_session_id bytea)
RETURNS TABLE (out_placement_id bytea, out_generation bigint, out_state text, out_intent text,
               out_intent_at timestamptz, out_restart_pending boolean, out_machine text,
               out_slot integer, out_revision text, out_requested_at timestamptz,
               out_ready_at timestamptz, out_released_at timestamptz, out_release_cause text,
               out_ended_outcome text, out_last_heartbeat_at timestamptz)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    RETURN QUERY
    SELECT h.placement_id, h.generation, h.state, h.intent, h.intent_at, h.restart_pending,
           substr(w.name, 7), h.slot, h.revision, h.requested_at, h.ready_at, h.released_at,
           h.release_cause, h.ended_outcome, h.last_heartbeat_at
      FROM df_runtime.table_host_placements h
      LEFT JOIN df_runtime.workers w ON w.worker_id = h.worker_id
     WHERE h.session_id = p_session_id
     ORDER BY h.generation DESC
     LIMIT 50;
END $$;

-- 5. The detail's funding command list (2.3), newest first (at most 50); no amounts exist here.
CREATE FUNCTION df_runtime.table_operator_commands(p_session_id bytea)
RETURNS TABLE (out_seq bigint, out_op text, out_state text, out_attempts integer,
               out_refusal text, out_created_at timestamptz, out_resolved_at timestamptz)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, df_runtime, df_meta, pg_temp
AS $$
BEGIN
    PERFORM df_runtime.require_service();
    RETURN QUERY
    SELECT c.seq, c.op, c.state, c.attempts, c.refusal, c.created_at, c.resolved_at
      FROM df_runtime.table_funding_commands c
     WHERE c.session_id = p_session_id
     ORDER BY c.seq DESC
     LIMIT 50;
END $$;

-- Ownership and grants: the new reads join the placer role's explicit allowlist (0086).
SELECT df_meta.adopt_objects();

GRANT EXECUTE ON FUNCTION df_runtime.table_operator_fleet() TO df_table_placer;
GRANT EXECUTE ON FUNCTION df_runtime.table_operator_tables(bytea, integer, integer)
    TO df_table_placer;
GRANT EXECUTE ON FUNCTION df_runtime.table_operator_placements(bytea) TO df_table_placer;
GRANT EXECUTE ON FUNCTION df_runtime.table_operator_commands(bytea) TO df_table_placer;
