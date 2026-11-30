-- `cancel_host_lobby` is the ledger authority's function (it runs as df_finance_definer and locks
-- finance rows), so it does not belong in `df_runtime`, whose functions the runtime definer owns
-- (the runtime catalog test checks this). Moving it keeps its owner, body and grants.
ALTER FUNCTION df_runtime.cancel_host_lobby(bytea,bytea) SET SCHEMA finance;

-- The replay marker table lives in df_runtime, so the runtime definer owns it like every other
-- object there; the finance definer keeps the grants it was given in 0031.
ALTER TABLE df_runtime.host_lobby_cancel OWNER TO df_runtime_definer;

-- Imagery definer functions (0040-0055) fixed `search_path = pg_catalog` without the trailing
-- pg_temp every definer function carries; every name in their bodies is already qualified.
ALTER FUNCTION imagery.mark_local_dispatch_sent(bytea,bytea,bytea,bytea,bytea,bigint,bigint)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.close_terminal_output(bytea,bytea,text,bytea,bytea,text,bytea,bytea,bytea,bigint,bigint)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.mark_hosted_dispatch_sent(bytea,bytea,bytea,bytea,bytea,bigint,bigint,bytea,bytea,bytea)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.allocate_local_output(bytea,bytea,bytea,bytea,bytea,bigint)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.mirror_local_analysis_failure(bytea,bytea,bytea,bytea,integer,bytea,bigint)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.mark_execution_dispatch_sent(bytea,bytea,bytea,bytea,bytea,bigint,bigint,boolean,boolean)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.stage_has_finance(bytea,bytea,bytea)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION finance.image_stage_protocol_required(bytea)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION finance.lock_image_stage_plan_targets(bytea[],bytea[],bytea[])
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION finance.image_stage_plan_targets(bytea[],bytea[],bytea[])
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.mirror_local_outcome(bytea,bytea,bytea,boolean,bigint)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.mirror_local_decision_outcome(bytea,bytea,bytea,bytea,integer,bytea,bytea,bigint)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.mirror_local_transport_outcome(bytea,bytea,bytea,bytea,bigint)
    SET search_path = pg_catalog, pg_temp;
ALTER FUNCTION imagery.mirror_local_candidate_outcome(bytea,bytea,bytea,bytea,integer,bigint)
    SET search_path = pg_catalog, pg_temp;
