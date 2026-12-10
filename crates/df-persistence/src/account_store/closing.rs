//! Account closure and its completion (J14; `planning/campaigns-and-table-research.md` 8.7).
//!
//! Closing is one transaction: the account row is locked and set `closing`, the campaign owner's
//! participant says what blocks, blockers roll it back, otherwise it commits together with the
//! scheduled deletions. Completion runs after the window, one account at a time: a check under the
//! account row lock, the campaign owner's chunked `leave_all` (each chunk its own transaction),
//! and only then, in a transaction of its own, the deletion of the account's personal data. The
//! service deletes the identity provider's user between the last two, and only for an account the
//! first two passed.

use df_customer::{
    AccountEvent, CloseOutcome, ClosureCheck, CompletionOutcome, DeviceLabel, EventKind,
    LeaveChunk, RevokeReason, RevokeScope, StoreResult,
};
use df_types::{AccountId, CampaignId, OperationId};

use super::{
    PostgresAccountStore,
    pool::{begin_transaction, with_client},
    rows::*,
};
use crate::account_closure;

/// Chunks one completion attempt runs before it yields; the next pass continues. Each chunk
/// leaves a bounded number of campaigns, so a very large membership list cannot hold one pass.
const MAXIMUM_CHUNKS_PER_ATTEMPT: usize = 50;

/// What one completion chunk found.
enum Chunk {
    NotDue,
    Blocked(ClosureCheck),
    Step(LeaveChunk),
}

impl PostgresAccountStore {
    pub(super) async fn close(
        &self,
        account: AccountId,
        now_ms: u64,
        delete_after_ms: u64,
        operation: Option<OperationId>,
    ) -> StoreResult<CloseOutcome> {
        let participant = self.participant();
        with_client!(self, client => {
            let transaction = begin_transaction(client).await.map_err(unavailable)?;
            // The account row is the first lock: a concurrent transfer acceptance either commits
            // before this or finds the account `closing`.
            let row = transaction
                .query_opt(
                    "SELECT status, delete_after_ms FROM account WHERE account_id = $1 \
                     FOR UPDATE",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(unavailable)?;
            let Some(row) = row else {
                return Ok(CloseOutcome::Blocked(ClosureCheck::default()));
            };
            let status: String = row.try_get(0).map_err(unavailable)?;
            if status == "closing" {
                let at: Option<i64> = row.try_get(1).map_err(unavailable)?;
                return Ok(CloseOutcome::AlreadyClosing {
                    delete_after_ms: at.map(to_u64).transpose()?.unwrap_or(delete_after_ms),
                });
            }
            if status != "active" {
                return Ok(CloseOutcome::Blocked(ClosureCheck::default()));
            }
            transaction
                .execute(
                    "UPDATE account SET status = 'closing', delete_after_ms = $2, \
                     closing_operation_id = $3 WHERE account_id = $1",
                    &[
                        &&account.as_bytes()[..],
                        &to_i64(delete_after_ms)?,
                        &operation.as_ref().map(|operation| &operation.as_bytes()[..]),
                    ],
                )
                .await
                .map_err(unavailable)?;
            let check = account_closure::closure_check(participant, &transaction, account).await?;
            if !check.blocking.is_empty() {
                // Dropping the transaction rolls it back: the account is not `closing`.
                return Ok(CloseOutcome::Blocked(check));
            }
            let scheduled =
                account_closure::schedule(participant, &transaction, account, delete_after_ms)
                    .await?;
            revoke(
                &transaction,
                account,
                RevokeScope::All,
                RevokeReason::AccountClosed,
                now_ms,
            )
            .await?;
            revoke_open_tokens(&transaction, account, now_ms).await?;
            insert_event(
                &transaction,
                account,
                AccountEvent {
                    kind: EventKind::Closed,
                    at_ms: now_ms,
                    device: DeviceLabel::Unknown,
                },
            )
            .await?;
            commit(transaction).await?;
            Ok(CloseOutcome::Closed {
                delete_after_ms,
                scheduled,
            })
        })
    }

    /// Reopens a closing account whose window has not passed. Exactly one row must change; any
    /// other count rolls back and answers `false`.
    pub(super) async fn reopen(
        &self,
        account: AccountId,
        now_ms: u64,
        closed_by: Option<OperationId>,
    ) -> StoreResult<bool> {
        let participant = self.participant();
        with_client!(self, client => {
            let transaction = begin_transaction(client).await.map_err(unavailable)?;
            // The row lock first, then a fresh look at the claims: a deletion claim taken while
            // this waited is visible now, and a claim is only ever taken under a share lock on
            // this row, so the two cannot both go ahead. `now_ms` was read before the wait, so a
            // completion that began meanwhile (it marks the row under the same lock) refuses
            // too: its campaign departures and provider deletions are never undone by a reopening.
            let locked = transaction
                .query_opt(
                    "SELECT 1 FROM account WHERE account_id = $1 AND status = 'closing' \
                     AND NOT closure_completion_started FOR UPDATE",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(unavailable)?;
            if locked.is_none() {
                return Ok(false);
            }
            let claimed = transaction
                .query_opt(
                    "SELECT 1 FROM identity_deletion_claim WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(unavailable)?;
            if claimed.is_some() {
                return Ok(false);
            }
            let reopened = transaction
                .execute(
                    // A reverse reopens only an account still closing under its staff closure.
                    "UPDATE account SET status = 'active', delete_after_ms = NULL, \
                     closing_operation_id = NULL WHERE account_id = $1 AND status = 'closing' \
                     AND delete_after_ms > $2 \
                     AND ($3::bytea IS NULL OR closing_operation_id = $3)",
                    &[
                        &&account.as_bytes()[..],
                        &to_i64(now_ms)?,
                        &closed_by.as_ref().map(|operation| &operation.as_bytes()[..]),
                    ],
                )
                .await
                .map_err(unavailable)?;
            if reopened != 1 {
                return Ok(false);
            }
            // A trial request cleared while the account was closing is raised again.
            transaction
                .execute(
                    "UPDATE account SET trial_due = true WHERE account_id = $1 \
                     AND verified_email_key IS NOT NULL AND NOT trial_barred \
                     AND trial_granted_key IS NULL AND email_verified_at_ms IS NOT NULL",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(unavailable)?;
            account_closure::cancel(participant, &transaction, account).await?;
            insert_event(
                &transaction,
                account,
                AccountEvent {
                    kind: EventKind::Reopened,
                    at_ms: now_ms,
                    device: DeviceLabel::Unknown,
                },
            )
            .await?;
            commit(transaction).await?;
            Ok(true)
        })
    }

    pub(super) async fn due(
        &self,
        now_ms: u64,
        limit: u32,
        after: Option<AccountId>,
    ) -> StoreResult<Vec<AccountId>> {
        with_client!(self, client => {
            let rows = client
                .query(
                    "SELECT account_id FROM account WHERE status = 'closing' \
                     AND delete_after_ms <= $1 AND account_id > $3 \
                     ORDER BY account_id LIMIT $2",
                    &[
                        &to_i64(now_ms)?,
                        &i64::from(limit),
                        &after.as_ref().map_or(&[][..], |id| &id.as_bytes()[..]),
                    ],
                )
                .await
                .map_err(unavailable)?;
            rows.iter()
                .map(|row| account_id(&row.try_get::<_, Vec<u8>>(0).map_err(unavailable)?))
                .collect()
        })
    }

    /// One completion chunk: its own transaction, which starts by locking the account row and
    /// checking the account is still `closing` and due. The first chunk also re-checks the
    /// blockers (a transfer may have made the account a host since it closed). A chunk that
    /// commits marks the account's completion as started, after which it never reopens.
    async fn chunk(
        &self,
        account: AccountId,
        now_ms: u64,
        after: Option<CampaignId>,
    ) -> StoreResult<Chunk> {
        let participant = self.participant();
        with_client!(self, client => {
            let transaction = begin_transaction(client).await.map_err(unavailable)?;
            let due = transaction
                .query_opt(
                    "SELECT 1 FROM account WHERE account_id = $1 AND status = 'closing' \
                     AND delete_after_ms <= $2 FOR UPDATE",
                    &[&&account.as_bytes()[..], &to_i64(now_ms)?],
                )
                .await
                .map_err(unavailable)?;
            if due.is_none() {
                return Ok(Chunk::NotDue);
            }
            if after.is_none() {
                let check =
                    account_closure::closure_check(participant, &transaction, account).await?;
                if !check.blocking.is_empty() {
                    return Ok(Chunk::Blocked(check));
                }
            }
            let step =
                account_closure::leave_chunk(participant, &transaction, account, after).await?;
            transaction
                .execute(
                    "UPDATE account SET closure_completion_started = true WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(unavailable)?;
            commit(transaction).await?;
            Ok(Chunk::Step(step))
        })
    }

    pub(super) async fn complete(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> StoreResult<CompletionOutcome> {
        let mut after = None;
        for _ in 0..MAXIMUM_CHUNKS_PER_ATTEMPT {
            match self.chunk(account, now_ms, after).await? {
                Chunk::NotDue => return Ok(CompletionOutcome::NotDue),
                Chunk::Blocked(check) => return Ok(CompletionOutcome::Blocked(check)),
                Chunk::Step(LeaveChunk::Done) => return Ok(CompletionOutcome::Completed),
                Chunk::Step(LeaveChunk::Continue(last)) => after = Some(last),
            }
        }
        Ok(CompletionOutcome::Continues)
    }

    /// Deletes one completed account's personal data, in one transaction, if it is still
    /// `closing`, due, and has no provider link left.
    pub(super) async fn purge_one(&self, account: AccountId, now_ms: u64) -> StoreResult<bool> {
        with_client!(self, client => {
            let transaction = begin_transaction(client).await.map_err(unavailable)?;
            let ready = transaction
                .query_opt(
                    "SELECT 1 FROM account a WHERE a.account_id = $1 AND a.status = 'closing' \
                     AND a.delete_after_ms <= $2 AND NOT EXISTS \
                     (SELECT 1 FROM identity_link l WHERE l.account_id = a.account_id) \
                     AND NOT EXISTS \
                     (SELECT 1 FROM identity_link_reconciled r WHERE r.account_id = a.account_id) \
                     FOR UPDATE OF a",
                    &[&&account.as_bytes()[..], &to_i64(now_ms)?],
                )
                .await
                .map_err(unavailable)?;
            if ready.is_none() {
                return Ok(false);
            }
            let id = account.as_bytes().to_vec();
            // The tombstone is the key the ledger granted the trial under, recorded on the
            // account in the grant's own transaction (or read from the ledger for a grant a
            // release without that record posted), not whatever address the account has now.
            transaction
                .execute(
                    "INSERT INTO email_tombstone (email_digest, recorded_at_ms) \
                     SELECT k, $2 FROM (SELECT COALESCE(trial_granted_key, \
                     ledger_grant_key(account_id)) AS k FROM account WHERE account_id = $1) s \
                     WHERE k IS NOT NULL ON CONFLICT (email_digest) DO NOTHING",
                    &[&id, &to_i64(now_ms)?],
                )
                .await
                .map_err(unavailable)?;
            // A suspended account leaves only its suspension record: the keyed digest of its
            // verified address and two dates (admin controls, decision 4). Its suspension and
            // sign-up review rows go with its data.
            transaction
                .execute(
                    "INSERT INTO suspension_tombstone (email_digest, suspended_at_ms, \
                     deleted_at_ms) SELECT a.verified_email_key, s.suspended_at_ms, $2 \
                     FROM account a JOIN account_suspension s ON s.account_id = a.account_id \
                     AND s.ended_at_ms IS NULL WHERE a.account_id = $1 \
                     AND a.verified_email_key IS NOT NULL ON CONFLICT (email_digest) DO UPDATE \
                     SET suspended_at_ms = LEAST(suspension_tombstone.suspended_at_ms, \
                     EXCLUDED.suspended_at_ms), deleted_at_ms = EXCLUDED.deleted_at_ms",
                    &[&id, &to_i64(now_ms)?],
                )
                .await
                .map_err(unavailable)?;
            for statement in [
                "DELETE FROM account_suspension WHERE account_id = $1",
                "DELETE FROM signup_review WHERE account_id = $1",
            ] {
                transaction
                    .execute(statement, &[&id])
                    .await
                    .map_err(unavailable)?;
            }
            // Staff reasons about the account are redacted with its data (admin controls,
            // decision 5); the append-only audit rows only point at them.
            transaction
                .execute(
                    "UPDATE operator_reason SET reason = $3, redacted_at_ms = $2 \
                     WHERE target_account = $1 AND redacted_at_ms IS NULL",
                    &[
                        &id,
                        &to_i64(now_ms)?,
                        &df_customer::operator_contract::REDACTED_REASON,
                    ],
                )
                .await
                .map_err(unavailable)?;
            for statement in [
                "DELETE FROM web_session WHERE account_id = $1",
                "DELETE FROM account_token WHERE account_id = $1",
                "DELETE FROM email_change WHERE account_id = $1",
                "DELETE FROM account_event WHERE account_id = $1",
                "DELETE FROM password_credential WHERE account_id = $1",
                "DELETE FROM identity_link_reconciled WHERE account_id = $1",
                "DELETE FROM identity_deletion_claim WHERE account_id = $1",
                "UPDATE account SET email_normalized = NULL, email_display = NULL, \
                 display_name = NULL, email_verified_at_ms = NULL, verified_email_key = NULL, \
                 verified_key_address = NULL, \
                 trial_granted_key = NULL, status = 'closed', \
                 delete_after_ms = NULL WHERE account_id = $1",
            ] {
                transaction
                    .execute(statement, &[&id])
                    .await
                    .map_err(unavailable)?;
            }
            commit(transaction).await?;
            Ok(true)
        })
    }
}
