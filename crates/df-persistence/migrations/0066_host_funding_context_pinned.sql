-- Once a session's funding is open, its price version and hourly rate are the ones it was opened
-- with (finance.session_funding), not the latest published price: the quote shown, the consent
-- check in Rust (`host_funding::record_consent`) and `finance.record_host_consent` then all judge
-- the same version, so a retry of the pinned consent is not refused after a newer price publishes.
-- Replaces `finance.host_funding_context` from 0031 (owner and grants are kept).
CREATE OR REPLACE FUNCTION finance.host_funding_context(p_session bytea, p_account bytea, p_now bigint)
RETURNS TABLE (campaign_id bytea, tenant_id bytea, phase text, is_active boolean,
    payer_active boolean, price_version_id bytea, hourly_micro_dollars bigint,
    available_micro_dollars bigint)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, finance, pg_temp AS $$
    SELECT c.campaign_id, c.tenant_id, s.phase,
           c.status = 'active' AND b.status = 'active', coalesce(p.standing = 'active', true),
           coalesce(f.price_version_id, v.price_version_id),
           coalesce(f.hourly_ceiling_micro_dollars,
              CASE WHEN c.spend_preset = 'custom' THEN c.custom_hourly_micro_dollars
                   ELSE (v.presets #>> ARRAY[c.spend_preset, 'hourly_ceiling_micro_dollars'])::bigint END),
           coalesce((SELECT sum(a.natural_micro_dollars)::bigint
              FROM finance.account_balance a JOIN finance.account_key k USING (key_id)
              JOIN finance.funding_lot l ON l.lot_id = k.lot_id
              WHERE k.payer_account_id = p_account AND k.code IN (2110,2210)
                AND l.state = 'active' AND l.currency = 'USD'
                AND (l.expires_at_ms IS NULL OR l.expires_at_ms > p_now)), 0)
      FROM df_runtime.table_sessions s
      JOIN campaigns.campaign c ON c.campaign_id = s.campaign_id AND c.tenant_id = s.tenant_id
      JOIN campaigns.campaign_member m ON m.campaign_id = c.campaign_id
           AND m.account_id = p_account AND m.role = 'host' AND m.status = 'active'
      JOIN accounts.account b ON b.account_id = p_account
      LEFT JOIN finance.payer p ON p.account_id = p_account
      LEFT JOIN finance.session_funding f ON f.session_id = p_session
      LEFT JOIN LATERAL (SELECT * FROM finance.price_version
          WHERE status = 'published' AND currency = 'USD' AND effective_from_ms <= p_now
          ORDER BY effective_from_ms DESC, price_version_id DESC LIMIT 1) v ON true
     WHERE s.session_id = p_session AND NOT EXISTS (SELECT 1 FROM finance.host_session_close x WHERE x.session_id = p_session)
$$;
