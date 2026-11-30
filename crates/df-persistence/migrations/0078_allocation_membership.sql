-- Whether a payer may put credit into a session's pot: an active member of the session's active
-- campaign. The allocation flow calls it inside its own transaction, after its finance locks, so
-- the answer holds until the allocation commits: the campaign row and the member row are held
-- FOR SHARE (campaign then member, after the finance locks, the order host funding uses in 0031),
-- and a member removed or leaving waits for the allocation or is refused by it. The finance role
-- reads no campaign table, so the check is a definer function.
CREATE FUNCTION finance.allocation_member(p_session bytea, p_account bytea) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_campaign bytea;
BEGIN
    SELECT s.campaign_id INTO v_campaign FROM finance.session_funding s WHERE s.session_id = p_session;
    IF v_campaign IS NULL THEN
        RETURN false;
    END IF;
    PERFORM 1 FROM campaigns.campaign c WHERE c.campaign_id = v_campaign AND c.status = 'active' FOR SHARE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;
    PERFORM 1 FROM campaigns.campaign_member m
     WHERE m.campaign_id = v_campaign AND m.account_id = p_account AND m.status = 'active' FOR SHARE;
    RETURN FOUND;
END $$;
REVOKE ALL ON FUNCTION finance.allocation_member(bytea, bytea) FROM PUBLIC;

DO $$
DECLARE v_role text;
BEGIN
    FOREACH v_role IN ARRAY ARRAY['df_finance', 'df_portal_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = v_role) THEN
            EXECUTE format('GRANT EXECUTE ON FUNCTION finance.allocation_member(bytea, bytea) TO %I', v_role);
        END IF;
    END LOOP;
END $$;
