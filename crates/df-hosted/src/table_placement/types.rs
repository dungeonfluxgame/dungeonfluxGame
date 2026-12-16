//! Domain enums, requests, responses, and view structs for the hosted placement directory.

use std::time::Duration;

use df_account_app::wire_campaign::{PlacementCause, StartReasonKey};
use df_campaign::table_link::PlacementId;
use df_types::{AccountId, CampaignId, MemberId, OperationId, SessionId, TenantId};

use super::{DirectoryError, Result};

keyed! {
    /// Where a placement is in its life (`table_host_placements.state`).
    TableState {
        Placing => "placing",
        Routing => "routing",
        Ready => "ready",
        Draining => "draining",
        Releasing => "releasing",
        Released => "released",
    }
}

keyed! {
    /// What the loop wants of the process.
    DesiredProcess { Run => "run", Stop => "stop" }
}

keyed! {
    /// A durable intent, lowest priority first: `idle`, `restart`, `abandon`, `cancel`, `end`.
    Intent {
        Idle => "idle",
        Restart => "restart",
        Abandon => "abandon",
        Cancel => "cancel",
        End => "end",
    }
}

keyed! {
    /// What the host committed in `ended`.
    EndedOutcome { Idle => "idle", Restart => "restart", End => "end", Cancel => "cancel" }
}

keyed! {
    /// How a session ended; the first cause recorded wins.
    SessionEnd { End => "end", Cancel => "cancel", Abandoned => "abandoned" }
}

keyed! {
    /// Why a queue entry or an open request was refused or ended without a table.
    EnterRefusal {
        Capacity => "capacity",
        NotFunded => "not_funded",
        Cancelled => "cancelled",
        NotManager => "not_manager",
        CutoverMissing => "cutover_missing",
        LegacyOwnerLive => "legacy_owner_live",
        Erased => "erased",
        AccountBusy => "account_busy",
    }
}

keyed! {
    /// The operations of a session's funding command list, executed by commerce.
    FundingOp {
        OpenLobbyReservation => "open_lobby_reservation",
        OpenRunFunding => "open_run_funding",
        RevertRunFunding => "revert_run_funding",
        CloseSessionFunding => "close_session_funding",
    }
}

keyed! {
    /// A session's funding state as the directory knows it.
    FundingState {
        None => "none",
        Reserved => "reserved",
        Running => "running",
        Closed => "closed",
    }
}

keyed! {
    /// The state of a Start decision.
    DecisionState {
        Granting => "granting",
        Granted => "granted",
        Activated => "activated",
        Aborted => "aborted",
    }
}

keyed! {
    /// What the idle clocks say is due.
    DueKind { Idle => "idle", Abandon => "abandon", EndPending => "end_pending" }
}

keyed! {
    /// Which access a rotation changes.
    LinkKind { Link => "link", Join => "join" }
}

/// Why a placement row was released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseCause {
    /// A drained path: the owner was released cleanly.
    Clean,
    /// The owner lease lapsed; the table was stopped and will be re-placed.
    LeaseExpired,
    /// A restart that had to force-stop the host.
    RestartForced,
    /// A typed failure of 2.4.
    Failed(PlacementCause),
}

impl ReleaseCause {
    /// The key the database stores.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::LeaseExpired => "lease_expired",
            Self::RestartForced => "restart_forced",
            Self::Failed(cause) => cause.key(),
        }
    }
}

impl TryFrom<&str> for ReleaseCause {
    type Error = DirectoryError;

    fn try_from(key: &str) -> Result<Self> {
        match key {
            "clean" => Ok(Self::Clean),
            "lease_expired" => Ok(Self::LeaseExpired),
            "restart_forced" => Ok(Self::RestartForced),
            other => PlacementCause::from_key(other)
                .map(Self::Failed)
                .ok_or(DirectoryError::Unexpected),
        }
    }
}

/// The limits an entry into the queue is checked against.
#[derive(Debug, Clone, Copy)]
pub struct QueueLimits {
    /// `max_waiting_placements`.
    pub max_waiting: u32,
    /// How long a legacy owner's lease must have been expired before the hosted placement takes
    /// the campaign (`legacy_grace`).
    pub legacy_grace: Duration,
    /// The life of a lobby reservation (`lobby_reservation_ttl`).
    pub reservation_ttl: Duration,
}

/// What the queue answered an open request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// Waiting, 1 is next to be placed.
    Queued {
        /// The 1-based place in the queue.
        position: u32,
    },
    /// The table already stands (or the operation was placed earlier).
    Placed(PlacementId),
    /// No table: the request ended with this cause.
    Refused(EnterRefusal),
}

/// Where and how to place the next table of a machine.
#[derive(Debug, Clone)]
pub struct PlaceRequest {
    /// The table machine; its worker is `table-<machine>`.
    pub machine: String,
    /// `max_table_hosts`.
    pub max_slots: u32,
    /// `table_base_port`; the player port is this plus the slot.
    pub base_port: u16,
    /// `table_control_base_port`.
    pub control_base_port: u16,
    /// The new placement's id (used only when a table is placed).
    pub placement: PlacementId,
    /// SHA-256 of the placement token the placer derived.
    pub token_digest: [u8; 32],
    /// `placing_lease`.
    pub placing_lease: Duration,
    /// The pinned release name.
    pub revision: String,
    /// The key root the placement's secrets derive from.
    pub root_id: String,
    /// `placement_wait_limit`.
    pub wait_limit: Duration,
    /// The life of a lobby reservation, for a re-issue while waiting.
    pub reservation_ttl: Duration,
}

/// A table that was just placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    /// The session it serves.
    pub session: SessionId,
    /// The placement row.
    pub placement: PlacementId,
    /// The tenant of the campaign.
    pub tenant: TenantId,
    /// The campaign.
    pub campaign: CampaignId,
    /// The host account the one-table-per-account limit counts.
    pub account: AccountId,
    /// The slot on the machine.
    pub slot: u32,
    /// The player port.
    pub port: u16,
    /// The control port.
    pub control_port: u16,
    /// The session's table generation, from 1.
    pub generation: u64,
}

/// The owner fence of a claimed placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claimed {
    /// The recovery epoch of the fence.
    pub recovery_epoch: i64,
    /// The claim sequence of the fence.
    pub claim_seq: i64,
    /// The owner lease's end, milliseconds since the Unix epoch on the database clock. The host
    /// fences itself `lease_safety_margin` before it.
    pub lease_until_ms: i64,
    /// Whether this was a repeat that returned the stored fence.
    pub replayed: bool,
    /// Whether the owner must reconstruct money before paid work (`reconstructing`/`frozen`).
    pub money_needs_reconstruction: bool,
}

/// A live placement row as the loop rebuilds it after a takeover (2.0): everything needed to
/// re-issue the next request without reading a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementRecord {
    /// The placement row.
    pub placement: PlacementId,
    /// Its session.
    pub session: SessionId,
    /// The campaign's tenant.
    pub tenant: TenantId,
    /// The campaign.
    pub campaign: CampaignId,
    /// The host account.
    pub account: AccountId,
    /// The slot on the machine.
    pub slot: u32,
    /// The player port.
    pub port: u16,
    /// The control port.
    pub control_port: u16,
    /// The session's table generation.
    pub generation: u64,
    /// The pinned release name.
    pub revision: String,
    /// The key root the secrets derive from.
    pub root_id: String,
    /// The row's state.
    pub state: TableState,
    /// What the loop wants of the process.
    pub desired: DesiredProcess,
    /// The request sequence of `desired`.
    pub desired_seq: i64,
    /// The standing intent.
    pub intent: Option<Intent>,
    /// The id of the standing intent (the host's `ended` and a retry name it).
    pub intent_id: Option<OperationId>,
    /// A restart waits for the host to be gone.
    pub restart_pending: bool,
    /// The claimed owner fence `(recovery_epoch, claim_seq)`, once claimed.
    pub fence: Option<(i64, i64)>,
    /// The unit's invocation id, once observed.
    pub invocation: Option<String>,
}

/// A table whose owner lease has lapsed while its row is not released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expired {
    /// The placement row.
    pub placement: PlacementId,
    /// Its session.
    pub session: SessionId,
    /// The row's state.
    pub state: TableState,
}

/// What `begin_intent` decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentOutcome {
    /// The intent now stands (or already stood with this id).
    Applied,
    /// The intent was refused: a Start decision is live (`cancel` only).
    StartInProgress,
    /// A higher or equal intent already stands.
    LowerPriority,
    /// The row is released or unknown.
    NoLiveRow,
}

/// What `record_ended` decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndedRecord {
    /// First report of the outcome.
    Recorded,
    /// The same outcome again.
    Replayed,
    /// Another outcome stands, or the row is released.
    Refused,
}

/// What `replace` decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replacement {
    /// The session is queued again (or refused with the cause), like an open request.
    Entered(Entry),
    /// A row of the session is still not released.
    NotReleased,
    /// More unclean releases than the restart budget in the window: show `Stopped{Crashed}`.
    BudgetExhausted,
}

/// A command of a session's funding list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FundingCommand {
    /// Its place in the session's list, from 1.
    pub seq: i64,
    /// What commerce is asked to do.
    pub op: FundingOp,
    /// The Start grant it opens funding for (`OpenRunFunding` only).
    pub grant: Option<[u8; 16]>,
    /// The reservation's life (`OpenLobbyReservation` only).
    pub ttl_seconds: Option<i32>,
    /// How often an answer was recorded for it.
    pub attempts: i32,
}

/// What commerce answered for a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FundingAnswer {
    /// The operation took effect.
    Applied,
    /// The operation was refused.
    Refused,
}

/// What recording an answer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FundingRecord {
    /// Recorded as applied.
    Applied,
    /// Recorded as refused; for an open command the queue entry or the Start ended.
    Refused,
    /// A revert or close was refused: never definitive, stays pending for a retry.
    Retry,
    /// The same answer again.
    Replayed,
    /// A different answer to an already settled command.
    Conflict,
    /// A lower command is still pending; send that one first.
    OutOfOrder,
    /// No such command.
    Unknown,
}

/// A host's `start_requested`, as the portal hands it to the directory.
#[derive(Debug, Clone)]
pub struct StartRequest {
    /// The current placement of the session (its owner fence is checked).
    pub placement: PlacementId,
    /// The session.
    pub session: SessionId,
    /// The outbox entry's id: a replay of it returns the stored decision.
    pub outbox: OperationId,
    /// The digest of what the host prepared; the same outbox id with another digest is refused.
    pub prepared_digest: [u8; 32],
    /// The seated members present at the table (absent members neither block nor join).
    pub present: Vec<MemberId>,
    /// The grant to store if this makes a new decision.
    pub grant: [u8; 16],
}

/// The answer to a Start request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartAnswer {
    /// The run funding is not applied yet: ask again with the same outbox id.
    Pending {
        /// The decision's grant.
        grant: [u8; 16],
        /// The attempt number, from 1.
        attempt: i32,
    },
    /// Granted: the roster is the party that plays.
    Granted {
        /// The grant.
        grant: [u8; 16],
        /// The attempt number.
        attempt: i32,
        /// The seated members who play, sorted.
        roster: Vec<MemberId>,
    },
    /// Refused with a reason key.
    Refused(StartRefusal),
}

keyed! {
    /// Why a Start decision was aborted (a closed list in SQL).
    AbortReason {
        NotFunded => "not_funded",
        PartyChanged => "party_changed",
        TableClosing => "table_closing",
        HostAborted => "host_aborted",
        MemberLeft => "member_left",
    }
}

/// Why a Start was refused: a wire reason, or one of the two the directory adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartRefusal {
    /// A reason the page shows.
    Reason(StartReasonKey),
    /// The session is not in the lobby.
    NotLobby,
    /// Another Start decision is live.
    StartInProgress,
    /// The decision was aborted for a reason the page has no key for (`host_aborted`,
    /// `member_left`).
    Aborted(AbortReason),
}

impl TryFrom<&str> for StartRefusal {
    type Error = DirectoryError;

    fn try_from(key: &str) -> Result<Self> {
        match key {
            "not_lobby" => Ok(Self::NotLobby),
            "start_in_progress" => Ok(Self::StartInProgress),
            other => StartReasonKey::from_key(other).map_or_else(
                || AbortReason::try_from(other).map(Self::Aborted),
                |reason| Ok(Self::Reason(reason)),
            ),
        }
    }
}

/// The answer to `activated`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    /// The session is `active` now.
    Activated,
    /// Already activated with this grant.
    Replayed,
    /// Refused; for `PartyChanged` the Start was aborted in the same transaction.
    Refused(StartRefusal),
    /// The grant is unknown, aborted, or the session is not `preparing`.
    NotGranted,
}

/// The answer to ending a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndAnswer {
    /// Ended now; the funding close command is queued.
    Ended,
    /// Already ended (the first cause stands).
    Replayed,
    /// Refused, with the reason key (`authority_changed`, `table_live`, `not_lobby`,
    /// `start_in_progress`, `end_committed`, `unknown`).
    Refused(EndRefusal),
}

keyed! {
    /// Why ending a session was refused.
    EndRefusal {
        AuthorityChanged => "authority_changed",
        TableLive => "table_live",
        NotLobby => "not_lobby",
        StartInProgress => "start_in_progress",
        EndCommitted => "end_committed",
        EndNotCommitted => "end_not_committed",
        WakeQueued => "wake_queued",
        PresenceFresh => "presence_fresh",
        Unknown => "unknown",
    }
}

/// What the loop learned from `check_party`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyCheck {
    /// No live Start decision.
    None,
    /// The roster still matches.
    Ok,
    /// The roster changed: the Start was aborted and the host asks again.
    Aborted,
}

/// A table that is due for the idle, abandon or End action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    /// The session.
    pub session: SessionId,
    /// The live row (absent for an abandon).
    pub placement: Option<PlacementId>,
    /// What is due.
    pub kind: DueKind,
}

/// Everything the session page and the loop read about a session's newest table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableView {
    /// The newest placement row, if any.
    pub placement: Option<PlacementId>,
    /// Its generation.
    pub generation: Option<u64>,
    /// Its state.
    pub state: Option<TableState>,
    /// The standing intent (absent for none).
    pub intent: Option<Intent>,
    /// What the loop wants of the process.
    pub desired: Option<DesiredProcess>,
    /// A restart waits for the host to be gone.
    pub restart_pending: bool,
    /// Why the row was released.
    pub release_cause: Option<ReleaseCause>,
    /// What the host committed when it ended.
    pub ended_outcome: Option<EndedOutcome>,
    /// 1-based queue place, 0 when not queued.
    pub queue_position: u32,
    /// The session's phase.
    pub session_phase: String,
    /// The session's funding state.
    pub funding: Option<FundingState>,
    /// The newest Start decision's state.
    pub decision: Option<DecisionState>,
    /// The queue entry cannot ask for its lobby reservation (its funding command list is full)
    /// and is skipped by promotion until the list has room.
    pub queue_blocked: bool,
    /// Why that decision was aborted.
    pub decision_reason: Option<AbortReason>,
}
