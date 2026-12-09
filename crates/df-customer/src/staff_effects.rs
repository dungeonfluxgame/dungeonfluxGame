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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaffLink {
    /// The address verification link (unverified accounts only).
    Verification,
    /// A password reset link (or the identity provider's), as the person's own "forgot
    /// password" would send.
    PasswordReset,
}

/// What re-sending a link did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    /// Suspends the account and revokes every session (one store transaction). With `after`,
    /// a reverse of the unsuspend `after`: only while that unsuspend is the newest change
    /// (`planning/admin-controls.md` section 13).
    pub async fn staff_suspend(
        &self,
        account: AccountId,
        operation: OperationId,
        by: AccountId,
        after: Option<OperationId>,
    ) -> Result<SuspendOutcome, ServiceError> {
        let outcome =
            write(
                self.shared
                    .store
                    .suspend_account(account, operation, by, self.now_ms(), after),
            )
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
    /// "forgot password" would send. Returns what happened to the reset link (`None`: not asked).
    pub async fn staff_sign_out_everywhere(
        &self,
        account: AccountId,
        by: AccountId,
        send_reset: bool,
    ) -> Result<Option<StaffResend>, ServiceError> {
        let revoked = write(self.shared.store.revoke_sessions(
            account,
            RevokeScope::All,
            RevokeReason::SignOutEverywhere,
            self.now_ms(),
            None,
        ))
        .await?;
        let reset = if send_reset {
            Some(self.staff_resend(account, StaffLink::PasswordReset).await?)
        } else {
            None
        };
        audit(
            "account.signed_out_by_staff",
            format!(
                "ACCOUNT signed_out_by_staff account={} by={} revoked={revoked} reset={}",
                account_label(account),
                account_label(by),
                reset.map_or_else(|| "none".to_owned(), |reset| format!("{reset:?}"))
            ),
        );
        Ok(reset)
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

    /// Clears the account's display name (`planning/admin-controls.md` section 5, reset profile).
    /// A cleared name does not come back.
    pub async fn staff_clear_display_name(
        &self,
        account: AccountId,
        by: AccountId,
    ) -> Result<(), ServiceError> {
        write(self.shared.store.update_profile(account, None)).await?;
        audit(
            "account.profile_reset_by_staff",
            format!(
                "ACCOUNT profile_reset_by_staff account={} by={}",
                account_label(account),
                account_label(by)
            ),
        );
        Ok(())
    }

    /// Closes the account for its holder at their verified request: the same 30-day window, the
    /// same campaign checks and member mail as their own closure (section 5, delete account).
    /// Money blockers are the caller's check, before this.
    pub async fn staff_close(
        &self,
        account: AccountId,
        operation: OperationId,
        by: AccountId,
    ) -> Result<crate::CloseOutcome, ServiceError> {
        let now_ms = self.now_ms();
        let window_ms = df_types::saturating_millis(self.shared.tunables.closure_window);
        let outcome = write(self.shared.store.close_account(
            account,
            now_ms,
            now_ms.saturating_add(window_ms),
            Some(operation),
        ))
        .await?;
        if let crate::CloseOutcome::Closed {
            delete_after_ms,
            scheduled,
        } = &outcome
        {
            self.notify_scheduled_deletions(scheduled, *delete_after_ms)
                .await;
        }
        audit(
            "account.closed_by_staff",
            format!(
                "ACCOUNT closed_by_staff account={} by={} outcome={}",
                account_label(account),
                account_label(by),
                match &outcome {
                    crate::CloseOutcome::Closed { .. } => "closing",
                    crate::CloseOutcome::Blocked(_) => "blocked",
                    crate::CloseOutcome::AlreadyClosing { .. } => "already_closing",
                }
            ),
        );
        Ok(outcome)
    }

    /// Reopens a closing account inside its window at its holder's verified request (section 5,
    /// restore). `false` when it is not closing or its window has passed. A suspended account
    /// is refused (`ServiceError::Suspended`): unsuspend it first. With `closed_by`, a reverse
    /// of that staff closure: only while the account is closing under it (section 13).
    pub async fn staff_reopen(
        &self,
        account: AccountId,
        by: AccountId,
        closed_by: Option<OperationId>,
    ) -> Result<bool, ServiceError> {
        let reopened = self.reopen(account, closed_by).await?;
        audit(
            "account.reopened_by_staff",
            format!(
                "ACCOUNT reopened_by_staff account={} by={} reopened={reopened}",
                account_label(account),
                account_label(by)
            ),
        );
        Ok(reopened)
    }

    /// Deletes a child's account now (admin only, `planning/admin-controls.md` section 5): the
    /// closure with no window, then the same close-out retention runs (campaigns, provider
    /// users, personal data). Money blockers are the caller's check, before this. `Purged` when
    /// the data is gone; `Finishing` when a step must wait (retention finishes it, the account
    /// stays closing and cannot be reopened by signing in, as its window has passed).
    pub async fn staff_delete_now(
        &self,
        account: AccountId,
        by: AccountId,
    ) -> Result<StaffDeletion, ServiceError> {
        let now_ms = self.now_ms();
        match write(
            self.shared
                .store
                .close_account(account, now_ms, now_ms, None),
        )
        .await?
        {
            crate::CloseOutcome::Blocked(check) => return Ok(StaffDeletion::Blocked(check)),
            crate::CloseOutcome::Closed { scheduled, .. } => {
                self.notify_scheduled_deletions(&scheduled, now_ms).await;
            }
            crate::CloseOutcome::AlreadyClosing { .. } => {
                write(self.shared.store.expedite_closure(account, now_ms)).await?;
            }
        }
        let outcome = crate::retention::close_out(&self.shared, account).await;
        audit(
            "account.deleted_now_by_staff",
            format!(
                "ACCOUNT deleted_now_by_staff account={} by={} outcome={outcome}",
                account_label(account),
                account_label(by)
            ),
        );
        Ok(if outcome == "purged" {
            StaffDeletion::Purged
        } else {
            StaffDeletion::Finishing
        })
    }

    /// The account's open sign-up review flag (`planning/admin-controls.md` section 7).
    pub async fn staff_signup_flag(
        &self,
        account: AccountId,
    ) -> Result<Option<crate::SignupFlag>, ServiceError> {
        read(self.shared.store.signup_flag(account)).await
    }

    /// Clears the account's sign-up flag after a staff review; `false` when none is open.
    pub async fn staff_clear_signup_flag(
        &self,
        account: AccountId,
        operation: OperationId,
        by: AccountId,
    ) -> Result<bool, ServiceError> {
        let cleared = write(self.shared.store.clear_signup_flag(
            account,
            operation,
            by,
            self.now_ms(),
        ))
        .await?;
        audit(
            "account.signup_flag_cleared",
            format!(
                "ACCOUNT signup_flag_cleared account={} by={} cleared={cleared}",
                account_label(account),
                account_label(by)
            ),
        );
        Ok(cleared)
    }

    /// The suspension record of an address, for a data-subject access request. An address that
    /// does not parse has none.
    pub async fn staff_suspension_record(
        &self,
        address: &str,
    ) -> Result<Option<crate::SuspensionRecord>, ServiceError> {
        let Ok(email) = crate::EmailAddress::parse(address) else {
            return Ok(None);
        };
        read(self.shared.store.suspension_record(email.normalized())).await
    }

    /// Erases the suspension record of an address (a successful objection or erasure request).
    pub async fn staff_erase_suspension_record(
        &self,
        address: &str,
        by: AccountId,
    ) -> Result<bool, ServiceError> {
        let Ok(email) = crate::EmailAddress::parse(address) else {
            return Ok(false);
        };
        let erased = write(
            self.shared
                .store
                .erase_suspension_record(email.normalized()),
        )
        .await?;
        audit(
            "account.suspension_record_erased",
            format!(
                "ACCOUNT suspension_record_erased by={} erased={erased}",
                account_label(by)
            ),
        );
        Ok(erased)
    }
}

/// What deleting an account now did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaffDeletion {
    /// The account's personal data is gone.
    Purged,
    /// Closed with no window; a step waits (a campaign chunk, a provider user) and retention
    /// finishes it.
    Finishing,
    /// A hosted campaign blocks closing; nothing changed.
    Blocked(crate::ClosureCheck),
}
