//! `GET /control/status` and the host's typed start exits (`planning/hosted-placement.md` 2.2,
//! 2.4). The host writes a [`StatusReport`]; the portal reads it and accepts `ready` only when the
//! ids equal what it placed, `revision` and the digests equal `release.json`, the engine is
//! started and `run` matches the descriptor's `session_phase`.

use std::fmt;

use serde::{Deserialize, Serialize};

use df_types::{CampaignId, SessionId};

use super::descriptor::SessionPhase;
use super::{PlacementId, SecretText, WireId};

/// Why a host did not start or stopped starting (2.4). The process exit code is [`Self::code`];
/// once the listener exists the same value rides in `StatusReport::fault`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartExit {
    /// The stdin frame was missing, over its bound, malformed or disagreed with the arguments.
    DescriptorRejected,
    /// A provider the descriptor selects has no key in it.
    ProviderKeyMissing,
    /// The engine is not installed.
    NoEngine,
    /// Another process holds the campaign store.
    StoreLocked,
    /// The listener address could not be bound.
    BindFailed,
    /// The store is damaged or inconsistent.
    StoreFault,
    /// The owner fence was lost.
    FenceLost,
    /// The pinned adventure is not in the catalog.
    NoAdventure,
    /// The adventure's packs did not validate.
    PackInvalid,
    /// The store could not be reached.
    StoreUnavailable,
    /// The machine cannot keep provider keys out of storage (swap, crash dumps): the custody start
    /// check refused it before the frame was read. Added after T0's first ten (H1, 74).
    CustodyRefused,
}

impl StartExit {
    /// Every exit.
    pub const ALL: [Self; 11] = [
        Self::DescriptorRejected,
        Self::ProviderKeyMissing,
        Self::NoEngine,
        Self::StoreLocked,
        Self::BindFailed,
        Self::StoreFault,
        Self::FenceLost,
        Self::NoAdventure,
        Self::PackInvalid,
        Self::StoreUnavailable,
        Self::CustodyRefused,
    ];

    /// The process exit code, 64 to 74 (the `sysexits` range the supervisor reads).
    pub fn code(self) -> u8 {
        match self {
            Self::DescriptorRejected => 64,
            Self::ProviderKeyMissing => 65,
            Self::NoEngine => 66,
            Self::StoreLocked => 67,
            Self::BindFailed => 68,
            Self::StoreFault => 69,
            Self::FenceLost => 70,
            Self::NoAdventure => 71,
            Self::PackInvalid => 72,
            Self::StoreUnavailable => 73,
            Self::CustodyRefused => 74,
        }
    }

    /// The exit for a process exit code; `None` for any other code.
    pub fn from_code(code: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|exit| i32::from(exit.code()) == code)
    }

    /// The serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::DescriptorRejected => "descriptor_rejected",
            Self::ProviderKeyMissing => "provider_key_missing",
            Self::NoEngine => "no_engine",
            Self::StoreLocked => "store_locked",
            Self::BindFailed => "bind_failed",
            Self::StoreFault => "store_fault",
            Self::FenceLost => "fence_lost",
            Self::NoAdventure => "no_adventure",
            Self::PackInvalid => "pack_invalid",
            Self::StoreUnavailable => "store_unavailable",
            Self::CustodyRefused => "custody_refused",
        }
    }

    /// The exit with a serde name.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|exit| exit.key() == key)
    }
}

impl fmt::Display for StartExit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the table host stopped starting: {} (exit {})",
            self.key(),
            self.code()
        )
    }
}

/// How a run ended: by the session's own End, a Start that was aborted (the session stays open),
/// or an abandonment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndKind {
    /// The session ended.
    End,
    /// Only the Start attempt ended; the session continues.
    StartAborted,
    /// The table was abandoned.
    Abandoned,
}

/// Why a run ended (the first recorded cause wins, 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndCause {
    /// The story finished.
    Completed,
    /// A manager ended it.
    ManagerEnded,
    /// Nobody came or everyone left.
    Abandoned,
    /// The platform drained the table.
    Drained,
    /// A fault stopped it.
    Faulted,
}

/// A reason a live run is paused (`in-host-runner.md` A7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseCause {
    /// The host paused.
    Host,
    /// The display link was lost for 30 seconds.
    TvLost,
    /// Every phone is away.
    AllAway,
    /// The portal's credit signal is `spent`.
    Credit,
    /// The store or the owner lease is unavailable.
    StoreUnavailable,
}

/// Where the host's run stands. `AwaitingClaim` is never `ready`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum RunState {
    /// Booted; the portal has not delivered the owner fence.
    AwaitingClaim {},
    /// The session-zero lobby; `open` is whether it takes joins.
    Lobby {
        /// Whether the lobby takes joins.
        open: bool,
    },
    /// A Start is being prepared.
    Preparing {},
    /// The run is live.
    Active {
        /// Why play is paused; empty when it is not.
        paused_causes: Vec<PauseCause>,
    },
    /// The run is over.
    Ended {
        /// The session that ended.
        session: WireId<SessionId>,
        /// The run generation that ended.
        run_generation: u64,
        /// How it ended.
        kind: EndKind,
        /// Why it ended.
        cause: EndCause,
    },
}

impl RunState {
    /// Whether the table is ready for the portal's `phase`. Readiness never accepts a terminal
    /// boot: a host whose head is `Ended` (any kind) reports `Ended` from boot and is not ready
    /// (`in-host-runner.md` A13), and `AwaitingClaim` is not ready either. Ended tables are
    /// reconciled with [`Self::matches_terminal`].
    pub fn is_ready_for(&self, phase: SessionPhase) -> bool {
        matches!(
            (self, phase),
            (Self::Lobby { .. }, SessionPhase::Lobby)
                | (Self::Preparing {}, SessionPhase::Preparing)
                | (Self::Active { .. }, SessionPhase::Active)
        )
    }

    /// Whether this is the end the portal is reconciling: an `Ended` head of kind `End` or
    /// `Abandoned` while the portal's phase is `Ended`. A `StartAborted` head leaves the session
    /// open and matches nothing. Never a readiness test.
    pub fn matches_terminal(&self, phase: SessionPhase) -> bool {
        matches!(
            (self, phase),
            (
                Self::Ended {
                    kind: EndKind::End | EndKind::Abandoned,
                    ..
                },
                SessionPhase::Ended
            )
        )
    }
}

/// The host's start progress (S5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartPhase {
    /// No Start has been requested.
    Idle,
    /// A Start decision is pending.
    Pending,
    /// The grant arrived; the run is starting.
    Starting,
    /// The run is active.
    Active,
}

/// The body of `GET /control/status`.
///
/// The room code is a guest admission factor: it is a [`SecretText`], so no `Debug` of the report
/// prints it, and the report has no `Clone`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusReport {
    /// The placement the host was started for.
    pub placement_id: WireId<PlacementId>,
    /// The placement generation.
    pub generation: u64,
    /// The session it serves.
    pub session: WireId<SessionId>,
    /// The campaign it serves.
    pub campaign: WireId<CampaignId>,
    /// The release revision the host runs.
    pub revision: String,
    /// The digest of the release's assets.
    pub assets_digest: String,
    /// The digest of the adventure catalog.
    pub catalog_digest: String,
    /// This process's invocation, to tell a restart from the same process.
    pub invocation_id: String,
    /// Whether the engine is started.
    pub engine: bool,
    /// The run state.
    pub run: RunState,
    /// A typed failure that happened after the listener existed.
    pub fault: Option<StartExit>,
    /// The start progress.
    pub start_phase: StartPhase,
    /// The link generation the host applies.
    pub links_generation: u64,
    /// The membership revision the host applies.
    pub members_revision: u64,
    /// The room code the host shows.
    pub room_code: Option<SecretText>,
}
