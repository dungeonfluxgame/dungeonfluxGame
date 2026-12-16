//! Web sessions, account audit events, idempotent operation receipts, retention purge, and summary.

use df_customer::{
    AccountEvent, AccountRecord, AccountStatus, AccountsSummary, CsrfSecret, EventKind, NewSession,
    OperationClaim, OperationKey, PurgeCounts, ReceiptOutcome, RecentAccount, RetentionCutoffs,
    RevokeReason, RevokeScope, SessionRecord, SessionSummary, StoreError, StoreResult, TokenDigest,
};
use df_types::{AccountId, WebSessionId};

use super::{
    PostgresAccountStore, oauth,
    pool::{begin_transaction, with_client},
    rows::{
        ACCOUNT_COLUMNS, account_from_row, commit, device, insert_event, insert_session, revoke,
        session_id, to_i64, to_u64, unavailable,
    },
};

/// How long a claim on a subject no account records is kept before retention sweeps it.
const ORPHAN_CLAIM_KEPT_MS: u64 = 24 * 60 * 60_000;

pub(super) async fn create_session(
    store: &PostgresAccountStore,
    session: NewSession,
    event: Option<AccountEvent>,
) -> StoreResult<()> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        let eligible = transaction
            .query_opt(
                "SELECT 1 FROM account a WHERE a.account_id = $1 AND a.status = 'active' \
                 AND a.credential_generation = $2 AND NOT EXISTS \
                 (SELECT 1 FROM account_suspension s \
                  WHERE s.account_id = a.account_id AND s.ended_at_ms IS NULL) \
                 FOR SHARE OF a",
                &[
                    &&session.account.as_bytes()[..],
                    &to_i64(session.credential_generation)?,
                ],
            )
            .await
            .map_err(unavailable)?;
        if eligible.is_none() {
            return Err(StoreError::Unavailable);
        }
        insert_session(&transaction, &session).await?;
        if let Some(event) = event {
            insert_event(&transaction, session.account, event).await?;
        }
        commit(transaction).await
    })
}

pub(super) async fn session_by_digest(
    store: &PostgresAccountStore,
    digest: TokenDigest,
) -> StoreResult<Option<(SessionRecord, AccountRecord)>> {
    with_client!(store, client => {
        let Some(row) = client
            .query_opt(
                &format!(
                    "SELECT s.session_id, s.credential_generation, s.created_at_ms, \
                     s.last_seen_at_ms, s.revoked_at_ms, s.csrf_secret, s.device_label, \
                     {ACCOUNT_COLUMNS} FROM web_session s \
                     JOIN account a ON a.account_id = s.account_id \
                     LEFT JOIN password_credential p ON p.account_id = s.account_id \
                     WHERE s.token_digest = $1"
                ),
                &[&&digest.as_bytes()[..]],
            )
            .await
            .map_err(unavailable)?
        else {
            return Ok(None);
        };
        let account = account_from_row(&row, 7)?;
        let csrf: Vec<u8> = row.try_get(5).map_err(unavailable)?;
        let csrf: [u8; 32] = csrf.try_into().map_err(|_| StoreError::InvalidRecord)?;
        let revoked: Option<i64> = row.try_get(4).map_err(unavailable)?;
        let label: String = row.try_get(6).map_err(unavailable)?;
        let session = SessionRecord {
            id: session_id(&row.try_get::<_, Vec<u8>>(0).map_err(unavailable)?)?,
            account: account.id,
            credential_generation: to_u64(row.try_get(1).map_err(unavailable)?)?,
            created_at_ms: to_u64(row.try_get(2).map_err(unavailable)?)?,
            last_seen_at_ms: to_u64(row.try_get(3).map_err(unavailable)?)?,
            is_revoked: revoked.is_some(),
            csrf_secret: CsrfSecret::from_bytes(csrf),
            device: device(&label)?,
        };
        Ok(Some((session, account)))
    })
}

pub(super) async fn touch_session(
    store: &PostgresAccountStore,
    id: WebSessionId,
    now_ms: u64,
) -> StoreResult<()> {
    with_client!(store, client => {
        client
            .execute(
                "UPDATE web_session SET last_seen_at_ms = GREATEST(last_seen_at_ms, $2) \
                 WHERE session_id = $1",
                &[&&id.as_bytes()[..], &to_i64(now_ms)?],
            )
            .await
            .map_err(|_| StoreError::Unknown)?;
        Ok(())
    })
}

pub(super) async fn revoke_sessions(
    store: &PostgresAccountStore,
    account: AccountId,
    scope: RevokeScope,
    reason: RevokeReason,
    now_ms: u64,
    event: Option<AccountEvent>,
) -> StoreResult<u64> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        let revoked = revoke(&transaction, account, scope, reason, now_ms).await?;
        if let Some(event) = event {
            insert_event(&transaction, account, event).await?;
        }
        commit(transaction).await?;
        Ok(revoked)
    })
}

pub(super) async fn sessions(
    store: &PostgresAccountStore,
    account: AccountId,
    now_ms: u64,
    idle_before_ms: u64,
) -> StoreResult<Vec<SessionSummary>> {
    with_client!(store, client => {
        let rows = client
            .query(
                "SELECT session_id, device_label, created_at_ms, last_seen_at_ms \
                 FROM web_session WHERE account_id = $1 AND revoked_at_ms IS NULL \
                 AND absolute_expires_at_ms > $2 AND last_seen_at_ms >= $3 \
                 ORDER BY last_seen_at_ms DESC, session_id",
                &[
                    &&account.as_bytes()[..],
                    &to_i64(now_ms)?,
                    &to_i64(idle_before_ms)?,
                ],
            )
            .await
            .map_err(unavailable)?;
        rows.iter()
            .map(|row| {
                let label: String = row.try_get(1).map_err(unavailable)?;
                Ok(SessionSummary {
                    id: session_id(&row.try_get::<_, Vec<u8>>(0).map_err(unavailable)?)?,
                    device: device(&label)?,
                    created_at_ms: to_u64(row.try_get(2).map_err(unavailable)?)?,
                    last_seen_at_ms: to_u64(row.try_get(3).map_err(unavailable)?)?,
                })
            })
            .collect()
    })
}

pub(super) async fn record_event(
    store: &PostgresAccountStore,
    account: AccountId,
    event: AccountEvent,
) -> StoreResult<()> {
    with_client!(store, client => {
        insert_event(&*client, account, event)
            .await
            .map_err(|_| StoreError::Unknown)
    })
}

pub(super) async fn events(
    store: &PostgresAccountStore,
    account: AccountId,
    limit: u32,
) -> StoreResult<Vec<AccountEvent>> {
    with_client!(store, client => {
        let rows = client
            .query(
                "SELECT kind, at_ms, device_label FROM account_event WHERE account_id = $1 \
                 ORDER BY event_id DESC LIMIT $2",
                &[&&account.as_bytes()[..], &i64::from(limit)],
            )
            .await
            .map_err(unavailable)?;
        rows.iter()
            .map(|row| {
                let kind: String = row.try_get(0).map_err(unavailable)?;
                let label: String = row.try_get(2).map_err(unavailable)?;
                Ok(AccountEvent {
                    kind: EventKind::parse(&kind).ok_or(StoreError::InvalidRecord)?,
                    at_ms: to_u64(row.try_get(1).map_err(unavailable)?)?,
                    device: device(&label)?,
                })
            })
            .collect()
    })
}

pub(super) async fn claim_operation(
    store: &PostgresAccountStore,
    key: OperationKey,
    fingerprint: [u8; 32],
    now_ms: u64,
) -> StoreResult<OperationClaim> {
    with_client!(store, client => {
        let inserted = client
            .execute(
                "INSERT INTO operation_receipt (namespace, principal, operation_id, \
                 fingerprint, created_at_ms) VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT DO NOTHING",
                &[
                    &key.namespace.label(),
                    &&key.principal[..],
                    &&key.operation.as_bytes()[..],
                    &&fingerprint[..],
                    &to_i64(now_ms)?,
                ],
            )
            .await
            .map_err(|_| StoreError::Unknown)?;
        if inserted == 1 {
            return Ok(OperationClaim::New);
        }
        let row = client
            .query_one(
                "SELECT fingerprint, outcome FROM operation_receipt \
                 WHERE namespace = $1 AND principal = $2 AND operation_id = $3",
                &[
                    &key.namespace.label(),
                    &&key.principal[..],
                    &&key.operation.as_bytes()[..],
                ],
            )
            .await
            .map_err(unavailable)?;
        let stored: Vec<u8> = row.try_get(0).map_err(unavailable)?;
        if stored != fingerprint {
            return Ok(OperationClaim::Conflict);
        }
        let outcome: Option<String> = row.try_get(1).map_err(unavailable)?;
        Ok(match outcome.as_deref() {
            None => OperationClaim::InProgress,
            Some(label) if label == ReceiptOutcome::Done.label() => {
                OperationClaim::Replayed(ReceiptOutcome::Done)
            }
            Some(_) => return Err(StoreError::InvalidRecord),
        })
    })
}

pub(super) async fn finish_operation(
    store: &PostgresAccountStore,
    key: OperationKey,
    outcome: ReceiptOutcome,
) -> StoreResult<()> {
    with_client!(store, client => {
        client
            .execute(
                "UPDATE operation_receipt SET outcome = $4 \
                 WHERE namespace = $1 AND principal = $2 AND operation_id = $3",
                &[
                    &key.namespace.label(),
                    &&key.principal[..],
                    &&key.operation.as_bytes()[..],
                    &outcome.label(),
                ],
            )
            .await
            .map_err(|_| StoreError::Unknown)?;
        Ok(())
    })
}

pub(super) async fn release_operation(
    store: &PostgresAccountStore,
    key: OperationKey,
) -> StoreResult<()> {
    with_client!(store, client => {
        client
            .execute(
                "DELETE FROM operation_receipt WHERE namespace = $1 AND principal = $2 \
                 AND operation_id = $3 AND outcome IS NULL",
                &[
                    &key.namespace.label(),
                    &&key.principal[..],
                    &&key.operation.as_bytes()[..],
                ],
            )
            .await
            .map_err(|_| StoreError::Unknown)?;
        Ok(())
    })
}

pub(super) async fn purge(
    store: &PostgresAccountStore,
    cutoffs: RetentionCutoffs,
) -> StoreResult<PurgeCounts> {
    with_client!(store, client => {
        let transaction = begin_transaction(client).await.map_err(unavailable)?;
        oauth::purge_expired(&transaction, cutoffs.now_ms).await?;
        // A confirmed claim no account owns (a provider user that is gone) only has to outlast
        // any login that was already holding its subject.
        transaction
            .execute(
                "DELETE FROM identity_deletion_claim WHERE account_id IS NULL \
                 AND confirmed_at_ms IS NOT NULL AND confirmed_at_ms < $1",
                &[&to_i64(cutoffs.now_ms.saturating_sub(ORPHAN_CLAIM_KEPT_MS))?],
            )
            .await
            .map_err(unavailable)?;
        let sessions = transaction
            .execute(
                "DELETE FROM web_session WHERE revoked_at_ms < $1 \
                 OR absolute_expires_at_ms < $1 OR last_seen_at_ms < $2",
                &[
                    &to_i64(cutoffs.sessions_ended_before_ms)?,
                    &to_i64(cutoffs.sessions_last_seen_before_ms)?,
                ],
            )
            .await
            .map_err(unavailable)?;
        // An expired record takes the sign-up reviews it raised with it.
        transaction
            .execute(
                "DELETE FROM signup_review review USING account, suspension_tombstone record \
                 WHERE review.account_id = account.account_id \
                 AND account.verified_email_key = record.email_digest \
                 AND record.deleted_at_ms < $1",
                &[&to_i64(cutoffs.suspension_records_before_ms)?],
            )
            .await
            .map_err(unavailable)?;
        transaction
            .execute(
                "DELETE FROM suspension_tombstone WHERE deleted_at_ms < $1",
                &[&to_i64(cutoffs.suspension_records_before_ms)?],
            )
            .await
            .map_err(unavailable)?;
        let tokens_before = to_i64(cutoffs.tokens_before_ms)?;
        let tokens = transaction
            .execute(
                "DELETE FROM account_token WHERE expires_at_ms < $1",
                &[&tokens_before],
            )
            .await
            .map_err(unavailable)?;
        transaction
            .execute(
                "DELETE FROM email_change c WHERE c.expires_at_ms < $1 AND NOT EXISTS \
                 (SELECT 1 FROM account_token t WHERE t.email_change_id = c.email_change_id)",
                &[&tokens_before],
            )
            .await
            .map_err(unavailable)?;
        let receipts = transaction
            .execute(
                "DELETE FROM operation_receipt WHERE created_at_ms < $1",
                &[&to_i64(cutoffs.receipts_before_ms)?],
            )
            .await
            .map_err(unavailable)?;
        commit(transaction).await?;
        Ok(PurgeCounts {
            sessions,
            tokens,
            receipts,
            deleted_accounts: 0,
        })
    })
}

pub(super) async fn summary(
    store: &PostgresAccountStore,
    recent: u32,
) -> StoreResult<AccountsSummary> {
    with_client!(store, client => {
        let mut summary = AccountsSummary::default();
        for row in client
            .query(
                "SELECT status, count(*), count(email_verified_at_ms) FROM account \
                 GROUP BY status",
                &[],
            )
            .await
            .map_err(unavailable)?
        {
            let status: String = row.try_get(0).map_err(unavailable)?;
            let count = to_u64(row.try_get(1).map_err(unavailable)?)?;
            summary.verified += to_u64(row.try_get(2).map_err(unavailable)?)?;
            match AccountStatus::parse(&status).ok_or(StoreError::InvalidRecord)? {
                AccountStatus::Active => summary.active = count,
                AccountStatus::Closing => summary.closing = count,
                AccountStatus::Closed => summary.closed = count,
            }
        }
        let rows = client
            .query(
                &format!(
                    "SELECT {ACCOUNT_COLUMNS}, \
                     (SELECT count(*) FROM web_session s WHERE s.account_id = a.account_id \
                      AND s.revoked_at_ms IS NULL), \
                     e.kind, e.at_ms, e.device_label \
                     FROM account a LEFT JOIN password_credential p USING (account_id) \
                     LEFT JOIN LATERAL (SELECT kind, at_ms, device_label FROM account_event \
                      WHERE account_id = a.account_id \
                      ORDER BY event_id DESC LIMIT 1) e ON true \
                     ORDER BY a.created_at_ms DESC, a.account_id LIMIT $1"
                ),
                &[&i64::from(recent)],
            )
            .await
            .map_err(unavailable)?;
        for row in rows {
            let account = account_from_row(&row, 0)?;
            let kind: Option<String> = row.try_get(12).map_err(unavailable)?;
            let last_event = match kind {
                Some(kind) => {
                    let label: String = row.try_get(14).map_err(unavailable)?;
                    Some(AccountEvent {
                        kind: EventKind::parse(&kind).ok_or(StoreError::InvalidRecord)?,
                        at_ms: to_u64(row.try_get(13).map_err(unavailable)?)?,
                        device: device(&label)?,
                    })
                }
                None => None,
            };
            summary.recent.push(RecentAccount {
                id: account.id,
                email: account.email,
                status: account.status,
                is_verified: account.is_verified,
                is_suspended: account.is_suspended,
                active_sessions: to_u64(row.try_get(11).map_err(unavailable)?)?,
                last_event,
            });
        }
        Ok(summary)
    })
}
