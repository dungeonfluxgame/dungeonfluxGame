//! The retention pass (`service-operations.md` retention classes): expired sessions and tokens,
//! receipts past 90 days, and the personal data of closed accounts whose reopening window ended.
//! One owned task; each pass is one bounded store call.

use std::{sync::Arc, time::Duration};

use df_types::{AccountId, saturating_millis};

use crate::{
    closure::CompletionOutcome,
    ports::AccountStore,
    records::{IdentityDeletion, RetentionCutoffs},
    service::{
        ProviderDeletion, RETENTION_INTERVAL, STORE_DEADLINE, Shared, account_label, audit,
        delete_provider_user,
    },
};

/// Unconfirmed orphan deletions retried per retention pass.
const ORPHANS_PER_PASS: u32 = 20;

/// Due accounts closed out per retention pass; the rest wait for the next.
const ACCOUNTS_PER_PASS: u32 = 20;
/// Store deadlines a completion (a handful of chunk transactions) may use in all.
const CHUNK_BUDGET: u32 = 6;
/// Revoked or expired sessions are kept this long for the security history, then deleted.
pub const SESSION_RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Expired tokens are kept this long, then deleted.
pub const TOKEN_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
/// Operation receipts are kept this long; older operation ids are refused as expired.
pub const RECEIPT_RETENTION: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// Sessions last used before this are idle-expired now.
pub(crate) fn idle_before_ms(now_ms: u64, idle: Duration) -> u64 {
    now_ms.saturating_sub(saturating_millis(idle))
}

pub(crate) fn cutoffs(
    now_ms: u64,
    idle: Duration,
    suspension_records: Duration,
) -> RetentionCutoffs {
    let ended_before_ms = now_ms.saturating_sub(saturating_millis(SESSION_RETENTION));
    RetentionCutoffs {
        now_ms,
        sessions_ended_before_ms: ended_before_ms,
        sessions_last_seen_before_ms: ended_before_ms.saturating_sub(saturating_millis(idle)),
        tokens_before_ms: now_ms.saturating_sub(saturating_millis(TOKEN_RETENTION)),
        receipts_before_ms: now_ms.saturating_sub(saturating_millis(RECEIPT_RETENTION)),
        suspension_records_before_ms: now_ms.saturating_sub(saturating_millis(suspension_records)),
    }
}

pub(crate) async fn run<S: AccountStore, M>(shared: Arc<Shared<S, M>>) {
    let mut interval = tokio::time::interval(RETENTION_INTERVAL);
    loop {
        interval.tick().await;
        pass(&shared).await;
    }
}

/// One retention pass: the accounts whose closing window has passed, one at a time, then the
/// general cleanup. Failures are per account: it is audited and skipped, and the pass goes on.
pub(crate) async fn pass<S: AccountStore, M>(shared: &Shared<S, M>) {
    close_out_due_accounts(shared).await;
    recover_orphan_deletions(shared).await;
    let cutoffs = cutoffs(
        shared.clock.now_ms(),
        shared.tunables.sessions.idle,
        shared.tunables.suspension_record_retention,
    );
    match tokio::time::timeout(STORE_DEADLINE, shared.store.purge(cutoffs)).await {
        Ok(Ok(counts)) => audit(
            "account.retention",
            format!(
                "ACCOUNT retention sessions={} tokens={} receipts={}",
                counts.sessions, counts.tokens, counts.receipts
            ),
        ),
        Ok(Err(_)) | Err(_) => audit(
            "account.retention",
            "ACCOUNT retention_failed reason=store_unavailable".to_owned(),
        ),
    }
}

/// Closes out at most `ACCOUNTS_PER_PASS` due accounts. For each, in order: the completion check
/// and the campaign side (blockers keep the account `closing` and delete nothing), then the
/// provider's user (deleted, and its link dropped, only for an account that passed), then the
/// account's personal data.
async fn close_out_due_accounts<S: AccountStore, M>(shared: &Shared<S, M>) {
    let after = shared.closure_cursor.lock().map_or(None, |cursor| *cursor);
    let mut due = match due_closures(shared, after).await {
        Some(due) => due,
        None => return,
    };
    if due.is_empty() && after.is_some() {
        due = match due_closures(shared, None).await {
            Some(due) => due,
            None => return,
        };
    }
    // The next pass continues after this batch, so a blocked account cannot hold up the rest.
    if let Ok(mut cursor) = shared.closure_cursor.lock() {
        *cursor = (due.len() == ACCOUNTS_PER_PASS as usize)
            .then(|| due.last().copied())
            .flatten();
    }
    for account in due {
        let outcome = close_out(shared, account).await;
        audit(
            "account.closure_completion",
            format!(
                "ACCOUNT closure_completion account={} outcome={outcome}",
                account_label(account)
            ),
        );
    }
}

/// Closes out one due account: completion and the campaign side, provider users, then the
/// personal data. Returns the audit word (`"purged"` when everything is gone).
pub(crate) async fn close_out<S: AccountStore, M>(
    shared: &Shared<S, M>,
    account: AccountId,
) -> &'static str {
    // Money that appeared during the window is settled before anything is left or deleted.
    match shared.money_hold.get() {
        Some(hold) => match tokio::time::timeout(STORE_DEADLINE, hold.holds_money(account)).await {
            Ok(Ok(false)) => {}
            Ok(Ok(true)) => return "money_held",
            Ok(Err(_)) | Err(_) => return "money_check_failed",
        },
        // Not connected yet (finance starts after this service): the account stays closing
        // and the next pass asks again; data is never deleted unchecked.
        None => {
            audit(
                "account.closure_money_check",
                format!(
                    "ACCOUNT closure_money_check account={} outcome=not_connected",
                    account_label(account)
                ),
            );
            return "money_check_not_connected";
        }
    }
    let now_ms = shared.clock.now_ms();
    match tokio::time::timeout(
        STORE_DEADLINE * CHUNK_BUDGET,
        shared.store.complete_closure(account, now_ms),
    )
    .await
    {
        Ok(Ok(CompletionOutcome::Completed)) => {}
        Ok(Ok(CompletionOutcome::Blocked(_))) => return "blocked",
        Ok(Ok(CompletionOutcome::NotDue)) => return "not_due",
        Ok(Ok(CompletionOutcome::Continues)) => return "continues",
        Ok(Err(_)) | Err(_) => return "completion_failed",
    }
    if !delete_provider_users(shared, account).await {
        return "provider_user_kept";
    }
    match tokio::time::timeout(STORE_DEADLINE, shared.store.purge_closed(account, now_ms)).await {
        Ok(Ok(true)) => "purged",
        Ok(Ok(false)) => "not_purged",
        Ok(Err(_)) | Err(_) => "purge_failed",
    }
}

/// What retention found for one provider subject of a closing account.
#[derive(Clone, Copy)]
enum Found {
    Deleted,
    Unknown,
    NotOurs,
    Busy,
}

impl Found {
    /// The audit value (`telemetry.rs` `PROVIDER_USERS`).
    fn label(self) -> &'static str {
        match self {
            Self::Deleted => "deleted",
            Self::Unknown => "unknown",
            Self::NotOurs => "not_ours",
            Self::Busy => "busy",
        }
    }
}

/// Deletes the account's provider users and drops their links. `false` when any is kept (a
/// provider failure, or a store failure dropping the link): the account is retried next pass.
async fn delete_provider_users<S: AccountStore, M>(
    shared: &Shared<S, M>,
    account: AccountId,
) -> bool {
    let Some(provider) = shared.identity.erased() else {
        return true;
    };
    let mut identities =
        match tokio::time::timeout(STORE_DEADLINE, shared.store.identities_of(account)).await {
            Ok(Ok(identities)) => identities,
            Ok(Err(_)) | Err(_) => return false,
        };
    match tokio::time::timeout(
        STORE_DEADLINE,
        shared.store.reconciled_identities_of(account),
    )
    .await
    {
        Ok(Ok(set_aside)) => identities.extend(set_aside),
        Ok(Err(_)) | Err(_) => return false,
    }
    for (kind, subject) in identities {
        // The claim fences the subject against every writer before the provider user is deleted.
        // A subject another account now holds (one an upgrade set aside, linked since) is not
        // ours to delete, so only our record of it is dropped; one another worker is deleting is
        // left to that worker and retried next pass.
        let claim = tokio::time::timeout(
            STORE_DEADLINE,
            shared.store.claim_identity_deletion(
                Some(account),
                kind,
                &subject,
                shared.clock.now_ms(),
            ),
        )
        .await;
        let (outcome, generation) = match claim {
            Ok(Ok(IdentityDeletion::Ours { generation })) => (
                match delete_provider_user(provider.as_ref(), &subject).await {
                    ProviderDeletion::Done => Found::Deleted,
                    ProviderDeletion::Unknown => Found::Unknown,
                },
                Some(generation),
            ),
            Ok(Ok(IdentityDeletion::HeldByAnother)) => (Found::NotOurs, None),
            Ok(Ok(IdentityDeletion::Busy)) => (Found::Busy, None),
            // Reopened, or not yet due: nothing of this account is deleted, and its records stay.
            Ok(Ok(IdentityDeletion::NotDue)) => return false,
            Ok(Err(_)) | Err(_) => return false,
        };
        // Only a confirmed deletion (or a subject that was never ours) drops the record, and the
        // claim then stays as a tombstone for any login still holding the subject. A completion
        // whose claim a successor took over is stale and removes nothing. An unknown outcome
        // keeps the fence until the lease passes and a later pass asks again.
        let unlinked = matches!(outcome, Found::Deleted | Found::NotOurs)
            && matches!(
                tokio::time::timeout(
                    STORE_DEADLINE,
                    shared
                        .store
                        .unlink_identity(account, kind, &subject, generation),
                )
                .await,
                Ok(Ok(true))
            );
        audit(
            "account.provider_user_deleted",
            format!(
                "ACCOUNT provider_user_deleted account={} provider={} provider_user={} \
                 unlinked={unlinked}",
                account_label(account),
                kind.label(),
                outcome.label()
            ),
        );
        if !unlinked {
            return false;
        }
    }
    true
}

/// The next batch of accounts due to close out after `after`; `None` when the store failed.
async fn due_closures<S: AccountStore, M>(
    shared: &Shared<S, M>,
    after: Option<AccountId>,
) -> Option<Vec<AccountId>> {
    match tokio::time::timeout(
        STORE_DEADLINE,
        shared
            .store
            .due_closures(shared.clock.now_ms(), ACCOUNTS_PER_PASS, after),
    )
    .await
    {
        Ok(Ok(due)) => Some(due),
        Ok(Err(_)) | Err(_) => {
            audit(
                "account.closure_completion",
                "ACCOUNT closure_completion_failed reason=store_unavailable".to_owned(),
            );
            None
        }
    }
}

/// Provider users no account records whose deletion was claimed and never confirmed (the answer
/// was lost, or the worker stopped) are deleted again; deleting a user that is already gone
/// succeeds, which confirms the claim.
async fn recover_orphan_deletions<S: AccountStore, M>(shared: &Shared<S, M>) {
    let Some(provider) = shared.identity.erased() else {
        return;
    };
    let now_ms = shared.clock.now_ms();
    let lapsed = match tokio::time::timeout(
        STORE_DEADLINE,
        shared.store.lapsed_orphan_claims(now_ms, ORPHANS_PER_PASS),
    )
    .await
    {
        Ok(Ok(lapsed)) => lapsed,
        Ok(Err(_)) | Err(_) => return,
    };
    for (kind, subject) in lapsed {
        let claim = tokio::time::timeout(
            STORE_DEADLINE,
            shared
                .store
                .claim_identity_deletion(None, kind, &subject, now_ms),
        )
        .await;
        let Ok(Ok(IdentityDeletion::Ours { generation })) = claim else {
            continue;
        };
        let confirmed = delete_provider_user(provider.as_ref(), &subject).await
            == ProviderDeletion::Done
            && matches!(
                tokio::time::timeout(
                    STORE_DEADLINE,
                    shared
                        .store
                        .confirm_identity_deletion(kind, &subject, generation),
                )
                .await,
                Ok(Ok(true))
            );
        audit(
            "account.orphan_deletion_recovered",
            format!(
                "ACCOUNT orphan_deletion_recovered provider={} confirmed={confirmed}",
                kind.label()
            ),
        );
    }
}
