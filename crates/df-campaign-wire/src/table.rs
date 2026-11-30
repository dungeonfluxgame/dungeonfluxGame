//! What a session's table is doing, as every crate sees it: the placement view, the start view,
//! the one mapping from a placement's own state to the view (`project`) and the one policy that
//! decides which action a person may be offered (`offer`). The portal builds its button from
//! `offer`, and every placement port implementation calls it again at commit to admit a new
//! action, so the button and the admission cannot disagree
//! (`planning/placement-slices/P0-session-page.md` sections 2 and 3).
//!
//! Only fieldless enums have `ALL`, `key` and `from_key`; each key equals its serde name.

use serde::{Deserialize, Serialize};

/// Declares a fieldless enum whose serde name, `key` and `from_key` are one literal per variant.
macro_rules! keyed_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $($(#[$variant_meta:meta])* $variant:ident => $key:literal),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
        pub enum $name {
            $($(#[$variant_meta])* #[serde(rename = $key)] $variant),+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The serde name.
            pub const fn key(self) -> &'static str {
                match self {
                    $(Self::$variant => $key),+
                }
            }

            /// The variant whose serde name is `key`.
            pub fn from_key(key: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|value| value.key() == key)
            }
        }
    };
}

keyed_enum! {
    /// The step of a start the placement is in.
    StartStage {
        Placing => "placing",
        Booting => "booting",
        OpeningLobby => "opening_lobby",
        PublishingRoute => "publishing_route",
    }
}

keyed_enum! {
    /// Why a table is over.
    StopReason {
        Ended => "ended",
        Abandoned => "abandoned",
        Crashed => "crashed",
        Superseded => "superseded",
    }
}

keyed_enum! {
    /// What a customer is told when a table did not start. A closed list: a placement cause
    /// maps to one of these (`project`), never to its own text.
    PlacementFailureKey {
        Capacity => "capacity",
        NotFunded => "not_funded",
        ProviderKeyMissing => "provider_key_missing",
        ReleaseProblem => "release_problem",
        StoreFault => "store_fault",
        StoreUnavailable => "store_unavailable",
        Unavailable => "unavailable",
    }
}

keyed_enum! {
    /// Why the story could not start yet (the `Refused` start view).
    StartReasonKey {
        NoAdventure => "no_adventure",
        PackInvalid => "pack_invalid",
        HeroNotReady => "hero_not_ready",
        OpeningNotReady => "opening_not_ready",
        ProviderUnavailable => "provider_unavailable",
        StoreUnavailable => "store_unavailable",
        PreparedStale => "prepared_stale",
        AuthorityChanged => "authority_changed",
        NotFunded => "not_funded",
        FundingBusy => "funding_busy",
        TableClosing => "table_closing",
        PartyChanged => "party_changed",
    }
}

keyed_enum! {
    /// A change a manager can ask of the table.
    PlacementAction {
        OpenTable => "open_table",
        RestartTable => "restart_table",
    }
}

keyed_enum! {
    /// How a placement queue ended without a table.
    QueueEnd {
        Capacity => "capacity",
        NotFunded => "not_funded",
        Cancelled => "cancelled",
    }
}

keyed_enum! {
    /// The closed list of placement causes (`planning/hosted-placement.md` 2.4). Later slices
    /// only add variants.
    PlacementCause {
        CapacityFull => "capacity_full",
        Cancelled => "cancelled",
        ProgramMissing => "program_missing",
        NotProduction => "not_production",
        SpawnFailed => "spawn_failed",
        SeedFailed => "seed_failed",
        DescriptorRejected => "descriptor_rejected",
        ProviderKeyMissing => "provider_key_missing",
        NoEngine => "no_engine",
        NoAdventure => "no_adventure",
        PackInvalid => "pack_invalid",
        StoreFault => "store_fault",
        FenceLost => "fence_lost",
        StoreLocked => "store_locked",
        BindFailed => "bind_failed",
        StoreUnavailable => "store_unavailable",
        StartDeadline => "start_deadline",
        ExitedEarly => "exited_early",
        RouteUnconfirmed => "route_unconfirmed",
        QueryFailed => "query_failed",
        Unknown => "unknown",
    }
}

keyed_enum! {
    /// Whether the host's credit lets the table open (`offer`).
    FundingState {
        Ready => "ready",
        ConsentNeeded => "consent_needed",
        Insufficient => "insufficient",
    }
}

keyed_enum! {
    /// Why an action is not offered. The first that applies, in this order, is the one given.
    PolicyDenial {
        NotManager => "not_manager",
        IntentOpen => "intent_open",
        Funding => "funding",
        NotOpenable => "not_openable",
    }
}

keyed_enum! {
    /// The state of a `PlacementView` without its fields.
    PlacementKind {
        NotOpened => "not_opened",
        Queued => "queued",
        Starting => "starting",
        Ready => "ready",
        Unresponsive => "unresponsive",
        Failed => "failed",
        Asleep => "asleep",
        Stopped => "stopped",
    }
}

keyed_enum! {
    /// The state of a `StartView` without its fields.
    StartKind {
        NotRequested => "not_requested",
        Preparing => "preparing",
        Refused => "refused",
        Granted => "granted",
        Starting => "starting",
        Active => "active",
    }
}

keyed_enum! {
    /// The state of a `PlacementInput` without its fields.
    InputKind {
        Idle => "idle",
        Queued => "queued",
        Queue => "queue",
        Stage => "stage",
        Cause => "cause",
        Ready => "ready",
        Unresponsive => "unresponsive",
        Asleep => "asleep",
        Stopped => "stopped",
    }
}

/// What the table is doing, as a customer sees it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PlacementView {
    NotOpened,
    Queued {
        position: u32,
    },
    Starting {
        stage: StartStage,
        since_ms: u64,
    },
    Ready,
    Unresponsive {
        since_ms: u64,
    },
    Failed {
        cause: PlacementFailureKey,
        can_retry: bool,
    },
    Asleep {
        since_ms: u64,
    },
    Stopped {
        reason: StopReason,
    },
}

impl PlacementView {
    /// The state of this view without its fields.
    pub const fn kind(&self) -> PlacementKind {
        match self {
            Self::NotOpened => PlacementKind::NotOpened,
            Self::Queued { .. } => PlacementKind::Queued,
            Self::Starting { .. } => PlacementKind::Starting,
            Self::Ready => PlacementKind::Ready,
            Self::Unresponsive { .. } => PlacementKind::Unresponsive,
            Self::Failed { .. } => PlacementKind::Failed,
            Self::Asleep { .. } => PlacementKind::Asleep,
            Self::Stopped { .. } => PlacementKind::Stopped,
        }
    }

    /// Whether the table has links a person can use (the TV and the phones).
    pub const fn has_links(&self) -> bool {
        matches!(self, Self::Ready | Self::Unresponsive { .. })
    }

    /// Whether nothing will ever change again: the page stops asking.
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Stopped {
                reason: StopReason::Ended | StopReason::Abandoned | StopReason::Superseded
            }
        )
    }
}

/// How far the story's start has got, once the table is ready.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StartView {
    NotRequested,
    Preparing,
    Refused { reasons: Vec<StartReasonKey> },
    Granted,
    Starting,
    Active,
}

impl StartView {
    /// The state of this view without its fields.
    pub const fn kind(&self) -> StartKind {
        match self {
            Self::NotRequested => StartKind::NotRequested,
            Self::Preparing => StartKind::Preparing,
            Self::Refused { .. } => StartKind::Refused,
            Self::Granted => StartKind::Granted,
            Self::Starting => StartKind::Starting,
            Self::Active => StartKind::Active,
        }
    }
}

/// What a placement itself knows, before it is made a customer view (`project`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PlacementInput {
    /// No placement has been asked for.
    Idle,
    Queued {
        position: u32,
    },
    Queue {
        end: QueueEnd,
    },
    Stage {
        stage: StartStage,
        since_ms: u64,
    },
    /// A placement that ended with `cause`; `waited_ms` of `wait_limit_ms` have passed (only
    /// the causes whose outcome is not yet known wait).
    Cause {
        cause: PlacementCause,
        since_ms: u64,
        waited_ms: u64,
        wait_limit_ms: u64,
    },
    Ready,
    Unresponsive {
        since_ms: u64,
    },
    Asleep {
        since_ms: u64,
    },
    Stopped {
        reason: StopReason,
    },
}

impl PlacementInput {
    /// The state of this input without its fields.
    pub const fn kind(&self) -> InputKind {
        match self {
            Self::Idle => InputKind::Idle,
            Self::Queued { .. } => InputKind::Queued,
            Self::Queue { .. } => InputKind::Queue,
            Self::Stage { .. } => InputKind::Stage,
            Self::Cause { .. } => InputKind::Cause,
            Self::Ready => InputKind::Ready,
            Self::Unresponsive { .. } => InputKind::Unresponsive,
            Self::Asleep { .. } => InputKind::Asleep,
            Self::Stopped { .. } => InputKind::Stopped,
        }
    }
}

const fn failed(cause: PlacementFailureKey, can_retry: bool) -> PlacementView {
    PlacementView::Failed { cause, can_retry }
}

/// The one mapping from a placement's state to the customer view; total over every variant.
pub fn project(input: &PlacementInput) -> PlacementView {
    match *input {
        PlacementInput::Idle => PlacementView::NotOpened,
        PlacementInput::Queued { position } => PlacementView::Queued { position },
        PlacementInput::Queue { end } => match end {
            QueueEnd::Capacity => failed(PlacementFailureKey::Capacity, true),
            QueueEnd::NotFunded => failed(PlacementFailureKey::NotFunded, true),
            QueueEnd::Cancelled => PlacementView::NotOpened,
        },
        PlacementInput::Stage { stage, since_ms } => PlacementView::Starting { stage, since_ms },
        PlacementInput::Cause {
            cause,
            since_ms,
            waited_ms,
            wait_limit_ms,
        } => match cause {
            PlacementCause::CapacityFull => failed(PlacementFailureKey::Capacity, true),
            PlacementCause::Cancelled => PlacementView::NotOpened,
            PlacementCause::ProviderKeyMissing => {
                failed(PlacementFailureKey::ProviderKeyMissing, true)
            }
            PlacementCause::NoAdventure | PlacementCause::PackInvalid => {
                failed(PlacementFailureKey::ReleaseProblem, false)
            }
            PlacementCause::StoreFault | PlacementCause::FenceLost => {
                failed(PlacementFailureKey::StoreFault, false)
            }
            PlacementCause::StoreLocked | PlacementCause::StoreUnavailable => {
                failed(PlacementFailureKey::StoreUnavailable, true)
            }
            PlacementCause::QueryFailed | PlacementCause::Unknown => {
                if waited_ms >= wait_limit_ms {
                    failed(PlacementFailureKey::Unavailable, true)
                } else {
                    PlacementView::Starting {
                        stage: StartStage::Booting,
                        since_ms,
                    }
                }
            }
            PlacementCause::ProgramMissing
            | PlacementCause::NotProduction
            | PlacementCause::SpawnFailed
            | PlacementCause::SeedFailed
            | PlacementCause::DescriptorRejected
            | PlacementCause::NoEngine
            | PlacementCause::BindFailed
            | PlacementCause::StartDeadline
            | PlacementCause::ExitedEarly
            | PlacementCause::RouteUnconfirmed => failed(PlacementFailureKey::Unavailable, true),
        },
        PlacementInput::Ready => PlacementView::Ready,
        PlacementInput::Unresponsive { since_ms } => PlacementView::Unresponsive { since_ms },
        PlacementInput::Asleep { since_ms } => PlacementView::Asleep { since_ms },
        PlacementInput::Stopped { reason } => PlacementView::Stopped { reason },
    }
}

/// What the policy needs to decide an offer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfferInput<'a> {
    /// The table as it will be shown (after an ended phase or a link failure replaced it).
    pub table: &'a PlacementView,
    /// Current authority (the delegated start-or-pause rule for a co-host).
    pub can_manage: bool,
    /// Whether the host's funding can open the table now (read with the table); it gates
    /// `OpenTable` only while `phase_needs_funding`.
    pub funding: FundingState,
    /// Another change to this table is in progress.
    pub change_in_progress: bool,
    /// The session is in the lobby or preparing: opening it needs the lobby reservation, so
    /// `OpenTable` is withheld unless `funding` is `Ready`. A wake of an active session and every
    /// restart are not funding-gated.
    pub phase_needs_funding: bool,
    /// Whether this deployment can place a table at all. One that cannot answers `NotOpenable`
    /// instead of offering a button that cannot work.
    pub placement_available: bool,
}

/// The action offered and, when none is, the first reason why.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Offer {
    pub action: Option<PlacementAction>,
    pub denial: Option<PolicyDenial>,
}

/// The action the table's state calls for, before any authority or funding check.
const fn wanted_action(table: &PlacementView) -> Option<PlacementAction> {
    match table {
        PlacementView::NotOpened | PlacementView::Asleep { .. } => Some(PlacementAction::OpenTable),
        PlacementView::Failed {
            cause: PlacementFailureKey::StoreFault,
            ..
        }
        | PlacementView::Unresponsive { .. }
        | PlacementView::Stopped {
            reason: StopReason::Crashed,
        } => Some(PlacementAction::RestartTable),
        PlacementView::Failed {
            can_retry: true, ..
        } => Some(PlacementAction::OpenTable),
        PlacementView::Failed { .. }
        | PlacementView::Queued { .. }
        | PlacementView::Starting { .. }
        | PlacementView::Ready
        | PlacementView::Stopped { .. } => None,
    }
}

/// The one policy. Denial precedence: `NotManager`, `IntentOpen`, `Funding`, `NotOpenable`.
pub fn offer(input: &OfferInput<'_>) -> Offer {
    let wanted = wanted_action(input.table);
    let denial = if !input.can_manage {
        Some(PolicyDenial::NotManager)
    } else if input.change_in_progress {
        Some(PolicyDenial::IntentOpen)
    } else if wanted == Some(PlacementAction::OpenTable)
        && input.phase_needs_funding
        && input.funding != FundingState::Ready
    {
        Some(PolicyDenial::Funding)
    } else if wanted.is_none() || !input.placement_available {
        Some(PolicyDenial::NotOpenable)
    } else {
        None
    };
    Offer {
        action: if denial.is_some() { None } else { wanted },
        denial,
    }
}
