//! The account-side effects of staff actions (`planning/admin-controls.md` sections 4 and 5).
//! Each is idempotent by its operation id or by its nature, so a retry after a crash between the
//! effect and its audit row repeats safely. Who may act is the caller's check
//! (`OperatorService::begin_action`); this only applies.

use df_types::{AccountId, OperationId};

use crate::records::{
    AccountRecord, RevokeReason, RevokeScope, SuspendOutcome, Suspension, UnsuspendOutcome,
};
use crate::service::{CustomerService, MailJob, ServiceError, account_label, audit, read, write};
use crate::throttle::{Subject, ThrottleScope};
use crate::{AccountStore, EmailSender};

/// Which link staff send again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaffLink {
    /// The address verification link (unverified accounts only).
    Verification,
    /// A password reset link (or the identity provider's), as the person's own "forgot
    /// password" would send.
    PasswordReset,
}

/// What re-sending a link did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaffResend {
    Sent,
    /// Verification asked for an address that is already verified.
    AlreadyVerified,
    /// The account's own resend limit was reached; nothing was sent.
    Throttled,
    /// No such account, or it has no address (closed).
    NoAccount,
}

impl<S: AccountStore, M: EmailSender> CustomerService<S, M> {
    /// The account record for a staff action, by id.
    pub async fn account_for_staff(
        &self,
        account: AccountId,
    ) -> Result<Option<AccountRecord>, ServiceError> {
        read(self.shared.store.account(account)).await
    }

    /// The account's live sign-in sessions, for the console.
    pub async fn staff_sessions(
        &self,
        account: AccountId,
    ) -> Result<Vec<crate::SessionSummary>, ServiceError> {
        let now_ms = self.now_ms();
        let idle_before_ms =
            crate::retention::idle_before_ms(now_ms, self.shared.tunables.sessions.idle);
        read(self.shared.store.sessions(account, now_ms, idle_before_ms)).await
    }

    /// Ends one sign-in session of the account (another account's session id matches nothing).
    /// Returns how many ended (0 or 1).
    pub async fn staff_revoke_session(
        &self,
        account: AccountId,
        session: df_types::WebSessionId,
        by: AccountId,
    ) -> Result<u64, ServiceError> {
        let revoked = write(self.shared.store.revoke_sessions(
            account,
            RevokeScope::One(session),
            RevokeReason::SignOutEverywhere,
            self.now_ms(),
            None,
        ))
        .await?;
        audit(
            "account.session_revoked_by_staff",
            format!(
                "ACCOUNT session_revoked_by_staff account={} by={} revoked={revoked}",
                account_label(account),
                account_label(by)
            ),
        );
        Ok(revoked)
    }

    /// The account's open suspension, if any.
    pub async fn staff_suspension(
        &self,
        account: AccountId,
    ) -> Result<Option<Suspension>, ServiceError> {
        read(self.shared.store.suspension(account)).await
    }

    /// Suspends the account and revokes every session (one store transaction).
    pub async fn staff_suspend(
        &self,
        account: AccountId,
        operation: OperationId,
        by: AccountId,
    ) -> Result<SuspendOutcome, ServiceError> {
        let outcome = write(self.shared.store.suspend_account(
            account,
            operation,
            by,
            self.now_ms(),
        ))
        .await?;
        audit(
            "account.suspended",
            format!(
                "ACCOUNT suspended account={} by={} outcome={outcome:?}",
                account_label(account),
                account_label(by)
            ),
        );
        Ok(outcome)
    }

    /// Ends the open suspension `suspension`; the person signs in again.
    pub async fn staff_unsuspend(
        &self,
        account: AccountId,
        suspension: OperationId,
        operation: OperationId,
        by: AccountId,
    ) -> Result<UnsuspendOutcome, ServiceError> {
        let outcome = write(self.shared.store.unsuspend_account(
            account,
            suspension,
            operation,
            by,
            self.now_ms(),
        ))
        .await?;
        audit(
            "account.unsuspended",
            format!(
                "ACCOUNT unsuspended account={} by={} outcome={outcome:?}",
                account_label(account),
                account_label(by)
            ),
        );
        Ok(outcome)
    }

    /// Signs the account out everywhere; with `send_reset`, queues the reset the person's own
    /// "forgot password" would send. Returns how many sessions ended.
    pub async fn staff_sign_out_everywhere(
        &self,
        account: AccountId,
        by: AccountId,
        send_reset: bool,
    ) -> Result<u64, ServiceError> {
        let revoked = write(self.shared.store.revoke_sessions(
            account,
            RevokeScope::All,
            RevokeReason::SignOutEverywhere,
            self.now_ms(),
            None,
        ))
        .await?;
        let reset = if send_reset {
            self.staff_resend(account, StaffLink::PasswordReset).await?
        } else {
            StaffResend::Sent
        };
        audit(
            "account.signed_out_by_staff",
            format!(
                "ACCOUNT signed_out_by_staff account={} by={} revoked={revoked} reset={}",
                account_label(account),
                account_label(by),
                if send_reset {
                    format!("{reset:?}")
                } else {
                    "none".to_owned()
                }
            ),
        );
        Ok(revoked)
    }

    /// Sends a link again, under the account's own resend limits.
    pub async fn staff_resend(
        &self,
        account: AccountId,
        link: StaffLink,
    ) -> Result<StaffResend, ServiceError> {
        let Some(record) = read(self.shared.store.account(account)).await? else {
            return Ok(StaffResend::NoAccount);
        };
        let Some(email) = record.email.clone() else {
            return Ok(StaffResend::NoAccount);
        };
        let outcome = match link {
            StaffLink::Verification => {
                if record.is_verified {
                    StaffResend::AlreadyVerified
                } else if !self.admit(
                    ThrottleScope::VerificationResendPerAccount,
                    Subject::Account(account),
                ) {
                    StaffResend::Throttled
                } else {
                    self.send_verification(&record, &email).await?;
                    StaffResend::Sent
                }
            }
            StaffLink::PasswordReset => {
                if self.admit(
                    ThrottleScope::ResetPerEmail,
                    Subject::Email(email.normalized()),
                ) {
                    self.reserve_mail()?.send(MailJob::PasswordReset {
                        normalized_email: email.normalized().to_owned(),
                    });
                    StaffResend::Sent
                } else {
                    StaffResend::Throttled
                }
            }
        };
        audit(
            "account.link_resent_by_staff",
            format!(
                "ACCOUNT link_resent_by_staff account={} link={link:?} outcome={outcome:?}",
                account_label(account)
            ),
        );
        Ok(outcome)
    }
}
