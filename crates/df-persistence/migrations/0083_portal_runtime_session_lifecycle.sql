-- What the provisioned portal runtime login (`df_portal_runtime`) needs to run a table's lifecycle
-- through the session directory: read and open table sessions, start one under the owner's fence.
-- The runtime tables are forced-row-security tables, so besides the table privileges the login
-- gets a policy of its own on exactly the two tables it uses, and execute on the two fence
-- functions Start calls. Nothing else in `df_runtime` is opened to it. Only when the deployment
-- created the role: development databases connect as a superuser.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_portal_runtime') THEN
        GRANT USAGE ON SCHEMA df_runtime TO df_portal_runtime;
        GRANT SELECT, INSERT ON df_runtime.table_sessions TO df_portal_runtime;
        GRANT UPDATE (phase, ended_at) ON df_runtime.table_sessions TO df_portal_runtime;
        GRANT SELECT ON df_runtime.campaign_owners TO df_portal_runtime;
        CREATE POLICY portal_runtime_sessions ON df_runtime.table_sessions
            FOR ALL TO df_portal_runtime USING (true) WITH CHECK (true);
        CREATE POLICY portal_runtime_owners ON df_runtime.campaign_owners
            FOR SELECT TO df_portal_runtime USING (true);
        GRANT EXECUTE ON FUNCTION df_runtime.enter_service() TO df_portal_runtime;
        GRANT EXECUTE ON FUNCTION df_runtime.fence_current(bytea, bytea, bigint, bigint, bytea,
            df_runtime.fence_path) TO df_portal_runtime;
    END IF;
END
$$;
