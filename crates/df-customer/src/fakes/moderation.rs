//! Staff suspension, expedited closure, signup flags, and suspension-record state methods.

use df_types::{AccountId, OperationId};

use super::state::{State, SuspensionRow};
use crate::records::{AccountStatus, RevokeScope};

impl State {
    pub(crate) fn suspend_account(
        &mut self,
        account: AccountId,
        operation: OperationId,
        by: AccountId,
        now_ms: u64,
        after: Option<OperationId>,
    ) -> crate::SuspendOutcome {
        if !self.accounts.contains_key(&account) {
            return crate::SuspendOutcome::NoAccount;
        }
        if self
            .suspensions
            .iter()
            .any(|row| row.open.operation == operation)
        {
            return crate::SuspendOutcome::Replayed;
        }
        if self
            .suspensions
            .iter()
            .any(|row| row.account == account && row.ended_by.is_none())
        {
            return crate::SuspendOutcome::AlreadySuspended;
        }
        if let Some(after) = after {
            let newest = self
                .suspensions
                .iter()
                .rev()
                .find(|row| row.account == account);
            if newest.and_then(|row| row.ended_by) != Some(after) {
                return crate::SuspendOutcome::Superseded;
            }
        }
        self.suspensions.push(SuspensionRow {
            account,
            open: crate::Suspension {
                operation,
                suspended_at_ms: now_ms,
                suspended_by: by,
            },
            ended_by: None,
        });
        if let Some(record) = self.accounts.get_mut(&account) {
            record.is_suspended = true;
        }
        let revoked = self.revoke(account, RevokeScope::All, now_ms);
        self.revoke_open_tokens(account);
        crate::SuspendOutcome::Suspended { revoked }
    }

    pub(crate) fn unsuspend_account(
        &mut self,
        account: AccountId,
        suspension: OperationId,
        operation: OperationId,
    ) -> crate::UnsuspendOutcome {
        if self
            .suspensions
            .iter()
            .any(|row| row.ended_by == Some(operation))
        {
            return crate::UnsuspendOutcome::Replayed;
        }
        let Some(row) = self.suspensions.iter_mut().find(|row| {
            row.account == account && row.open.operation == suspension && row.ended_by.is_none()
        }) else {
            return crate::UnsuspendOutcome::NotOpen;
        };
        row.ended_by = Some(operation);
        if let Some(record) = self.accounts.get_mut(&account) {
            record.is_suspended = false;
        }
        crate::UnsuspendOutcome::Unsuspended
    }

    pub(crate) fn expedite_closure(&mut self, account: AccountId, now_ms: u64) -> bool {
        let Some(record) = self
            .accounts
            .get_mut(&account)
            .filter(|record| record.status == AccountStatus::Closing)
        else {
            return false;
        };
        record.delete_after_ms = Some(record.delete_after_ms.map_or(now_ms, |at| at.min(now_ms)));
        true
    }

    pub(crate) fn signup_flag(&self, account: AccountId) -> Option<crate::SignupFlag> {
        if self.cleared_signup_flags.contains_key(&account) {
            return None;
        }
        self.accounts
            .get(&account)
            .filter(|record| record.is_verified)
            .and_then(|record| record.email.as_ref())
            .filter(|email| self.suspension_records.contains_key(email.normalized()))
            .and_then(|_| self.accounts.get(&account))
            .map(|record| crate::SignupFlag {
                flagged_at_ms: record.created_at_ms,
            })
    }

    pub(crate) fn clear_signup_flag(&mut self, account: AccountId, operation: OperationId) -> bool {
        if self.cleared_signup_flags.get(&account) == Some(&operation) {
            return true;
        }
        if self.signup_flag(account).is_none() {
            return false;
        }
        self.cleared_signup_flags.insert(account, operation);
        true
    }

    pub(crate) fn suspension_record(
        &self,
        normalized_email: &str,
    ) -> Option<crate::SuspensionRecord> {
        self.suspension_records.get(normalized_email).copied()
    }

    pub(crate) fn erase_suspension_record(&mut self, normalized_email: &str) -> bool {
        self.suspension_records.remove(normalized_email).is_some()
    }

    pub(crate) fn suspension(&self, account: AccountId) -> Option<crate::Suspension> {
        self.suspensions
            .iter()
            .find(|row| row.account == account && row.ended_by.is_none())
            .map(|row| row.open)
    }
}
