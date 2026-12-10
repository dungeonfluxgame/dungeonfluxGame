//! Staff suspension rows (`planning/admin-controls.md` section 4, `0087_admin_controls.sql`):
//! suspend opens a row keyed by its operation id and revokes every session under the account row
//! lock; unsuspend ends the named open row. Sign-in and every authenticated request read the open
//! row through `ACCOUNT_COLUMNS`.

use tokio_postgres::Transaction;

use df_customer::{
    RevokeReason, RevokeScope, StoreResult, SuspendOutcome, Suspension, UnsuspendOutcome,
};
use df_types::{AccountId, OperationId};

use super::rows::{account_id, revoke, revoke_open_tokens, to_i64, to_u64, unavailable};

pub(super) async fn suspend(
    transaction: &Transaction<'_>,
    account: AccountId,
    operation: OperationId,
    by: AccountId,
    now_ms: u64,
    after: Option<OperationId>,
) -> StoreResult<SuspendOutcome> {
    let id = &account.as_bytes()[..];
    let operation_bytes = &operation.as_bytes()[..];
    let exists = transaction
        .query_opt(
            "SELECT 1 FROM account WHERE account_id = $1 FOR UPDATE",
            &[&id],
        )
        .await
        .map_err(unavailable)?;
    if exists.is_none() {
        return Ok(SuspendOutcome::NoAccount);
    }
    let replayed = transaction
        .query_opt(
            "SELECT 1 FROM account_suspension WHERE operation_id = $1",
            &[&operation_bytes],
        )
        .await
        .map_err(unavailable)?;
    if replayed.is_some() {
        return Ok(SuspendOutcome::Replayed);
    }
    let open = transaction
        .query_opt(
            "SELECT 1 FROM account_suspension WHERE account_id = $1 AND ended_at_ms IS NULL",
            &[&id],
        )
        .await
        .map_err(unavailable)?;
    if open.is_some() {
        return Ok(SuspendOutcome::AlreadySuspended);
    }
    // A reverse of an unsuspend: only while that unsuspend ended the newest suspension.
    if let Some(after) = after {
        let newest = transaction
            .query_opt(
                "SELECT end_operation_id FROM account_suspension WHERE account_id = $1 \
                 ORDER BY suspension_id DESC LIMIT 1",
                &[&id],
            )
            .await
            .map_err(unavailable)?;
        let ended_by: Option<Vec<u8>> = match newest {
            Some(row) => row.try_get(0).map_err(unavailable)?,
            None => None,
        };
        if ended_by.as_deref() != Some(&after.as_bytes()[..]) {
            return Ok(SuspendOutcome::Superseded);
        }
    }
    transaction
        .execute(
            "INSERT INTO account_suspension (account_id, operation_id, suspended_at_ms, \
             suspended_by) VALUES ($1, $2, $3, $4)",
            &[&id, &operation_bytes, &to_i64(now_ms)?, &&by.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?;
    let revoked = revoke(
        transaction,
        account,
        RevokeScope::All,
        RevokeReason::SignOutEverywhere,
        now_ms,
    )
    .await?;
    revoke_open_tokens(transaction, account, now_ms).await?;
    Ok(SuspendOutcome::Suspended { revoked })
}

pub(super) async fn unsuspend(
    transaction: &Transaction<'_>,
    account: AccountId,
    suspension: OperationId,
    operation: OperationId,
    by: AccountId,
    now_ms: u64,
) -> StoreResult<UnsuspendOutcome> {
    let id = &account.as_bytes()[..];
    transaction
        .query_opt(
            "SELECT 1 FROM account WHERE account_id = $1 FOR UPDATE",
            &[&id],
        )
        .await
        .map_err(unavailable)?;
    let replayed = transaction
        .query_opt(
            "SELECT 1 FROM account_suspension WHERE end_operation_id = $1",
            &[&&operation.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?;
    if replayed.is_some() {
        return Ok(UnsuspendOutcome::Replayed);
    }
    let ended = transaction
        .execute(
            "UPDATE account_suspension SET ended_at_ms = $3, ended_by = $4, \
             end_operation_id = $5 WHERE account_id = $1 AND operation_id = $2 \
             AND ended_at_ms IS NULL",
            &[
                &id,
                &&suspension.as_bytes()[..],
                &to_i64(now_ms)?,
                &&by.as_bytes()[..],
                &&operation.as_bytes()[..],
            ],
        )
        .await
        .map_err(unavailable)?;
    Ok(if ended == 1 {
        UnsuspendOutcome::Unsuspended
    } else {
        UnsuspendOutcome::NotOpen
    })
}

pub(super) async fn open_suspension(
    client: &impl tokio_postgres::GenericClient,
    account: AccountId,
) -> StoreResult<Option<Suspension>> {
    let row = client
        .query_opt(
            "SELECT operation_id, suspended_at_ms, suspended_by FROM account_suspension \
             WHERE account_id = $1 AND ended_at_ms IS NULL",
            &[&&account.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?;
    row.map(|row| {
        let operation: Vec<u8> = row.try_get(0).map_err(unavailable)?;
        let by: Vec<u8> = row.try_get(2).map_err(unavailable)?;
        Ok(Suspension {
            operation: OperationId::from_bytes(&operation)
                .map_err(|_| df_customer::StoreError::InvalidRecord)?,
            suspended_at_ms: to_u64(row.try_get(1).map_err(unavailable)?)?,
            suspended_by: account_id(&by)?,
        })
    })
    .transpose()
}

pub(super) async fn signup_flag(
    client: &impl tokio_postgres::GenericClient,
    account: AccountId,
) -> StoreResult<Option<df_customer::SignupFlag>> {
    let row = client
        .query_opt(
            "SELECT flagged_at_ms FROM signup_review WHERE account_id = $1 \
             AND cleared_at_ms IS NULL",
            &[&&account.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?;
    row.map(|row| {
        Ok(df_customer::SignupFlag {
            flagged_at_ms: to_u64(row.try_get(0).map_err(unavailable)?)?,
        })
    })
    .transpose()
}

pub(super) async fn clear_signup_flag(
    client: &impl tokio_postgres::GenericClient,
    account: AccountId,
    operation: OperationId,
    by: AccountId,
    now_ms: u64,
) -> StoreResult<bool> {
    let cleared = client
        .execute(
            "UPDATE signup_review SET cleared_at_ms = $2, cleared_by = $3, \
             clear_operation_id = $4 WHERE account_id = $1 AND cleared_at_ms IS NULL",
            &[
                &&account.as_bytes()[..],
                &to_i64(now_ms)?,
                &&by.as_bytes()[..],
                &&operation.as_bytes()[..],
            ],
        )
        .await
        .map_err(unavailable)?;
    if cleared == 1 {
        return Ok(true);
    }
    // A repeat of the operation that cleared it.
    Ok(client
        .query_opt(
            "SELECT 1 FROM signup_review WHERE account_id = $1 AND clear_operation_id = $2",
            &[&&account.as_bytes()[..], &&operation.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?
        .is_some())
}

pub(super) async fn suspension_record(
    client: &impl tokio_postgres::GenericClient,
    key: &[u8; 32],
) -> StoreResult<Option<df_customer::SuspensionRecord>> {
    let row = client
        .query_opt(
            "SELECT suspended_at_ms, deleted_at_ms FROM suspension_tombstone \
             WHERE email_digest = $1",
            &[&&key[..]],
        )
        .await
        .map_err(unavailable)?;
    row.map(|row| {
        Ok(df_customer::SuspensionRecord {
            suspended_at_ms: to_u64(row.try_get(0).map_err(unavailable)?)?,
            deleted_at_ms: to_u64(row.try_get(1).map_err(unavailable)?)?,
        })
    })
    .transpose()
}

pub(super) async fn erase_suspension_record(
    client: &impl tokio_postgres::GenericClient,
    key: &[u8; 32],
) -> StoreResult<bool> {
    Ok(client
        .execute(
            // The sign-up reviews the record raised go with it, in the same statement.
            "WITH reviews AS (DELETE FROM signup_review WHERE account_id IN \
             (SELECT account_id FROM account WHERE verified_email_key = $1)) \
             DELETE FROM suspension_tombstone WHERE email_digest = $1",
            &[&&key[..]],
        )
        .await
        .map_err(unavailable)?
        == 1)
}
