-- One lock order for account, campaign and session rows: (1) account rows, (2) the campaign row,
-- (3) the session row, then the campaign's child rows. Start (df-hosted `Sessions::start_session`),
-- host cancellation (below), host transfer, closure handover and unarchive all follow it. Host
-- cancellation used to take the session row before the campaign row; this replaces
-- `finance.lock_host_funding` (owner and grants are kept by CREATE OR REPLACE).
CREATE OR REPLACE FUNCTION finance.lock_host_funding(p_session bytea, p_account bytea) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, finance, pg_temp AS $$
BEGIN
    PERFORM finance.lock_host_session(p_session);
    PERFORM 1 FROM accounts.account WHERE account_id = p_account FOR SHARE;
    PERFORM finance.lock_flow_allocate(jsonb_build_object('payer', encode(p_account, 'hex'),
                                                        'session', encode(p_session, 'hex')));
    PERFORM 1 FROM campaigns.campaign c JOIN df_runtime.table_sessions s
        ON s.campaign_id = c.campaign_id AND s.tenant_id = c.tenant_id
        WHERE s.session_id = p_session FOR SHARE OF c;
    PERFORM 1 FROM df_runtime.table_sessions WHERE session_id = p_session FOR SHARE;
    PERFORM 1 FROM campaigns.campaign_member m JOIN df_runtime.table_sessions s
        ON s.campaign_id = m.campaign_id WHERE s.session_id = p_session
        AND m.role = 'host' AND m.status = 'active' FOR SHARE OF m;
END $$;

-- Why a host's cancellation did nothing, independent of any price and of finance's closure rows:
-- 'not_host' (no such session, not its active host, host or payer not active), 'ended', 'lobby'
-- or 'started'.
CREATE FUNCTION finance.host_lobby_cancel_state(p_session bytea, p_account bytea) RETURNS text
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE v_phase text; v_campaign bytea; v_tenant bytea;
BEGIN
    SELECT s.phase, s.campaign_id, s.tenant_id INTO v_phase, v_campaign, v_tenant
        FROM df_runtime.table_sessions s WHERE s.session_id = p_session;
    IF NOT FOUND OR NOT EXISTS (
        SELECT 1 FROM campaigns.campaign c JOIN campaigns.campaign_member m USING (campaign_id)
            JOIN accounts.account a ON a.account_id = m.account_id
            LEFT JOIN finance.payer p ON p.account_id = a.account_id
            WHERE c.campaign_id = v_campaign AND c.tenant_id = v_tenant AND c.status = 'active'
                AND m.account_id = p_account AND m.role = 'host' AND m.status = 'active'
                AND a.status = 'active' AND coalesce(p.standing = 'active', true)
    ) THEN RETURN 'not_host'; END IF;
    RETURN CASE v_phase WHEN 'ended' THEN 'ended' WHEN 'lobby' THEN 'lobby' ELSE 'started' END;
END $$;
ALTER FUNCTION finance.host_lobby_cancel_state(bytea,bytea) OWNER TO df_finance_definer;
REVOKE ALL ON FUNCTION finance.host_lobby_cancel_state(bytea,bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.host_lobby_cancel_state(bytea,bytea) TO df_finance;

-- Whether the campaign has a live (not ended) session, for the campaign store's host-change guards
-- (the store's role reads no runtime table).
CREATE FUNCTION df_runtime.campaign_has_live_session(p_campaign bytea) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp AS $$
    SELECT EXISTS (SELECT 1 FROM df_runtime.table_sessions
        WHERE campaign_id = p_campaign AND phase <> 'ended')
$$;
REVOKE ALL ON FUNCTION df_runtime.campaign_has_live_session(bytea) FROM PUBLIC;

DO $$
DECLARE v_role text;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_runtime_definer') THEN
        ALTER FUNCTION df_runtime.campaign_has_live_session(bytea) OWNER TO df_runtime_definer;
    END IF;
    FOREACH v_role IN ARRAY ARRAY['df_campaigns', 'df_accounts', 'df_portal_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = v_role) THEN
            EXECUTE format('GRANT USAGE ON SCHEMA df_runtime TO %I', v_role);
            EXECUTE format('GRANT EXECUTE ON FUNCTION df_runtime.campaign_has_live_session(bytea) TO %I', v_role);
        END IF;
    END LOOP;
END
$$;
