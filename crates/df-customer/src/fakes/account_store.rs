//! `AccountStore` implementation for `MemoryAccountStore`, delegating to domain state methods.

use std::time::Duration;

use df_types::{AccountId, OperationId, TenantId, WebSessionId};

use super::state::{MemoryAccountStore, random_tenant};
use crate::{
    closure::{CloseOutcome, CompletionOutcome},
    ports::{AccountStore, ResetPolicy, StoreResult},
    provider::IdentityProviderKind,
    records::{
        AccountEvent, AccountRecord, AccountsSummary, ConfirmChangeOutcome, CreateOutcome,
        DisplayName, EmailChangeDecision, EmailChangeOutcome, EmailChangeRequest, IdentityDeletion,
        LinkOutcome, NewAccount, NewIdentityAccount, NewSession, NewToken, OperationClaim,
        OperationKey, PasswordChange, PasswordChangeOutcome, PurgeCounts, ReceiptOutcome,
        ResetOutcome, RetentionCutoffs, RevokeReason, RevokeScope, SessionRecord, SessionSummary,
        VerificationTarget, VerifyOutcome,
    },
    tokens::{PasswordHash, TokenDigest},
};

impl AccountStore for MemoryAccountStore {
    async fn create_account(&self, account: NewAccount) -> StoreResult<CreateOutcome> {
        Ok(self.state().create_account(account))
    }

    async fn create_identity_account(
        &self,
        account: NewIdentityAccount,
    ) -> StoreResult<CreateOutcome> {
        let tenant = random_tenant()?;
        self.state().create_identity_account(account, tenant)
    }

    async fn account_for_identity(
        &self,
        provider: IdentityProviderKind,
        subject: &str,
    ) -> StoreResult<Option<AccountRecord>> {
        Ok(self.state().account_for_identity(provider, subject))
    }

    async fn identity_for_account(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
    ) -> StoreResult<Option<String>> {
        Ok(self.state().identity_for_account(account, provider))
    }

    async fn identities_of(
        &self,
        account: AccountId,
    ) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
        Ok(self.state().identities_of(account))
    }

    async fn reconciled_identities_of(
        &self,
        _account: AccountId,
    ) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
        Ok(Vec::new())
    }

    async fn claim_identity_deletion(
        &self,
        account: Option<AccountId>,
        provider: IdentityProviderKind,
        subject: &str,
        now_ms: u64,
    ) -> StoreResult<IdentityDeletion> {
        Ok(self
            .state()
            .claim_identity_deletion(account, provider, subject, now_ms))
    }

    async fn lapsed_orphan_claims(
        &self,
        now_ms: u64,
        limit: u32,
    ) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
        Ok(self.state().lapsed_orphan_claims(now_ms, limit))
    }

    async fn confirm_identity_deletion(
        &self,
        provider: IdentityProviderKind,
        subject: &str,
        generation: u64,
    ) -> StoreResult<bool> {
        Ok(self
            .state()
            .confirm_identity_deletion(provider, subject, generation))
    }

    async fn unlink_identity(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        claim: Option<u64>,
    ) -> StoreResult<bool> {
        Ok(self
            .state()
            .unlink_identity(account, provider, subject, claim))
    }

    async fn link_identity(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        verified_email: &str,
        _now_ms: u64,
    ) -> StoreResult<LinkOutcome> {
        if let Some(gate) = self.link_gate() {
            gate.wait().await;
        }
        Ok(self
            .state()
            .link_identity(account, provider, subject, verified_email))
    }

    async fn account_by_email(&self, normalized_email: &str) -> StoreResult<Option<AccountRecord>> {
        Ok(self.state().account_by_email(normalized_email))
    }

    async fn account(&self, id: AccountId) -> StoreResult<Option<AccountRecord>> {
        Ok(self.state().accounts.get(&id).cloned())
    }

    async fn tenant_for(&self, account: AccountId) -> StoreResult<Option<TenantId>> {
        Ok(self.state().tenant_for(account))
    }

    async fn issue_token(&self, token: NewToken) -> StoreResult<()> {
        self.state().issue_token(token);
        Ok(())
    }

    async fn verification_target(
        &self,
        digest: TokenDigest,
        now_ms: u64,
    ) -> StoreResult<Option<VerificationTarget>> {
        Ok(self.state().verification_target(digest, now_ms))
    }

    async fn verify_email(
        &self,
        digest: TokenDigest,
        now_ms: u64,
        replacement: Option<PasswordHash>,
    ) -> StoreResult<VerifyOutcome> {
        let tenant = random_tenant()?;
        Ok(self
            .state()
            .verify_email(digest, now_ms, replacement, tenant))
    }

    async fn create_session(
        &self,
        session: NewSession,
        event: Option<AccountEvent>,
    ) -> StoreResult<()> {
        self.state().create_session(session, event)
    }

    async fn session_by_digest(
        &self,
        digest: TokenDigest,
    ) -> StoreResult<Option<(SessionRecord, AccountRecord)>> {
        Ok(self.state().session_by_digest(digest))
    }

    async fn touch_session(&self, id: WebSessionId, now_ms: u64) -> StoreResult<()> {
        self.state().touch_session(id, now_ms);
        Ok(())
    }

    async fn revoke_sessions(
        &self,
        account: AccountId,
        scope: RevokeScope,
        _reason: RevokeReason,
        now_ms: u64,
        event: Option<AccountEvent>,
    ) -> StoreResult<u64> {
        Ok(self.state().revoke_sessions(account, scope, now_ms, event))
    }

    async fn sessions(
        &self,
        account: AccountId,
        now_ms: u64,
        idle_before_ms: u64,
    ) -> StoreResult<Vec<SessionSummary>> {
        Ok(self.state().sessions(account, now_ms, idle_before_ms))
    }

    async fn change_password(&self, change: PasswordChange) -> StoreResult<PasswordChangeOutcome> {
        Ok(self.state().change_password(change))
    }

    async fn rehash_password(
        &self,
        account: AccountId,
        expected_generation: u64,
        new_hash: PasswordHash,
    ) -> StoreResult<()> {
        self.state()
            .rehash_password(account, expected_generation, new_hash);
        Ok(())
    }

    async fn reset_password(
        &self,
        digest: TokenDigest,
        new_hash: PasswordHash,
        now_ms: u64,
        policy: ResetPolicy,
    ) -> StoreResult<ResetOutcome> {
        let tenant = random_tenant()?;
        Ok(self
            .state()
            .apply_reset(digest, now_ms, policy, Some(new_hash), tenant))
    }

    async fn consume_reset_token(
        &self,
        digest: TokenDigest,
        now_ms: u64,
        policy: ResetPolicy,
    ) -> StoreResult<ResetOutcome> {
        let tenant = random_tenant()?;
        Ok(self
            .state()
            .apply_reset(digest, now_ms, policy, None, tenant))
    }

    async fn request_email_change(
        &self,
        request: EmailChangeRequest,
        now_ms: u64,
    ) -> StoreResult<EmailChangeOutcome> {
        Ok(self.state().request_email_change(request, now_ms))
    }

    async fn confirm_email_change(
        &self,
        digest: TokenDigest,
        decision: EmailChangeDecision,
        now_ms: u64,
    ) -> StoreResult<ConfirmChangeOutcome> {
        Ok(self.state().confirm_email_change(digest, decision, now_ms))
    }

    async fn update_profile(
        &self,
        account: AccountId,
        display_name: Option<DisplayName>,
    ) -> StoreResult<()> {
        self.state().update_profile(account, display_name);
        Ok(())
    }

    async fn close_account(
        &self,
        account: AccountId,
        now_ms: u64,
        delete_after_ms: u64,
        operation: Option<OperationId>,
    ) -> StoreResult<CloseOutcome> {
        Ok(self
            .state()
            .close_account(account, now_ms, delete_after_ms, operation))
    }

    async fn reopen_account(
        &self,
        account: AccountId,
        now_ms: u64,
        closed_by: Option<OperationId>,
    ) -> StoreResult<bool> {
        Ok(self.state().reopen_account(account, now_ms, closed_by))
    }

    async fn due_closures(
        &self,
        now_ms: u64,
        limit: u32,
        after: Option<AccountId>,
    ) -> StoreResult<Vec<AccountId>> {
        Ok(self.state().due_closures(now_ms, limit, after))
    }

    async fn complete_closure(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> StoreResult<CompletionOutcome> {
        Ok(self.state().complete_closure(account, now_ms))
    }

    async fn purge_closed(&self, account: AccountId, now_ms: u64) -> StoreResult<bool> {
        Ok(self.state().purge_closed(account, now_ms))
    }

    async fn record_event(&self, account: AccountId, event: AccountEvent) -> StoreResult<()> {
        let delay_ms = self.event_write_delay_ms();
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        self.state().events.entry(account).or_default().push(event);
        Ok(())
    }

    async fn events(&self, account: AccountId, limit: u32) -> StoreResult<Vec<AccountEvent>> {
        Ok(self.state().events(account, limit))
    }

    async fn claim_operation(
        &self,
        key: OperationKey,
        fingerprint: [u8; 32],
        now_ms: u64,
    ) -> StoreResult<OperationClaim> {
        Ok(self.state().claim_operation(key, fingerprint, now_ms))
    }

    async fn finish_operation(
        &self,
        key: OperationKey,
        outcome: ReceiptOutcome,
    ) -> StoreResult<()> {
        self.state().finish_operation(key, outcome);
        Ok(())
    }

    async fn release_operation(&self, key: OperationKey) -> StoreResult<()> {
        self.state().release_operation(key);
        Ok(())
    }

    async fn purge(&self, cutoffs: RetentionCutoffs) -> StoreResult<PurgeCounts> {
        Ok(self.state().purge(cutoffs))
    }

    async fn summary(&self, recent: u32) -> StoreResult<AccountsSummary> {
        Ok(self.state().summary(recent))
    }

    async fn suspend_account(
        &self,
        account: AccountId,
        operation: OperationId,
        by: AccountId,
        now_ms: u64,
        after: Option<OperationId>,
    ) -> StoreResult<crate::SuspendOutcome> {
        Ok(self
            .state()
            .suspend_account(account, operation, by, now_ms, after))
    }

    async fn unsuspend_account(
        &self,
        account: AccountId,
        suspension: OperationId,
        operation: OperationId,
        _by: AccountId,
        _now_ms: u64,
    ) -> StoreResult<crate::UnsuspendOutcome> {
        Ok(self
            .state()
            .unsuspend_account(account, suspension, operation))
    }

    async fn expedite_closure(&self, account: AccountId, now_ms: u64) -> StoreResult<bool> {
        Ok(self.state().expedite_closure(account, now_ms))
    }

    async fn signup_flag(&self, account: AccountId) -> StoreResult<Option<crate::SignupFlag>> {
        Ok(self.state().signup_flag(account))
    }

    async fn clear_signup_flag(
        &self,
        account: AccountId,
        operation: OperationId,
        _by: AccountId,
        _now_ms: u64,
    ) -> StoreResult<bool> {
        Ok(self.state().clear_signup_flag(account, operation))
    }

    async fn suspension_record(
        &self,
        normalized_email: &str,
    ) -> StoreResult<Option<crate::SuspensionRecord>> {
        Ok(self.state().suspension_record(normalized_email))
    }

    async fn erase_suspension_record(&self, normalized_email: &str) -> StoreResult<bool> {
        Ok(self.state().erase_suspension_record(normalized_email))
    }

    async fn suspension(&self, account: AccountId) -> StoreResult<Option<crate::Suspension>> {
        Ok(self.state().suspension(account))
    }
}
