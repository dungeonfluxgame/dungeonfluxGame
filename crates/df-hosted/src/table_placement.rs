//! The hosted placement directory (slice D0, `planning/hosted-placement.md` 1.3, 1.4, 2.4, 2.5;
//! `planning/placement-slices/D0-directory.md`): a typed client of the `df_runtime.table_*` definer
//! functions of migration 0084. It owns no rule. The database owns the queue, the slots, the owner
//! fence, the Start decisions and the funding command list; this module only calls one function
//! per method, in one short transaction, and turns the answer into closed Rust types.
//!
//! Every method that changes state takes the caller's [`PlacerEpoch`] (from [`takeover`]); the
//! database refuses a stale one with [`DirectoryError::StalePlacer`], so a placer that lost its
//! lease cannot write. The connection should log in as a member of `df_table_placer`, the only role
//! that may execute these functions; the module never uses any other table or function.
//!
//! [`takeover`]: TablePlacementDirectory::takeover

use std::{sync::Arc, time::Duration};

use tokio::sync::Mutex;
use tokio_postgres::{Config, Row, types::ToSql};

use df_account_app::wire_campaign::{PlacementCause, StartReasonKey};
use df_campaign::table_link::PlacementId;
use df_persistence::postgres_tls::PostgresTransport;
use df_types::{AccountId, CampaignId, MemberId, OperationId, SessionId, TenantId};

use crate::database::{Connection, DatabaseError};

/// Where the directory lives: a PostgreSQL connection string (`host=... port=... user=...
/// dbname=...`). Our own type, so callers never name the database library's.
#[derive(Clone, PartialEq, Eq)]
pub struct DirectoryTarget(String);

impl std::fmt::Debug for DirectoryTarget {
    /// The connection string can carry a password: it is never printed.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DirectoryTarget(redacted)")
    }
}

impl DirectoryTarget {
    /// Wraps a connection string; it is parsed when the directory opens.
    pub fn new(connection_string: impl Into<String>) -> Self {
        Self(connection_string.into())
    }
}

/// The placer's epoch: the proof, carried in every state change, that the caller still holds the
/// placement loop. Only [`TablePlacementDirectory::takeover`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlacerEpoch(i64);

impl PlacerEpoch {
    /// The epoch's number, for logs.
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// Why a directory call did not give an answer. Typed, so the loop can tell "stop, you lost the
/// loop" from "try again".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryError {
    /// The database could not be reached or the call failed; nothing is known to have changed.
    Unavailable,
    /// The epoch is no longer current: another placer took over. Stop issuing requests.
    StalePlacer,
    /// The service is halting or restoring (`DF002`); repeat after a pause.
    Halting,
    /// A session's funding command list is full (`DF011`).
    CommandListFull,
    /// A deploy fact is missing: no cutover evidence or no registered worker for the machine
    /// (`DF012`).
    NotProvisioned,
    /// The arguments were refused (`22023`): a bug in the caller.
    Invalid,
    /// The database answered with a value this module does not know.
    Unexpected,
}

fn failure(error: &tokio_postgres::Error) -> DirectoryError {
    let code = error.code().map(tokio_postgres::error::SqlState::code);
    df_observe::record_audit_line(
        "hosted.table_placement_failed",
        format!(
            "PLACEMENT directory_failed sqlstate={}",
            code.unwrap_or("connection")
        ),
    );
    match code {
        Some("DF010") => DirectoryError::StalePlacer,
        Some("DF002") => DirectoryError::Halting,
        Some("DF011") => DirectoryError::CommandListFull,
        Some("DF012") => DirectoryError::NotProvisioned,
        Some("22023") => DirectoryError::Invalid,
        _ => DirectoryError::Unavailable,
    }
}

type Result<T> = std::result::Result<T, DirectoryError>;

/// A closed list of keys shared with the SQL: one enum, `key` and `from_key`.
macro_rules! keyed {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($(#[$vmeta:meta])* $variant:ident => $key:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vmeta])* $variant),+ }

        impl $name {
            /// The key the database stores.
            pub const fn key(self) -> &'static str {
                match self { $(Self::$variant => $key),+ }
            }

        }

        impl TryFrom<&str> for $name {
            type Error = DirectoryError;

            fn try_from(key: &str) -> Result<Self> {
                match key { $($key => Ok(Self::$variant),)+ _ => Err(DirectoryError::Unexpected) }
            }
        }
    };
}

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

fn millis(at: std::time::SystemTime) -> Result<i64> {
    let since = at
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| DirectoryError::Unexpected)?;
    i64::try_from(since.as_millis()).map_err(|_| DirectoryError::Unexpected)
}

fn secs(duration: Duration) -> Result<i32> {
    i32::try_from(duration.as_secs()).map_err(|_| DirectoryError::Invalid)
}

fn id16<T>(bytes: Vec<u8>, make: impl Fn(&[u8]) -> Option<T>) -> Result<T> {
    make(&bytes).ok_or(DirectoryError::Unexpected)
}

fn session_of(bytes: &[u8]) -> Option<SessionId> {
    SessionId::from_bytes(bytes).ok()
}

fn placement_of(bytes: &[u8]) -> Option<PlacementId> {
    PlacementId::from_bytes(bytes)
}

fn get<'a, T: tokio_postgres::types::FromSql<'a>>(row: &'a Row, column: &str) -> Result<T> {
    row.try_get(column).map_err(|_| DirectoryError::Unexpected)
}

fn array16(bytes: [u8; 16]) -> Vec<u8> {
    bytes.to_vec()
}

fn members(rows: Vec<Vec<u8>>) -> Result<Vec<MemberId>> {
    rows.into_iter()
        .map(|bytes| MemberId::from_bytes(&bytes).map_err(|_| DirectoryError::Unexpected))
        .collect()
}

fn entry(row: &Row) -> Result<Entry> {
    let result: String = get(row, "out_result")?;
    let cause: Option<String> = get(row, "out_cause")?;
    let position: i32 = get(row, "out_position")?;
    let placement: Option<Vec<u8>> = get(row, "out_placement_id")?;
    match (result.as_str(), cause, placement) {
        ("queued", None, None) => Ok(Entry::Queued {
            position: u32::try_from(position).map_err(|_| DirectoryError::Unexpected)?,
        }),
        ("placed", None, Some(placement)) => Ok(Entry::Placed(id16(placement, placement_of)?)),
        ("refused", Some(cause), None) => {
            Ok(Entry::Refused(EnterRefusal::try_from(cause.as_str())?))
        }
        _ => Err(DirectoryError::Unexpected),
    }
}

/// The typed client. One connection, one call at a time; every call is one short transaction,
/// and every function it calls takes the service's shared lock without waiting (`require_service`),
/// so a halt refuses it with [`DirectoryError::Halting`] and it never straddles a halt.
#[derive(Clone)]
pub struct TablePlacementDirectory(Arc<Mutex<Connection>>);

impl TablePlacementDirectory {
    /// Connects to `target`. `role` is the role to act as (`SET ROLE`) when the login is a member
    /// of `df_table_placer` but not itself that role; `None` uses the login as it is.
    pub async fn open(
        target: &DirectoryTarget,
        transport: &PostgresTransport,
        role: Option<&str>,
    ) -> std::result::Result<Self, DirectoryError> {
        let config: Config = target.0.parse().map_err(|_| DirectoryError::Invalid)?;
        let config = &config;
        let connection =
            Connection::open(config, transport)
                .await
                .map_err(|error| match error {
                    DatabaseError::Query(cause) => failure(&cause),
                    DatabaseError::Connect | DatabaseError::Migration { .. } => {
                        DirectoryError::Unavailable
                    }
                })?;
        if let Some(role) = role {
            if !role
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            {
                return Err(DirectoryError::Invalid);
            }
            connection
                .client
                .batch_execute(&format!("SET ROLE {role}"))
                .await
                .map_err(|error| failure(&error))?;
        }
        Ok(Self(Arc::new(Mutex::new(connection))))
    }

    async fn rows(&self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>> {
        let mut connection = self.0.lock().await;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(|error| failure(&error))?;
        let rows = transaction
            .query(sql, params)
            .await
            .map_err(|error| failure(&error))?;
        transaction
            .commit()
            .await
            .map_err(|error| failure(&error))?;
        Ok(rows)
    }

    async fn one(&self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Option<Row>> {
        Ok(self.rows(sql, params).await?.into_iter().next())
    }

    /// Takes the placement loop for `holder` for `lease`. `None` while another holder's lease
    /// lives. Re-stamps every non-released row with the new epoch in the same transaction.
    pub async fn takeover(
        &self,
        holder: &str,
        lease: Duration,
    ) -> Result<Option<(PlacerEpoch, u32)>> {
        let lease = secs(lease)?;
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_takeover($1, $2)",
                &[&holder, &lease],
            )
            .await?
        else {
            return Ok(None);
        };
        let restamped: i32 = get(&row, "out_restamped")?;
        Ok(Some((
            PlacerEpoch(get(&row, "out_epoch")?),
            u32::try_from(restamped).map_err(|_| DirectoryError::Unexpected)?,
        )))
    }

    /// Keeps the lease of this epoch; false when the epoch is no longer the current one.
    pub async fn renew_placer(&self, epoch: PlacerEpoch, lease: Duration) -> Result<bool> {
        let lease = secs(lease)?;
        let row = self
            .one(
                "SELECT df_runtime.table_placer_renew($1, $2) AS ok",
                &[&epoch.0, &lease],
            )
            .await?;
        row.map_or(Ok(false), |row| get(&row, "ok"))
    }

    /// Registers the machine's worker row (`table-<machine>`).
    pub async fn register_worker(
        &self,
        epoch: PlacerEpoch,
        machine: &str,
        slots: u32,
    ) -> Result<()> {
        let slots = i32::try_from(slots).map_err(|_| DirectoryError::Invalid)?;
        self.rows(
            "SELECT df_runtime.table_worker_register($1, $2, $3)",
            &[&epoch.0, &machine, &slots],
        )
        .await
        .map(|_| ())
    }

    /// Records the deploy fact that the legacy runner is not on `machine`. Returns the number of
    /// campaigns with a live legacy owner; the evidence is stored only when that is 0.
    pub async fn record_cutover(&self, machine: &str, evidence: &str) -> Result<u32> {
        let row = self
            .one(
                "SELECT df_runtime.table_cutover_record($1, $2) AS live",
                &[&machine, &evidence],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let live: i32 = get(&row, "live")?;
        u32::try_from(live).map_err(|_| DirectoryError::Unexpected)
    }

    /// Stage 0 entry: queue the session's table as `operation`. Idempotent.
    pub async fn enter(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        operation: OperationId,
        manager: MemberId,
        limits: QueueLimits,
    ) -> Result<Entry> {
        let max_waiting = i32::try_from(limits.max_waiting).map_err(|_| DirectoryError::Invalid)?;
        let (grace, ttl) = (secs(limits.legacy_grace)?, secs(limits.reservation_ttl)?);
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_queue_enter($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &operation.as_bytes().as_slice(),
                    &manager.as_bytes().as_slice(),
                    &max_waiting,
                    &grace,
                    &ttl,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        entry(&row)
    }

    /// Withdraws the session from the queue (its queued operations end `cancelled`).
    pub async fn cancel_queued(&self, epoch: PlacerEpoch, session: SessionId) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_queue_cancel($1, $2) AS queued",
                &[&epoch.0, &session.as_bytes().as_slice()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "queued")
    }

    /// What became of an operation id, if it is known.
    pub async fn operation(
        &self,
        session: SessionId,
        operation: OperationId,
    ) -> Result<Option<Entry>> {
        self.one(
            "SELECT * FROM df_runtime.table_operation($1, $2)",
            &[
                &session.as_bytes().as_slice(),
                &operation.as_bytes().as_slice(),
            ],
        )
        .await?
        .map(|row| entry(&row))
        .transpose()
    }

    /// Promotes the first placeable queue entry into the lowest free slot, or `None`.
    pub async fn place(
        &self,
        epoch: PlacerEpoch,
        request: &PlaceRequest,
    ) -> Result<Option<Placed>> {
        let max_slots = i32::try_from(request.max_slots).map_err(|_| DirectoryError::Invalid)?;
        let (base, control) = (
            i32::from(request.base_port),
            i32::from(request.control_base_port),
        );
        let (lease, wait, ttl) = (
            secs(request.placing_lease)?,
            secs(request.wait_limit)?,
            secs(request.reservation_ttl)?,
        );
        let digest = request.token_digest.to_vec();
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_place(\
                 $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
                &[
                    &epoch.0,
                    &request.machine,
                    &max_slots,
                    &base,
                    &control,
                    &request.placement.as_bytes().as_slice(),
                    &digest,
                    &lease,
                    &request.revision,
                    &request.root_id,
                    &wait,
                    &ttl,
                ],
            )
            .await?
        else {
            return Ok(None);
        };
        let slot: i32 = get(&row, "out_slot")?;
        let port: i32 = get(&row, "out_port")?;
        let control_port: i32 = get(&row, "out_control_port")?;
        let generation: i64 = get(&row, "out_generation")?;
        Ok(Some(Placed {
            session: id16(get(&row, "out_session_id")?, session_of)?,
            placement: id16(get(&row, "out_placement_id")?, placement_of)?,
            tenant: TenantId::from_bytes(&get::<Vec<u8>>(&row, "out_tenant_id")?)
                .map_err(|_| DirectoryError::Unexpected)?,
            campaign: CampaignId::from_bytes(&get::<Vec<u8>>(&row, "out_campaign_id")?)
                .map_err(|_| DirectoryError::Unexpected)?,
            account: AccountId::from_bytes(&get::<Vec<u8>>(&row, "out_account_id")?)
                .map_err(|_| DirectoryError::Unexpected)?,
            slot: u32::try_from(slot).map_err(|_| DirectoryError::Unexpected)?,
            port: u16::try_from(port).map_err(|_| DirectoryError::Unexpected)?,
            control_port: u16::try_from(control_port).map_err(|_| DirectoryError::Unexpected)?,
            generation: u64::try_from(generation).map_err(|_| DirectoryError::Unexpected)?,
        }))
    }

    /// The owner claim, idempotent per placement (see `table_claim`). `token` is the placement
    /// token whose digest `place` stored. `None` when there is no fence to give.
    pub async fn claim(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
        lease: Duration,
        reconstruction: [u8; 16],
    ) -> Result<Option<Claimed>> {
        let lease = secs(lease)?;
        let reconstruction = array16(reconstruction);
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_claim($1, $2, $3, $4, $5)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &token,
                    &lease,
                    &reconstruction,
                ],
            )
            .await?
        else {
            return Ok(None);
        };
        let money: String = get(&row, "out_money_state")?;
        Ok(Some(Claimed {
            recovery_epoch: get(&row, "out_recovery_epoch")?,
            claim_seq: get(&row, "out_claim_seq")?,
            lease_until_ms: millis(get(&row, "out_lease_until")?)?,
            replayed: get(&row, "out_replayed")?,
            money_needs_reconstruction: money != "reconciled",
        }))
    }

    /// Renews the owner lease (never opens or rolls a meter segment) and returns its new end in
    /// milliseconds since the Unix epoch on the database clock; `None` when refused.
    pub async fn renew(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
        lease: Duration,
    ) -> Result<Option<i64>> {
        let lease = secs(lease)?;
        let row = self
            .one(
                "SELECT df_runtime.table_renew($1, $2, $3, $4) AS lease_until",
                &[&epoch.0, &placement.as_bytes().as_slice(), &token, &lease],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get::<Option<std::time::SystemTime>>(&row, "lease_until")?
            .map(millis)
            .transpose()
    }

    /// Moves a row to `to` (`Routing`, `Ready`, `Draining`, `Releasing`); `None` when that is not
    /// an edge of the state machine.
    pub async fn advance(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        to: TableState,
    ) -> Result<Option<TableState>> {
        let row = self
            .one(
                "SELECT df_runtime.table_advance($1, $2, $3) AS state",
                &[&epoch.0, &placement.as_bytes().as_slice(), &to.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get::<Option<String>>(&row, "state")?
            .map(|key| TableState::try_from(key.as_str()))
            .transpose()
    }

    /// Records what the loop saw of the unit and the host.
    pub async fn observe(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        invocation: Option<&str>,
        heartbeat: bool,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_observe($1, $2, $3, $4) AS seen",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &invocation,
                    &heartbeat,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "seen")
    }

    /// Sets what the loop wants of the process; the sequence rises only on a change.
    pub async fn set_desired(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        desired: DesiredProcess,
    ) -> Result<Option<i64>> {
        let row = self
            .one(
                "SELECT df_runtime.table_set_desired($1, $2, $3) AS seq",
                &[&epoch.0, &placement.as_bytes().as_slice(), &desired.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "seq")
    }

    /// The durable intent compare-and-set.
    pub async fn begin_intent(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        intent: Intent,
        intent_id: OperationId,
    ) -> Result<IntentOutcome> {
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_begin_intent($1, $2, $3, $4)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &intent.key(),
                    &intent_id.as_bytes().as_slice(),
                ],
            )
            .await?
        else {
            return Ok(IntentOutcome::NoLiveRow);
        };
        let applied: bool = get(&row, "out_applied")?;
        let refusal: Option<String> = get(&row, "out_refusal")?;
        match (applied, refusal.as_deref()) {
            (true, None) => Ok(IntentOutcome::Applied),
            (false, Some("start_in_progress")) => Ok(IntentOutcome::StartInProgress),
            (false, Some("lower_priority")) => Ok(IntentOutcome::LowerPriority),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// Drops an intent the host did not act on (only the same id, before any outcome).
    pub async fn clear_intent(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        intent_id: OperationId,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_clear_intent($1, $2, $3) AS cleared",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &intent_id.as_bytes().as_slice(),
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "cleared")
    }

    /// The host's committed `ended` outcome.
    pub async fn record_ended(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        outcome: EndedOutcome,
    ) -> Result<EndedRecord> {
        let row = self
            .one(
                "SELECT df_runtime.table_record_ended($1, $2, $3) AS result",
                &[&epoch.0, &placement.as_bytes().as_slice(), &outcome.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<String>(&row, "result")?.as_str() {
            "recorded" => Ok(EndedRecord::Recorded),
            "replayed" => Ok(EndedRecord::Replayed),
            "refused" => Ok(EndedRecord::Refused),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// A drained path's release: the owner is released cleanly. Needs the placement token.
    pub async fn release_clean(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_release_clean($1, $2, $3) AS released",
                &[&epoch.0, &placement.as_bytes().as_slice(), &token],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "released")
    }

    /// The release on an observed `gone`, with a typed cause (never `Clean`).
    pub async fn confirm_released(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        cause: ReleaseCause,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_confirm_released($1, $2, $3) AS released",
                &[&epoch.0, &placement.as_bytes().as_slice(), &cause.key()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "released")
    }

    /// The runtime's one money move: `reconstructing` to `frozen` for the owner of this placement,
    /// when the reconstruction deadline passed. False when the owner is not reconstructing.
    pub async fn freeze_money(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        token: &str,
    ) -> Result<bool> {
        let row = self
            .one(
                "SELECT df_runtime.table_reconstruction_deadline($1, $2, $3) AS frozen",
                &[&epoch.0, &placement.as_bytes().as_slice(), &token],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        get(&row, "frozen")
    }

    /// Every live placement in full, for a new placer to rebuild its loop from after a takeover.
    pub async fn live(&self, epoch: PlacerEpoch) -> Result<Vec<PlacementRecord>> {
        self.rows("SELECT * FROM df_runtime.table_live($1)", &[&epoch.0])
            .await?
            .iter()
            .map(|row| {
                let fence = (
                    get::<Option<i64>>(row, "out_claimed_recovery_epoch")?,
                    get::<Option<i64>>(row, "out_claimed_claim_seq")?,
                );
                let intent: String = get(row, "out_intent")?;
                let port: i32 = get(row, "out_port")?;
                let control: i32 = get(row, "out_control_port")?;
                let slot: i32 = get(row, "out_slot")?;
                let generation: i64 = get(row, "out_generation")?;
                Ok(PlacementRecord {
                    placement: id16(get(row, "out_placement_id")?, placement_of)?,
                    session: id16(get(row, "out_session_id")?, session_of)?,
                    tenant: TenantId::from_bytes(&get::<Vec<u8>>(row, "out_tenant_id")?)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    campaign: CampaignId::from_bytes(&get::<Vec<u8>>(row, "out_campaign_id")?)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    account: AccountId::from_bytes(&get::<Vec<u8>>(row, "out_account_id")?)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    slot: u32::try_from(slot).map_err(|_| DirectoryError::Unexpected)?,
                    port: u16::try_from(port).map_err(|_| DirectoryError::Unexpected)?,
                    control_port: u16::try_from(control).map_err(|_| DirectoryError::Unexpected)?,
                    generation: u64::try_from(generation)
                        .map_err(|_| DirectoryError::Unexpected)?,
                    revision: get(row, "out_revision")?,
                    root_id: get(row, "out_root_id")?,
                    state: TableState::try_from(get::<String>(row, "out_state")?.as_str())?,
                    desired: DesiredProcess::try_from(
                        get::<String>(row, "out_desired_process")?.as_str(),
                    )?,
                    desired_seq: get(row, "out_desired_seq")?,
                    intent: match intent.as_str() {
                        "none" => None,
                        key => Some(Intent::try_from(key)?),
                    },
                    intent_id: get::<Option<Vec<u8>>>(row, "out_intent_id")?
                        .map(|bytes| {
                            OperationId::from_bytes(&bytes).map_err(|_| DirectoryError::Unexpected)
                        })
                        .transpose()?,
                    restart_pending: get(row, "out_restart_pending")?,
                    fence: match fence {
                        (Some(recovery_epoch), Some(claim_seq)) => {
                            Some((recovery_epoch, claim_seq))
                        }
                        _ => None,
                    },
                    invocation: get(row, "out_invocation_id")?,
                })
            })
            .collect()
    }

    /// Rows whose owner lease lapsed while they are not released.
    pub async fn expired(&self, epoch: PlacerEpoch) -> Result<Vec<Expired>> {
        self.rows("SELECT * FROM df_runtime.table_expired($1)", &[&epoch.0])
            .await?
            .iter()
            .map(|row| {
                Ok(Expired {
                    placement: id16(get(row, "out_placement_id")?, placement_of)?,
                    session: id16(get(row, "out_session_id")?, session_of)?,
                    state: TableState::try_from(get::<String>(row, "out_state")?.as_str())?,
                })
            })
            .collect()
    }

    /// Queues a released table's session again, within the restart budget.
    pub async fn replace(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        operation: OperationId,
        budget: u32,
        window: Duration,
        limits: QueueLimits,
    ) -> Result<Replacement> {
        let budget = i32::try_from(budget).map_err(|_| DirectoryError::Invalid)?;
        let max_waiting = i32::try_from(limits.max_waiting).map_err(|_| DirectoryError::Invalid)?;
        let (window, grace, ttl) = (
            secs(window)?,
            secs(limits.legacy_grace)?,
            secs(limits.reservation_ttl)?,
        );
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_replace($1, $2, $3, $4, $5, $6, $7, $8)",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &operation.as_bytes().as_slice(),
                    &budget,
                    &window,
                    &max_waiting,
                    &grace,
                    &ttl,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<Option<String>>(&row, "out_refusal")?.as_deref() {
            Some("not_released") => Ok(Replacement::NotReleased),
            Some("budget") => Ok(Replacement::BudgetExhausted),
            None => Ok(Replacement::Entered(entry(&row)?)),
            Some(_) => Err(DirectoryError::Unexpected),
        }
    }

    /// The only command commerce may be sent for the session now.
    pub async fn next_funding(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
    ) -> Result<Option<FundingCommand>> {
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_funding_next($1, $2)",
                &[&epoch.0, &session.as_bytes().as_slice()],
            )
            .await?
        else {
            return Ok(None);
        };
        let grant: Option<Vec<u8>> = get(&row, "out_grant_id")?;
        Ok(Some(FundingCommand {
            seq: get(&row, "out_seq")?,
            op: FundingOp::try_from(get::<String>(&row, "out_op")?.as_str())?,
            grant: grant
                .map(|bytes| bytes.try_into().map_err(|_| DirectoryError::Unexpected))
                .transpose()?,
            ttl_seconds: get(&row, "out_ttl_seconds")?,
            attempts: get(&row, "out_attempts")?,
        }))
    }

    /// Records commerce's answer for command `seq`.
    pub async fn record_funding(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        seq: i64,
        answer: FundingAnswer,
        refusal: Option<&str>,
    ) -> Result<FundingRecord> {
        let answer = match answer {
            FundingAnswer::Applied => "applied",
            FundingAnswer::Refused => "refused",
        };
        let row = self
            .one(
                "SELECT df_runtime.table_funding_result($1, $2, $3, $4, $5) AS result",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &seq,
                    &answer,
                    &refusal,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<String>(&row, "result")?.as_str() {
            "applied" => Ok(FundingRecord::Applied),
            "refused" => Ok(FundingRecord::Refused),
            "retry" => Ok(FundingRecord::Retry),
            "replayed" => Ok(FundingRecord::Replayed),
            "conflict" => Ok(FundingRecord::Conflict),
            "out_of_order" => Ok(FundingRecord::OutOfOrder),
            "unknown" => Ok(FundingRecord::Unknown),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// The portal's decision on `start_requested` for the present party.
    pub async fn start(&self, epoch: PlacerEpoch, request: &StartRequest) -> Result<StartAnswer> {
        let StartRequest {
            placement,
            session,
            outbox,
            prepared_digest,
            present,
            grant,
        } = request;
        let present: Vec<Vec<u8>> = present
            .iter()
            .map(|member| member.as_bytes().to_vec())
            .collect();
        let (digest, grant_bytes) = (prepared_digest.to_vec(), array16(*grant));
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_start($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &session.as_bytes().as_slice(),
                    &outbox.as_bytes().as_slice(),
                    &digest,
                    &present,
                    &grant_bytes,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let result: String = get(&row, "out_result")?;
        let reason: Option<String> = get(&row, "out_reason")?;
        let stored: Option<Vec<u8>> = get(&row, "out_grant_id")?;
        let attempt: i32 = get(&row, "out_attempt")?;
        let stored = stored
            .map(|bytes| <[u8; 16]>::try_from(bytes).map_err(|_| DirectoryError::Unexpected))
            .transpose()?;
        match (result.as_str(), reason, stored) {
            ("pending", None, Some(grant)) => Ok(StartAnswer::Pending { grant, attempt }),
            ("granted", None, Some(grant)) => Ok(StartAnswer::Granted {
                grant,
                attempt,
                roster: members(get::<Vec<Vec<u8>>>(&row, "out_roster")?)?,
            }),
            ("refused", Some(reason), _) => Ok(StartAnswer::Refused(StartRefusal::try_from(
                reason.as_str(),
            )?)),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// `activated{grant}`: `preparing -> active`, the party validated in the same transaction.
    pub async fn activate(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        session: SessionId,
        grant: [u8; 16],
    ) -> Result<Activation> {
        let grant = array16(grant);
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_session_activate($1, $2, $3, $4)",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &session.as_bytes().as_slice(),
                    &grant,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let reason: Option<String> = get(&row, "out_reason")?;
        match (
            get::<String>(&row, "out_result")?.as_str(),
            reason.as_deref(),
        ) {
            ("activated", None) => Ok(Activation::Activated),
            ("replayed", None) => Ok(Activation::Replayed),
            ("refused", Some("not_granted")) => Ok(Activation::NotGranted),
            ("refused", Some(reason)) => Ok(Activation::Refused(StartRefusal::try_from(reason)?)),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// `start_aborted{grant}`: the compare-and-set abort. True when aborted now or before.
    pub async fn abort_start(
        &self,
        epoch: PlacerEpoch,
        placement: PlacementId,
        session: SessionId,
        grant: [u8; 16],
        reason: AbortReason,
    ) -> Result<bool> {
        let grant = array16(grant);
        let row = self
            .one(
                "SELECT df_runtime.table_abort_start($1, $2, $3, $4, $5) AS result",
                &[
                    &epoch.0,
                    &placement.as_bytes().as_slice(),
                    &session.as_bytes().as_slice(),
                    &grant,
                    &reason.key(),
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        Ok(matches!(
            get::<String>(&row, "result")?.as_str(),
            "aborted" | "replayed"
        ))
    }

    /// Checks a live Start decision against the party; aborts it when it no longer holds.
    pub async fn check_party(&self, epoch: PlacerEpoch, session: SessionId) -> Result<PartyCheck> {
        let row = self
            .one(
                "SELECT df_runtime.table_check_party($1, $2) AS result",
                &[&epoch.0, &session.as_bytes().as_slice()],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        match get::<String>(&row, "result")?.as_str() {
            "none" => Ok(PartyCheck::None),
            "ok" => Ok(PartyCheck::Ok),
            "aborted" => Ok(PartyCheck::Aborted),
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// Ends the session. `End` and `Cancel` need the live `placement` of this session, under its
    /// fence, after `record_ended` stored the same outcome; `Abandoned` needs the placement
    /// `None` and the abandon window, which the database re-checks against fresh presence and a
    /// queued wake under the lock.
    pub async fn end_session(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        cause: SessionEnd,
        placement: Option<PlacementId>,
        abandon_after: Option<Duration>,
    ) -> Result<EndAnswer> {
        let placement = placement.map(|placement| placement.as_bytes().to_vec());
        let window = abandon_after.map(secs).transpose()?;
        let row = self
            .one(
                "SELECT * FROM df_runtime.table_session_end($1, $2, $3, $4, $5)",
                &[
                    &epoch.0,
                    &session.as_bytes().as_slice(),
                    &cause.key(),
                    &placement,
                    &window,
                ],
            )
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let reason: Option<String> = get(&row, "out_reason")?;
        match (get::<String>(&row, "out_result")?.as_str(), reason) {
            ("ended", None) => Ok(EndAnswer::Ended),
            ("replayed", None) => Ok(EndAnswer::Replayed),
            ("refused", Some(reason)) => {
                Ok(EndAnswer::Refused(EndRefusal::try_from(reason.as_str())?))
            }
            _ => Err(DirectoryError::Unexpected),
        }
    }

    /// Rotates the link generation or the join epoch; returns both after.
    pub async fn new_links(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        kind: LinkKind,
    ) -> Result<Option<(i64, i64)>> {
        self.one(
            "SELECT * FROM df_runtime.table_new_links($1, $2, $3)",
            &[&epoch.0, &session.as_bytes().as_slice(), &kind.key()],
        )
        .await?
        .map(|row| {
            Ok((
                get(&row, "out_link_generation")?,
                get(&row, "out_join_epoch")?,
            ))
        })
        .transpose()
    }

    /// What the heartbeat said about phones (coalesced to a minute in the database).
    pub async fn presence(
        &self,
        epoch: PlacerEpoch,
        session: SessionId,
        phones: bool,
    ) -> Result<()> {
        self.rows(
            "SELECT df_runtime.table_presence($1, $2, $3)",
            &[&epoch.0, &session.as_bytes().as_slice(), &phones],
        )
        .await
        .map(|_| ())
    }

    /// Tables the idle, abandon and End clocks say are due now.
    pub async fn due(
        &self,
        epoch: PlacerEpoch,
        wake_grace: Duration,
        idle_after: Duration,
        abandon_after: Duration,
    ) -> Result<Vec<Due>> {
        let (wake, idle, abandon) = (secs(wake_grace)?, secs(idle_after)?, secs(abandon_after)?);
        self.rows(
            "SELECT * FROM df_runtime.table_idle_due($1, $2, $3, $4)",
            &[&epoch.0, &wake, &idle, &abandon],
        )
        .await?
        .iter()
        .map(|row| {
            let placement: Option<Vec<u8>> = get(row, "out_placement_id")?;
            Ok(Due {
                session: id16(get(row, "out_session_id")?, session_of)?,
                placement: placement
                    .map(|bytes| id16(bytes, placement_of))
                    .transpose()?,
                kind: DueKind::try_from(get::<String>(row, "out_kind")?.as_str())?,
            })
        })
        .collect()
    }

    /// The sweeper: sessions with unapplied funding, and a repair of ended sessions that never
    /// got their close command.
    pub async fn sweep(&self, epoch: PlacerEpoch, limit: u32) -> Result<Vec<SessionId>> {
        let limit = i32::try_from(limit).map_err(|_| DirectoryError::Invalid)?;
        self.rows(
            "SELECT * FROM df_runtime.table_sweep($1, $2)",
            &[&epoch.0, &limit],
        )
        .await?
        .iter()
        .map(|row| id16(get(row, "out_session_id")?, session_of))
        .collect()
    }

    /// The facts about the session's newest table, or `None` for an unknown session.
    pub async fn view(&self, session: SessionId) -> Result<Option<TableView>> {
        let Some(row) = self
            .one(
                "SELECT * FROM df_runtime.table_view($1)",
                &[&session.as_bytes().as_slice()],
            )
            .await?
        else {
            return Ok(None);
        };
        let placement: Option<Vec<u8>> = get(&row, "out_placement_id")?;
        let generation: Option<i64> = get(&row, "out_generation")?;
        let state: Option<String> = get(&row, "out_state")?;
        let intent: Option<String> = get(&row, "out_intent")?;
        let desired: Option<String> = get(&row, "out_desired_process")?;
        let cause: Option<String> = get(&row, "out_release_cause")?;
        let outcome: Option<String> = get(&row, "out_ended_outcome")?;
        let funding: Option<String> = get(&row, "out_funding_state")?;
        let decision: Option<String> = get(&row, "out_decision_state")?;
        let position: i32 = get(&row, "out_queue_position")?;
        Ok(Some(TableView {
            placement: placement
                .map(|bytes| id16(bytes, placement_of))
                .transpose()?,
            generation: generation
                .map(|value| u64::try_from(value).map_err(|_| DirectoryError::Unexpected))
                .transpose()?,
            state: state.as_deref().map(TableState::try_from).transpose()?,
            intent: match intent.as_deref() {
                None | Some("none") => None,
                Some(key) => Some(Intent::try_from(key)?),
            },
            desired: desired
                .as_deref()
                .map(DesiredProcess::try_from)
                .transpose()?,
            restart_pending: get::<Option<bool>>(&row, "out_restart_pending")?.unwrap_or(false),
            release_cause: cause.as_deref().map(ReleaseCause::try_from).transpose()?,
            ended_outcome: outcome.as_deref().map(EndedOutcome::try_from).transpose()?,
            queue_position: u32::try_from(position).map_err(|_| DirectoryError::Unexpected)?,
            session_phase: get(&row, "out_session_phase")?,
            funding: funding.as_deref().map(FundingState::try_from).transpose()?,
            decision: decision
                .as_deref()
                .map(DecisionState::try_from)
                .transpose()?,
            decision_reason: get::<Option<String>>(&row, "out_decision_reason")?
                .as_deref()
                .map(AbortReason::try_from)
                .transpose()?,
            queue_blocked: get(&row, "out_queue_blocked")?,
        }))
    }
}

#[path = "table_placement_operator.rs"]
mod operator;

pub use operator::{
    CommandState, MachineSlots, OperatorCommand, OperatorDecision, OperatorFleet,
    OperatorFundingPending, OperatorPlacement, OperatorQueue, OperatorTableRow, PlacerLease,
    QueueBlock, SessionPhase,
};

#[cfg(test)]
#[path = "table_placement_tests.rs"]
mod tests;
