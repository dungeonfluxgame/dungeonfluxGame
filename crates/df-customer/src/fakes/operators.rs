//! A faithful in-memory `OperatorStore` (grants, receipts, audit and the staff two-step rows of
//! `planning/staff-access.md` section 4), over a `MemoryAccountStore` for account status and
//! credential generation. Same rules as the PostgreSQL adapter; not for production.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use df_types::{AccountId, OperationId, WebSessionId};

use super::MemoryAccountStore;
use crate::operator_contract::{
    BeginEnrolment, ConfirmEnrolment, FinishAction, MAXIMUM_OPERATOR_GRANT_MS, NewActionProof,
    NewOperatorAudit, NewSessionProof, OperatorActionProof, OperatorAuditAction, OperatorAuditId,
    OperatorAuditOutcome, OperatorAuditRecord, OperatorAuditTarget, OperatorCommand,
    OperatorEnrolmentTicket, OperatorError, OperatorGrant, OperatorGrantId, OperatorMfaRecord,
    OperatorMfaState, OperatorPageSize, OperatorReceipt, OperatorScope, OperatorSessionBasis,
    STAFF_ACTION_PROOF_MS, STAFF_PROOF_IDLE_MS, StaffMember, StaffMfa, StoredReason,
};
use crate::operator_ports::OperatorStore;
use crate::ports::AccountStore;
use crate::records::AccountStatus;

#[derive(Clone)]
struct Proof {
    basis: OperatorSessionBasis,
    expires_at_ms: u64,
    last_seen_at_ms: u64,
    revoked_at_ms: Option<u64>,
}

#[derive(Default)]
struct State {
    mfa: HashMap<AccountId, OperatorMfaRecord>,
    tickets: HashMap<[u8; 32], OperatorEnrolmentTicket>,
    grants: Vec<OperatorGrant>,
    proofs: Vec<Proof>,
    audit: Vec<(AccountId, OperatorAuditRecord)>,
    receipts: HashMap<OperationId, ([u8; 32], OperatorReceipt)>,
    /// Staff action proofs, with the step each used up.
    action_proofs: Vec<OperatorActionProof>,
}

impl State {
    fn append(&mut self, account: AccountId, event: NewOperatorAudit) -> OperatorAuditId {
        let id = OperatorAuditId(self.audit.len() as u64 + 1);
        self.audit
            .push((account, OperatorAuditRecord { id, event }));
        id
    }

    fn current_grants(&self, account: AccountId, now_ms: u64) -> Vec<&OperatorGrant> {
        let Some(mfa) = self.mfa.get(&account) else {
            return Vec::new();
        };
        if mfa.state != OperatorMfaState::Active {
            return Vec::new();
        }
        self.grants
            .iter()
            .filter(|grant| {
                grant.account == account
                    && grant.scope == OperatorScope::Global
                    && grant.enrolment_generation == mfa.generation
                    && grant.issued_at_ms <= now_ms
                    && grant.expires_at_ms > now_ms
                    && grant.revoked_at_ms.is_none()
            })
            .collect()
    }
}

/// In-memory operator store sharing the accounts of a `MemoryAccountStore`.
#[derive(Clone)]
pub struct MemoryOperatorStore {
    accounts: MemoryAccountStore,
    state: Arc<Mutex<State>>,
}

impl MemoryOperatorStore {
    pub fn new(accounts: MemoryAccountStore) -> Self {
        Self {
            accounts,
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    #[cfg(test)]
    pub(crate) fn mark_action_proof_consumed(&self, operation: OperationId, at_ms: u64) {
        if let Some(proof) = self
            .lock()
            .action_proofs
            .iter_mut()
            .find(|proof| proof.operation == operation)
        {
            proof.consumed_at_ms = Some(at_ms);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account's status and current credential generation, when it is active and verified.
    async fn eligible(&self, account: AccountId) -> Result<Option<u64>, OperatorError> {
        let record = self
            .accounts
            .account(account)
            .await
            .map_err(|_| OperatorError::Unavailable)?;
        Ok(record
            .filter(|record| record.is_verified && record.status == AccountStatus::Active)
            .map(|record| record.credential_generation))
    }

    async fn credential_generation(&self, account: AccountId) -> Result<u64, OperatorError> {
        self.accounts
            .account(account)
            .await
            .map_err(|_| OperatorError::Unavailable)?
            .map(|record| record.credential_generation)
            .ok_or(OperatorError::NotFound)
    }
}

impl OperatorStore for MemoryOperatorStore {
    async fn receipt(
        &self,
        command: &OperatorCommand,
    ) -> Result<Option<OperatorReceipt>, OperatorError> {
        let state = self.lock();
        match state.receipts.get(&command.operation()) {
            None => Ok(None),
            Some((fingerprint, receipt)) if *fingerprint == command.fingerprint().0 => {
                Ok(Some(*receipt))
            }
            Some(_) => Err(OperatorError::PayloadConflict),
        }
    }

    async fn execute(
        &self,
        command: OperatorCommand,
        now_ms: u64,
    ) -> Result<OperatorReceipt, OperatorError> {
        if let Some(receipt) = self.receipt(&command).await? {
            return Ok(receipt);
        }
        let eligible = self.eligible(command.account()).await?;
        let mut state = self.lock();
        let (grant, version, action, reason, correlation) = match &command {
            OperatorCommand::Grant(value) => {
                if value.expires_at_ms <= now_ms
                    || value.expires_at_ms - now_ms > MAXIMUM_OPERATOR_GRANT_MS
                {
                    return Err(OperatorError::InvalidExpiry);
                }
                let Some(credential_generation) = eligible else {
                    return Err(OperatorError::AccountNotVerified);
                };
                let enrolment = state
                    .mfa
                    .get(&value.account)
                    .filter(|mfa| {
                        mfa.state == OperatorMfaState::Active
                            && mfa.credential_generation == credential_generation
                    })
                    .map(|mfa| mfa.generation)
                    .ok_or(OperatorError::ConfirmedMfaRequired)?;
                let id = OperatorGrantId(value.operation);
                state.grants.push(OperatorGrant {
                    id,
                    account: value.account,
                    capabilities: value.capabilities.clone(),
                    scope: value.scope,
                    version: 1,
                    issued_at_ms: now_ms,
                    expires_at_ms: value.expires_at_ms,
                    revoked_at_ms: None,
                    enrolment_generation: enrolment,
                });
                (
                    id,
                    1,
                    OperatorAuditAction::Grant,
                    value.reason.clone(),
                    value.correlation,
                )
            }
            OperatorCommand::Revoke(value) => {
                let grant = state
                    .grants
                    .iter_mut()
                    .find(|grant| grant.id == value.grant && grant.account == value.account)
                    .ok_or(OperatorError::NotFound)?;
                if grant.version != value.expected_version || grant.revoked_at_ms.is_some() {
                    return Err(OperatorError::StaleVersion);
                }
                grant.version += 1;
                grant.revoked_at_ms = Some(now_ms);
                (
                    value.grant,
                    grant.version,
                    OperatorAuditAction::Revoke,
                    value.reason.clone(),
                    value.correlation,
                )
            }
        };
        let audit = state.append(
            command.account(),
            NewOperatorAudit {
                basis: crate::operator_contract::OperatorAuditBasis::Host,
                action,
                target: OperatorAuditTarget::Grant(grant),
                reason,
                operation: command.operation(),
                fingerprint: command.fingerprint(),
                outcome: OperatorAuditOutcome::Applied,
                correlation,
                at_ms: now_ms,
                reverses: None,
            },
        );
        let receipt = OperatorReceipt {
            operation: command.operation(),
            grant,
            version,
            audit,
        };
        state
            .receipts
            .insert(command.operation(), (command.fingerprint().0, receipt));
        Ok(receipt)
    }

    async fn current_grant(
        &self,
        id: OperatorGrantId,
        now_ms: u64,
    ) -> Result<Option<OperatorGrant>, OperatorError> {
        let account = self
            .lock()
            .grants
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.account);
        let Some(account) = account else {
            return Ok(None);
        };
        let eligible = self.eligible(account).await?;
        let state = self.lock();
        let Some(credential_generation) = eligible else {
            return Ok(None);
        };
        if state
            .mfa
            .get(&account)
            .is_none_or(|mfa| mfa.credential_generation != credential_generation)
        {
            return Ok(None);
        }
        Ok(state
            .current_grants(account, now_ms)
            .into_iter()
            .find(|grant| grant.id == id)
            .cloned())
    }

    async fn grants(
        &self,
        account: AccountId,
        after: Option<OperatorGrantId>,
        limit: OperatorPageSize,
    ) -> Result<Vec<OperatorGrant>, OperatorError> {
        let state = self.lock();
        let mut grants: Vec<OperatorGrant> = state
            .grants
            .iter()
            .filter(|grant| grant.account == account)
            .filter(|grant| after.is_none_or(|after| grant.id.0.as_bytes() > after.0.as_bytes()))
            .cloned()
            .collect();
        grants.sort_by(|a, b| a.id.0.as_bytes().cmp(b.id.0.as_bytes()));
        grants.truncate(usize::from(limit.get()));
        Ok(grants)
    }

    async fn audit(
        &self,
        account: AccountId,
        after: Option<OperatorAuditId>,
        limit: OperatorPageSize,
    ) -> Result<Vec<OperatorAuditRecord>, OperatorError> {
        Ok(self
            .lock()
            .audit
            .iter()
            .filter(|(owner, record)| {
                *owner == account && after.is_none_or(|after| record.id > after)
            })
            .take(usize::from(limit.get()))
            .map(|(_, record)| record.clone())
            .collect())
    }

    async fn staff_mfa(&self, account: AccountId) -> Result<Option<StaffMfa>, OperatorError> {
        let generation = self.credential_generation(account).await?;
        Ok(self.lock().mfa.get(&account).map(|record| StaffMfa {
            record: record.clone(),
            account_credential_generation: generation,
        }))
    }

    async fn begin_enrolment(
        &self,
        enrolment: BeginEnrolment,
        now_ms: u64,
    ) -> Result<(), OperatorError> {
        let Some(credential_generation) = self.eligible(enrolment.account).await? else {
            return Err(OperatorError::AccountNotVerified);
        };
        let mut state = self.lock();
        let current = state.mfa.get(&enrolment.account);
        if current.map(|mfa| mfa.generation) != enrolment.expected_generation
            || credential_generation != enrolment.credential_generation
        {
            return Err(OperatorError::StaleVersion);
        }
        if current.is_some_and(|mfa| {
            mfa.state == OperatorMfaState::Active
                && mfa.credential_generation == credential_generation
        }) {
            return Err(OperatorError::AlreadyEnrolled);
        }
        if enrolment.generation != enrolment.expected_generation.unwrap_or(0) + 1 {
            return Err(OperatorError::StaleVersion);
        }
        state.mfa.insert(
            enrolment.account,
            OperatorMfaRecord {
                account: enrolment.account,
                generation: enrolment.generation,
                credential_generation,
                state: OperatorMfaState::Pending,
                sealed: enrolment.sealed,
                created_at_ms: now_ms,
                confirmed_at_ms: None,
                last_used_step: None,
            },
        );
        state.tickets.insert(
            *enrolment.ticket.as_bytes(),
            OperatorEnrolmentTicket {
                digest: enrolment.ticket,
                account: enrolment.account,
                enrolment_generation: enrolment.generation,
                credential_generation,
                issued_at_ms: now_ms,
                expires_at_ms: enrolment.ticket_expires_at_ms,
                consumed_at_ms: None,
            },
        );
        state.append(enrolment.account, enrolment.audit);
        Ok(())
    }

    async fn reset_enrolment(
        &self,
        account: AccountId,
        audit: NewOperatorAudit,
        _now_ms: u64,
    ) -> Result<u64, OperatorError> {
        let mut state = self.lock();
        let mfa = state.mfa.get_mut(&account).ok_or(OperatorError::NotFound)?;
        mfa.generation += 1;
        mfa.state = OperatorMfaState::Revoked;
        let generation = mfa.generation;
        state.append(account, audit);
        Ok(generation)
    }

    async fn enrolment_ticket(
        &self,
        ticket: crate::TokenDigest,
    ) -> Result<Option<(OperatorEnrolmentTicket, StaffMfa)>, OperatorError> {
        let found = self.lock().tickets.get(ticket.as_bytes()).cloned();
        let Some(found) = found else {
            return Ok(None);
        };
        Ok(self.staff_mfa(found.account).await?.map(|mfa| (found, mfa)))
    }

    async fn confirm_enrolment(
        &self,
        confirm: ConfirmEnrolment,
        now_ms: u64,
    ) -> Result<(), OperatorError> {
        let generation = self.credential_generation(confirm.account).await?;
        let mut state = self.lock();
        let ticket_ok = state
            .tickets
            .get(confirm.ticket.as_bytes())
            .is_some_and(|ticket| {
                ticket.account == confirm.account
                    && ticket.enrolment_generation == confirm.generation
                    && ticket.credential_generation == confirm.credential_generation
                    && ticket.consumed_at_ms.is_none()
                    && ticket.expires_at_ms > now_ms
            });
        let row_ok = state.mfa.get(&confirm.account).is_some_and(|mfa| {
            mfa.state == OperatorMfaState::Pending
                && mfa.generation == confirm.generation
                && mfa.credential_generation == generation
                && generation == confirm.credential_generation
        });
        if !ticket_ok || !row_ok {
            return Err(OperatorError::StaleVersion);
        }
        if let Some(ticket) = state.tickets.get_mut(confirm.ticket.as_bytes()) {
            ticket.consumed_at_ms = Some(now_ms);
        }
        if let Some(mfa) = state.mfa.get_mut(&confirm.account) {
            mfa.state = OperatorMfaState::Active;
            mfa.confirmed_at_ms = Some(now_ms);
            mfa.last_used_step = Some(confirm.step);
        }
        state.append(confirm.account, confirm.audit);
        Ok(())
    }

    async fn prove_session(
        &self,
        proof: NewSessionProof,
        now_ms: u64,
    ) -> Result<OperatorSessionBasis, OperatorError> {
        let Some(credential_generation) = self.eligible(proof.account).await? else {
            return Err(OperatorError::AccountNotVerified);
        };
        let mut state = self.lock();
        let row_ok = state.mfa.get(&proof.account).is_some_and(|mfa| {
            mfa.state == OperatorMfaState::Active
                && mfa.generation == proof.generation
                && mfa.credential_generation == credential_generation
                && credential_generation == proof.credential_generation
                && mfa.last_used_step.is_none_or(|used| proof.step > used)
        });
        if !row_ok {
            return Err(OperatorError::CodeRefused);
        }
        let grants = state.current_grants(proof.account, now_ms);
        let [grant] = grants.as_slice() else {
            return Err(OperatorError::NoSingleGrant);
        };
        let basis = OperatorSessionBasis {
            account: proof.account,
            session: proof.session,
            credential_generation,
            enrolment_generation: proof.generation,
            proof: proof.proof,
            verified_at_ms: now_ms,
            grant: grant.id,
            grant_version: grant.version,
        };
        if let Some(mfa) = state.mfa.get_mut(&proof.account) {
            mfa.last_used_step = Some(proof.step);
            if let Some(resealed) = proof.resealed {
                mfa.sealed = resealed;
            }
        }
        state.proofs.push(Proof {
            basis,
            expires_at_ms: proof.expires_at_ms,
            last_seen_at_ms: now_ms,
            revoked_at_ms: None,
        });
        let mut audit = proof.audit;
        audit.basis = crate::operator_contract::OperatorAuditBasis::Session(basis);
        state.append(proof.account, audit);
        Ok(basis)
    }

    async fn session_grant(
        &self,
        account: AccountId,
        session: WebSessionId,
        credential_generation: u64,
        now_ms: u64,
    ) -> Result<Option<(OperatorGrant, OperatorSessionBasis)>, OperatorError> {
        if self.eligible(account).await? != Some(credential_generation) {
            return Ok(None);
        }
        let mut state = self.lock();
        let Some(mfa) = state.mfa.get(&account).cloned() else {
            return Ok(None);
        };
        let current: Vec<OperatorGrant> = state
            .current_grants(account, now_ms)
            .into_iter()
            .cloned()
            .collect();
        let [grant] = current.as_slice() else {
            return Ok(None);
        };
        let found = state.proofs.iter_mut().rev().find(|proof| {
            proof.basis.account == account
                && proof.basis.session == session
                && proof.revoked_at_ms.is_none()
                && proof.expires_at_ms > now_ms
                && now_ms.saturating_sub(proof.last_seen_at_ms) < STAFF_PROOF_IDLE_MS
                && proof.basis.credential_generation == credential_generation
                && proof.basis.enrolment_generation == mfa.generation
                && mfa.credential_generation == credential_generation
                && proof.basis.grant == grant.id
                && proof.basis.grant_version == grant.version
        });
        let Some(proof) = found else {
            return Ok(None);
        };
        if now_ms.saturating_sub(proof.last_seen_at_ms) >= 60_000 {
            proof.last_seen_at_ms = now_ms;
        }
        Ok(Some((grant.clone(), proof.basis)))
    }

    async fn record_audit(
        &self,
        account: AccountId,
        audit: NewOperatorAudit,
    ) -> Result<OperatorAuditId, OperatorError> {
        Ok(self.lock().append(account, audit))
    }

    async fn refusals_since(
        &self,
        account: AccountId,
        action: OperatorAuditAction,
        since_ms: u64,
    ) -> Result<u32, OperatorError> {
        Ok(self
            .lock()
            .audit
            .iter()
            .filter(|(owner, record)| {
                *owner == account
                    && record.event.action == action
                    && record.event.outcome == OperatorAuditOutcome::Refused
                    && record.event.at_ms >= since_ms
            })
            .count() as u32)
    }

    async fn staff(
        &self,
        since_ms: u64,
        limit: OperatorPageSize,
    ) -> Result<Vec<StaffMember>, OperatorError> {
        let latest: Vec<OperatorGrant> = {
            let state = self.lock();
            let mut latest: HashMap<AccountId, OperatorGrant> = HashMap::new();
            for grant in state
                .grants
                .iter()
                .filter(|grant| grant.issued_at_ms >= since_ms)
            {
                let keep = latest
                    .get(&grant.account)
                    .is_none_or(|known| grant.issued_at_ms >= known.issued_at_ms);
                if keep {
                    latest.insert(grant.account, grant.clone());
                }
            }
            let mut latest: Vec<OperatorGrant> = latest.into_values().collect();
            latest.sort_by(|a, b| a.account.as_bytes().cmp(b.account.as_bytes()));
            latest.truncate(usize::from(limit.get()));
            latest
        };
        let mut members = Vec::with_capacity(latest.len());
        for grant in latest {
            let email = self
                .accounts
                .account(grant.account)
                .await
                .map_err(|_| OperatorError::Unavailable)?
                .and_then(|record| record.email)
                .map(|email| email.display().to_owned())
                .unwrap_or_default();
            let mfa = self.lock().mfa.get(&grant.account).map(|mfa| mfa.state);
            members.push(StaffMember {
                account: grant.account,
                email,
                grant,
                mfa,
            });
        }
        Ok(members)
    }

    async fn record_action_proof(
        &self,
        proof: NewActionProof,
        now_ms: u64,
    ) -> Result<(), OperatorError> {
        let mut state = self.lock();
        if state
            .action_proofs
            .iter()
            .any(|known| known.operation == proof.operation)
        {
            return Err(OperatorError::PayloadConflict);
        }
        let Some(mfa) = state.mfa.get_mut(&proof.basis.account) else {
            return Err(OperatorError::CodeRefused);
        };
        if mfa.state != OperatorMfaState::Active
            || mfa.generation != proof.basis.enrolment_generation
            || mfa.last_used_step.is_some_and(|used| proof.step <= used)
        {
            return Err(OperatorError::CodeRefused);
        }
        mfa.last_used_step = Some(proof.step);
        self.accounts.keep_operator_reason(
            proof.operation,
            proof.target_account,
            proof.reason.as_str(),
        );
        state.action_proofs.push(OperatorActionProof {
            id: proof.proof,
            basis: proof.basis,
            operation: proof.operation,
            action: proof.action,
            target: proof.target,
            fingerprint: proof.fingerprint,
            expires_at_ms: proof.expires_at_ms.max(now_ms),
            consumed_at_ms: None,
        });
        Ok(())
    }

    async fn action_proof(
        &self,
        operation: OperationId,
    ) -> Result<Option<OperatorActionProof>, OperatorError> {
        Ok(self
            .lock()
            .action_proofs
            .iter()
            .find(|proof| proof.operation == operation)
            .cloned())
    }

    async fn finish_action(
        &self,
        finish: FinishAction,
        now_ms: u64,
    ) -> Result<OperatorAuditRecord, OperatorError> {
        let mut state = self.lock();
        let operation = finish.audit.operation;
        if let Some((_, record)) = state
            .audit
            .iter()
            .find(|(_, record)| record.event.operation == operation)
        {
            return Ok(record.clone());
        }
        if let Some(proof) = state
            .action_proofs
            .iter_mut()
            .find(|proof| proof.operation == operation)
        {
            proof.consumed_at_ms.get_or_insert(now_ms);
        }
        self.accounts.keep_operator_reason(
            operation,
            finish.target_account,
            finish.reason.as_str(),
        );
        let id = state.append(finish.operator, finish.audit.clone());
        Ok(OperatorAuditRecord {
            id,
            event: finish.audit,
        })
    }

    async fn audit_for_operation(
        &self,
        operation: OperationId,
    ) -> Result<Option<OperatorAuditRecord>, OperatorError> {
        Ok(self
            .lock()
            .audit
            .iter()
            .find(|(_, record)| record.event.operation == operation)
            .map(|(_, record)| record.clone()))
    }

    async fn action_proofs_since(
        &self,
        account: AccountId,
        actions: &[OperatorAuditAction],
        since_ms: u64,
    ) -> Result<u32, OperatorError> {
        Ok(self
            .lock()
            .action_proofs
            .iter()
            .filter(|proof| {
                proof.basis.account == account
                    && actions.contains(&proof.action)
                    && proof.expires_at_ms.saturating_sub(STAFF_ACTION_PROOF_MS) >= since_ms
            })
            .count() as u32)
    }

    async fn audit_entry(
        &self,
        id: OperatorAuditId,
    ) -> Result<Option<OperatorAuditRecord>, OperatorError> {
        Ok(self
            .lock()
            .audit
            .iter()
            .find(|(_, record)| record.id == id)
            .map(|(_, record)| record.clone()))
    }

    async fn reverse_of(
        &self,
        id: OperatorAuditId,
    ) -> Result<Option<OperatorAuditId>, OperatorError> {
        Ok(self
            .lock()
            .audit
            .iter()
            .find(|(_, record)| {
                record.event.reverses == Some(id)
                    && matches!(
                        record.event.outcome,
                        OperatorAuditOutcome::Applied | OperatorAuditOutcome::Unknown
                    )
            })
            .map(|(_, record)| record.id))
    }

    async fn recent_audit(
        &self,
        limit: OperatorPageSize,
    ) -> Result<Vec<(AccountId, OperatorAuditRecord)>, OperatorError> {
        Ok(self
            .lock()
            .audit
            .iter()
            .rev()
            .take(usize::from(limit.get()))
            .cloned()
            .collect())
    }

    async fn reason(&self, operation: OperationId) -> Result<Option<StoredReason>, OperatorError> {
        Ok(self.accounts.operator_reason(operation))
    }
}
