//! A fresh deployment, as production runs it: the administrator applies the role bootstrap
//! (`deploy/db/create-roles.sh`), then the migrations run as `df_migrator` (NOSUPERUSER,
//! NOCREATEROLE): the account store's first, then the hosted list with the customer prices.
//! `deploy/db/test-fresh-deploy.sh` makes the throwaway cluster, applies the bootstrap and runs
//! this test with `DUNGEONFLUX_FRESH_DEPLOY_DSN` naming `df_migrator`'s login; without it the
//! test reports SKIPPED.

use df_persistence::{
    account_closure::TimeoutPolicy, account_store::PostgresAccountStore,
    postgres_tls::PostgresTransport,
};

use super::{Connection, migrate_with_prices};

#[tokio::test]
async fn every_migration_applies_as_the_unprivileged_migrator_after_the_role_bootstrap() {
    let Ok(dsn) = std::env::var("DUNGEONFLUX_FRESH_DEPLOY_DSN") else {
        eprintln!("SKIPPED: DUNGEONFLUX_FRESH_DEPLOY_DSN must name df_migrator on a fresh cluster");
        return;
    };
    let config: tokio_postgres::Config = dsn.parse().expect("the migrator's connection string");
    assert_eq!(config.get_user(), Some("df_migrator"));
    let accounts = PostgresAccountStore::open(
        config.clone(),
        PostgresTransport::PlaintextLoopbackOnly,
        1,
        TimeoutPolicy::NotChecked,
    )
    .await
    .expect("the account store migrates as df_migrator");
    drop(accounts);
    let mut connection = Connection::open(&config, &PostgresTransport::PlaintextLoopbackOnly)
        .await
        .expect("df_migrator connects");
    let privileged: bool = connection
        .client
        .query_one(
            "SELECT rolsuper OR rolcreaterole FROM pg_roles WHERE rolname = current_user",
            &[],
        )
        .await
        .expect("role")
        .get(0);
    assert!(
        !privileged,
        "the migrator holds no role or superuser privilege"
    );
    migrate_with_prices(
        &mut connection,
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(crate::finance::DEFAULT_CUSTOMER_PRICES),
    )
    .await
    .unwrap_or_else(|error| panic!("the hosted migrations apply as df_migrator: {error:?}"));
    // The finance boundary is where the bootstrap matters: its definer functions belong to the
    // definer role, and only the operator role may resolve a review.
    let owner: String = connection
        .client
        .query_one(
            "SELECT pg_get_userbyid(proowner) FROM pg_proc \
              WHERE oid = 'finance.resolve_account_review(jsonb)'::regprocedure",
            &[],
        )
        .await
        .expect("owner")
        .get(0);
    assert_eq!(owner, "df_finance_definer");
    let operator_may: bool = connection
        .client
        .query_one(
            "SELECT has_function_privilege('df_finance_operator', \
                     'finance.resolve_account_review(jsonb)', 'EXECUTE') \
                AND NOT has_function_privilege('df_finance', \
                     'finance.resolve_account_review(jsonb)', 'EXECUTE')",
            &[],
        )
        .await
        .expect("privilege")
        .get(0);
    assert!(operator_may);
    // The role defaults the bootstrap owns are in force for the finance logins.
    let defaults: i64 = connection
        .client
        .query_one(
            "SELECT count(*) FROM pg_db_role_setting s JOIN pg_roles r ON r.oid = s.setrole \
              WHERE r.rolname IN ('df_finance_service', 'df_finance_replay')",
            &[],
        )
        .await
        .expect("role settings")
        .get(0);
    assert_eq!(defaults, 2, "both finance logins carry their timeouts");
}
