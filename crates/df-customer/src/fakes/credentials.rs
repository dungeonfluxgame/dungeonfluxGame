//! Tokens, email verification, sessions, password changes, email changes, and profile updates.

use df_types::{AccountId, TenantId, WebSessionId};

use super::state::{ChangeRow, State};
use crate::{
    ports::StoreResult,
    records::{
        AccountEvent, AccountRecord, AccountStatus, ConfirmChangeOutcome, DeviceLabel, DisplayName,
        EmailChangeDecision, EmailChangeOutcome, EmailChangeRequest, EventKind, NewSession,
        NewToken, PasswordChange, PasswordChangeOutcome, RevokeScope, SessionRecord,
        SessionSummary, TokenPurpose, VerificationTarget, VerifyOutcome,
    },
    tokens::{PasswordHash, TokenDigest},
};

impl State {
    pub(crate) fn issue_token(&mut self, token: NewToken) {
        for row in self.tokens.values_mut() {
            if row.token.account == token.account && row.token.purpose == token.purpose {
                row.is_consumed = true;
            }
        }
        self.insert_token(token);
    }

    pub(crate) fn verification_target(
        &self,
        digest: TokenDigest,
        now_ms: u64,
    ) -> Option<VerificationTarget> {
        let row = self.tokens.get(&digest)?;
        if row.token.purpose != TokenPurpose::VerifyEmail {
            return None;
        }
        let account = row.token.account;
        let record = self.accounts.get(&account)?;
        if record.status != AccountStatus::Active || record.is_suspended {
            return None;
        }
        let already_verified = record.is_verified;
        let is_open = !row.is_consumed && now_ms < row.token.expires_at_ms;
        (already_verified || is_open).then_some(VerificationTarget {
            account,
            already_verified,
            status: record.status,
            is_suspended: record.is_suspended,
        })
    }

    pub(crate) fn verify_email(
        &mut self,
        digest: TokenDigest,
        now_ms: u64,
        replacement: Option<PasswordHash>,
        tenant: TenantId,
    ) -> VerifyOutcome {
        let Some(row) = self.tokens.get(&digest) else {
            return VerifyOutcome::Invalid;
        };
        if row.token.purpose != TokenPurpose::VerifyEmail {
            return VerifyOutcome::Invalid;
        }
        let account = row.token.account;
        let is_open = !row.is_consumed && now_ms < row.token.expires_at_ms;
        let Some(record) = self.accounts.get(&account) else {
            return VerifyOutcome::Invalid;
        };
        if record.status != AccountStatus::Active || record.is_suspended {
            return VerifyOutcome::Invalid;
        }
        let is_verified = record.is_verified;
        if is_verified {
            return VerifyOutcome::AlreadyVerified(account);
        }
        if !is_open {
            return VerifyOutcome::Invalid;
        }
        if let Some(row) = self.tokens.get_mut(&digest) {
            row.is_consumed = true;
        }
        let Some(record) = self.accounts.get_mut(&account) else {
            return VerifyOutcome::Invalid;
        };
        record.is_verified = true;
        // Proof of the mailbox ends every session made before it, and a password chosen at
        // this step replaces whatever the sign-up set.
        record.credential_generation = record.credential_generation.saturating_add(1);
        if let Some(hash) = replacement {
            record.password_hash = Some(hash);
        }
        self.issue_tenant(account, tenant);
        self.revoke(account, RevokeScope::All, now_ms);
        self.event(account, EventKind::Verified, now_ms, DeviceLabel::Unknown);
        VerifyOutcome::Verified(account)
    }

    pub(crate) fn create_session(
        &mut self,
        session: NewSession,
        event: Option<AccountEvent>,
    ) -> StoreResult<()> {
        let account = session.account;
        let eligible = self.accounts.get(&account).is_some_and(|row| {
            row.status == AccountStatus::Active
                && !row.is_suspended
                && row.credential_generation == session.credential_generation
        });
        if !eligible {
            return Err(crate::StoreError::Unavailable);
        }
        self.insert_session(session);
        if let Some(event) = event {
            self.events.entry(account).or_default().push(event);
        }
        Ok(())
    }

    pub(crate) fn session_by_digest(
        &self,
        digest: TokenDigest,
    ) -> Option<(SessionRecord, AccountRecord)> {
        self.sessions
            .values()
            .find(|row| row.digest == digest)
            .and_then(|row| {
                let account = self.accounts.get(&row.record.account)?;
                Some((row.record.clone(), account.clone()))
            })
    }

    pub(crate) fn touch_session(&mut self, id: WebSessionId, now_ms: u64) {
        if let Some(row) = self.sessions.get_mut(&id) {
            row.record.last_seen_at_ms = row.record.last_seen_at_ms.max(now_ms);
        }
    }

    pub(crate) fn revoke_sessions(
        &mut self,
        account: AccountId,
        scope: RevokeScope,
        now_ms: u64,
        event: Option<AccountEvent>,
    ) -> u64 {
        let revoked = self.revoke(account, scope, now_ms);
        if let Some(event) = event {
            self.events.entry(account).or_default().push(event);
        }
        revoked
    }

    pub(crate) fn sessions(
        &self,
        account: AccountId,
        now_ms: u64,
        idle_before_ms: u64,
    ) -> Vec<SessionSummary> {
        let mut sessions: Vec<SessionSummary> = self
            .sessions
            .values()
            .filter(|row| {
                row.record.account == account
                    && row.revoked_at_ms.is_none()
                    && now_ms < row.absolute_expires_at_ms
                    && row.record.last_seen_at_ms >= idle_before_ms
            })
            .map(|row| SessionSummary {
                id: row.record.id,
                device: row.record.device,
                created_at_ms: row.record.created_at_ms,
                last_seen_at_ms: row.record.last_seen_at_ms,
            })
            .collect();
        sessions.sort_by(|a, b| {
            b.last_seen_at_ms
                .cmp(&a.last_seen_at_ms)
                .then(a.id.cmp(&b.id))
        });
        sessions
    }

    pub(crate) fn change_password(&mut self, change: PasswordChange) -> PasswordChangeOutcome {
        let Some(account) = self.accounts.get_mut(&change.account) else {
            return PasswordChangeOutcome::StaleGeneration;
        };
        if account.status != AccountStatus::Active
            || account.is_suspended
            || account.credential_generation != change.expected_generation
        {
            return PasswordChangeOutcome::StaleGeneration;
        }
        account.credential_generation += 1;
        account.password_hash = Some(change.new_hash);
        self.revoke(change.account, RevokeScope::All, change.at_ms);
        let device = change.replacement.device;
        self.insert_session(change.replacement);
        self.event(
            change.account,
            EventKind::PasswordChanged,
            change.at_ms,
            device,
        );
        PasswordChangeOutcome::Changed
    }

    pub(crate) fn rehash_password(
        &mut self,
        account: AccountId,
        expected_generation: u64,
        new_hash: PasswordHash,
    ) {
        if let Some(account) = self.accounts.get_mut(&account)
            && account.credential_generation == expected_generation
        {
            account.password_hash = Some(new_hash);
        }
    }

    pub(crate) fn request_email_change(
        &mut self,
        request: EmailChangeRequest,
        now_ms: u64,
    ) -> EmailChangeOutcome {
        if self.by_email.contains_key(request.new_email.normalized()) {
            return EmailChangeOutcome::AddressTaken;
        }
        let earlier: Vec<[u8; 16]> = self
            .changes
            .iter()
            .filter(|(_, change)| change.account == request.account && change.is_open)
            .map(|(id, _)| *id)
            .collect();
        for id in earlier {
            if let Some(change) = self.changes.get_mut(&id) {
                change.is_open = false;
            }
            self.consume_change_tokens(id);
        }
        self.changes.insert(
            request.id,
            ChangeRow {
                account: request.account,
                new_email: request.new_email,
                is_old_confirmed: false,
                is_new_confirmed: false,
                is_open: true,
                expires_at_ms: request.expires_at_ms,
            },
        );
        for token in [request.old_address_token, request.new_address_token] {
            self.insert_token(token);
        }
        self.event(
            request.account,
            EventKind::EmailChangeRequested,
            now_ms,
            DeviceLabel::Unknown,
        );
        EmailChangeOutcome::Requested
    }

    pub(crate) fn confirm_email_change(
        &mut self,
        digest: TokenDigest,
        decision: EmailChangeDecision,
        now_ms: u64,
    ) -> ConfirmChangeOutcome {
        let Some(row) = self.open_token(&digest, now_ms) else {
            return ConfirmChangeOutcome::Invalid;
        };
        let purpose = row.token.purpose;
        let (Some(change_id), true) = (
            row.token.email_change,
            matches!(
                purpose,
                TokenPurpose::EmailChangeOld | TokenPurpose::EmailChangeNew
            ),
        ) else {
            return ConfirmChangeOutcome::Invalid;
        };
        let Some(account_id) = self
            .changes
            .get(&change_id)
            .filter(|change| change.is_open && now_ms < change.expires_at_ms)
            .map(|change| change.account)
        else {
            return ConfirmChangeOutcome::Invalid;
        };
        if !self.is_account_active_and_unsuspended(account_id) {
            return ConfirmChangeOutcome::Invalid;
        }
        let Some(change) = self.changes.get_mut(&change_id) else {
            return ConfirmChangeOutcome::Invalid;
        };
        if decision == EmailChangeDecision::Cancel {
            change.is_open = false;
            self.consume_change_tokens(change_id);
            return ConfirmChangeOutcome::Cancelled {
                account: account_id,
            };
        }
        if purpose == TokenPurpose::EmailChangeOld {
            change.is_old_confirmed = true;
        } else {
            change.is_new_confirmed = true;
        }
        let is_complete = change.is_old_confirmed && change.is_new_confirmed;
        let new_email = change.new_email.clone();
        if let Some(row) = self.tokens.get_mut(&digest) {
            row.is_consumed = true;
        }
        if !is_complete {
            return ConfirmChangeOutcome::AwaitingOtherAddress;
        }
        if let Some(change) = self.changes.get_mut(&change_id) {
            change.is_open = false;
        }
        if self.by_email.contains_key(new_email.normalized()) {
            return ConfirmChangeOutcome::AddressTaken;
        }
        let Some(account) = self.accounts.get_mut(&account_id) else {
            return ConfirmChangeOutcome::Invalid;
        };
        let Some(old_email) = account.email.replace(new_email.clone()) else {
            return ConfirmChangeOutcome::Invalid;
        };
        account.credential_generation += 1;
        account.is_verified = true;
        self.by_email.remove(old_email.normalized());
        self.by_email
            .insert(new_email.normalized().to_owned(), account_id);
        self.revoke(account_id, RevokeScope::All, now_ms);
        self.event(
            account_id,
            EventKind::EmailChanged,
            now_ms,
            DeviceLabel::Unknown,
        );
        ConfirmChangeOutcome::Completed {
            account: account_id,
            old_email,
            new_email,
        }
    }

    pub(crate) fn update_profile(&mut self, account: AccountId, display_name: Option<DisplayName>) {
        if let Some(account) = self.accounts.get_mut(&account) {
            account.display_name = display_name;
        }
    }
}
