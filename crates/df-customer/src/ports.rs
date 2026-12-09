//! Consumer-owned ports (`subsystem-architecture.md`: async ports belong to their consumer).
//! `df-persistence` implements `AccountStore`; email adapters implement `EmailSender`.
//! Composition builds the adapters and hands them to the service.
//!
//! Every store call runs under the service's `STORE_DEADLINE`. Each mutating method is one
//! transaction: it either commits all of its rows or none.

use std::future::Future;

use df_types::{AccountId, TenantId, WebSessionId};

use crate::{
    closure::{CloseOutcome, CompletionOutcome},
    email::Message,
    provider::IdentityProviderKind,
    records::{
        AccountEvent, AccountRecord, AccountsSummary, ConfirmChangeOutcome, CreateOutcome,
        DisplayName, EmailChangeDecision, EmailChangeOutcome, EmailChangeRequest, IdentityDeletion,
        LinkOutcome, NewAccount, NewIdentityAccount, NewSession, NewToken, OperationClaim,
        OperationKey, PasswordChange, PasswordChangeOutcome, PurgeCounts, ReceiptOutcome,
        ResetOutcome, ResetSnapshot, RetentionCutoffs, RevokeReason, RevokeScope, SessionRecord,
        SessionSummary, VerificationTarget, VerifyOutcome,
    },
    tokens::{PasswordHash, TokenDigest},
};

/// A store failure. `Unavailable` made no change; `Unknown` may have committed (a lost commit
/// acknowledgement or a deadline during commit) and must never be reported as failure or success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    Unavailable,
    Unknown,
    /// A stored row failed validation on read (a corrupt or foreign value).
    InvalidRecord,
}

pub type StoreResult<T> = Result<T, StoreError>;

/// The reset policy the store runs inside its transaction, over the loaded snapshot.
pub type ResetPolicy =
    Box<dyn FnOnce(&mut ResetSnapshot) -> Result<(), df_auth::recovery::AccountRefusal> + Send>;

pub trait AccountStore: Send + Sync + 'static {
    /// Inserts the account, its password credential, its verification token and a `SignedUp`
    /// event; `EmailTaken` when the normalized address exists (nothing is written).
    fn create_account(
        &self,
        account: NewAccount,
    ) -> impl Future<Output = StoreResult<CreateOutcome>> + Send;

    /// Inserts an account whose credentials live at an identity provider (no password hash),
    /// with its identity link, its verification token when one is given and a `SignedUp` event,
    /// in one transaction; `EmailTaken` when the address exists (nothing is written).
    fn create_identity_account(
        &self,
        account: NewIdentityAccount,
    ) -> impl Future<Output = StoreResult<CreateOutcome>> + Send;

    /// The account linked to a provider subject.
    fn account_for_identity(
        &self,
        provider: IdentityProviderKind,
        subject: &str,
    ) -> impl Future<Output = StoreResult<Option<AccountRecord>>> + Send;

    /// Links a provider subject to an existing account, atomically and only while the account
    /// still has `verified_email` as its verified address and is active (else
    /// [`LinkOutcome::Stale`]). Idempotent for the same pair; [`LinkOutcome::Conflict`] when the
    /// account already has another identity for this provider or the subject belongs to
    /// another account.
    fn link_identity(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        verified_email: &str,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<LinkOutcome>> + Send;

    /// The provider subject linked to an account, if any.
    fn identity_for_account(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
    ) -> impl Future<Output = StoreResult<Option<String>>> + Send;

    /// Every provider identity linked to an account.
    fn identities_of(
        &self,
        account: AccountId,
    ) -> impl Future<Output = StoreResult<Vec<(IdentityProviderKind, String)>>> + Send;

    /// Provider identities a database upgrade set aside because the account held several for one
    /// provider. They still name provider users, so closing the account deletes them at the
    /// provider too ([`Self::unlink_identity`] drops them). Stores that never reconcile return
    /// none.
    fn reconciled_identities_of(
        &self,
        account: AccountId,
    ) -> impl Future<Output = StoreResult<Vec<(IdentityProviderKind, String)>>> + Send;

    /// Claims `(provider, subject)` for deletion at the provider. `account` is the account whose
    /// record of the subject (live or set aside) is being cleaned up, or `None` for a provider
    /// user no account records. For an account the claim is taken under a share lock on its row
    /// and only while it is `closing` with its window ended at `now_ms`
    /// ([`IdentityDeletion::NotDue`] otherwise), and reopening takes the same row lock and
    /// refuses while the account holds a claim, so a reopened customer's login is never deleted.
    /// The answer is [`IdentityDeletion::Ours`] only when this call took the claim, or took over
    /// the same claimant's claim after [`crate::IDENTITY_CLAIM_LEASE_MS`]: the subject is recorded
    /// for that claimant alone and nobody else holds a claim on it. While a claim exists the
    /// store refuses to link the subject or sign it up, whichever writer asks. The claim stays
    /// until it is removed by [`Self::unlink_identity`] or
    /// [`Self::confirm_identity_deletion`] confirms the deletion; a confirmed claim stays as a
    /// tombstone until retention sweeps it as old.
    fn claim_identity_deletion(
        &self,
        account: Option<AccountId>,
        provider: IdentityProviderKind,
        subject: &str,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<IdentityDeletion>> + Send;

    /// Marks the claim of `generation` on a subject no account records as confirmed: its provider
    /// user is gone. The claim stays as a tombstone (retention sweeps it a day later), so no
    /// login that was already holding the subject can persist it. `false` when the claim is no
    /// longer that generation's. A deletion whose outcome is not known is never confirmed and the
    /// claim stays until the lease passes and the same cleanup runs again.
    fn confirm_identity_deletion(
        &self,
        provider: IdentityProviderKind,
        subject: &str,
        generation: u64,
    ) -> impl Future<Output = StoreResult<bool>> + Send;

    /// Drops a provider link and a set-aside link of the account in one transaction after the
    /// provider's user was deleted (or was never ours). With `claim` (the generation of the
    /// account's claim) the claim becomes a confirmed tombstone in the same transaction, and
    /// `false` means the claim is no longer that generation's (a successor holds it) and nothing
    /// was removed.
    fn unlink_identity(
        &self,
        account: AccountId,
        provider: IdentityProviderKind,
        subject: &str,
        claim: Option<u64>,
    ) -> impl Future<Output = StoreResult<bool>> + Send;

    fn account_by_email(
        &self,
        normalized_email: &str,
    ) -> impl Future<Output = StoreResult<Option<AccountRecord>>> + Send;

    fn account(
        &self,
        id: AccountId,
    ) -> impl Future<Output = StoreResult<Option<AccountRecord>>> + Send;

    /// The verified active account's personal tenant, only while its standing is active.
    /// The binding survives account closure and tenant restrictions, but cannot be used then.
    fn tenant_for(
        &self,
        account: AccountId,
    ) -> impl Future<Output = StoreResult<Option<TenantId>>> + Send;

    /// Stores a token and consumes the account's earlier unconsumed tokens of the same purpose.
    fn issue_token(&self, token: NewToken) -> impl Future<Output = StoreResult<()>> + Send;

    /// The open verification link's account, without consuming it: `None` for an unknown,
    /// spent, expired or wrong-purpose token.
    fn verification_target(
        &self,
        digest: TokenDigest,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<Option<VerificationTarget>>> + Send;

    /// Consumes a verification token and marks the address verified, with a `Verified` event.
    /// Verifying bumps the credential generation and revokes every session of the account (all
    /// of them were created before the proof, so anyone who signed up with someone else's address
    /// cannot keep the account). `replacement` is the password chosen at this step, stored in the
    /// same transaction (local passwords; a provider holds its own).
    fn verify_email(
        &self,
        digest: TokenDigest,
        now_ms: u64,
        replacement: Option<PasswordHash>,
    ) -> impl Future<Output = StoreResult<VerifyOutcome>> + Send;

    /// Inserts a session and, when given, records the event in the same transaction.
    fn create_session(
        &self,
        session: NewSession,
        event: Option<AccountEvent>,
    ) -> impl Future<Output = StoreResult<()>> + Send;

    fn session_by_digest(
        &self,
        digest: TokenDigest,
    ) -> impl Future<Output = StoreResult<Option<(SessionRecord, AccountRecord)>>> + Send;

    fn touch_session(
        &self,
        id: WebSessionId,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<()>> + Send;

    /// Revokes the account's own sessions only; another account's session id matches nothing.
    /// Returns how many were revoked and records `event` when given.
    fn revoke_sessions(
        &self,
        account: AccountId,
        scope: RevokeScope,
        reason: RevokeReason,
        now_ms: u64,
        event: Option<AccountEvent>,
    ) -> impl Future<Output = StoreResult<u64>> + Send;

    fn sessions(
        &self,
        account: AccountId,
        now_ms: u64,
        idle_before_ms: u64,
    ) -> impl Future<Output = StoreResult<Vec<SessionSummary>>> + Send;

    /// Replaces the hash, bumps the generation, revokes every session of the account and inserts
    /// the replacement session, if the generation is still `expected_generation`.
    fn change_password(
        &self,
        change: PasswordChange,
    ) -> impl Future<Output = StoreResult<PasswordChangeOutcome>> + Send;

    /// Stores a fresh hash of the same password (new cost parameters) if the generation is
    /// still `expected_generation`; sessions and the generation are untouched.
    fn rehash_password(
        &self,
        account: AccountId,
        expected_generation: u64,
        new_hash: PasswordHash,
    ) -> impl Future<Output = StoreResult<()>> + Send;

    /// Loads the reset token's snapshot under lock, runs `policy`, writes the snapshot back and,
    /// when it succeeds, stores `new_hash`, revokes every session and records the event.
    fn reset_password(
        &self,
        digest: TokenDigest,
        new_hash: PasswordHash,
        now_ms: u64,
        policy: ResetPolicy,
    ) -> impl Future<Output = StoreResult<ResetOutcome>> + Send;

    fn request_email_change(
        &self,
        request: EmailChangeRequest,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<EmailChangeOutcome>> + Send;

    /// Applies one address's decision. When both have confirmed and the address is still free,
    /// the address changes, the generation bumps and every session is revoked.
    fn confirm_email_change(
        &self,
        digest: TokenDigest,
        decision: EmailChangeDecision,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<ConfirmChangeOutcome>> + Send;

    fn update_profile(
        &self,
        account: AccountId,
        display_name: Option<DisplayName>,
    ) -> impl Future<Output = StoreResult<()>> + Send;

    /// Spends one attempt on a reset token the provider issued (stored by digest when the mail
    /// was queued). Loads the token's snapshot under lock and runs `policy`; when it succeeds the
    /// token is consumed, the credential generation bumps, every session is revoked and
    /// `PasswordReset` is recorded, in one transaction. The password itself stays at the provider.
    fn consume_reset_token(
        &self,
        digest: TokenDigest,
        now_ms: u64,
        policy: ResetPolicy,
    ) -> impl Future<Output = StoreResult<ResetOutcome>> + Send;

    /// The close transaction (J14): sets the account `closing` until `delete_after_ms` and
    /// revokes every session, unless campaigns block (nothing changes) or it was already closing.
    /// `operation` is a staff closure's operation id, recorded on the account until it reopens
    /// (what a reverse of that closure is pinned to, `planning/admin-controls.md` section 13);
    /// `None` for the holder's own closure. An account already closing keeps its first record.
    fn close_account(
        &self,
        account: AccountId,
        now_ms: u64,
        delete_after_ms: u64,
        operation: Option<df_types::OperationId>,
    ) -> impl Future<Output = StoreResult<CloseOutcome>> + Send;

    /// Reopens a closing account whose window has not passed (its owner logged in) and cancels
    /// the deletions its closing scheduled, in one transaction. `true` only when exactly one
    /// account row changed; `false` leaves everything as it was and no session may be issued.
    /// Once [`Self::complete_closure`] has begun for the account it is `false` for any `now_ms`
    /// (a login reads the clock before it waits for the account). With `closed_by`, only an
    /// account closing under that staff operation reopens (a reverse); `None` is sign-in's
    /// reopening of any closing account.
    fn reopen_account(
        &self,
        account: AccountId,
        now_ms: u64,
        closed_by: Option<df_types::OperationId>,
    ) -> impl Future<Output = StoreResult<bool>> + Send;

    /// Provider subjects no account records whose deletion was claimed and never confirmed, and
    /// whose lease has passed (a worker stopped, or the provider's answer was lost): the cleanup
    /// is repeated for them (deleting a user that is already gone is a success). At most `limit`.
    fn lapsed_orphan_claims(
        &self,
        now_ms: u64,
        limit: u32,
    ) -> impl Future<Output = StoreResult<Vec<(IdentityProviderKind, String)>>> + Send;

    /// Closing accounts whose window has passed, in account order after `after` (`None` starts
    /// from the first), at most `limit`, so a caller can walk a long list in steps.
    fn due_closures(
        &self,
        now_ms: u64,
        limit: u32,
        after: Option<AccountId>,
    ) -> impl Future<Output = StoreResult<Vec<AccountId>>> + Send;

    /// The completion check and the campaign side of closure for one account that is due: under
    /// the account row lock, re-checks the blockers, then leaves the campaigns in chunks (each its
    /// own transaction). Only `Completed` permits what follows.
    fn complete_closure(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<CompletionOutcome>> + Send;

    /// Deletes the personal data of one completed account (one transaction), if it is still
    /// closing, due and has no provider link left. `true` when it was purged.
    fn purge_closed(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<bool>> + Send;

    fn record_event(
        &self,
        account: AccountId,
        event: AccountEvent,
    ) -> impl Future<Output = StoreResult<()>> + Send;

    /// The most recent events, newest first, at most `limit`.
    fn events(
        &self,
        account: AccountId,
        limit: u32,
    ) -> impl Future<Output = StoreResult<Vec<AccountEvent>>> + Send;

    fn claim_operation(
        &self,
        key: OperationKey,
        fingerprint: [u8; 32],
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<OperationClaim>> + Send;

    fn finish_operation(
        &self,
        key: OperationKey,
        outcome: ReceiptOutcome,
    ) -> impl Future<Output = StoreResult<()>> + Send;

    /// Forgets a claim whose operation was refused, so the corrected form can be sent again.
    fn release_operation(&self, key: OperationKey) -> impl Future<Output = StoreResult<()>> + Send;

    /// Applies the retention cutoffs to sessions, tokens, email changes and receipts. Accounts
    /// are closed out one at a time by `complete_closure` and `purge_closed`.
    fn purge(
        &self,
        cutoffs: RetentionCutoffs,
    ) -> impl Future<Output = StoreResult<PurgeCounts>> + Send;

    fn summary(&self, recent: u32) -> impl Future<Output = StoreResult<AccountsSummary>> + Send;

    /// Staff suspension (`planning/admin-controls.md` section 4): under the account row lock,
    /// opens a suspension row keyed by `operation` and revokes every session, in one transaction.
    /// With `after` (a reverse of an unsuspend, section 13), only when the account's newest
    /// suspension was ended by that operation; otherwise `Superseded`.
    fn suspend_account(
        &self,
        account: AccountId,
        operation: df_types::OperationId,
        by: AccountId,
        now_ms: u64,
        after: Option<df_types::OperationId>,
    ) -> impl Future<Output = StoreResult<crate::SuspendOutcome>> + Send;

    /// Ends the open suspension `suspension` (its operation id), recording `operation` and `by`.
    /// Revoked sessions do not come back.
    fn unsuspend_account(
        &self,
        account: AccountId,
        suspension: df_types::OperationId,
        operation: df_types::OperationId,
        by: AccountId,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<crate::UnsuspendOutcome>> + Send;

    /// Brings a closing account's deletion date forward to `now_ms` (the admin-only deletion of
    /// a child's account, `planning/admin-controls.md` section 5). `false` when it is not closing.
    fn expedite_closure(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<bool>> + Send;

    /// The account's open sign-up review flag (its verified address matched a suspension record).
    fn signup_flag(
        &self,
        account: AccountId,
    ) -> impl Future<Output = StoreResult<Option<crate::SignupFlag>>> + Send;

    /// Clears the account's open sign-up flag under `operation`; a repeat of the same operation
    /// is `true` again. `false` when there is no open flag.
    fn clear_signup_flag(
        &self,
        account: AccountId,
        operation: df_types::OperationId,
        by: AccountId,
        now_ms: u64,
    ) -> impl Future<Output = StoreResult<bool>> + Send;

    /// The suspension record of an address (a data-subject access request), if one is kept.
    fn suspension_record(
        &self,
        normalized_email: &str,
    ) -> impl Future<Output = StoreResult<Option<crate::SuspensionRecord>>> + Send;

    /// Erases the suspension record of an address (a successful objection or erasure request).
    /// `true` when one was erased.
    fn erase_suspension_record(
        &self,
        normalized_email: &str,
    ) -> impl Future<Output = StoreResult<bool>> + Send;

    /// The account's open suspension, if any.
    fn suspension(
        &self,
        account: AccountId,
    ) -> impl Future<Output = StoreResult<Option<crate::Suspension>>> + Send;
}

/// The money side's say on deleting an account's data (`planning/admin-controls.md` section 6):
/// retention asks it right before a closing account is closed out, so money that appeared during
/// the window (a late dispute, a pending hold) keeps the account closing instead of being lost.
/// The finance owner implements it.
pub trait MoneyHold: Send + Sync + 'static {
    /// `Ok(true)` while the account holds money that must be settled first (purchased balance,
    /// pending holds, an open dispute).
    fn holds_money(
        &self,
        account: AccountId,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<bool, crate::StoreError>> + Send + '_>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailError {
    /// Not delivered and known not delivered.
    Failed,
    /// The deadline passed; delivery is unknown.
    Unknown,
}

pub trait EmailSender: Send + Sync + 'static {
    fn send(&self, message: Message) -> impl Future<Output = Result<(), EmailError>> + Send;
}
