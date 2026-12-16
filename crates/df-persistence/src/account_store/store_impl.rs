//! `AccountStore` trait implementation delegating to the account store's domain submodules.

use df_customer::{
    AccountEvent, AccountRecord, AccountStore, AccountsSummary, CloseOutcome, CompletionOutcome,
    ConfirmChangeOutcome, CreateOutcome, DisplayName, EmailChangeDecision, EmailChangeOutcome,
    EmailChangeRequest, IdentityDeletion, IdentityProviderKind, LinkOutcome, NewAccount,
    NewIdentityAccount, NewSession, NewToken, OperationClaim, OperationKey, PasswordChange,
    PasswordChangeOutcome, PasswordHash, PurgeCounts, ReceiptOutcome, ResetOutcome, ResetPolicy,
    RetentionCutoffs, RevokeReason, RevokeScope, SessionRecord, SessionSummary, StoreResult,
    TokenDigest, VerificationTarget, VerifyOutcome,
};
use df_types::{AccountId, TenantId, WebSessionId};

use super::{
    PostgresAccountStore, credentials, identities,
    pool::{begin_transaction, with_client},
    rows::{commit, unavailable},
    sessions, suspension,
};

impl AccountStore for PostgresAccountStore {
    async fn create_account(&self, account: NewAccount) -> StoreResult<CreateOutcome> {
        credentials::create_account(self, account).await
    }

    async fn create_identity_account(
        &self,
        account: NewIdentityAccount,
    ) -> StoreResult<CreateOutcome> {
        identities::create_identity_account(self, account).await
    }

    async fn account_for_identity(
        &self,
        provider: IdentityProviderKind,
        subject: &str,
    ) -> StoreResult<Option<AccountRecord>> {
        identities::account_for_identity(self, provider, subject).await
    }

    async fn identity_for_account(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
    ) -> StoreResult<Option<String>> {
        identities::identity_for_account(self, account, provider).await
    }

    async fn identities_of(
        &self,
        account: AccountId,
    ) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
        identities::identities_of(self, account).await
    }

    async fn unlink_identity(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        claim: Option<u64>,
    ) -> StoreResult<bool> {
        identities::unlink_identity(self, account, provider, subject, claim).await
    }

    async fn claim_identity_deletion(
        &self,
        account: Option<AccountId>,
        provider: IdentityProviderKind,
        subject: &str,
        now_ms: u64,
    ) -> StoreResult<IdentityDeletion> {
        identities::claim_identity_deletion(self, account, provider, subject, now_ms).await
    }

    async fn lapsed_orphan_claims(
        &self,
        now_ms: u64,
        limit: u32,
    ) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
        identities::lapsed_orphan_claims(self, now_ms, limit).await
    }

    async fn confirm_identity_deletion(
        &self,
        provider: IdentityProviderKind,
        subject: &str,
        generation: u64,
    ) -> StoreResult<bool> {
        identities::confirm_identity_deletion(self, provider, subject, generation).await
    }

    async fn reconciled_identities_of(
        &self,
        account: AccountId,
    ) -> StoreResult<Vec<(IdentityProviderKind, String)>> {
        identities::reconciled_identities_of(self, account).await
    }

    async fn link_identity(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        verified_email: &str,
        now_ms: u64,
    ) -> StoreResult<LinkOutcome> {
        identities::link_identity(self, account, provider, subject, verified_email, now_ms).await
    }

    async fn account_by_email(&self, normalized_email: &str) -> StoreResult<Option<AccountRecord>> {
        credentials::account_by_email(self, normalized_email).await
    }

    async fn account(&self, id: AccountId) -> StoreResult<Option<AccountRecord>> {
        credentials::account(self, id).await
    }

    async fn tenant_for(&self, account: AccountId) -> StoreResult<Option<TenantId>> {
        credentials::tenant_for(self, account).await
    }

    async fn issue_token(&self, token: NewToken) -> StoreResult<()> {
        credentials::issue_token(self, token).await
    }

    async fn verification_target(
        &self,
        digest: TokenDigest,
        now_ms: u64,
    ) -> StoreResult<Option<VerificationTarget>> {
        credentials::verification_target(self, digest, now_ms).await
    }

    async fn verify_email(
        &self,
        digest: TokenDigest,
        now_ms: u64,
        replacement: Option<PasswordHash>,
    ) -> StoreResult<VerifyOutcome> {
        credentials::verify_email(self, digest, now_ms, replacement).await
    }

    async fn create_session(
        &self,
        session: NewSession,
        event: Option<AccountEvent>,
    ) -> StoreResult<()> {
        sessions::create_session(self, session, event).await
    }

    async fn session_by_digest(
        &self,
        digest: TokenDigest,
    ) -> StoreResult<Option<(SessionRecord, AccountRecord)>> {
        sessions::session_by_digest(self, digest).await
    }

    async fn touch_session(&self, id: WebSessionId, now_ms: u64) -> StoreResult<()> {
        sessions::touch_session(self, id, now_ms).await
    }

    async fn revoke_sessions(
        &self,
        account: AccountId,
        scope: RevokeScope,
        reason: RevokeReason,
        now_ms: u64,
        event: Option<AccountEvent>,
    ) -> StoreResult<u64> {
        sessions::revoke_sessions(self, account, scope, reason, now_ms, event).await
    }

    async fn sessions(
        &self,
        account: AccountId,
        now_ms: u64,
        idle_before_ms: u64,
    ) -> StoreResult<Vec<SessionSummary>> {
        sessions::sessions(self, account, now_ms, idle_before_ms).await
    }

    async fn change_password(&self, change: PasswordChange) -> StoreResult<PasswordChangeOutcome> {
        credentials::change_password(self, change).await
    }

    async fn rehash_password(
        &self,
        account: AccountId,
        expected_generation: u64,
        new_hash: PasswordHash,
    ) -> StoreResult<()> {
        credentials::rehash_password(self, account, expected_generation, new_hash).await
    }

    async fn reset_password(
        &self,
        digest: TokenDigest,
        new_hash: PasswordHash,
        now_ms: u64,
        policy: ResetPolicy,
    ) -> StoreResult<ResetOutcome> {
        self.reset(digest, now_ms, policy, Some(new_hash)).await
    }

    async fn consume_reset_token(
        &self,
        digest: TokenDigest,
        now_ms: u64,
        policy: ResetPolicy,
    ) -> StoreResult<ResetOutcome> {
        self.reset(digest, now_ms, policy, None).await
    }

    async fn request_email_change(
        &self,
        request: EmailChangeRequest,
        now_ms: u64,
    ) -> StoreResult<EmailChangeOutcome> {
        credentials::request_email_change(self, request, now_ms).await
    }

    async fn confirm_email_change(
        &self,
        digest: TokenDigest,
        decision: EmailChangeDecision,
        now_ms: u64,
    ) -> StoreResult<ConfirmChangeOutcome> {
        credentials::confirm_email_change(self, digest, decision, now_ms).await
    }

    async fn update_profile(
        &self,
        account: AccountId,
        display_name: Option<DisplayName>,
    ) -> StoreResult<()> {
        credentials::update_profile(self, account, display_name).await
    }

    async fn close_account(
        &self,
        account: AccountId,
        now_ms: u64,
        delete_after_ms: u64,
        operation: Option<df_types::OperationId>,
    ) -> StoreResult<CloseOutcome> {
        self.close(account, now_ms, delete_after_ms, operation)
            .await
    }

    async fn reopen_account(
        &self,
        account: AccountId,
        now_ms: u64,
        closed_by: Option<df_types::OperationId>,
    ) -> StoreResult<bool> {
        self.reopen(account, now_ms, closed_by).await
    }

    async fn due_closures(
        &self,
        now_ms: u64,
        limit: u32,
        after: Option<AccountId>,
    ) -> StoreResult<Vec<AccountId>> {
        self.due(now_ms, limit, after).await
    }

    async fn complete_closure(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> StoreResult<CompletionOutcome> {
        self.complete(account, now_ms).await
    }

    async fn purge_closed(&self, account: AccountId, now_ms: u64) -> StoreResult<bool> {
        self.purge_one(account, now_ms).await
    }

    async fn record_event(&self, account: AccountId, event: AccountEvent) -> StoreResult<()> {
        sessions::record_event(self, account, event).await
    }

    async fn events(&self, account: AccountId, limit: u32) -> StoreResult<Vec<AccountEvent>> {
        sessions::events(self, account, limit).await
    }

    async fn claim_operation(
        &self,
        key: OperationKey,
        fingerprint: [u8; 32],
        now_ms: u64,
    ) -> StoreResult<OperationClaim> {
        sessions::claim_operation(self, key, fingerprint, now_ms).await
    }

    async fn finish_operation(
        &self,
        key: OperationKey,
        outcome: ReceiptOutcome,
    ) -> StoreResult<()> {
        sessions::finish_operation(self, key, outcome).await
    }

    async fn release_operation(&self, key: OperationKey) -> StoreResult<()> {
        sessions::release_operation(self, key).await
    }

    async fn purge(&self, cutoffs: RetentionCutoffs) -> StoreResult<PurgeCounts> {
        sessions::purge(self, cutoffs).await
    }

    async fn summary(&self, recent: u32) -> StoreResult<AccountsSummary> {
        sessions::summary(self, recent).await
    }

    async fn suspend_account(
        &self,
        account: AccountId,
        operation: df_types::OperationId,
        by: AccountId,
        now_ms: u64,
        after: Option<df_types::OperationId>,
    ) -> StoreResult<df_customer::SuspendOutcome> {
        with_client!(self, client => {
            let transaction = begin_transaction(client).await.map_err(unavailable)?;
            let outcome =
                suspension::suspend(&transaction, account, operation, by, now_ms, after).await?;
            commit(transaction).await?;
            Ok(outcome)
        })
    }

    async fn unsuspend_account(
        &self,
        account: AccountId,
        suspended: df_types::OperationId,
        operation: df_types::OperationId,
        by: AccountId,
        now_ms: u64,
    ) -> StoreResult<df_customer::UnsuspendOutcome> {
        with_client!(self, client => {
            let transaction = begin_transaction(client).await.map_err(unavailable)?;
            let outcome =
                suspension::unsuspend(&transaction, account, suspended, operation, by, now_ms)
                    .await?;
            commit(transaction).await?;
            Ok(outcome)
        })
    }

    async fn expedite_closure(&self, account: AccountId, now_ms: u64) -> StoreResult<bool> {
        credentials::expedite_closure(self, account, now_ms).await
    }

    async fn signup_flag(
        &self,
        account: AccountId,
    ) -> StoreResult<Option<df_customer::SignupFlag>> {
        with_client!(self, client => suspension::signup_flag(&*client, account).await)
    }

    async fn clear_signup_flag(
        &self,
        account: AccountId,
        operation: df_types::OperationId,
        by: AccountId,
        now_ms: u64,
    ) -> StoreResult<bool> {
        with_client!(self, client => {
            suspension::clear_signup_flag(&*client, account, operation, by, now_ms).await
        })
    }

    async fn suspension_record(
        &self,
        normalized_email: &str,
    ) -> StoreResult<Option<df_customer::SuspensionRecord>> {
        let key = self.grant_key_of(normalized_email)?;
        with_client!(self, client => suspension::suspension_record(&*client, &key).await)
    }

    async fn erase_suspension_record(&self, normalized_email: &str) -> StoreResult<bool> {
        let key = self.grant_key_of(normalized_email)?;
        with_client!(self, client => suspension::erase_suspension_record(&*client, &key).await)
    }

    async fn suspension(&self, account: AccountId) -> StoreResult<Option<df_customer::Suspension>> {
        with_client!(self, client => suspension::open_suspension(&*client, account).await)
    }
}
