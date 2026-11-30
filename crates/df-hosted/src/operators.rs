//! The hosted operator directory over `df_customer::OperatorService` and the account store's
//! operator tables (`PostgresOperatorStore`): staff two-step and grants per
//! `planning/staff-access.md`. What a sign-in session may do comes from its live second step's
//! grant (`df_portal::app_api::staff::session_operator_grant`); before the second step the
//! account's single current grant is reported with `has_second_factor: false`, so the console
//! asks for the code and refuses every operator route. Without seal keys
//! (`DF_PORTAL_OPERATOR_SEAL_KEYS`) staff steps answer unavailable. Audit and session revocation
//! stay with their owner (B) and refuse.

use std::sync::Arc;

use df_account_app::wire::{ActionOutcome, AuditRow, StaffEnrolmentView, StaffView};
use df_customer::SystemClock;
use df_customer::staff::StaffCaller;
use df_persistence::account_store::PostgresAccountStore;
use df_persistence::operator_store::PostgresOperatorStore;
use df_portal::app_api::ports::{
    AuditEntry, OperatorAct, OperatorDirectory, OperatorGrant, PortResult,
};
use df_portal::app_api::staff::{
    enrolment_view, parse_token, session_operator_grant, staff_port_error, staff_view,
};
use df_types::AccountId;

#[derive(Clone)]
pub(crate) struct HostedOperators {
    service: Arc<df_customer::OperatorService<PostgresAccountStore, PostgresOperatorStore>>,
}

impl HostedOperators {
    pub(crate) fn new(
        accounts: PostgresAccountStore,
        store: PostgresOperatorStore,
        seal_keys: Option<Arc<df_customer::seal::SealKeys>>,
    ) -> Self {
        let service = df_customer::OperatorService::new(accounts, store, Arc::new(SystemClock));
        let service = match seal_keys {
            Some(keys) => service.with_sealer(keys),
            None => service,
        };
        Self {
            service: Arc::new(service),
        }
    }

    /// The staff service, for the server command (`df-portal-hosted staff ...`).
    pub(crate) fn service(
        &self,
    ) -> &df_customer::OperatorService<PostgresAccountStore, PostgresOperatorStore> {
        &self.service
    }
}

impl OperatorDirectory for HostedOperators {
    async fn grant(&self, caller: StaffCaller) -> PortResult<Option<OperatorGrant>> {
        session_operator_grant(&self.service, caller).await
    }

    async fn reveal_enrolment(
        &self,
        caller: StaffCaller,
        token: &str,
        label: &str,
    ) -> PortResult<StaffEnrolmentView> {
        let token = parse_token(token)?;
        self.service
            .reveal_enrolment(&token, caller, label)
            .await
            .map_err(staff_port_error)
            .and_then(enrolment_view)
    }

    async fn confirm_enrolment(
        &self,
        caller: StaffCaller,
        token: &str,
        code: &str,
    ) -> PortResult<()> {
        let token = parse_token(token)?;
        self.service
            .confirm_enrolment(&token, caller, code)
            .await
            .map_err(staff_port_error)
    }

    async fn prove_session(&self, caller: StaffCaller, code: &str) -> PortResult<()> {
        self.service
            .prove_session(caller, code)
            .await
            .map(|_| ())
            .map_err(staff_port_error)
    }

    async fn staff(&self) -> PortResult<StaffView> {
        self.service
            .staff()
            .await
            .map(staff_view)
            .map_err(staff_port_error)
    }

    async fn append_audit(&self, _entry: AuditEntry) -> PortResult<String> {
        crate::ports::unavailable("B")
    }

    async fn audit(&self) -> PortResult<Vec<AuditRow>> {
        crate::ports::unavailable("B")
    }

    async fn revoke_account_session(
        &self,
        _act: OperatorAct,
        _account: AccountId,
        _session_id: &str,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("B")
    }
}
