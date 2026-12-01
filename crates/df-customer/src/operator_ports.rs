//! Consumer-owned durable operator store. Grant commands recheck current account and MFA
//! authority inside their transaction; no caller-provided verification boolean is accepted.

use std::future::Future;

use df_types::{AccountId, WebSessionId};

use crate::operator_contract::{
    BeginEnrolment, ConfirmEnrolment, FinishAction, NewActionProof, NewOperatorAudit,
    NewSessionProof, OperatorActionProof, OperatorAuditAction, OperatorAuditId,
    OperatorAuditRecord, OperatorCommand, OperatorError, OperatorGrant, OperatorGrantId,
    OperatorPageSize, OperatorReceipt, OperatorSessionBasis, SessionGrant, StaffMember, StaffMfa,
    StoredReason, TicketWithRow,
};

pub trait OperatorStore: Clone + Send + Sync + 'static {
    /// Replay lookup precedes time/account checks; a conflicting payload always refuses.
    fn receipt(
        &self,
        command: &OperatorCommand,
    ) -> impl Future<Output = Result<Option<OperatorReceipt>, OperatorError>> + Send;

    /// Mutation, immutable receipt and authoritative audit commit together. `now_ms` is injected.
    fn execute(
        &self,
        command: OperatorCommand,
        now_ms: u64,
    ) -> impl Future<Output = Result<OperatorReceipt, OperatorError>> + Send;

    /// Only current verified accounts with active matching MFA and a live grant are returned.
    fn current_grant(
        &self,
        id: OperatorGrantId,
        now_ms: u64,
    ) -> impl Future<Output = Result<Option<OperatorGrant>, OperatorError>> + Send;

    /// Historical grants for one account, ordered by stable grant id, including revocations.
    fn grants(
        &self,
        account: AccountId,
        after: Option<OperatorGrantId>,
        limit: OperatorPageSize,
    ) -> impl Future<Output = Result<Vec<OperatorGrant>, OperatorError>> + Send;

    /// Account-scoped keyset audit. This internal projection requires caller admission.
    fn audit(
        &self,
        account: AccountId,
        after: Option<OperatorAuditId>,
        limit: OperatorPageSize,
    ) -> impl Future<Output = Result<Vec<OperatorAuditRecord>, OperatorError>> + Send;

    // ---- Staff two-step (`planning/staff-access.md` section 4). The service checks codes and
    // seals secrets; the store keeps rows, each method one transaction with its audit row.

    /// The account's two-step row and current credential generation, if a row exists.
    fn staff_mfa(
        &self,
        account: AccountId,
    ) -> impl Future<Output = Result<Option<StaffMfa>, OperatorError>> + Send;

    /// A pending row and its ticket. `StaleVersion` if the row moved since it was read;
    /// `AlreadyEnrolled` if it is active at the account's current credential generation.
    fn begin_enrolment(
        &self,
        enrolment: BeginEnrolment,
        now_ms: u64,
    ) -> impl Future<Output = Result<(), OperatorError>> + Send;

    /// The row to `revoked` and its generation raised by one: every grant and proof of the old
    /// generation ends. Returns the new generation; `NotFound` without a row.
    fn reset_enrolment(
        &self,
        account: AccountId,
        audit: NewOperatorAudit,
        now_ms: u64,
    ) -> impl Future<Output = Result<u64, OperatorError>> + Send;

    /// The ticket with its account's row, by digest; no validity checks.
    fn enrolment_ticket(
        &self,
        ticket: crate::TokenDigest,
    ) -> impl Future<Output = Result<Option<TicketWithRow>, OperatorError>> + Send;

    /// Consume the ticket and activate the row, if both are still as the service checked them
    /// (`StaleVersion` otherwise).
    fn confirm_enrolment(
        &self,
        confirm: ConfirmEnrolment,
        now_ms: u64,
    ) -> impl Future<Output = Result<(), OperatorError>> + Send;

    /// Under the row lock: the row active at the proof's generations with `last_used_step` before
    /// the proof's step (`CodeRefused` otherwise) and exactly one current global grant
    /// (`NoSingleGrant` otherwise); records the step, any re-sealed secret and the proof.
    fn prove_session(
        &self,
        proof: NewSessionProof,
        now_ms: u64,
    ) -> impl Future<Output = Result<OperatorSessionBasis, OperatorError>> + Send;

    /// The live proof of this session and its grant: the proof unrevoked, before its absolute
    /// expiry, seen within the idle window and at `credential_generation`; the row active at its
    /// generations; the grant current at the proof's version; exactly one current grant. Touches
    /// the proof's last-seen time.
    fn session_grant(
        &self,
        account: AccountId,
        session: WebSessionId,
        credential_generation: u64,
        now_ms: u64,
    ) -> impl Future<Output = Result<Option<SessionGrant>, OperatorError>> + Send;

    /// Appends one audit row outside a command (refusals, page views).
    fn record_audit(
        &self,
        account: AccountId,
        audit: NewOperatorAudit,
    ) -> impl Future<Output = Result<OperatorAuditId, OperatorError>> + Send;

    /// Refused audit rows of `action` for the account since `since_ms` (the durable lock count).
    fn refusals_since(
        &self,
        account: AccountId,
        action: OperatorAuditAction,
        since_ms: u64,
    ) -> impl Future<Output = Result<u32, OperatorError>> + Send;

    /// Accounts with a grant issued since `since_ms`, the latest grant each, at most `limit`.
    fn staff(
        &self,
        since_ms: u64,
        limit: OperatorPageSize,
    ) -> impl Future<Output = Result<Vec<StaffMember>, OperatorError>> + Send;

    // ---- Staff actions (`planning/admin-controls.md` section 3).

    /// Uses up the code's step and stores the unconsumed proof (see `NewActionProof`);
    /// `PayloadConflict` if the operation already has a proof.
    fn record_action_proof(
        &self,
        proof: NewActionProof,
        now_ms: u64,
    ) -> impl Future<Output = Result<(), OperatorError>> + Send;

    /// The operation's action proof, consumed or not, with the session basis it rests on.
    fn action_proof(
        &self,
        operation: df_types::OperationId,
    ) -> impl Future<Output = Result<Option<OperatorActionProof>, OperatorError>> + Send;

    /// See `FinishAction`.
    fn finish_action(
        &self,
        finish: FinishAction,
        now_ms: u64,
    ) -> impl Future<Output = Result<OperatorAuditRecord, OperatorError>> + Send;

    /// The audit row of an operation, if any (an action's replay).
    fn audit_for_operation(
        &self,
        operation: df_types::OperationId,
    ) -> impl Future<Output = Result<Option<OperatorAuditRecord>, OperatorError>> + Send;

    /// Action proofs of `actions` this account recorded since `since_ms` (the hourly cap).
    fn action_proofs_since(
        &self,
        account: AccountId,
        actions: &[OperatorAuditAction],
        since_ms: u64,
    ) -> impl Future<Output = Result<u32, OperatorError>> + Send;

    /// One audit row by id.
    fn audit_entry(
        &self,
        id: OperatorAuditId,
    ) -> impl Future<Output = Result<Option<OperatorAuditRecord>, OperatorError>> + Send;

    /// A reverse of the row `id` whose outcome is `Applied` or `Unknown` (it may have applied).
    fn reverse_of(
        &self,
        id: OperatorAuditId,
    ) -> impl Future<Output = Result<Option<OperatorAuditId>, OperatorError>> + Send;

    /// The newest audit rows across all accounts, newest first, with the acting account.
    fn recent_audit(
        &self,
        limit: OperatorPageSize,
    ) -> impl Future<Output = Result<Vec<(AccountId, OperatorAuditRecord)>, OperatorError>> + Send;

    /// The reason kept for an operation.
    fn reason(
        &self,
        operation: df_types::OperationId,
    ) -> impl Future<Output = Result<Option<StoredReason>, OperatorError>> + Send;
}
