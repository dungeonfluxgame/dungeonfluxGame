//! The hosted operator directory over `df_customer::OperatorService` and the account store's
//! operator tables (`PostgresOperatorStore`): staff two-step and grants per
//! `planning/staff-access.md`. What a sign-in session may do comes from its live second step's
//! grant (`df_portal::app_api::staff::session_operator_grant`); before the second step the
//! account's single current grant is reported with `has_second_factor: false`, so the console
//! asks for the code and refuses every operator route. Without seal keys
//! (`DF_PORTAL_OPERATOR_SEAL_KEYS`) staff steps answer unavailable. The console's audit log and
//! staff actions (`planning/admin-controls.md`) run on the same service and tables.

use std::sync::Arc;

use df_account_app::wire::{AuditRow, StaffEnrolmentView, StaffView};
use df_customer::SystemClock;
use df_customer::operator_contract::{OperatorAuditOutcome, StaffRoles};
use df_customer::staff::StaffCaller;
use df_customer::staff_actions::{ActionTicket, StaffActionRequest};
use df_persistence::account_store::PostgresAccountStore;
use df_persistence::operator_store::PostgresOperatorStore;
use df_portal::app_api::ports::{
    ActionAdmission, AuditAppendOutcome, AuditEntry, OperatorDirectory, OperatorGrant, PortResult,
};
use df_portal::app_api::staff::{
    append_console_audit, append_console_audit_outcome, audit_entry_of, begin_staff_action,
    console_audit_rows, enrolment_view, finish_staff_action, kept_reason, parse_token,
    session_operator_grant, staff_port_error, staff_view,
};
use df_types::OperationId;

#[derive(Clone)]
pub(crate) struct HostedOperators {
    service: Arc<df_customer::OperatorService<PostgresAccountStore, PostgresOperatorStore>>,
    /// The roles file; `None` while it is missing or broken (staff features off).
    roles: Option<Arc<StaffRoles>>,
}

/// Reads the roles file; a missing or broken file is logged and turns staff features off
/// (`planning/admin-controls.md` section 1). Customers are unaffected.
pub(crate) fn load_staff_roles(path: &std::path::Path) -> Option<Arc<StaffRoles>> {
    let loaded = std::fs::read_to_string(path)
        .map_err(|_| None)
        .and_then(|text| StaffRoles::parse(&text).map_err(Some));
    match loaded {
        Ok(roles) => Some(Arc::new(roles)),
        Err(error) => {
            df_observe::record_audit_line(
                "staff.roles_unavailable",
                format!(
                    "STAFF roles_unavailable reason={}",
                    error.map_or_else(|| "unreadable".to_owned(), |error| format!("{error:?}"))
                ),
            );
            None
        }
    }
}

impl HostedOperators {
    pub(crate) fn new(
        accounts: PostgresAccountStore,
        store: PostgresOperatorStore,
        seal_keys: Option<Arc<df_customer::seal::SealKeys>>,
        roles: Option<Arc<StaffRoles>>,
    ) -> Self {
        let service = df_customer::OperatorService::new(accounts, store, Arc::new(SystemClock));
        let service = match seal_keys {
            Some(keys) => service.with_sealer(keys),
            None => service,
        };
        Self {
            service: Arc::new(service),
            roles,
        }
    }

    /// The roles file, for the server command; `None` while it is unavailable.
    pub(crate) fn roles(&self) -> Option<&StaffRoles> {
        self.roles.as_deref()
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
        let members = self.service.staff().await.map_err(staff_port_error)?;
        staff_view(members, self.roles.as_deref())
    }

    async fn append_audit(&self, entry: AuditEntry) -> PortResult<String> {
        append_console_audit(&self.service, entry).await
    }

    async fn append_audit_outcome(&self, entry: AuditEntry) -> PortResult<AuditAppendOutcome> {
        append_console_audit_outcome(&self.service, entry).await
    }

    async fn audit(&self) -> PortResult<Vec<AuditRow>> {
        console_audit_rows(&self.service).await
    }

    async fn begin_action(
        &self,
        caller: StaffCaller,
        request: StaffActionRequest,
        code: Option<&str>,
    ) -> PortResult<ActionAdmission> {
        begin_staff_action(&self.service, caller, request, code).await
    }

    async fn finish_action(
        &self,
        ticket: ActionTicket,
        outcome: OperatorAuditOutcome,
    ) -> PortResult<String> {
        finish_staff_action(&self.service, ticket, outcome).await
    }

    async fn reason(&self, operation: OperationId) -> PortResult<Option<String>> {
        kept_reason(&self.service, operation).await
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
        audit_entry_of(&self.service, id).await
    }
}
