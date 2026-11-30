//! The hosted operator directory: what an account may do in the operator console comes from its
//! current grants in the account store (`accounts.operator_grant`, through
//! `PostgresOperatorStore`). A grant is current only for an active, verified account whose MFA
//! enrolment is active and of the grant's generation, unexpired and unrevoked. Only global grants
//! count: the console reads every account.
//!
//! An enrolment is not a sign-in's second factor. The console requires a second-factor proof for
//! the session (`accounts.operator_session_proof`), and nothing verifies or records one yet, so
//! every grant answers `has_second_factor: false` and the console refuses every operator route,
//! the review list included, until per-session MFA exists. Audit and session
//! revocation stay with their owner (B) and refuse.

use df_account_app::wire::{ActionOutcome, AuditRow, OperatorCapability as ConsoleCapability};
use df_customer::OperatorStore;
use df_customer::operator_contract::{OperatorCapability, OperatorPageSize, OperatorScope};
use df_persistence::operator_store::PostgresOperatorStore;
use df_portal::app_api::ports::{
    AuditEntry, OperatorAct, OperatorDirectory, OperatorGrant, PortError, PortResult,
};
use df_types::AccountId;

/// The console capability a store capability grants, when the console has one.
fn console_capability(capability: OperatorCapability) -> Option<ConsoleCapability> {
    match capability {
        OperatorCapability::SupportInspect => Some(ConsoleCapability::SupportInspect),
        OperatorCapability::Refund => Some(ConsoleCapability::Refund),
        OperatorCapability::GoodwillCredit => Some(ConsoleCapability::GoodwillCredit),
        OperatorCapability::ContentReview => Some(ConsoleCapability::ContentReview),
        OperatorCapability::EmailReveal
        | OperatorCapability::AccountRestriction
        | OperatorCapability::SessionInspect
        | OperatorCapability::SessionTerminate
        | OperatorCapability::SupportTriage
        | OperatorCapability::SupportContent
        | OperatorCapability::AuditInspect => None,
    }
}

#[derive(Clone)]
pub(crate) struct HostedOperators {
    store: PostgresOperatorStore,
}

impl HostedOperators {
    pub(crate) fn new(store: PostgresOperatorStore) -> Self {
        Self { store }
    }
}

fn now_ms() -> PortResult<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .ok_or(PortError::Unavailable)
}

impl OperatorDirectory for HostedOperators {
    async fn grant(&self, account: AccountId) -> PortResult<Option<OperatorGrant>> {
        let now = now_ms()?;
        let page = OperatorPageSize::new(100).map_err(|_| PortError::Unavailable)?;
        let grants = self
            .store
            .grants(account, None, page)
            .await
            .map_err(|_| PortError::Unavailable)?;
        let mut capabilities = Vec::new();
        for grant in grants {
            let Some(current) = self
                .store
                .current_grant(grant.id, now)
                .await
                .map_err(|_| PortError::Unavailable)?
            else {
                continue;
            };
            if current.account != account || current.scope != OperatorScope::Global {
                continue;
            }
            for capability in current.capabilities.as_slice() {
                if let Some(console) = console_capability(*capability)
                    && !capabilities.contains(&console)
                {
                    capabilities.push(console);
                }
            }
        }
        // No session-proof verifier exists yet: never a second factor from enrolment alone.
        Ok((!capabilities.is_empty()).then_some(OperatorGrant {
            capabilities,
            has_second_factor: false,
        }))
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
