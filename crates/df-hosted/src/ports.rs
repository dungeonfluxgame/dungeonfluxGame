//! Native account API adapters; missing owner contracts refuse without changing state.

use df_account_app::wire::{
    ActionOutcome, ReviewDecision, ReviewItem, TableAction, TableDetailView, TableHealth,
    TableListView,
};
use df_portal::app_api::ports::{
    OperatorAct, OperatorTables, PortError, PortResult, Ports, ReviewQueue,
};
use df_types::SessionId;

pub(crate) struct Refusing;

// TODO(O2): the review owner must export its PG queue projection.
impl ReviewQueue for Refusing {
    async fn pending(&self) -> PortResult<Vec<ReviewItem>> {
        unavailable("O2")
    }

    async fn decide(
        &self,
        _act: OperatorAct,
        _item_id: &str,
        _decision: ReviewDecision,
    ) -> PortResult<ActionOutcome> {
        unavailable("O2")
    }
}

// Hosted live-tables adapter answers Unavailable until A1 opens the placement directory
// (`planning/live-tables.md` sections 2.6 and 3).
impl OperatorTables for Refusing {
    async fn list(
        &self,
        _health: Option<TableHealth>,
        _query: Option<&str>,
    ) -> PortResult<TableListView> {
        unavailable("A1")
    }

    async fn detail(&self, _session: SessionId) -> PortResult<TableDetailView> {
        unavailable("A1")
    }

    async fn act(
        &self,
        _act: OperatorAct,
        _session: SessionId,
        _action: TableAction,
    ) -> PortResult<ActionOutcome> {
        unavailable("A1")
    }
}

pub(crate) struct HostedPorts {
    pub(crate) finance: crate::finance::Finance,
    pub(crate) campaigns: std::sync::Arc<crate::campaigns::Campaigns>,
    pub(crate) placement: crate::table_placement_stub::HostedPlacement,
    pub(crate) checkout: crate::checkout::Checkout,
    pub(crate) assets: crate::account_records::Assets,
    pub(crate) extras: crate::account_records::Extras,
    pub(crate) operators: crate::operators::HostedOperators,
    pub(crate) unavailable: Refusing,
}
impl Ports for HostedPorts {
    type Finance = crate::finance::Finance;
    type Checkout = crate::checkout::Checkout;
    type Campaigns = crate::campaigns::Campaigns;
    type Operators = crate::operators::HostedOperators;
    type Review = Refusing;
    type Assets = crate::account_records::Assets;
    type Extras = crate::account_records::Extras;
    type Placement = crate::table_placement_stub::HostedPlacement;
    type OperatorTables = Refusing;
    fn finance(&self) -> &Self::Finance {
        &self.finance
    }
    fn checkout(&self) -> &Self::Checkout {
        &self.checkout
    }
    fn campaigns(&self) -> &Self::Campaigns {
        &self.campaigns
    }
    fn operators(&self) -> &Self::Operators {
        &self.operators
    }
    fn review(&self) -> &Self::Review {
        &self.unavailable
    }
    fn assets(&self) -> &Self::Assets {
        &self.assets
    }
    fn extras(&self) -> &Self::Extras {
        &self.extras
    }
    fn placement(&self) -> &Self::Placement {
        &self.placement
    }
    fn operator_tables(&self) -> &Self::OperatorTables {
        &self.unavailable
    }
}

pub(super) fn unavailable<T>(owner: &'static str) -> PortResult<T> {
    df_observe::record_audit_line(
        "hosted.owner_port_unavailable",
        format!("HOSTED owner_port_unavailable owner={owner}"),
    );
    Err(PortError::Unavailable)
}
