//! Fake operator directory (TODO(B): replaced by B's operator grants, second factor and audit log)
//! and fake review queue (TODO(O2): replaced by `CatalogService::review_queue`).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use df_account_app::wire::{
    ActionOutcome, AuditAction, AuditRow, OperatorCapability, ReviewDecision, ReviewFlag,
    ReviewItem, ReviewKind,
};
use df_customer::Clock;
use df_types::{AccountId, OperationId};

use super::{Receipts, lock};
use crate::app_api::ports::{
    AuditAppendOutcome, AuditEntry, OperatorAct, OperatorDirectory, OperatorGrant, PortError,
    PortResult, ReviewQueue,
};

struct RecordedAudit {
    account: AccountId,
    action: AuditAction,
    target: String,
    reason: String,
    audit_id: String,
}

#[derive(Default)]
struct DirectoryState {
    grants: HashMap<AccountId, OperatorGrant>,
    /// Newest first.
    audit: Vec<AuditRow>,
    audited: HashMap<OperationId, RecordedAudit>,
}

/// The staff service over in-memory stores, when the preview turns staff two-step on.
type StaffService = df_customer::OperatorService<
    df_customer::fakes::MemoryAccountStore,
    df_customer::fakes::MemoryOperatorStore,
>;

pub struct FakeOperators {
    clock: Arc<dyn Clock>,
    state: Mutex<DirectoryState>,
    /// Staff two-step (`planning/staff-access.md`) over the real service and in-memory stores;
    /// off unless `enable_staff` is called (tests use `set_grant` instead).
    staff: Mutex<
        Option<(
            Arc<StaffService>,
            df_customer::fakes::MemoryOperatorStore,
            df_customer::fakes::MemoryAccountStore,
        )>,
    >,
    /// The roles file the Staff page names roles from; `None`: unavailable (staff features off).
    roles: Mutex<Option<df_customer::operator_contract::StaffRoles>>,
}

impl FakeOperators {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            state: Mutex::new(DirectoryState::default()),
            staff: Mutex::new(None),
            roles: Mutex::new(None),
        }
    }

    /// Turns staff two-step on over the portal's account store, with the fixed test seal key and
    /// `roles` (`None`: the roles file is unavailable).
    pub fn enable_staff(
        &self,
        accounts: df_customer::fakes::MemoryAccountStore,
        roles: Option<df_customer::operator_contract::StaffRoles>,
    ) {
        *lock(&self.roles) = roles;
        let store = df_customer::fakes::MemoryOperatorStore::new(accounts.clone());
        let service = df_customer::OperatorService::new(
            accounts.clone(),
            store.clone(),
            Arc::clone(&self.clock),
        )
        .with_sealer(Arc::new(df_customer::seal::SealKeys::for_tests()));
        *lock(&self.staff) = Some((Arc::new(service), store, accounts));
    }

    /// The staff service for an account that is not one of the tests' plain grants.
    fn staff_for(&self, account: AccountId) -> Option<Arc<StaffService>> {
        if lock(&self.state).grants.contains_key(&account) {
            return None;
        }
        self.staff_service().ok()
    }

    fn staff_service(&self) -> PortResult<Arc<StaffService>> {
        lock(&self.staff)
            .as_ref()
            .map(|(service, _, _)| Arc::clone(service))
            .ok_or(PortError::Unavailable)
    }

    /// Seeds an enrolled staff member holding one grant of `capabilities` for 30 days, with no
    /// second step yet (the preview's `ops@example.test`).
    pub async fn seed_staff(
        &self,
        account: AccountId,
        capabilities: df_customer::operator_contract::OperatorCapabilities,
    ) -> PortResult<()> {
        use df_customer::AccountStore;
        use df_customer::operator_contract::OperatorReason;
        let service = self.staff_service()?;
        let accounts = lock(&self.staff)
            .as_ref()
            .map(|(_, _, accounts)| accounts.clone())
            .ok_or(PortError::Unavailable)?;
        let credential_generation = accounts
            .account(account)
            .await
            .map_err(|_| PortError::Unavailable)?
            .ok_or(PortError::NotFound)?
            .credential_generation;
        let reason =
            OperatorReason::parse("preview seed").map_err(super::super::staff::staff_port_error)?;
        let token = service
            .begin_enrolment(account, reason.clone())
            .await
            .map_err(super::super::staff::staff_port_error)?;
        let caller = df_customer::staff::StaffCaller {
            account,
            session: df_types::WebSessionId::from_bytes(&[1; 16])
                .map_err(|_| PortError::Unavailable)?,
            signed_in_at_ms: self.clock.now_ms(),
            credential_generation,
        };
        let shown = service
            .reveal_enrolment(&token, caller, "preview")
            .await
            .map_err(super::super::staff::staff_port_error)?;
        let secret = df_customer::totp::TotpSecret::from_base32(&shown.base32)
            .ok_or(PortError::Unavailable)?;
        service
            .confirm_enrolment(&token, caller, &secret.code_at(self.clock.now_ms()))
            .await
            .map_err(super::super::staff::staff_port_error)?;
        service
            .grant_capabilities(account, capabilities, 30, reason)
            .await
            .map_err(super::super::staff::staff_port_error)?;
        Ok(())
    }

    /// Seeds a pending enrolment and returns its link token (the preview's new staff member).
    pub async fn seed_enrolment(&self, account: AccountId) -> PortResult<String> {
        let reason = df_customer::operator_contract::OperatorReason::parse("preview seed")
            .map_err(super::super::staff::staff_port_error)?;
        Ok(self
            .staff_service()?
            .begin_enrolment(account, reason)
            .await
            .map_err(super::super::staff::staff_port_error)?
            .text())
    }

    /// The code a seeded staff member's authenticator shows now (the preview's code helper);
    /// `None` without an authenticator.
    pub async fn preview_code(&self, account: AccountId) -> PortResult<Option<String>> {
        use df_customer::operator_ports::OperatorStore;
        use df_customer::seal::SecretSealer;
        let store = lock(&self.staff)
            .as_ref()
            .map(|(_, store, _)| store.clone())
            .ok_or(PortError::Unavailable)?;
        let Some(mfa) = store
            .staff_mfa(account)
            .await
            .map_err(super::super::staff::staff_port_error)?
        else {
            return Ok(None);
        };
        let secret = df_customer::seal::SealKeys::for_tests()
            .open(account, mfa.record.generation, &mfa.record.sealed)
            .map_err(|_| PortError::Unavailable)?;
        // A step already used (set-up or seeding just now) would be refused: give the next step's
        // code, which the one step of skew accepts now.
        let now_ms = self.clock.now_ms();
        let step_ms = df_customer::totp::TOTP_STEP_SECONDS * 1_000;
        let at_ms = if mfa.record.last_used_step == Some(df_customer::totp::step_at(now_ms)) {
            now_ms + step_ms
        } else {
            now_ms
        };
        Ok(Some(secret.code_at(at_ms)))
    }

    /// Makes `account` an operator with the given capabilities.
    pub fn set_grant(&self, account: AccountId, grant: OperatorGrant) {
        lock(&self.state).grants.insert(account, grant);
    }

    pub fn grant_all(&self, account: AccountId, has_second_factor: bool) {
        self.set_grant(
            account,
            OperatorGrant {
                capabilities: vec![
                    OperatorCapability::SupportInspect,
                    OperatorCapability::Refund,
                    OperatorCapability::GoodwillCredit,
                    OperatorCapability::DisputeResponse,
                    OperatorCapability::ProviderControl,
                    OperatorCapability::ContentReview,
                    OperatorCapability::AuditInspect,
                    OperatorCapability::EmailReveal,
                    OperatorCapability::AccountRestriction,
                    OperatorCapability::SessionTerminate,
                    OperatorCapability::ProfileReset,
                    OperatorCapability::AccountDeletion,
                    OperatorCapability::AccountRestore,
                    OperatorCapability::ActionReverse,
                    OperatorCapability::LinkResend,
                    OperatorCapability::ChildDeletion,
                    OperatorCapability::TableInspect,
                    OperatorCapability::TableControl,
                ],
                has_second_factor,
            },
        );
    }
}

impl OperatorDirectory for FakeOperators {
    async fn grant(
        &self,
        caller: df_customer::staff::StaffCaller,
    ) -> PortResult<Option<OperatorGrant>> {
        if let Some(grant) = lock(&self.state).grants.get(&caller.account).cloned() {
            return Ok(Some(grant));
        }
        let Some(service) = lock(&self.staff)
            .as_ref()
            .map(|(service, _, _)| Arc::clone(service))
        else {
            return Ok(None);
        };
        super::super::staff::session_operator_grant(&service, caller).await
    }

    async fn reveal_enrolment(
        &self,
        caller: df_customer::staff::StaffCaller,
        token: &str,
        label: &str,
    ) -> PortResult<df_account_app::wire::StaffEnrolmentView> {
        let token = super::super::staff::parse_token(token)?;
        self.staff_service()?
            .reveal_enrolment(&token, caller, label)
            .await
            .map_err(super::super::staff::staff_port_error)
            .and_then(super::super::staff::enrolment_view)
    }

    async fn confirm_enrolment(
        &self,
        caller: df_customer::staff::StaffCaller,
        token: &str,
        code: &str,
    ) -> PortResult<()> {
        let token = super::super::staff::parse_token(token)?;
        self.staff_service()?
            .confirm_enrolment(&token, caller, code)
            .await
            .map_err(super::super::staff::staff_port_error)
    }

    async fn prove_session(
        &self,
        caller: df_customer::staff::StaffCaller,
        code: &str,
    ) -> PortResult<()> {
        self.staff_service()?
            .prove_session(caller, code)
            .await
            .map(|_| ())
            .map_err(super::super::staff::staff_port_error)
    }

    async fn staff(&self) -> PortResult<df_account_app::wire::StaffView> {
        let members = self
            .staff_service()?
            .staff()
            .await
            .map_err(super::super::staff::staff_port_error)?;
        super::super::staff::staff_view(members, lock(&self.roles).as_ref())
    }

    async fn append_audit(&self, entry: AuditEntry) -> PortResult<String> {
        match self.append_audit_outcome(entry).await? {
            AuditAppendOutcome::Recorded(id) | AuditAppendOutcome::Replayed(id) => Ok(id),
        }
    }

    async fn append_audit_outcome(&self, entry: AuditEntry) -> PortResult<AuditAppendOutcome> {
        // A staff member of the staff service records through it, as hosted does.
        if let Some(service) = self.staff_for(entry.caller.account) {
            return super::super::staff::append_console_audit_outcome(&service, entry).await;
        }
        let mut state = lock(&self.state);
        let target = super::super::staff::target_text(&entry.target);
        if let Some(first) = state.audited.get(&entry.operation) {
            if first.account == entry.caller.account
                && first.action == entry.action
                && first.target == target
                && first.reason == entry.reason
            {
                return Ok(AuditAppendOutcome::Replayed(first.audit_id.clone()));
            }
            return Err(PortError::OPERATION_REUSED);
        }
        let audit_id = format!("audit-{}", state.audit.len() + 1);
        state.audit.insert(
            0,
            AuditRow {
                audit_id: audit_id.clone(),
                at_ms: self.clock.now_ms(),
                operator: entry.operator_label,
                action: entry.action,
                target: target.clone(),
                reason: entry.reason.clone(),
                reversible: false,
                reverses: None,
            },
        );
        state.audited.insert(
            entry.operation,
            RecordedAudit {
                account: entry.caller.account,
                action: entry.action,
                target,
                reason: entry.reason,
                audit_id: audit_id.clone(),
            },
        );
        Ok(AuditAppendOutcome::Recorded(audit_id))
    }

    async fn audit(&self) -> PortResult<Vec<AuditRow>> {
        let mut rows = lock(&self.state).audit.clone();
        let service = lock(&self.staff)
            .as_ref()
            .map(|(service, _, _)| Arc::clone(service));
        if let Some(service) = service {
            rows.extend(super::super::staff::console_audit_rows(&service).await?);
            rows.sort_by_key(|row| std::cmp::Reverse(row.at_ms));
        }
        Ok(rows)
    }

    async fn begin_action(
        &self,
        caller: df_customer::staff::StaffCaller,
        request: df_customer::staff_actions::StaffActionRequest,
        code: Option<&str>,
    ) -> PortResult<crate::app_api::ports::ActionAdmission> {
        // A test grant has no authenticator to check a code against: unavailable, never a pass.
        let service = self
            .staff_for(caller.account)
            .ok_or(PortError::Unavailable)?;
        super::super::staff::begin_staff_action(&service, caller, request, code).await
    }

    async fn finish_action(
        &self,
        ticket: df_customer::staff_actions::ActionTicket,
        outcome: df_customer::operator_contract::OperatorAuditOutcome,
    ) -> PortResult<String> {
        let service = self.staff_service()?;
        super::super::staff::finish_staff_action(&service, ticket, outcome).await
    }

    async fn reason(&self, operation: OperationId) -> PortResult<Option<String>> {
        let service = self.staff_service()?;
        super::super::staff::kept_reason(&service, operation).await
    }

    async fn audit_entry(
        &self,
        id: df_customer::operator_contract::OperatorAuditId,
    ) -> PortResult<
        Option<(
            df_customer::operator_contract::OperatorAuditRecord,
            Option<OperationId>,
        )>,
    > {
        let service = self.staff_service()?;
        super::super::staff::audit_entry_of(&service, id).await
    }
}

const REVIEW_WINDOW_MS: u64 = 3 * 24 * 60 * 60 * 1000;

#[derive(Default)]
struct ReviewState {
    items: Vec<ReviewItem>,
    receipts: Receipts<ActionOutcome>,
    decided: Vec<(String, ReviewDecision)>,
}

pub struct FakeReview {
    clock: Arc<dyn Clock>,
    state: Mutex<ReviewState>,
}

impl FakeReview {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            state: Mutex::new(ReviewState::default()),
        }
    }

    /// Queues an uploaded portrait for review; its deadline is three days after submission.
    pub fn seed_item(&self, item_id: &str, campaign_name: &str, flag: ReviewFlag) {
        let submitted_at_ms = self.clock.now_ms();
        lock(&self.state).items.push(ReviewItem {
            item_id: item_id.to_owned(),
            kind: ReviewKind::UploadedPortrait,
            campaign_name: campaign_name.to_owned(),
            submitted_at_ms,
            review_deadline_ms: submitted_at_ms + REVIEW_WINDOW_MS,
            flag,
        });
    }

    /// The decisions taken so far, oldest first.
    pub fn decisions(&self) -> Vec<(String, ReviewDecision)> {
        lock(&self.state).decided.clone()
    }
}

impl ReviewQueue for FakeReview {
    async fn pending(&self) -> PortResult<Vec<ReviewItem>> {
        Ok(lock(&self.state).items.clone())
    }

    async fn decide(
        &self,
        act: OperatorAct,
        item_id: &str,
        decision: ReviewDecision,
    ) -> PortResult<ActionOutcome> {
        let mut state = lock(&self.state);
        if let Some(first) = state.receipts.replay(act.operator, act.operation) {
            return Ok(first);
        }
        let position = state
            .items
            .iter()
            .position(|item| item.item_id == item_id)
            .ok_or(PortError::NotFound)?;
        state.items.remove(position);
        state.decided.push((item_id.to_owned(), decision));
        state
            .receipts
            .record(act.operator, act.operation, ActionOutcome::Done);
        Ok(ActionOutcome::Done)
    }
}
