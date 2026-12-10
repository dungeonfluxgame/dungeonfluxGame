//! Staff two-step sign-in and role grants (`planning/staff-access.md` sections 4 and 5): the
//! service checks codes and seals secrets; the `OperatorStore` keeps the rows and audit. Commands
//! (`begin_enrolment`, `reset_enrolment`, `grant_capabilities`, `revoke_all`, `staff`) are for the
//! server command only; the web calls `reveal_enrolment`, `confirm_enrolment`, `prove_session` and
//! `session_grant`.

use sha2::{Digest, Sha256};

use df_types::{AccountId, OperationId, WebSessionId};

use crate::operator_contract::{
    BeginEnrolment, ConfirmEnrolment, GrantOperator, NewOperatorAudit, NewSessionProof,
    OperatorAuditAction, OperatorAuditBasis, OperatorAuditOutcome, OperatorAuditTarget,
    OperatorCommand, OperatorError, OperatorFingerprint, OperatorGrant, OperatorMfaState,
    OperatorPageSize, OperatorReason, OperatorReceipt, OperatorScope, OperatorSessionBasis,
    RevokeOperator, STAFF_ENROLMENT_TICKET_MS, STAFF_LOCK_REFUSALS, STAFF_PROOF_ABSOLUTE_MS,
    STAFF_RECENT_SIGN_IN_MS, StaffMember,
};
use crate::operator_ports::OperatorStore;
use crate::operators::OperatorService;
use crate::seal::SecretSealer;
use crate::tokens::new_operation_id;
use crate::totp::{TotpCode, TotpSecret, accepted_step};
use crate::{AccountStatus, AccountStore, SecretToken};

/// Refused codes in this window before staff steps wait.
const SHORT_WINDOW_MS: u64 = 15 * 60 * 1_000;
const SHORT_WINDOW_REFUSALS: u32 = 5;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// The Staff page lists grants issued in this window.
const STAFF_LIST_WINDOW_MS: u64 = 90 * DAY_MS;
const STAFF_LIST_LIMIT: u16 = crate::operator_contract::MAXIMUM_OPERATOR_PAGE;
/// The name authenticator apps show for the account.
const ISSUER: &str = "DungeonFlux";

/// The secret shown on the set-up page: typed in, or scanned from the address.
pub struct StaffEnrolmentSecret {
    pub base32: String,
    pub otpauth_uri: String,
}

impl std::fmt::Debug for StaffEnrolmentSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("StaffEnrolmentSecret(<redacted>)")
    }
}

/// Who is asking, from their signed-in session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaffCaller {
    pub account: AccountId,
    pub session: WebSessionId,
    pub signed_in_at_ms: u64,
    pub credential_generation: u64,
}

/// Prune dead weak lock entries once the map grows past this many accounts.
const STAFF_LOCK_PRUNE_THRESHOLD: usize = 64;

/// Holds an account's staff code-check mutex and removes its weak map entry once idle.
pub(crate) struct StaffAccountLock<'a> {
    locks: &'a std::sync::Mutex<
        std::collections::HashMap<AccountId, std::sync::Weak<tokio::sync::Mutex<()>>>,
    >,
    account: AccountId,
    guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for StaffAccountLock<'_> {
    fn drop(&mut self) {
        // Release the owned mutex guard first so `strong_count` reflects remaining waiters only.
        drop(self.guard.take());
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if locks
            .get(&self.account)
            .is_some_and(|weak| weak.strong_count() == 0)
        {
            locks.remove(&self.account);
        }
    }
}

fn fingerprint(
    action: OperatorAuditAction,
    account: AccountId,
    operation: OperationId,
) -> OperatorFingerprint {
    let mut hash = Sha256::new();
    hash.update(b"dungeonflux.staff-event/1");
    hash.update((action as i16).to_be_bytes());
    hash.update(account.as_bytes());
    hash.update(operation.as_bytes());
    OperatorFingerprint(hash.finalize().into())
}

fn fixed_reason(text: &str) -> Result<OperatorReason, OperatorError> {
    OperatorReason::parse(text)
}

impl<A: AccountStore, S: OperatorStore> OperatorService<A, S> {
    pub(crate) fn sealer(&self) -> Result<&dyn SecretSealer, OperatorError> {
        self.sealer.as_deref().ok_or(OperatorError::Unavailable)
    }

    fn event(
        &self,
        action: OperatorAuditAction,
        account: AccountId,
        basis: OperatorAuditBasis,
        target: OperatorAuditTarget,
        reason: OperatorReason,
        outcome: OperatorAuditOutcome,
    ) -> Result<NewOperatorAudit, OperatorError> {
        let now_ms = self.clock.now_ms();
        let operation = new_operation_id(now_ms).map_err(|_| OperatorError::Unavailable)?;
        Ok(NewOperatorAudit {
            basis,
            action,
            target,
            reason,
            operation,
            fingerprint: fingerprint(action, account, operation),
            outcome,
            correlation: operation,
            at_ms: now_ms,
            reverses: None,
        })
    }

    fn line(&self, event: &'static str, account: AccountId, outcome: &str) {
        df_observe::record_audit_line(
            event,
            format!(
                "STAFF {} account_hash={} outcome={outcome}",
                event.trim_start_matches("staff."),
                df_observe::operation_hash(account.as_bytes())
            ),
        );
    }

    /// Refuses with `Locked` or `Throttled` when the account's refused codes say so.
    /// Holds the account's staff check lock until the guard drops.
    pub(crate) async fn account_lock(&self, account: AccountId) -> StaffAccountLock<'_> {
        let lock = {
            let mut locks = self
                .staff_locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = locks.get(&account).and_then(std::sync::Weak::upgrade) {
                existing
            } else {
                if locks.len() >= STAFF_LOCK_PRUNE_THRESHOLD {
                    locks.retain(|_, weak| weak.strong_count() > 0);
                }
                let created = std::sync::Arc::new(tokio::sync::Mutex::new(()));
                locks.insert(account, std::sync::Arc::downgrade(&created));
                created
            }
        };
        let guard = lock.lock_owned().await;
        StaffAccountLock {
            locks: &self.staff_locks,
            account,
            guard: Some(guard),
        }
    }

    /// Where refusals start counting: the account's latest enrolment, so a reset and a new
    /// enrolment start clean.
    pub(crate) async fn refusal_floor(&self, account: AccountId) -> Result<u64, OperatorError> {
        Ok(self
            .store
            .staff_mfa(account)
            .await?
            // Refusals strictly after the enrolment began count.
            .map_or(0, |mfa| mfa.record.created_at_ms.saturating_add(1)))
    }

    pub(crate) async fn check_refusals(
        &self,
        account: AccountId,
        floor_ms: u64,
    ) -> Result<(), OperatorError> {
        let now_ms = self.clock.now_ms();
        let day = self
            .store
            .refusals_since(
                account,
                OperatorAuditAction::VerifyMfa,
                now_ms.saturating_sub(DAY_MS).max(floor_ms),
            )
            .await?;
        if day >= STAFF_LOCK_REFUSALS {
            return Err(OperatorError::Locked);
        }
        let recent = self
            .store
            .refusals_since(
                account,
                OperatorAuditAction::VerifyMfa,
                now_ms.saturating_sub(SHORT_WINDOW_MS).max(floor_ms),
            )
            .await?;
        if recent >= SHORT_WINDOW_REFUSALS {
            return Err(OperatorError::Throttled);
        }
        Ok(())
    }

    /// Records a refused code; at the daily limit the authenticator is reset (only `staff reset`
    /// and a new enrolment recover).
    pub(crate) async fn refuse_code(&self, account: AccountId, floor_ms: u64) -> OperatorError {
        let recorded = async {
            let event = self.event(
                OperatorAuditAction::VerifyMfa,
                account,
                OperatorAuditBasis::Host,
                OperatorAuditTarget::Account(account),
                fixed_reason("refused code")?,
                OperatorAuditOutcome::Refused,
            )?;
            self.store.record_audit(account, event).await?;
            let now_ms = self.clock.now_ms();
            let day = self
                .store
                .refusals_since(
                    account,
                    OperatorAuditAction::VerifyMfa,
                    now_ms.saturating_sub(DAY_MS).max(floor_ms),
                )
                .await?;
            if day >= STAFF_LOCK_REFUSALS {
                let event = self.event(
                    OperatorAuditAction::Revoke,
                    account,
                    OperatorAuditBasis::Host,
                    OperatorAuditTarget::Account(account),
                    fixed_reason("locked after repeated refused codes")?,
                    OperatorAuditOutcome::Applied,
                )?;
                self.store.reset_enrolment(account, event, now_ms).await?;
                self.line("staff.locked", account, "applied");
                return Ok::<_, OperatorError>(OperatorError::Locked);
            }
            Ok(OperatorError::CodeRefused)
        };
        self.line("staff.second_step_refused", account, "refused");
        recorded.await.unwrap_or(OperatorError::Unavailable)
    }

    /// Server command: a fresh pending authenticator and its single-use link token (the caller
    /// mails it). Refused while an active one at the current credential generation exists.
    pub async fn begin_enrolment(
        &self,
        account: AccountId,
        reason: OperatorReason,
    ) -> Result<SecretToken, OperatorError> {
        let sealer = self.sealer()?;
        let record = self
            .accounts
            .account(account)
            .await
            .map_err(|_| OperatorError::Unavailable)?
            .filter(|record| record.is_verified && record.status == AccountStatus::Active)
            .ok_or(OperatorError::AccountNotVerified)?;
        let current = self.store.staff_mfa(account).await?;
        let expected = current.as_ref().map(|mfa| mfa.record.generation);
        let generation = expected.unwrap_or(0) + 1;
        let secret = TotpSecret::generate().map_err(|_| OperatorError::Unavailable)?;
        let sealed = sealer
            .seal(account, generation, &secret)
            .map_err(|_| OperatorError::Unavailable)?;
        let token = SecretToken::generate().map_err(|_| OperatorError::Unavailable)?;
        let now_ms = self.clock.now_ms();
        let audit = self.event(
            OperatorAuditAction::PrepareEnrolment,
            account,
            OperatorAuditBasis::Host,
            OperatorAuditTarget::Account(account),
            reason,
            OperatorAuditOutcome::Applied,
        )?;
        self.store
            .begin_enrolment(
                BeginEnrolment {
                    account,
                    expected_generation: expected,
                    generation,
                    credential_generation: record.credential_generation,
                    sealed,
                    ticket: token.digest(),
                    ticket_expires_at_ms: now_ms + STAFF_ENROLMENT_TICKET_MS,
                    audit,
                },
                now_ms,
            )
            .await?;
        self.line("staff.enrolment_begun", account, "applied");
        Ok(token)
    }

    /// Server command: the authenticator revoked and its generation raised, ending every grant
    /// and second step; then `begin_enrolment` issues a new link.
    pub async fn reset_enrolment(
        &self,
        account: AccountId,
        reason: OperatorReason,
    ) -> Result<u64, OperatorError> {
        let event = self.event(
            OperatorAuditAction::Revoke,
            account,
            OperatorAuditBasis::Host,
            OperatorAuditTarget::Account(account),
            reason,
            OperatorAuditOutcome::Applied,
        )?;
        let generation = self
            .store
            .reset_enrolment(account, event, self.clock.now_ms())
            .await?;
        self.line("staff.reset", account, "applied");
        Ok(generation)
    }

    /// The pending ticket's row, if the ticket, the row and the caller all still match.
    async fn pending(
        &self,
        token: &SecretToken,
        caller: StaffCaller,
    ) -> Result<
        (
            crate::operator_contract::OperatorEnrolmentTicket,
            crate::operator_contract::StaffMfa,
        ),
        OperatorError,
    > {
        let now_ms = self.clock.now_ms();
        if now_ms.saturating_sub(caller.signed_in_at_ms) > STAFF_RECENT_SIGN_IN_MS {
            return Err(OperatorError::SignInTooOld);
        }
        let (ticket, mfa) = self
            .store
            .enrolment_ticket(token.digest())
            .await?
            .ok_or(OperatorError::NotFound)?;
        let matches = ticket.account == caller.account
            && ticket.consumed_at_ms.is_none()
            && ticket.expires_at_ms > now_ms
            && ticket.enrolment_generation == mfa.record.generation
            && mfa.record.state == OperatorMfaState::Pending
            && ticket.credential_generation == mfa.account_credential_generation
            && caller.credential_generation == mfa.account_credential_generation;
        if !matches {
            return Err(OperatorError::NotFound);
        }
        Ok((ticket, mfa))
    }

    /// The set-up page: the pending secret, shown again until it is confirmed.
    pub async fn reveal_enrolment(
        &self,
        token: &SecretToken,
        caller: StaffCaller,
        label: &str,
    ) -> Result<StaffEnrolmentSecret, OperatorError> {
        // Reject non-staff accounts before creating a per-account mutex entry.
        if self.store.staff_mfa(caller.account).await?.is_none() {
            return Err(OperatorError::NotFound);
        }
        let _check = self.account_lock(caller.account).await;
        let floor = self.refusal_floor(caller.account).await?;
        self.check_refusals(caller.account, floor).await?;
        let (_, mfa) = self.pending(token, caller).await?;
        let secret = self
            .sealer()?
            .open(caller.account, mfa.record.generation, &mfa.record.sealed)
            .map_err(|_| OperatorError::Unavailable)?;
        let shown = self.event(
            OperatorAuditAction::PrepareEnrolment,
            caller.account,
            OperatorAuditBasis::Host,
            OperatorAuditTarget::Account(caller.account),
            fixed_reason("authenticator secret shown")?,
            OperatorAuditOutcome::Applied,
        )?;
        self.store.record_audit(caller.account, shown).await?;
        self.line("staff.enrolment_revealed", caller.account, "applied");
        Ok(StaffEnrolmentSecret {
            base32: secret.base32(),
            otpauth_uri: secret.otpauth_uri(ISSUER, label),
        })
    }

    /// The first code activates the authenticator.
    pub async fn confirm_enrolment(
        &self,
        token: &SecretToken,
        caller: StaffCaller,
        code: &str,
    ) -> Result<(), OperatorError> {
        // Reject non-staff accounts before creating a per-account mutex entry.
        if self.store.staff_mfa(caller.account).await?.is_none() {
            return Err(OperatorError::NotFound);
        }
        let _check = self.account_lock(caller.account).await;
        let floor = self.refusal_floor(caller.account).await?;
        self.check_refusals(caller.account, floor).await?;
        let (ticket, mfa) = self.pending(token, caller).await?;
        let secret = self
            .sealer()?
            .open(caller.account, mfa.record.generation, &mfa.record.sealed)
            .map_err(|_| OperatorError::Unavailable)?;
        let now_ms = self.clock.now_ms();
        let Some(step) = TotpCode::parse(code)
            .and_then(|code| accepted_step(&secret, code, now_ms, mfa.record.last_used_step))
        else {
            return Err(self.refuse_code(caller.account, floor).await);
        };
        let audit = self.event(
            OperatorAuditAction::ConfirmEnrolment,
            caller.account,
            OperatorAuditBasis::Host,
            OperatorAuditTarget::Account(caller.account),
            fixed_reason("authenticator confirmed")?,
            OperatorAuditOutcome::Applied,
        )?;
        self.store
            .confirm_enrolment(
                ConfirmEnrolment {
                    ticket: ticket.digest,
                    account: caller.account,
                    generation: mfa.record.generation,
                    credential_generation: mfa.account_credential_generation,
                    step,
                    audit,
                },
                now_ms,
            )
            .await?;
        self.line("staff.enrolled", caller.account, "applied");
        Ok(())
    }

    /// The second step for this sign-in session.
    pub async fn prove_session(
        &self,
        caller: StaffCaller,
        code: &str,
    ) -> Result<OperatorSessionBasis, OperatorError> {
        if self
            .accounts
            .account(caller.account)
            .await
            .map_err(|_| OperatorError::Unavailable)?
            .is_none_or(|record| record.is_suspended)
        {
            return Err(OperatorError::AccountNotVerified);
        }
        // Reject non-staff accounts before creating a per-account mutex entry.
        if self.store.staff_mfa(caller.account).await?.is_none() {
            return Err(OperatorError::ConfirmedMfaRequired);
        }
        let _check = self.account_lock(caller.account).await;
        let floor = self.refusal_floor(caller.account).await?;
        self.check_refusals(caller.account, floor).await?;
        let sealer = self.sealer()?;
        let mfa = self
            .store
            .staff_mfa(caller.account)
            .await?
            .filter(|mfa| {
                mfa.record.state == OperatorMfaState::Active
                    && mfa.record.credential_generation == mfa.account_credential_generation
                    && mfa.account_credential_generation == caller.credential_generation
            })
            .ok_or(OperatorError::ConfirmedMfaRequired)?;
        let secret = sealer
            .open(caller.account, mfa.record.generation, &mfa.record.sealed)
            .map_err(|_| OperatorError::Unavailable)?;
        let now_ms = self.clock.now_ms();
        let Some(step) = TotpCode::parse(code)
            .and_then(|code| accepted_step(&secret, code, now_ms, mfa.record.last_used_step))
        else {
            return Err(self.refuse_code(caller.account, floor).await);
        };
        let resealed = if sealer.is_current(&mfa.record.sealed) {
            None
        } else {
            sealer
                .seal(caller.account, mfa.record.generation, &secret)
                .ok()
        };
        let audit = self.event(
            OperatorAuditAction::VerifyMfa,
            caller.account,
            OperatorAuditBasis::Host,
            OperatorAuditTarget::WebSession(caller.session),
            fixed_reason("second step")?,
            OperatorAuditOutcome::Applied,
        )?;
        let proof = new_operation_id(now_ms).map_err(|_| OperatorError::Unavailable)?;
        let basis = self
            .store
            .prove_session(
                NewSessionProof {
                    proof,
                    account: caller.account,
                    session: caller.session,
                    generation: mfa.record.generation,
                    credential_generation: caller.credential_generation,
                    step,
                    resealed,
                    expires_at_ms: now_ms + STAFF_PROOF_ABSOLUTE_MS,
                    audit,
                },
                now_ms,
            )
            .await;
        match basis {
            Err(OperatorError::CodeRefused) => Err(self.refuse_code(caller.account, floor).await),
            other => {
                self.line(
                    "staff.second_step",
                    caller.account,
                    if other.is_ok() { "applied" } else { "refused" },
                );
                other
            }
        }
    }

    /// What this sign-in session may do: its live second step's grant.
    pub async fn session_grant(
        &self,
        caller: StaffCaller,
    ) -> Result<Option<(OperatorGrant, OperatorSessionBasis)>, OperatorError> {
        if self.sealer.is_none() {
            return Ok(None);
        }
        self.store
            .session_grant(
                caller.account,
                caller.session,
                caller.credential_generation,
                self.clock.now_ms(),
            )
            .await
    }

    /// The account's single current grant, whatever this session has proved (so a page can ask
    /// for the second step); `None` without exactly one.
    pub async fn account_grant(
        &self,
        account: AccountId,
    ) -> Result<Option<OperatorGrant>, OperatorError> {
        let now_ms = self.clock.now_ms();
        let mut current = Vec::new();
        for grant in self
            .store
            .grants(account, None, OperatorPageSize::new(100)?)
            .await?
        {
            if grant.revoked_at_ms.is_none()
                && grant.expires_at_ms > now_ms
                && let Some(live) = self.store.current_grant(grant.id, now_ms).await?
            {
                current.push(live);
            }
        }
        Ok(match <[OperatorGrant; 1]>::try_from(current) {
            Ok([grant]) => Some(grant),
            Err(_) => None,
        })
    }

    /// Server command: one current grant of exactly `capabilities` for `days` (earlier grants are
    /// revoked first): a role from the roles file, or a custom set (the preview's operator).
    pub async fn grant_capabilities(
        &self,
        account: AccountId,
        capabilities: crate::operator_contract::OperatorCapabilities,
        days: u64,
        reason: OperatorReason,
    ) -> Result<OperatorReceipt, OperatorError> {
        self.revoke_all(account, reason.clone()).await?;
        let now_ms = self.clock.now_ms();
        let operation = new_operation_id(now_ms).map_err(|_| OperatorError::Unavailable)?;
        self.execute_host(OperatorCommand::Grant(GrantOperator {
            account,
            capabilities,
            scope: OperatorScope::Global,
            expires_at_ms: now_ms + days * DAY_MS,
            reason,
            operation,
            correlation: operation,
        }))
        .await
    }

    /// Server command: revokes every current grant; returns how many.
    pub async fn revoke_all(
        &self,
        account: AccountId,
        reason: OperatorReason,
    ) -> Result<usize, OperatorError> {
        let page = OperatorPageSize::new(100)?;
        let now_ms = self.clock.now_ms();
        let mut revoked = 0;
        for grant in self.store.grants(account, None, page).await? {
            if grant.revoked_at_ms.is_some() || grant.expires_at_ms <= now_ms {
                continue;
            }
            let operation = new_operation_id(now_ms).map_err(|_| OperatorError::Unavailable)?;
            self.execute_host(OperatorCommand::Revoke(RevokeOperator {
                grant: grant.id,
                account,
                expected_version: grant.version,
                reason: reason.clone(),
                operation,
                correlation: operation,
            }))
            .await?;
            revoked += 1;
        }
        Ok(revoked)
    }

    /// The Staff page rows, emails masked.
    pub async fn staff(&self) -> Result<Vec<StaffMember>, OperatorError> {
        let now_ms = self.clock.now_ms();
        let mut members = self
            .store
            .staff(
                now_ms.saturating_sub(STAFF_LIST_WINDOW_MS),
                OperatorPageSize::new(STAFF_LIST_LIMIT)?,
            )
            .await?;
        for member in &mut members {
            member.email = crate::EmailAddress::parse(&member.email)
                .map(|email| email.masked())
                .unwrap_or_default();
        }
        Ok(members)
    }
}
