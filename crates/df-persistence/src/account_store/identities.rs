//! External identity links, account creation via identity providers, and deletion claims.

use df_customer::{
    AccountEvent, AccountRecord, CreateOutcome, DeviceLabel, EventKind, IDENTITY_CLAIM_LEASE_MS,
    IdentityDeletion, IdentityProviderKind, LinkOutcome, NewIdentityAccount, StoreError,
    StoreResult,
};
use df_types::AccountId;

use super::{
    PostgresAccountStore, issue_tenant,
    pool::{UNIQUE_VIOLATION, begin_transaction, with_client},
    rows::{
        ACCOUNT_COLUMNS, account_from_row, commit, insert_event, insert_token, to_i64, to_u64,
        unavailable,
    },
};

pub(super) async fn create_identity_account(
    store: &PostgresAccountStore,
    account: NewIdentityAccount,
) -> StoreResult<CreateOutcome> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        lock_identity(&transaction, account.provider.label(), &account.subject).await?;
        if identity_is_being_deleted(&transaction, account.provider.label(), &account.subject)
            .await?
        {
            return Err(StoreError::Unavailable);
        }
        let created = to_i64(account.created_at_ms)?;
        let verified_at = account.is_verified.then_some(created);
        let inserted = transaction
            .execute(
                "INSERT INTO account (account_id, email_normalized, email_display, \
                 email_verified_at_ms, status, credential_generation, created_at_ms, \
                 adult_attested_at, terms_version, terms_accepted_at) \
                 VALUES ($1, $2, $3, $4, 'active', 1, $5, $6, $7, $8) \
                 ON CONFLICT (email_normalized) DO NOTHING",
                &[
                    &&account.id.as_bytes()[..],
                    &account.email.normalized(),
                    &account.email.display(),
                    &verified_at,
                    &created,
                    &account.adult_attested_at.map(to_i64).transpose()?,
                    &account.terms_version,
                    &account.terms_accepted_at.map(to_i64).transpose()?,
                ],
            )
            .await
            .map_err(unavailable)?;
        if inserted == 0 {
            return Ok(CreateOutcome::EmailTaken);
        }
        if account.is_verified {
            issue_tenant(&transaction, account.id).await?;
            store.record_verified_address(&transaction, account.id).await?;
        }
        if let Some(token) = &account.verification {
            insert_token(&transaction, token).await?;
        }
        transaction
            .execute(
                "INSERT INTO identity_link (provider, subject, account_id, linked_at_ms) \
                 VALUES ($1, $2, $3, $4)",
                &[
                    &account.provider.label(),
                    &account.subject,
                    &&account.id.as_bytes()[..],
                    &created,
                ],
            )
            .await
            .map_err(unavailable)?;
        insert_event(
            &transaction,
            account.id,
            AccountEvent {
                kind: EventKind::SignedUp,
                at_ms: account.created_at_ms,
                device: DeviceLabel::Unknown,
            },
        )
        .await?;
        commit(transaction).await?;
        Ok(CreateOutcome::Created)
    })
}

pub(super) async fn account_for_identity(
    store: &PostgresAccountStore,
    provider: IdentityProviderKind,
    subject: &str,
) -> StoreResult<Option<AccountRecord>> {
    with_client!(store, client => {
        let row = client
            .query_opt(
                &format!(
                    "SELECT {ACCOUNT_COLUMNS} FROM identity_link l \
                     JOIN account a ON a.account_id = l.account_id \
                     LEFT JOIN password_credential p ON p.account_id = a.account_id \
                     WHERE l.provider = $1 AND l.subject = $2"
                ),
                &[&provider.label(), &subject],
            )
            .await
            .map_err(unavailable)?;
        row.map(|row| account_from_row(&row, 0)).transpose()
    })
}

pub(super) async fn identity_for_account(
    store: &PostgresAccountStore,
    account: AccountId,
    provider: IdentityProviderKind,
) -> StoreResult<Option<String>> {
    with_client!(store, client => {
        let row = client
            .query_opt(
                "SELECT subject FROM identity_link WHERE account_id = $1 AND provider = $2 \
                 ORDER BY linked_at_ms, subject LIMIT 1",
                &[&&account.as_bytes()[..], &provider.label()],
            )
            .await
            .map_err(unavailable)?;
        row.map(|row| row.try_get(0).map_err(unavailable)).transpose()
    })
}

pub(super) async fn identities_of(
    store: &PostgresAccountStore,
    account: AccountId,
) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
    with_client!(store, client => {
        let rows = client
            .query(
                "SELECT provider, subject FROM identity_link WHERE account_id = $1 \
                 ORDER BY provider, subject",
                &[&&account.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?;
        rows.iter()
            .map(|row| {
                let provider: String = row.try_get(0).map_err(unavailable)?;
                Ok((
                    IdentityProviderKind::parse(&provider).ok_or(StoreError::InvalidRecord)?,
                    row.try_get(1).map_err(unavailable)?,
                ))
            })
            .collect()
    })
}

pub(super) async fn unlink_identity(
    store: &PostgresAccountStore,
    account: AccountId,
    provider: IdentityProviderKind,
    subject: &str,
    claim: Option<u64>,
) -> StoreResult<bool> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        lock_identity(&transaction, provider.label(), subject).await?;
        if let Some(generation) = claim {
            // The claim becomes a tombstone: the provider user is gone, and the subject stays
            // unlinkable for anyone still holding it from before the deletion.
            let held = transaction
                .execute(
                    "UPDATE identity_deletion_claim SET account_id = NULL, \
                     confirmed_at_ms = claimed_at_ms WHERE account_id = $1 \
                     AND provider = $2 AND subject = $3 AND generation = $4 \
                     AND confirmed_at_ms IS NULL",
                    &[
                        &&account.as_bytes()[..],
                        &provider.label(),
                        &subject,
                        &to_i64(generation)?,
                    ],
                )
                .await
                .map_err(unavailable)?;
            if held == 0 {
                return Ok(false);
            }
        }
        for table in ["identity_link", "identity_link_reconciled"] {
            transaction
                .execute(
                    &format!(
                        "DELETE FROM {table} WHERE account_id = $1 AND provider = $2 \
                         AND subject = $3"
                    ),
                    &[&&account.as_bytes()[..], &provider.label(), &subject],
                )
                .await
                .map_err(unavailable)?;
        }
        commit(transaction).await?;
        Ok(true)
    })
}

pub(super) async fn claim_identity_deletion(
    store: &PostgresAccountStore,
    account: Option<AccountId>,
    provider: IdentityProviderKind,
    subject: &str,
    now_ms: u64,
) -> StoreResult<IdentityDeletion> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        lock_identity(&transaction, provider.label(), subject).await?;
        if let Some(account) = account {
            // The account must still be closing and due, and stays so until this claim
            // commits: the share lock makes a concurrent reopening wait, and reopening
            // refuses once the claim is visible.
            let due = transaction
                .query_opt(
                    "SELECT 1 FROM account WHERE account_id = $1 AND status = 'closing' \
                     AND delete_after_ms <= $2 FOR SHARE",
                    &[&&account.as_bytes()[..], &to_i64(now_ms)?],
                )
                .await
                .map_err(unavailable)?;
            if due.is_none() {
                return Ok(IdentityDeletion::NotDue);
            }
        }
        let mut recorded: Vec<Vec<u8>> = Vec::new();
        for table in ["identity_link", "identity_link_reconciled"] {
            let rows = transaction
                .query(
                    &format!(
                        "SELECT account_id FROM {table} WHERE provider = $1 AND subject = $2"
                    ),
                    &[&provider.label(), &subject],
                )
                .await
                .map_err(unavailable)?;
            for row in rows {
                recorded.push(row.try_get(0).map_err(unavailable)?);
            }
        }
        let mine: Option<Vec<u8>> = account.map(|account| account.as_bytes().to_vec());
        let is_ours = match &mine {
            Some(mine) => !recorded.is_empty() && recorded.iter().all(|row| row == mine),
            None => recorded.is_empty(),
        };
        if !is_ours {
            return Ok(IdentityDeletion::HeldByAnother);
        }
        let now = to_i64(now_ms)?;
        let lease = i64::try_from(IDENTITY_CLAIM_LEASE_MS).unwrap_or(i64::MAX);
        // One statement each way, under the subject's lock that every completion also takes:
        // the generation comes back only with a claim that exists, and a takeover that finds
        // the claim gone or changed answers `Busy`, never `Ours`.
        let inserted = transaction
            .query_opt(
                "INSERT INTO identity_deletion_claim \
                 (provider, subject, account_id, claimed_at_ms) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT DO NOTHING RETURNING generation",
                &[&provider.label(), &subject, &mine, &now],
            )
            .await
            .map_err(unavailable)?;
        let generation: i64 = match inserted {
            Some(row) => row.try_get(0).map_err(unavailable)?,
            None => {
                // The same claimant's earlier worker stopped without finishing: after the
                // lease its claim is taken over under a new generation; within it, that
                // worker may still be at the provider. A confirmed claim is never taken.
                let taken = transaction
                    .query_opt(
                        "UPDATE identity_deletion_claim \
                         SET claimed_at_ms = $3, \
                             generation = nextval('accounts.identity_claim_generation') \
                         WHERE provider = $1 AND subject = $2 \
                         AND account_id IS NOT DISTINCT FROM $4 \
                         AND confirmed_at_ms IS NULL AND claimed_at_ms + $5 <= $3 \
                         RETURNING generation",
                        &[&provider.label(), &subject, &now, &mine, &lease],
                    )
                    .await
                    .map_err(unavailable)?;
                match taken {
                    Some(row) => row.try_get(0).map_err(unavailable)?,
                    None => return Ok(IdentityDeletion::Busy),
                }
            }
        };
        commit(transaction).await?;
        Ok(IdentityDeletion::Ours { generation: to_u64(generation)? })
    })
}

pub(super) async fn lapsed_orphan_claims(
    store: &PostgresAccountStore,
    now_ms: u64,
    limit: u32,
) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
    with_client!(store, client => {
        let lease = i64::try_from(IDENTITY_CLAIM_LEASE_MS).unwrap_or(i64::MAX);
        let rows = client
            .query(
                "SELECT provider, subject FROM identity_deletion_claim \
                 WHERE account_id IS NULL AND confirmed_at_ms IS NULL \
                 AND claimed_at_ms + $2 <= $1 ORDER BY claimed_at_ms LIMIT $3",
                &[&to_i64(now_ms)?, &lease, &i64::from(limit)],
            )
            .await
            .map_err(unavailable)?;
        rows.iter()
            .map(|row| {
                let provider: String = row.try_get(0).map_err(unavailable)?;
                Ok((
                    IdentityProviderKind::parse(&provider).ok_or(StoreError::InvalidRecord)?,
                    row.try_get(1).map_err(unavailable)?,
                ))
            })
            .collect()
    })
}

pub(super) async fn confirm_identity_deletion(
    store: &PostgresAccountStore,
    provider: IdentityProviderKind,
    subject: &str,
    generation: u64,
) -> StoreResult<bool> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        lock_identity(&transaction, provider.label(), subject).await?;
        let confirmed = transaction
            .execute(
                "UPDATE identity_deletion_claim SET confirmed_at_ms = claimed_at_ms \
                 WHERE provider = $1 AND subject = $2 AND account_id IS NULL \
                 AND generation = $3 AND confirmed_at_ms IS NULL",
                &[&provider.label(), &subject, &to_i64(generation)?],
            )
            .await
            .map_err(unavailable)?;
        commit(transaction).await?;
        Ok(confirmed > 0)
    })
}

pub(super) async fn reconciled_identities_of(
    store: &PostgresAccountStore,
    account: AccountId,
) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
    with_client!(store, client => {
        let rows = client
            .query(
                "SELECT provider, subject FROM identity_link_reconciled WHERE account_id = $1 \
                 ORDER BY provider, subject",
                &[&&account.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?;
        rows.iter()
            .map(|row| {
                let provider: String = row.try_get(0).map_err(unavailable)?;
                Ok((
                    IdentityProviderKind::parse(&provider).ok_or(StoreError::InvalidRecord)?,
                    row.try_get(1).map_err(unavailable)?,
                ))
            })
            .collect()
    })
}

pub(super) async fn link_identity(
    store: &PostgresAccountStore,
    account: AccountId,
    provider: IdentityProviderKind,
    subject: &str,
    verified_email: &str,
    now_ms: u64,
) -> StoreResult<LinkOutcome> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        lock_identity(&transaction, provider.label(), subject).await?;
        if identity_is_being_deleted(&transaction, provider.label(), subject).await? {
            return Ok(LinkOutcome::Conflict);
        }
        let inserted = transaction
            .execute(
                concat!(
                    "INSERT INTO identity_link (provider, subject, account_id, linked_at_ms) ",
                    "SELECT $1, $2, a.account_id, $4 FROM account a ",
                    "WHERE a.account_id = $3 AND a.status = 'active' ",
                    "AND a.email_verified_at_ms IS NOT NULL AND a.email_normalized = $5 ",
                    "AND NOT EXISTS (SELECT 1 FROM account_suspension s ",
                    "WHERE s.account_id = a.account_id AND s.ended_at_ms IS NULL) ",
                    "FOR SHARE OF a"
                ),
                &[
                    &provider.label(),
                    &subject,
                    &&account.as_bytes()[..],
                    &to_i64(now_ms)?,
                    &verified_email,
                ],
            )
            .await;
        match inserted {
            Ok(1) => {
                commit(transaction).await?;
                Ok(LinkOutcome::Linked)
            }
            // The guarded insert selected no row: the account is not active, verified and at
            // this address any more.
            Ok(_) => Ok(LinkOutcome::Stale),
            Err(error) if error.code().map(|code| code.code()) == Some(UNIQUE_VIOLATION) => {
                // The failed insert aborted the transaction; the question is asked afresh.
                drop(transaction);
                let same_pair = client
                    .query_opt(
                        concat!(
                            "SELECT 1 FROM identity_link WHERE provider = $1 AND subject = $2 ",
                            "AND account_id = $3"
                        ),
                        &[&provider.label(), &subject, &&account.as_bytes()[..]],
                    )
                    .await
                    .map_err(unavailable)?;
                Ok(if same_pair.is_some() {
                    LinkOutcome::Linked
                } else {
                    LinkOutcome::Conflict
                })
            }
            Err(_) => Err(StoreError::Unknown),
        }
    })
}

/// Serializes every claim and every link of one provider subject: a live link and a deletion
/// claim take this lock first, so whichever runs second sees the other's committed row.
async fn lock_identity(
    transaction: &tokio_postgres::Transaction<'_>,
    provider: &str,
    subject: &str,
) -> StoreResult<()> {
    transaction
        .execute(
            "SELECT pg_advisory_xact_lock(hashtextextended($1 || ':' || $2, 0))",
            &[&provider, &subject],
        )
        .await
        .map_err(unavailable)?;
    Ok(())
}

async fn identity_is_being_deleted(
    transaction: &tokio_postgres::Transaction<'_>,
    provider: &str,
    subject: &str,
) -> StoreResult<bool> {
    Ok(transaction
        .query_opt(
            "SELECT 1 FROM identity_deletion_claim WHERE provider = $1 AND subject = $2",
            &[&provider, &subject],
        )
        .await
        .map_err(unavailable)?
        .is_some())
}
