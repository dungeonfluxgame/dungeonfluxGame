-- The one-table-per-host rule is checked inside the campaign store's own transactions (host
-- transfer, account-closure handover, unarchive, withdrawing an unopened campaign). The store's
-- role reads no runtime table (they are forced-row-security tables), so it asks through these two
-- definer functions, owned by the runtime definer like every other df_runtime function.

-- Whether the account hosts a live (not ended) table in an active campaign other than p_campaign.
CREATE FUNCTION df_runtime.host_has_other_live_table(p_host bytea, p_campaign bytea) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $$
    SELECT EXISTS (
        SELECT 1 FROM df_runtime.table_sessions s
        JOIN campaigns.campaign_member m ON m.campaign_id = s.campaign_id
            AND m.role = 'host' AND m.status = 'active'
        JOIN campaigns.campaign c ON c.campaign_id = s.campaign_id AND c.status = 'active'
        WHERE m.account_id = p_host AND s.campaign_id <> p_campaign AND s.phase <> 'ended')
$$;

-- Whether the campaign has ever had a session, in any phase.
CREATE FUNCTION df_runtime.campaign_has_session(p_campaign bytea) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $$
    SELECT EXISTS (SELECT 1 FROM df_runtime.table_sessions WHERE campaign_id = p_campaign)
$$;

REVOKE ALL ON FUNCTION df_runtime.host_has_other_live_table(bytea,bytea) FROM PUBLIC;
REVOKE ALL ON FUNCTION df_runtime.campaign_has_session(bytea) FROM PUBLIC;

DO $$
DECLARE v_role text;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_runtime_definer') THEN
        ALTER FUNCTION df_runtime.host_has_other_live_table(bytea,bytea) OWNER TO df_runtime_definer;
        ALTER FUNCTION df_runtime.campaign_has_session(bytea) OWNER TO df_runtime_definer;
        GRANT USAGE ON SCHEMA campaigns TO df_runtime_definer;
        GRANT SELECT ON campaigns.campaign, campaigns.campaign_member TO df_runtime_definer;
    END IF;
    -- The campaign store's role, the accounts role (closure runs the campaign side inside its transaction), and the provisioned portal runtime login when the deployment
    -- created it.
    FOREACH v_role IN ARRAY ARRAY['df_campaigns', 'df_accounts', 'df_portal_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = v_role) THEN
            EXECUTE format('GRANT USAGE ON SCHEMA df_runtime TO %I', v_role);
            EXECUTE format('GRANT EXECUTE ON FUNCTION df_runtime.host_has_other_live_table(bytea,bytea) TO %I', v_role);
            EXECUTE format('GRANT EXECUTE ON FUNCTION df_runtime.campaign_has_session(bytea) TO %I', v_role);
        END IF;
    END LOOP;
END
$$;
