//! PostgreSQL adapter for `df_customer::AccountStore` (schema `accounts` of the hosted database,
//! with versioned account migrations). Every mutating method is one transaction; queries are
//! parameterized and scoped by account id. A failure before commit is `Unavailable`; a failed or
//! lost commit is `Unknown`. Credentials never appear in errors or logs.

use df_customer::StoreResult;
use df_types::AccountId;

mod closing;
mod credentials;
mod identities;
mod oauth;
mod pool;
mod resets;
mod rows;
mod sessions;
mod store_impl;
mod suspension;

pub use pool::{
    AccountStoreOpenError, PostgresAccountStore, TrialStanding, account_migrations,
    previous_release_running,
};

#[cfg(test)]
impl PostgresAccountStore {
    pub(crate) async fn stalled_statement_is_cut_off(&self) -> StoreResult<bool> {
        pool::with_client!(self, client => {
            let transaction = client.transaction().await.map_err(rows::unavailable)?;
            transaction
                .batch_execute("SET LOCAL transaction_timeout = '100ms'")
                .await
                .map_err(rows::unavailable)?;
            Ok(transaction.query_one("SELECT pg_sleep(1)", &[]).await.is_err())
        })
    }

    /// Runs SQL for tests that seed the campaign model the closure scenarios use.
    pub(crate) async fn test_batch(&self, sql: &str) {
        let mut slot = self.pool.checkout().await.expect("test connection");
        let client = slot.client.as_mut().expect("test client");
        client.batch_execute(sql).await.expect("test sql");
    }

    pub(crate) async fn test_query(
        &self,
        sql: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Vec<tokio_postgres::Row> {
        let mut slot = self.pool.checkout().await.expect("test connection");
        let client = slot.client.as_mut().expect("test client");
        client.query(sql, params).await.expect("test query")
    }
}

#[cfg(test)]
#[path = "account_store_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "account_closure_tests.rs"]
mod closure_tests;

async fn issue_tenant(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
) -> StoreResult<()> {
    transaction
        .execute(
            "INSERT INTO tenant (owner_account_id) VALUES ($1) \
         ON CONFLICT (owner_account_id) DO NOTHING",
            &[&&account.as_bytes()[..]],
        )
        .await
        .map_err(|error| {
            df_observe::record_audit_line(
                "account.tenant_issuance_failed",
                format!(
                    "ACCOUNT tenant_issuance_failed account={} sqlstate={}",
                    df_customer::HexId::of(account.as_bytes()).as_str(),
                    error.code().map_or("connection", |code| code.code()),
                ),
            );
            rows::unavailable(error)
        })?;
    Ok(())
}
