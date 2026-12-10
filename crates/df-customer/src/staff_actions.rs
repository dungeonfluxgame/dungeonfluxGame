//! Staff actions on customer accounts (`planning/admin-controls.md` section 3): one model for
//! every action. `begin_action` replays a known operation first, then refuses (capability, self
//! or staff target, the hourly cap), then checks a fresh code, which it uses up, and records an
//! action proof. The caller applies the effect through its owner, idempotent by the operation id,
//! and `finish_action` consumes the proof and appends the audit row and the reason together.

use sha2::{Digest, Sha256};

use df_types::{AccountId, OperationId};

use crate::AccountStore;
use crate::operator_contract::{
    FinishAction, NewActionProof, NewOperatorAudit, OperatorAuditAction, OperatorAuditBasis,
    OperatorAuditOutcome, OperatorAuditRecord, OperatorAuditTarget, OperatorCapability,
    OperatorError, OperatorFingerprint, OperatorMfaState, OperatorPageSize, OperatorReason,
    OperatorSessionBasis, STAFF_ACTION_PROOF_MS, STAFF_DESTRUCTIVE_PER_HOUR,
};
use crate::operator_ports::OperatorStore;
use crate::operators::OperatorService;
use crate::staff::StaffCaller;
use crate::tokens::new_operation_id;
use crate::totp::{TotpCode, accepted_step};

const HOUR_MS: u64 = 60 * 60 * 1_000;

/// The actions the hourly cap counts.
const DESTRUCTIVE: [OperatorAuditAction; 4] = [
    OperatorAuditAction::RestrictAccount,
    OperatorAuditAction::SignOutEverywhere,
    OperatorAuditAction::CloseAccount,
    OperatorAuditAction::DeleteChildAccount,
];

/// One staff action as asked: what, on whom, under which operation id and why. `inputs` are the
/// request's other fields in a fixed encoding (the same request gives the same bytes); with the
/// action and target they make the fingerprint a replay must match.
#[derive(Debug, Clone)]
pub struct StaffActionRequest {
    pub action: OperatorAuditAction,
    pub capability: OperatorCapability,
    pub target: AccountId,
    pub operation: OperationId,
    pub reason: OperatorReason,
    pub inputs: Vec<u8>,
    /// A reverse (`planning/admin-controls.md` section 13): the row it reverses. The grant must
    /// also hold `ActionReverse`; `capability` is the inverse's, which the caller derives from
    /// that row (never from the request).
    pub reverses: Option<crate::operator_contract::OperatorAuditId>,
}

impl StaffActionRequest {
    fn fingerprint(&self) -> OperatorFingerprint {
        let mut hash = Sha256::new();
        hash.update(b"dungeonflux.staff-action/1");
        hash.update((self.action as i16).to_be_bytes());
        hash.update(self.target.as_bytes());
        hash.update((self.inputs.len() as u64).to_be_bytes());
        hash.update(&self.inputs);
        hash.update(self.reason.as_str().as_bytes());
        if let Some(reversed) = self.reverses {
            hash.update(b"reverses");
            hash.update(reversed.0.to_be_bytes());
        }
        OperatorFingerprint(hash.finalize().into())
    }

    /// Re-send links needs no code (`planning/admin-controls.md` section 3).
    fn needs_code(&self) -> bool {
        self.action != OperatorAuditAction::ResendLink
    }
}

/// Where an action stands after `begin_action`.
#[derive(Debug)]
pub enum ActionStart {
    /// This operation finished before; its audit row, outcome included. No effect runs again.
    Replayed(OperatorAuditRecord),
    /// Apply the effect, then `finish_action`.
    Ready(ActionTicket),
}

/// Outcome of recording a console audit event under an `operation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsoleAuditOutcome {
    /// Newly recorded under `operation`; the caller may apply the mutation.
    Recorded(OperatorAuditRecord),
    /// An identical earlier request already recorded under `operation`; do not mutate again.
    Replayed(OperatorAuditRecord),
}

/// An admitted action, from `begin_action` to `finish_action`.
#[derive(Debug)]
pub struct ActionTicket {
    request: StaffActionRequest,
    basis: OperatorSessionBasis,
    fingerprint: OperatorFingerprint,
    /// An earlier attempt was admitted and did not finish: its effect may already have applied.
    is_retry: bool,
}

impl ActionTicket {
    /// Whether an earlier attempt of this operation was admitted and did not finish, so the
    /// effect may already have applied (an effect that finds nothing left to do then applied).
    pub fn is_retry(&self) -> bool {
        self.is_retry
    }

    pub fn target(&self) -> AccountId {
        self.request.target
    }

    pub fn operation(&self) -> OperationId {
        self.request.operation
    }

    /// Who acts (the staff account).
    pub fn operator(&self) -> AccountId {
        self.basis.account
    }
}

impl<A: AccountStore, S: OperatorStore> OperatorService<A, S> {
    /// Admits one staff action (`planning/admin-controls.md` section 3, steps 1 to 3).
    pub async fn begin_action(
        &self,
        caller: StaffCaller,
        request: StaffActionRequest,
        code: Option<&str>,
    ) -> Result<ActionStart, OperatorError> {
        let (grant, basis) = self
            .session_grant(caller)
            .await?
            .ok_or(OperatorError::ConfirmedMfaRequired)?;
        if !grant.capabilities.contains(request.capability)
            || (request.reverses.is_some()
                && !grant
                    .capabilities
                    .contains(OperatorCapability::ActionReverse))
        {
            return Err(OperatorError::ConfirmedMfaRequired);
        }
        let fingerprint = request.fingerprint();
        // 1. Replay first.
        if let Some(start) = self.replay(&request, basis, fingerprint).await? {
            return Ok(start);
        }
        // 2. Refusals before the code.
        if request.target == caller.account {
            return Err(OperatorError::SelfTarget);
        }
        if self.holds_grant(request.target).await? {
            return Err(OperatorError::StaffTarget);
        }
        let ticket = ActionTicket {
            request,
            basis,
            fingerprint,
            is_retry: false,
        };
        if !ticket.request.needs_code() {
            return Ok(ActionStart::Ready(ticket));
        }
        // No code typed: refused without counting toward the wait or the lock.
        let Some(code) = code else {
            return Err(OperatorError::CodeRefused);
        };
        // 3. The code, under the account's staff lock (the cap is counted inside it too, from the
        // proofs it records, so parallel actions cannot both pass the limit).
        let _check = self.account_lock(caller.account).await;
        let now_ms = self.clock.now_ms();
        if DESTRUCTIVE.contains(&ticket.request.action)
            && self
                .store
                .action_proofs_since(caller.account, &DESTRUCTIVE, now_ms.saturating_sub(HOUR_MS))
                .await?
                >= STAFF_DESTRUCTIVE_PER_HOUR
        {
            return Err(OperatorError::HourlyLimit);
        }
        let floor = self.refusal_floor(caller.account).await?;
        self.check_refusals(caller.account, floor).await?;
        let sealer = self.sealer()?;
        let mfa = self
            .store
            .staff_mfa(caller.account)
            .await?
            .filter(|mfa| {
                mfa.record.state == OperatorMfaState::Active
                    && mfa.record.generation == basis.enrolment_generation
            })
            .ok_or(OperatorError::ConfirmedMfaRequired)?;
        let secret = sealer
            .open(caller.account, mfa.record.generation, &mfa.record.sealed)
            .map_err(|_| OperatorError::Unavailable)?;
        let Some(step) = TotpCode::parse(code)
            .and_then(|code| accepted_step(&secret, code, now_ms, mfa.record.last_used_step))
        else {
            return Err(self.refuse_code(caller.account, floor).await);
        };
        let recorded = self
            .store
            .record_action_proof(
                NewActionProof {
                    proof: new_operation_id(now_ms).map_err(|_| OperatorError::Unavailable)?,
                    basis,
                    operation: ticket.request.operation,
                    action: ticket.request.action,
                    target: OperatorAuditTarget::Account(ticket.request.target),
                    fingerprint,
                    step,
                    expires_at_ms: now_ms + STAFF_ACTION_PROOF_MS,
                    target_account: ticket.request.target,
                    reason: ticket.request.reason.clone(),
                },
                now_ms,
            )
            .await;
        match recorded {
            Ok(()) => Ok(ActionStart::Ready(ticket)),
            Err(OperatorError::CodeRefused) => Err(self.refuse_code(caller.account, floor).await),
            Err(error) => Err(error),
        }
    }

    /// Step 5: the proof consumed, the audit row and the reason written together. Repeating it
    /// for the same operation returns the first row's id.
    pub async fn finish_action(
        &self,
        ticket: ActionTicket,
        outcome: OperatorAuditOutcome,
    ) -> Result<OperatorAuditRecord, OperatorError> {
        let now_ms = self.clock.now_ms();
        let audit = NewOperatorAudit {
            basis: OperatorAuditBasis::Session(ticket.basis),
            action: ticket.request.action,
            target: OperatorAuditTarget::Account(ticket.request.target),
            reason: OperatorReason::parse(crate::operator_contract::REASON_IN_STORE)?,
            operation: ticket.request.operation,
            fingerprint: ticket.fingerprint,
            outcome,
            correlation: ticket.request.operation,
            at_ms: now_ms,
            reverses: ticket.request.reverses,
        };
        let record = self
            .store
            .finish_action(
                FinishAction {
                    operator: ticket.basis.account,
                    target_account: ticket.request.target,
                    reason: ticket.request.reason,
                    audit,
                },
                now_ms,
            )
            .await?;
        df_observe::record_audit_line(
            "staff.action",
            format!(
                "STAFF action={:?} operator_hash={} target_hash={} operation_hash={} outcome={:?}",
                record.event.action,
                df_observe::operation_hash(ticket.basis.account.as_bytes()),
                df_observe::operation_hash(ticket.request.target.as_bytes()),
                df_observe::operation_hash(ticket.request.operation.as_bytes()),
                record.event.outcome
            ),
        );
        Ok(record)
    }

    /// An earlier attempt of this operation: finished (its row), admitted but not finished (ready
    /// again without a code), or another request under the same id (`PayloadConflict`).
    async fn replay(
        &self,
        request: &StaffActionRequest,
        basis: OperatorSessionBasis,
        fingerprint: OperatorFingerprint,
    ) -> Result<Option<ActionStart>, OperatorError> {
        if let Some(record) = self.store.audit_for_operation(request.operation).await? {
            let same = record.event.fingerprint == fingerprint
                && matches!(record.event.basis, OperatorAuditBasis::Session(first)
                    if first.account == basis.account);
            return if same {
                Ok(Some(ActionStart::Replayed(record)))
            } else {
                Err(OperatorError::PayloadConflict)
            };
        }
        let Some(proof) = self.store.action_proof(request.operation).await? else {
            return Ok(None);
        };
        if proof.fingerprint != fingerprint || proof.basis.account != basis.account {
            return Err(OperatorError::PayloadConflict);
        }
        let now_ms = self.clock.now_ms();
        if proof.consumed_at_ms.is_some() || proof.expires_at_ms <= now_ms {
            return Err(OperatorError::CodeRefused);
        }
        if proof.basis.session != basis.session
            || proof.basis.enrolment_generation != basis.enrolment_generation
            || proof.basis.credential_generation != basis.credential_generation
        {
            return Err(OperatorError::ConfirmedMfaRequired);
        }
        if request.target == basis.account {
            return Err(OperatorError::SelfTarget);
        }
        if self.holds_grant(request.target).await? {
            return Err(OperatorError::StaffTarget);
        }
        Ok(Some(ActionStart::Ready(ActionTicket {
            request: request.clone(),
            basis: proof.basis,
            fingerprint,
            is_retry: true,
        })))
    }

    /// Whether the account holds any current grant (staff are changed only by the server command).
    async fn holds_grant(&self, account: AccountId) -> Result<bool, OperatorError> {
        let now_ms = self.clock.now_ms();
        for grant in self
            .store
            .grants(account, None, OperatorPageSize::new(100)?)
            .await?
        {
            if grant.revoked_at_ms.is_none() && grant.expires_at_ms > now_ms {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Records one console action that has no code step (refunds, credits, reviews, provider
    /// switches, an email shown): on the caller's live second step, keyed by `operation`. A
    /// repeat by the same operator with the same action, target and reason returns the first row;
    /// another operator or any differing payload is `PayloadConflict`. A reason about a customer
    /// account goes to the reason store.
    pub async fn record_console_event(
        &self,
        caller: StaffCaller,
        action: OperatorAuditAction,
        target: OperatorAuditTarget,
        reason: OperatorReason,
        operation: OperationId,
    ) -> Result<OperatorAuditRecord, OperatorError> {
        Ok(
            match self
                .record_console_event_outcome(caller, action, target, reason, operation)
                .await?
            {
                ConsoleAuditOutcome::Recorded(record) | ConsoleAuditOutcome::Replayed(record) => {
                    record
                }
            },
        )
    }

    /// Like [`Self::record_console_event`], but distinguishes a newly recorded audit row from an
    /// identical replay so callers never re-apply non-idempotent side effects on replay.
    pub async fn record_console_event_outcome(
        &self,
        caller: StaffCaller,
        action: OperatorAuditAction,
        target: OperatorAuditTarget,
        reason: OperatorReason,
        operation: OperationId,
    ) -> Result<ConsoleAuditOutcome, OperatorError> {
        let (_, basis) = self
            .session_grant(caller)
            .await?
            .ok_or(OperatorError::ConfirmedMfaRequired)?;
        if let Some(first) = self.store.audit_for_operation(operation).await? {
            let same_operator = matches!(
                first.event.basis,
                OperatorAuditBasis::Session(known) if known.account == caller.account
            );
            let same_reason = match &target {
                OperatorAuditTarget::Account(_) => self
                    .store
                    .reason(operation)
                    .await?
                    .is_some_and(|stored| !stored.is_redacted && stored.text == reason.as_str()),
                _ => first.event.reason == reason,
            };
            if same_operator
                && first.event.action == action
                && first.event.target == target
                && same_reason
            {
                return Ok(ConsoleAuditOutcome::Replayed(first));
            }
            return Err(OperatorError::PayloadConflict);
        }
        let mut hash = Sha256::new();
        hash.update(b"dungeonflux.console-event/1");
        hash.update((action as i16).to_be_bytes());
        hash.update(operation.as_bytes());
        hash.update(reason.as_str().as_bytes());
        let now_ms = self.clock.now_ms();
        let account_reason = match target {
            OperatorAuditTarget::Account(account) => Some(account),
            _ => None,
        };
        let audit = NewOperatorAudit {
            basis: OperatorAuditBasis::Session(basis),
            action,
            target,
            reason: if account_reason.is_some() {
                OperatorReason::parse(crate::operator_contract::REASON_IN_STORE)?
            } else {
                reason.clone()
            },
            operation,
            fingerprint: OperatorFingerprint(hash.finalize().into()),
            outcome: OperatorAuditOutcome::Applied,
            correlation: operation,
            at_ms: now_ms,
            reverses: None,
        };
        let record = match account_reason {
            Some(target_account) => {
                self.store
                    .finish_action(
                        FinishAction {
                            operator: caller.account,
                            target_account,
                            reason,
                            audit,
                        },
                        now_ms,
                    )
                    .await?
            }
            None => {
                let id = self
                    .store
                    .record_audit(caller.account, audit.clone())
                    .await?;
                OperatorAuditRecord { id, event: audit }
            }
        };
        Ok(ConsoleAuditOutcome::Recorded(record))
    }

    /// One audit row by id, and the operation of a reverse of it that applied (or may have: an
    /// unknown outcome counts), for the reverse step (`planning/admin-controls.md` section 13).
    /// A retry of that same reverse is a replay, not a second reverse.
    pub async fn audit_entry(
        &self,
        id: crate::operator_contract::OperatorAuditId,
    ) -> Result<Option<(OperatorAuditRecord, Option<OperationId>)>, OperatorError> {
        let Some(record) = self.store.audit_entry(id).await? else {
            return Ok(None);
        };
        let reversed_by = match self.store.reverse_of(id).await? {
            Some(reverse) => self
                .store
                .audit_entry(reverse)
                .await?
                .map(|row| row.event.operation),
            None => None,
        };
        Ok(Some((record, reversed_by)))
    }

    /// The reason kept for an operation (a suspension's banner).
    pub async fn kept_reason(
        &self,
        operation: OperationId,
    ) -> Result<Option<String>, OperatorError> {
        Ok(self.store.reason(operation).await?.map(|kept| kept.text))
    }

    /// The newest audit rows for the console log, with the acting account's masked email and
    /// the reason (from the reason store when the row's reason is there).
    pub async fn audit_log(&self, limit: u16) -> Result<Vec<AuditLogRow>, OperatorError> {
        let rows = self
            .store
            .recent_audit(OperatorPageSize::new(limit)?)
            .await?;
        let mut log = Vec::with_capacity(rows.len());
        for (operator, record) in rows {
            let operator_email = self
                .accounts
                .account(operator)
                .await
                .map_err(|_| OperatorError::Unavailable)?
                .and_then(|account| account.email)
                .map(|email| email.masked());
            let reason =
                if record.event.reason.as_str() == crate::operator_contract::REASON_IN_STORE {
                    self.store
                        .reason(record.event.operation)
                        .await?
                        .map_or_else(|| record.event.reason.as_str().to_owned(), |kept| kept.text)
                } else {
                    record.event.reason.as_str().to_owned()
                };
            log.push(AuditLogRow {
                operator,
                operator_email,
                record,
                reason,
            });
        }
        Ok(log)
    }
}

/// One row of the console's audit log.
#[derive(Debug, Clone)]
pub struct AuditLogRow {
    pub operator: AccountId,
    /// Masked; `None` once the staff account is closed.
    pub operator_email: Option<String>,
    pub record: OperatorAuditRecord,
    /// The reason as kept (redacted after the target's deletion).
    pub reason: String,
}
