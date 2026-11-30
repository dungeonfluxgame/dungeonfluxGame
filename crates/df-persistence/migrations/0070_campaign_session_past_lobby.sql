-- Whether a campaign's session is past the lobby: preparing with funding open (paid work may be
-- admitted), or playing (active, paused, settling). An idle lobby, and preparing with funding not
-- open, are not, so a non-host owner who cannot end a lobby is never locked out of archive and
-- delete by one (planning/campaigns-and-table-research.md, "Archive and delete with a session").
-- A definer function owned by the runtime definer, like the other host-table checks (0061, 0062):
-- the campaign store's role reads no runtime table.
CREATE FUNCTION df_runtime.campaign_session_past_lobby(p_campaign bytea) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $$
    SELECT EXISTS (SELECT 1 FROM df_runtime.table_sessions s
        WHERE s.campaign_id = p_campaign
          AND (s.phase NOT IN ('scheduled', 'lobby', 'preparing', 'ended')
               OR (s.phase = 'preparing' AND EXISTS (SELECT 1 FROM finance.session_funding f
                    WHERE f.session_id = s.session_id AND f.status = 'open'))))
$$;
REVOKE ALL ON FUNCTION df_runtime.campaign_session_past_lobby(bytea) FROM PUBLIC;

DO $$
DECLARE v_role text;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_runtime_definer') THEN
        ALTER FUNCTION df_runtime.campaign_session_past_lobby(bytea) OWNER TO df_runtime_definer;
        GRANT USAGE ON SCHEMA finance TO df_runtime_definer;
        GRANT SELECT ON finance.session_funding TO df_runtime_definer;
    END IF;
    FOREACH v_role IN ARRAY ARRAY['df_campaigns', 'df_accounts', 'df_portal_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = v_role) THEN
            EXECUTE format('GRANT USAGE ON SCHEMA df_runtime TO %I', v_role);
            EXECUTE format('GRANT EXECUTE ON FUNCTION df_runtime.campaign_session_past_lobby(bytea) TO %I', v_role);
        END IF;
    END LOOP;
END
$$;
