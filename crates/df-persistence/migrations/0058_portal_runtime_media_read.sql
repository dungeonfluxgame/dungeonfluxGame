-- The provisioned portal runtime login (`df_portal_runtime`, deploy/demo/provision-portal-db.sh)
-- reads a campaign's media totals for the campaign overview (`media.quota_usage`, #1203) and checks
-- the media catalog's migration ledger when it opens that read. Read only, and only when the
-- deployment created the role: development databases connect as a superuser and have no such role.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_portal_runtime') THEN
        GRANT USAGE ON SCHEMA media TO df_portal_runtime;
        GRANT SELECT ON media.schema_migration, media.quota_usage, media.asset, media.asset_variant
            TO df_portal_runtime;
    END IF;
END
$$;
