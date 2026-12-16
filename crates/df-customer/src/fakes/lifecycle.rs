//! Account closure, reopening, retention purge, event history, receipts, and summary methods.

use df_types::AccountId;

use super::state::{ReceiptRow, State, receipt_key};
use crate::{
    closure::{CloseOutcome, ClosureCheck, CompletionOutcome, ScheduledDeletion},
    records::{
        AccountEvent, AccountRecord, AccountStatus, AccountsSummary, DeviceLabel, EventKind,
        OperationClaim, OperationKey, PurgeCounts, ReceiptOutcome, RecentAccount, RetentionCutoffs,
        RevokeScope,
    },
};

impl State {
    pub(crate) fn close_account(
        &mut self,
        account: AccountId,
        now_ms: u64,
        delete_after_ms: u64,
        operation: Option<df_types::OperationId>,
    ) -> CloseOutcome {
        let Some(record) = self.accounts.get(&account) else {
            return CloseOutcome::Blocked(ClosureCheck::default());
        };
        if record.status == AccountStatus::Closing {
            return CloseOutcome::AlreadyClosing {
                delete_after_ms: record.delete_after_ms.unwrap_or(delete_after_ms),
            };
        }
        // The decision is made before anything is written, which is what a rolled-back
        // transaction leaves behind.
        let check = self.closure_check(account);
        if !check.blocking.is_empty() {
            return CloseOutcome::Blocked(check);
        }
        if let Some(record) = self.accounts.get_mut(&account) {
            record.status = AccountStatus::Closing;
            record.delete_after_ms = Some(delete_after_ms);
        }
        if let Some(operation) = operation {
            self.closing_operations.insert(account, operation);
        }
        let mut scheduled = Vec::new();
        for entry in &mut self.campaigns {
            if entry.seed.archived
                && entry.seed.owner == account
                && entry.scheduled_delete_at_ms.is_none()
            {
                entry.scheduled_delete_at_ms = Some(delete_after_ms);
                scheduled.push(ScheduledDeletion {
                    campaign: entry.seed.campaign,
                    name: entry.seed.name.clone(),
                    members: entry.seed.members.clone(),
                });
            }
        }
        for proposal in &mut self.proposals {
            if proposal.from == account {
                proposal.is_open = false;
            }
        }
        self.revoke(account, RevokeScope::All, now_ms);
        self.revoke_open_tokens(account);
        self.event(account, EventKind::Closed, now_ms, DeviceLabel::Unknown);
        CloseOutcome::Closed {
            delete_after_ms,
            scheduled,
        }
    }

    pub(crate) fn reopen_account(
        &mut self,
        account: AccountId,
        now_ms: u64,
        closed_by: Option<df_types::OperationId>,
    ) -> bool {
        if closed_by.is_some() && self.closing_operations.get(&account) != closed_by.as_ref() {
            return false;
        }
        // Once its completion has begun (and so before its provider users are deleted), the
        // account cannot come back.
        if self.completing.contains(&account)
            || self
                .deleting
                .values()
                .any(|held| held.claimant == Some(account))
        {
            return false;
        }
        let Some(record) = self.accounts.get_mut(&account).filter(|record| {
            record.status == AccountStatus::Closing
                && record.delete_after_ms.is_some_and(|at| at > now_ms)
        }) else {
            return false;
        };
        record.status = AccountStatus::Active;
        record.delete_after_ms = None;
        self.closing_operations.remove(&account);
        for entry in &mut self.campaigns {
            if entry.seed.owner == account {
                entry.scheduled_delete_at_ms = None;
            }
        }
        self.event(account, EventKind::Reopened, now_ms, DeviceLabel::Unknown);
        true
    }

    pub(crate) fn due_closures(
        &self,
        now_ms: u64,
        limit: u32,
        after: Option<AccountId>,
    ) -> Vec<AccountId> {
        let mut due: Vec<(AccountId, u64)> = self
            .accounts
            .values()
            .filter(|account| account.status == AccountStatus::Closing)
            .filter(|account| after.is_none_or(|after| account.id.as_bytes() > after.as_bytes()))
            .filter_map(|account| {
                account
                    .delete_after_ms
                    .filter(|at| *at <= now_ms)
                    .map(|at| (account.id, at))
            })
            .collect();
        due.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        due.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        due.into_iter().map(|(id, _)| id).collect()
    }

    pub(crate) fn complete_closure(
        &mut self,
        account: AccountId,
        now_ms: u64,
    ) -> CompletionOutcome {
        if !self.is_closure_due(account, now_ms) {
            return CompletionOutcome::NotDue;
        }
        let check = self.closure_check(account);
        if !check.blocking.is_empty() {
            return CompletionOutcome::Blocked(check);
        }
        for entry in &mut self.campaigns {
            entry.seed.members.retain(|member| *member != account);
        }
        self.completing.insert(account);
        CompletionOutcome::Completed
    }

    pub(crate) fn purge_closed(&mut self, account: AccountId, now_ms: u64) -> bool {
        let purgeable = self.is_closure_due(account, now_ms)
            && !self.identities.values().any(|linked| *linked == account);
        if !purgeable {
            return false;
        }
        let verified_email = self
            .accounts
            .get(&account)
            .filter(|record| record.is_verified)
            .and_then(|record| record.email.as_ref())
            .map(|email| email.normalized().to_owned());
        if let Some(record) = self.accounts.get_mut(&account) {
            if let Some(email) = record.email.take() {
                self.by_email.remove(email.normalized());
            }
            record.password_hash = None;
            record.display_name = None;
            record.status = AccountStatus::Closed;
            record.delete_after_ms = None;
        }
        self.sessions.retain(|_, row| row.record.account != account);
        self.tokens.retain(|_, row| row.token.account != account);
        self.changes.retain(|_, change| change.account != account);
        self.events.remove(&account);
        self.google_links.retain(|_, linked| *linked != account);
        self.oauth_attempts
            .retain(|_, row| row.account != Some(account));
        self.google_proofs
            .retain(|session, _| self.sessions.contains_key(session));
        // A suspended account leaves only its suspension record: the address key and two dates.
        if let Some(row) = self
            .suspensions
            .iter()
            .find(|row| row.account == account && row.ended_by.is_none())
            && let Some(email) = &verified_email
        {
            self.suspension_records.insert(
                email.clone(),
                crate::SuspensionRecord {
                    suspended_at_ms: row.open.suspended_at_ms,
                    deleted_at_ms: now_ms,
                },
            );
        }
        self.suspensions.retain(|row| row.account != account);
        self.cleared_signup_flags.remove(&account);
        for (target, reason) in self.operator_reasons.values_mut() {
            if *target == account && !reason.is_redacted {
                crate::operator_contract::REDACTED_REASON.clone_into(&mut reason.text);
                reason.is_redacted = true;
            }
        }
        true
    }

    pub(crate) fn events(&self, account: AccountId, limit: u32) -> Vec<AccountEvent> {
        self.events
            .get(&account)
            .map(|events| {
                events
                    .iter()
                    .rev()
                    .take(usize::try_from(limit).unwrap_or(usize::MAX))
                    .copied()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn claim_operation(
        &mut self,
        key: OperationKey,
        fingerprint: [u8; 32],
        now_ms: u64,
    ) -> OperationClaim {
        let entry = receipt_key(&key);
        if let Some(receipt) = self.receipts.get(&entry) {
            if receipt.fingerprint != fingerprint {
                return OperationClaim::Conflict;
            }
            return receipt
                .outcome
                .map_or(OperationClaim::InProgress, OperationClaim::Replayed);
        }
        self.receipts.insert(
            entry,
            ReceiptRow {
                fingerprint,
                outcome: None,
                created_at_ms: now_ms,
            },
        );
        OperationClaim::New
    }

    pub(crate) fn finish_operation(&mut self, key: OperationKey, outcome: ReceiptOutcome) {
        if let Some(receipt) = self.receipts.get_mut(&receipt_key(&key)) {
            receipt.outcome = Some(outcome);
        }
    }

    pub(crate) fn release_operation(&mut self, key: OperationKey) {
        let entry = receipt_key(&key);
        if self
            .receipts
            .get(&entry)
            .is_some_and(|receipt| receipt.outcome.is_none())
        {
            self.receipts.remove(&entry);
        }
    }

    pub(crate) fn purge(&mut self, cutoffs: RetentionCutoffs) -> PurgeCounts {
        let mut counts = PurgeCounts::default();
        self.oauth_attempts
            .retain(|_, attempt| attempt.expires_at_ms > cutoffs.now_ms);
        let before = self.sessions.len();
        self.sessions.retain(|_, row| {
            let ended = row
                .revoked_at_ms
                .is_some_and(|at| at < cutoffs.sessions_ended_before_ms)
                || row.absolute_expires_at_ms < cutoffs.sessions_ended_before_ms
                || row.record.last_seen_at_ms < cutoffs.sessions_last_seen_before_ms;
            !ended
        });
        counts.sessions = u64::try_from(before - self.sessions.len()).unwrap_or(u64::MAX);
        self.google_proofs
            .retain(|session, _| self.sessions.contains_key(session));
        let before = self.tokens.len();
        self.tokens
            .retain(|_, row| row.token.expires_at_ms >= cutoffs.tokens_before_ms);
        counts.tokens = u64::try_from(before - self.tokens.len()).unwrap_or(u64::MAX);
        self.suspension_records
            .retain(|_, record| record.deleted_at_ms >= cutoffs.suspension_records_before_ms);
        let before = self.receipts.len();
        self.receipts
            .retain(|_, receipt| receipt.created_at_ms >= cutoffs.receipts_before_ms);
        counts.receipts = u64::try_from(before - self.receipts.len()).unwrap_or(u64::MAX);
        counts
    }

    pub(crate) fn summary(&self, recent: u32) -> AccountsSummary {
        let mut summary = AccountsSummary::default();
        for account in self.accounts.values() {
            match account.status {
                AccountStatus::Active => summary.active += 1,
                AccountStatus::Closing => summary.closing += 1,
                AccountStatus::Closed => summary.closed += 1,
            }
            if account.is_verified {
                summary.verified += 1;
            }
        }
        let mut accounts: Vec<&AccountRecord> = self.accounts.values().collect();
        accounts.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms).then(a.id.cmp(&b.id)));
        summary.recent = accounts
            .into_iter()
            .take(usize::try_from(recent).unwrap_or(usize::MAX))
            .map(|account| RecentAccount {
                id: account.id,
                email: account.email.clone(),
                status: account.status,
                is_verified: account.is_verified,
                is_suspended: account.is_suspended,
                active_sessions: self
                    .sessions
                    .values()
                    .filter(|row| row.record.account == account.id && row.revoked_at_ms.is_none())
                    .count() as u64,
                last_event: self
                    .events
                    .get(&account.id)
                    .and_then(|events| events.last().copied()),
            })
            .collect();
        summary
    }
}
