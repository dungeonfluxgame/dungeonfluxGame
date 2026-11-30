-- The pace a table was opened at, recorded with its funding. The hourly maximum a funding pins
-- cannot say whether the host chose a preset or a custom rate that happens to equal one, and the
-- campaign's own setting can change afterwards; this row is written in the transaction that opens
-- the funding, from the campaign's setting at that moment, and never changes.
CREATE TABLE finance.session_pace (
    session_id bytea PRIMARY KEY REFERENCES finance.session_funding (session_id),
    pace text NOT NULL CHECK (pace IN ('story', 'immersive', 'cinematic', 'custom')),
    recorded_at_ms bigint NOT NULL CHECK (recorded_at_ms >= 0)
);

CREATE FUNCTION finance.record_session_pace(p_session bytea) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, finance, pg_temp AS $$
BEGIN
    INSERT INTO finance.session_pace (session_id, pace, recorded_at_ms)
    SELECT s.session_id, c.spend_preset, finance.now_ms()
      FROM finance.session_funding s
      JOIN campaigns.campaign c ON c.campaign_id = s.campaign_id
     WHERE s.session_id = p_session
    ON CONFLICT (session_id) DO NOTHING;
END $$;
REVOKE ALL ON FUNCTION finance.record_session_pace(bytea) FROM PUBLIC;

DO $$
DECLARE v_role text;
BEGIN
    FOREACH v_role IN ARRAY ARRAY['df_finance', 'df_portal_runtime'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = v_role) THEN
            EXECUTE format('GRANT SELECT ON finance.session_pace TO %I', v_role);
            EXECUTE format('GRANT EXECUTE ON FUNCTION finance.record_session_pace(bytea) TO %I', v_role);
        END IF;
    END LOOP;
END $$;

-- Closing a table releases the credit of every allocation on it. Allocating takes the payer's row
-- and then the table's funding row; closing used to take the funding row first and the payers
-- after, so a close and an allocation by a contributor could wait on each other. Closing now takes
-- the table's flight lock and then every allocating payer's row, in payer order, before anything
-- else, which is the order allocating can wait in. Returns the payers it locked.
CREATE FUNCTION finance.lock_close_payers(p_session bytea) RETURNS bytea[]
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, finance, pg_temp AS $$
DECLARE
    v_payers bytea[];
BEGIN
    PERFORM finance.lock_host_session(p_session);
    SELECT coalesce(array_agg(locked.account_id ORDER BY locked.account_id), '{}'::bytea[])
      INTO v_payers
      FROM (SELECT p.account_id FROM finance.payer p
             WHERE p.account_id IN (SELECT a.payer_account_id FROM finance.allocation a
                                     WHERE a.session_id = p_session)
             ORDER BY p.account_id FOR UPDATE) locked;
    RETURN v_payers;
END $$;
REVOKE ALL ON FUNCTION finance.lock_close_payers(bytea) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance_definer') THEN
        ALTER FUNCTION finance.lock_close_payers(bytea) OWNER TO df_finance_definer;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance') THEN
        GRANT EXECUTE ON FUNCTION finance.lock_close_payers(bytea) TO df_finance;
    END IF;
END $$;
