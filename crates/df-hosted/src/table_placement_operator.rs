//! The operator reads of the placement directory (`planning/live-tables.md` 2.1-2.5, migration
//! 0091): the fleet header, the list of tables, one session's history and its funding commands.
//! They take no epoch, change nothing and carry no secret (no token digest, key root, port, fence
//! or invocation id). Times are milliseconds since the Unix epoch on the database clock, and every
//! read returns that clock's `now_ms`, so the caller never judges a row by its own clock.

use std::time::{Duration, SystemTime};

use tokio_postgres::Row;

use df_campaign::table_link::PlacementId;
use df_types::{AccountId, CampaignId, SessionId, TenantId};

use super::{
    AbortReason, DecisionState, DirectoryError, EndedOutcome, FundingOp, FundingState, Intent,
    ReleaseCause, Result, SessionEnd, TablePlacementDirectory, TableState, get, id16, millis,
    placement_of, session_of,
};

keyed! {
    /// A table session's phase (`df_runtime.table_sessions.phase`).
    SessionPhase {
        Scheduled => "scheduled",
        Lobby => "lobby",
        Preparing => "preparing",
        Active => "active",
        Paused => "paused",
        Settling => "settling",
        Ended => "ended",
    }
}

keyed! {
    /// Why a queue entry is skipped by promotion (`table_placement_queue.blocked_reason`).
    QueueBlock { FundingListFull => "funding_list_full" }
}

keyed! {
    /// A funding command's state.
    CommandState { Pending => "pending", Applied => "applied", Refused => "refused" }
}

/// The placer lease: who runs the placement loop and until when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacerLease {
    /// The holder's name.
    pub holder: String,
    /// The lease's end.
    pub lease_until_ms: i64,
}

/// One table machine's slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineSlots {
    /// The machine (the worker `table-<machine>`).
    pub machine: String,
    /// Placements not released on it.
    pub used: u32,
    /// The slots it registered.
    pub total: u32,
}

/// The fleet header (2.1), computed over every row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorFleet {
    /// The database clock.
    pub now_ms: i64,
    /// The placer lease, if a placer ever took it.
    pub placer: Option<PlacerLease>,
    /// Every table machine, by name.
    pub machines: Vec<MachineSlots>,
    /// Queue entries.
    pub queue_length: u32,
    /// When the oldest queue entry entered.
    pub queue_oldest_ms: Option<i64>,
    /// Queue entries skipped by promotion.
    pub queue_blocked: u32,
}

/// A placement row as the operator sees it: no token digest, key root, port, fence or invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorPlacement {
    /// The placement row.
    pub placement: PlacementId,
    /// The session's table generation.
    pub generation: u64,
    /// The row's state.
    pub state: TableState,
    /// The standing intent (kept on a released row, as the directory keeps it).
    pub intent: Option<Intent>,
    /// When the intent was set.
    pub intent_at_ms: Option<i64>,
    /// A restart waits for the host to be gone.
    pub restart_pending: bool,
    /// The machine, when its worker is known.
    pub machine: Option<String>,
    /// The slot on the machine.
    pub slot: u32,
    /// The pinned release name.
    pub revision: String,
    /// When it was placed.
    pub requested_at_ms: i64,
    /// When it became ready.
    pub ready_at_ms: Option<i64>,
    /// When it was released.
    pub released_at_ms: Option<i64>,
    /// Why it was released.
    pub release_cause: Option<ReleaseCause>,
    /// What the host committed when it ended.
    pub ended_outcome: Option<EndedOutcome>,
    /// The host's last heartbeat.
    pub last_heartbeat_ms: Option<i64>,
}

/// A session's queue entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorQueue {
    /// 1-based place, 1 is next.
    pub position: u32,
    /// When it entered.
    pub entered_at_ms: i64,
    /// Why promotion skips it.
    pub blocked: Option<QueueBlock>,
}

/// The newest Start decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorDecision {
    /// Its state.
    pub state: DecisionState,
    /// The attempt, from 1.
    pub attempt: u32,
    /// Why it was aborted.
    pub reason: Option<AbortReason>,
    /// How many seats it froze.
    pub roster_size: u32,
}

/// The session's pending funding commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorFundingPending {
    /// How many are pending.
    pub count: u32,
    /// When the oldest was appended.
    pub since_ms: i64,
    /// The most attempts any of them has had.
    pub attempts: u32,
}

/// One session in the operator's list, or the summary of its detail (2.2, 2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorTableRow {
    /// The database clock.
    pub now_ms: i64,
    /// The session.
    pub session: SessionId,
    /// The campaign's tenant.
    pub tenant: TenantId,
    /// The campaign.
    pub campaign: CampaignId,
    /// The host account (the placement's, the queue entry's, or the campaign's active host).
    pub account: Option<AccountId>,
    /// The session's phase.
    pub phase: SessionPhase,
    /// The session's funding state.
    pub funding: Option<FundingState>,
    /// The newest placement row.
    pub newest: Option<OperatorPlacement>,
    /// The queue entry.
    pub queue: Option<OperatorQueue>,
    /// When a phone was last seen.
    pub last_phone_seen_ms: Option<i64>,
    /// Releases other than `clean` within the restart window.
    pub unclean_in_window: u32,
    /// Pending funding commands, if any.
    pub funding_pending: Option<OperatorFundingPending>,
    /// The newest Start decision.
    pub decision: Option<OperatorDecision>,
    /// How and when the session ended.
    pub end: Option<(SessionEnd, i64)>,
}

/// A funding command (2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorCommand {
    /// Its number in the session's list.
    pub seq: u64,
    /// What commerce is asked to do.
    pub op: FundingOp,
    /// Its state.
    pub state: CommandState,
    /// Attempts so far.
    pub attempts: u32,
    /// Commerce's refusal key, if refused.
    pub refusal: Option<String>,
    /// When it was appended.
    pub created_ms: i64,
    /// When it was answered.
    pub resolved_ms: Option<i64>,
}

fn time(row: &Row, column: &str) -> Result<i64> {
    millis(get::<SystemTime>(row, column)?)
}

fn time_opt(row: &Row, column: &str) -> Result<Option<i64>> {
    get::<Option<SystemTime>>(row, column)?
        .map(millis)
        .transpose()
}

fn count(value: i32) -> Result<u32> {
    u32::try_from(value).map_err(|_| DirectoryError::Unexpected)
}

fn keyed_opt<T>(row: &Row, column: &str, parse: impl Fn(&str) -> Result<T>) -> Result<Option<T>> {
    get::<Option<String>>(row, column)?
        .as_deref()
        .map(parse)
        .transpose()
}

fn intent_of(key: &str) -> Result<Option<Intent>> {
    match key {
        "none" => Ok(None),
        key => Intent::try_from(key).map(Some),
    }
}

fn table_row(row: &Row) -> Result<OperatorTableRow> {
    let newest = match get::<Option<Vec<u8>>>(row, "out_placement_id")? {
        None => None,
        Some(placement) => Some(OperatorPlacement {
            placement: id16(placement, placement_of)?,
            generation: u64::try_from(get::<i64>(row, "out_generation")?)
                .map_err(|_| DirectoryError::Unexpected)?,
            state: TableState::try_from(get::<String>(row, "out_state")?.as_str())?,
            intent: intent_of(&get::<String>(row, "out_intent")?)?,
            intent_at_ms: time_opt(row, "out_intent_at")?,
            restart_pending: get(row, "out_restart_pending")?,
            machine: get(row, "out_machine")?,
            slot: count(get(row, "out_slot")?)?,
            revision: get(row, "out_revision")?,
            requested_at_ms: time(row, "out_requested_at")?,
            ready_at_ms: time_opt(row, "out_ready_at")?,
            released_at_ms: time_opt(row, "out_released_at")?,
            release_cause: keyed_opt(row, "out_release_cause", |key| ReleaseCause::try_from(key))?,
            ended_outcome: keyed_opt(row, "out_ended_outcome", |key| EndedOutcome::try_from(key))?,
            last_heartbeat_ms: time_opt(row, "out_last_heartbeat_at")?,
        }),
    };
    let queue = match time_opt(row, "out_queue_entered_at")? {
        None => None,
        Some(entered_at_ms) => Some(OperatorQueue {
            position: count(get(row, "out_queue_position")?)?,
            entered_at_ms,
            blocked: keyed_opt(row, "out_queue_blocked", |key| QueueBlock::try_from(key))?,
        }),
    };
    let funding_pending = match count(get(row, "out_funding_pending")?)? {
        0 => None,
        pending => Some(OperatorFundingPending {
            count: pending,
            since_ms: time(row, "out_funding_pending_since")?,
            attempts: count(get(row, "out_funding_attempts")?)?,
        }),
    };
    let decision = match keyed_opt(row, "out_decision_state", |key| {
        DecisionState::try_from(key)
    })? {
        None => None,
        Some(state) => Some(OperatorDecision {
            state,
            attempt: count(get(row, "out_decision_attempt")?)?,
            reason: keyed_opt(row, "out_decision_reason", |key| AbortReason::try_from(key))?,
            roster_size: count(get(row, "out_roster_size")?)?,
        }),
    };
    let end = match keyed_opt(row, "out_end_cause", |key| SessionEnd::try_from(key))? {
        None => None,
        Some(cause) => Some((cause, time(row, "out_ended_at")?)),
    };
    Ok(OperatorTableRow {
        now_ms: time(row, "out_now")?,
        session: id16(get(row, "out_session_id")?, session_of)?,
        tenant: TenantId::from_bytes(&get::<Vec<u8>>(row, "out_tenant_id")?)
            .map_err(|_| DirectoryError::Unexpected)?,
        campaign: CampaignId::from_bytes(&get::<Vec<u8>>(row, "out_campaign_id")?)
            .map_err(|_| DirectoryError::Unexpected)?,
        account: get::<Option<Vec<u8>>>(row, "out_account_id")?
            .map(|bytes| AccountId::from_bytes(&bytes).map_err(|_| DirectoryError::Unexpected))
            .transpose()?,
        phase: SessionPhase::try_from(get::<String>(row, "out_phase")?.as_str())?,
        funding: keyed_opt(row, "out_funding_state", |key| FundingState::try_from(key))?,
        newest,
        queue,
        last_phone_seen_ms: time_opt(row, "out_last_phone_seen_at")?,
        unclean_in_window: count(get(row, "out_unclean_in_window")?)?,
        funding_pending,
        decision,
        end,
    })
}

impl TablePlacementDirectory {
    /// The fleet header (2.1): the placer lease, the table machines' slots and the queue.
    pub async fn operator_fleet(&self) -> Result<OperatorFleet> {
        let row = self
            .one("SELECT * FROM df_runtime.table_operator_fleet()", &[])
            .await?
            .ok_or(DirectoryError::Unexpected)?;
        let names: Vec<String> = get(&row, "out_machines")?;
        let used: Vec<i32> = get(&row, "out_slots_used")?;
        let total: Vec<i32> = get(&row, "out_slots_total")?;
        if names.len() != used.len() || names.len() != total.len() {
            return Err(DirectoryError::Unexpected);
        }
        let machines = names
            .into_iter()
            .zip(used.into_iter().zip(total))
            .map(|(machine, (used, total))| {
                Ok(MachineSlots {
                    machine,
                    used: count(used)?,
                    total: count(total)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let placer = match get::<Option<String>>(&row, "out_placer_holder")? {
            None => None,
            Some(holder) => Some(PlacerLease {
                holder,
                lease_until_ms: time(&row, "out_placer_lease_until")?,
            }),
        };
        Ok(OperatorFleet {
            now_ms: time(&row, "out_now")?,
            placer,
            machines,
            queue_length: count(get(&row, "out_queue_length")?)?,
            queue_oldest_ms: time_opt(&row, "out_queue_oldest_at")?,
            queue_blocked: count(get(&row, "out_queue_blocked")?)?,
        })
    }

    /// The operator's list (2.2), at most `limit` rows, stalest first; with `session`, that one
    /// session whatever its state. `window` counts unclean releases (the restart window).
    pub async fn operator_tables(
        &self,
        session: Option<SessionId>,
        limit: u32,
        window: Duration,
    ) -> Result<Vec<OperatorTableRow>> {
        let limit = i32::try_from(limit).map_err(|_| DirectoryError::Invalid)?;
        let window = i32::try_from(window.as_secs()).map_err(|_| DirectoryError::Invalid)?;
        let session = session.map(|session| session.as_bytes().to_vec());
        self.rows(
            "SELECT * FROM df_runtime.table_operator_tables($1, $2, $3)",
            &[&session, &limit, &window],
        )
        .await?
        .iter()
        .map(table_row)
        .collect()
    }

    /// A session's placement rows, newest first (at most 50).
    pub async fn operator_placements(&self, session: SessionId) -> Result<Vec<OperatorPlacement>> {
        self.rows(
            "SELECT * FROM df_runtime.table_operator_placements($1)",
            &[&session.as_bytes().as_slice()],
        )
        .await?
        .iter()
        .map(|row| {
            Ok(OperatorPlacement {
                placement: id16(get(row, "out_placement_id")?, placement_of)?,
                generation: u64::try_from(get::<i64>(row, "out_generation")?)
                    .map_err(|_| DirectoryError::Unexpected)?,
                state: TableState::try_from(get::<String>(row, "out_state")?.as_str())?,
                intent: intent_of(&get::<String>(row, "out_intent")?)?,
                intent_at_ms: time_opt(row, "out_intent_at")?,
                restart_pending: get(row, "out_restart_pending")?,
                machine: get(row, "out_machine")?,
                slot: count(get(row, "out_slot")?)?,
                revision: get(row, "out_revision")?,
                requested_at_ms: time(row, "out_requested_at")?,
                ready_at_ms: time_opt(row, "out_ready_at")?,
                released_at_ms: time_opt(row, "out_released_at")?,
                release_cause: keyed_opt(row, "out_release_cause", |key| {
                    ReleaseCause::try_from(key)
                })?,
                ended_outcome: keyed_opt(row, "out_ended_outcome", |key| {
                    EndedOutcome::try_from(key)
                })?,
                last_heartbeat_ms: time_opt(row, "out_last_heartbeat_at")?,
            })
        })
        .collect()
    }

    /// A session's funding commands, newest first (at most 50).
    pub async fn operator_commands(&self, session: SessionId) -> Result<Vec<OperatorCommand>> {
        self.rows(
            "SELECT * FROM df_runtime.table_operator_commands($1)",
            &[&session.as_bytes().as_slice()],
        )
        .await?
        .iter()
        .map(|row| {
            Ok(OperatorCommand {
                seq: u64::try_from(get::<i64>(row, "out_seq")?)
                    .map_err(|_| DirectoryError::Unexpected)?,
                op: FundingOp::try_from(get::<String>(row, "out_op")?.as_str())?,
                state: CommandState::try_from(get::<String>(row, "out_state")?.as_str())?,
                attempts: count(get(row, "out_attempts")?)?,
                refusal: get(row, "out_refusal")?,
                created_ms: time(row, "out_created_at")?,
                resolved_ms: time_opt(row, "out_resolved_at")?,
            })
        })
        .collect()
    }
}
