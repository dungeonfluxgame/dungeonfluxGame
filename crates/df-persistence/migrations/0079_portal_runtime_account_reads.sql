-- What the hosted account pages read that the provisioned portal runtime login
-- (`df_portal_runtime`, deploy/demo/provision-portal-db.sh) could not: the customer's character
-- library, and the table sessions (a forced-row-security table: the login is given two narrow
-- definer functions, as 0061 does, never the table). Only when the deployment created the role:
-- development databases connect as a superuser.

-- The open (not ended) table session of each campaign asked about.
CREATE FUNCTION df_runtime.portal_live_sessions(p_campaigns bytea[])
RETURNS TABLE (campaign_id bytea, session_id bytea)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $$
    SELECT s.campaign_id, s.session_id FROM df_runtime.table_sessions s
     WHERE s.campaign_id = ANY(p_campaigns) AND s.phase <> 'ended'
$$;

-- When each session asked about ended (milliseconds since the epoch), if it has.
CREATE FUNCTION df_runtime.portal_session_ends(p_sessions bytea[])
RETURNS TABLE (session_id bytea, ended_at_ms bigint)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $$
    SELECT s.session_id, (extract(epoch FROM s.ended_at) * 1000)::bigint
      FROM df_runtime.table_sessions s WHERE s.session_id = ANY(p_sessions)
$$;

REVOKE ALL ON FUNCTION df_runtime.portal_live_sessions(bytea[]) FROM PUBLIC;
REVOKE ALL ON FUNCTION df_runtime.portal_session_ends(bytea[]) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_runtime_definer') THEN
        ALTER FUNCTION df_runtime.portal_live_sessions(bytea[]) OWNER TO df_runtime_definer;
        ALTER FUNCTION df_runtime.portal_session_ends(bytea[]) OWNER TO df_runtime_definer;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_portal_runtime') THEN
        GRANT USAGE ON SCHEMA df_runtime TO df_portal_runtime;
        GRANT EXECUTE ON FUNCTION df_runtime.portal_live_sessions(bytea[]) TO df_portal_runtime;
        GRANT EXECUTE ON FUNCTION df_runtime.portal_session_ends(bytea[]) TO df_portal_runtime;
        GRANT USAGE ON SCHEMA library TO df_portal_runtime;
        GRANT SELECT ON library.character_template, library.template_revision
            TO df_portal_runtime;
    END IF;
END
$$;
