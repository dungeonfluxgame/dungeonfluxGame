//! In-memory fake of `OperatorTables` (`planning/live-tables.md` D1 & D2) for tests and the local
//! preview. Holds realistic fleet/table records and executes staff Restart, Stop now, and Close
//! idempotently by operation id.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use df_account_app::wire::{
    ActionOutcome, TableAction, TableDetailView, TableFleet, TableFundingCommandRow, TableHealth,
    TableListView, TableMachineFleet, TablePlacementRow, TableRow,
};
use df_customer::Clock;
use df_types::{AccountId, SessionId};

use super::{Receipts, lock};
use crate::app_api::{
    ids,
    ports::{OperatorAct, OperatorTables, PortError, PortResult},
};

#[derive(Debug, Clone)]
pub struct SeededTable {
    pub session_id: SessionId,
    pub campaign_id: String,
    pub campaign_name: String,
    pub host_account_id: AccountId,
    pub host_email: String,
    pub health: TableHealth,
    pub phase: String,
    pub funding_state: String,
    pub ready_at_ms: Option<u64>,
    pub last_heartbeat_ms: Option<u64>,
    pub last_phone_seen_ms: Option<u64>,
    pub machine: Option<String>,
    pub slot: Option<u32>,
    pub generation: u32,
    pub revision: u64,
    pub unclean_releases: u32,
    pub queue_position: Option<u32>,
    pub blocked_reason: Option<String>,
    pub standing_intent: Option<String>,
    pub intent_id: Option<String>,
    pub intent_age_ms: Option<u64>,
    pub restart_pending: bool,
    pub start_state: Option<String>,
    pub start_attempt: Option<u32>,
    pub start_abort_reason: Option<String>,
    pub seated_count: Option<u32>,
    pub placements: Vec<TablePlacementRow>,
    pub funding_commands: Vec<TableFundingCommandRow>,
    pub end_cause: Option<String>,
}

struct State {
    tables: HashMap<SessionId, SeededTable>,
    receipts: Receipts<ActionOutcome>,
    loop_running: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tables: HashMap::new(),
            receipts: Receipts::default(),
            loop_running: true,
        }
    }
}

#[derive(Clone)]
pub struct FakeOperatorTables {
    state: Arc<Mutex<State>>,
    clock: Arc<dyn Clock>,
}

impl FakeOperatorTables {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            clock,
        }
    }

    pub fn seed_table(&self, table: SeededTable) {
        lock(&self.state).tables.insert(table.session_id, table);
    }

    pub fn set_loop_running(&self, running: bool) {
        lock(&self.state).loop_running = running;
    }
}

fn offered_actions(table: &SeededTable) -> Vec<TableAction> {
    if table.end_cause.is_some() {
        return Vec::new();
    }
    let has_live_row = table
        .placements
        .last()
        .is_some_and(|placement| placement.released_at_ms.is_none());
    let mut actions = Vec::new();
    if matches!(
        table.health,
        TableHealth::Running | TableHealth::Unresponsive | TableHealth::Crashed
    ) && table.standing_intent.is_none()
    {
        actions.push(TableAction::Restart);
    }
    if has_live_row && table.standing_intent.as_deref() != Some("stop") {
        actions.push(TableAction::Stop);
    }
    if !has_live_row {
        actions.push(TableAction::Close);
    }
    actions
}

fn to_row(table: &SeededTable, loop_running: bool) -> TableRow {
    let health = if loop_running {
        table.health
    } else {
        TableHealth::LoopDown
    };
    TableRow {
        session_id: ids::hex(table.session_id.as_bytes()),
        campaign_id: table.campaign_id.clone(),
        campaign_name: table.campaign_name.clone(),
        host_account_id: ids::account_text(table.host_account_id),
        host_email: table.host_email.clone(),
        health,
        phase: table.phase.clone(),
        funding_state: table.funding_state.clone(),
        ready_at_ms: table.ready_at_ms,
        last_heartbeat_ms: table.last_heartbeat_ms,
        last_phone_seen_ms: table.last_phone_seen_ms,
        machine: table.machine.clone(),
        slot: table.slot,
        generation: table.generation,
        revision: table.revision,
        unclean_releases: table.unclean_releases,
        queue_position: table.queue_position,
        blocked_reason: table.blocked_reason.clone(),
    }
}

fn fleet_summary(state: &State, now_ms: u64) -> TableFleet {
    let mut east1_used = 0_u32;
    let mut east2_used = 0_u32;
    let mut queue_length = 0_u32;
    let mut blocked_count = 0_u32;
    for table in state.tables.values() {
        let live = table
            .placements
            .last()
            .is_some_and(|placement| placement.released_at_ms.is_none());
        if live {
            match table.machine.as_deref() {
                Some("host-east-2") => east2_used += 1,
                Some(_) => east1_used += 1,
                None => {}
            }
        }
        if table.queue_position.is_some() {
            queue_length += 1;
        }
        if table.blocked_reason.is_some() {
            blocked_count += 1;
        }
    }
    TableFleet {
        placer_holder: Some("placer-east-01".to_owned()),
        lease_until_ms: Some(if state.loop_running {
            now_ms.saturating_add(25_000)
        } else {
            now_ms.saturating_sub(45_000)
        }),
        loop_running: state.loop_running,
        machines: vec![
            TableMachineFleet {
                machine: "host-east-1".to_owned(),
                slots_used: east1_used,
                slots_total: 8,
            },
            TableMachineFleet {
                machine: "host-east-2".to_owned(),
                slots_used: east2_used,
                slots_total: 8,
            },
        ],
        queue_length,
        oldest_wait_ms: (queue_length > 0).then_some(14_000),
        blocked_count,
    }
}

fn is_listed_by_default(table: &SeededTable) -> bool {
    if table.end_cause.is_some() {
        return false;
    }
    let has_live_row = table
        .placements
        .last()
        .is_some_and(|placement| placement.released_at_ms.is_none());
    has_live_row || table.queue_position.is_some() || table.health == TableHealth::Crashed
}

impl OperatorTables for FakeOperatorTables {
    async fn list(
        &self,
        health: Option<TableHealth>,
        query: Option<&str>,
    ) -> PortResult<TableListView> {
        let now_ms = self.clock.now_ms();
        let state = lock(&self.state);
        let fleet = fleet_summary(&state, now_ms);
        let needle = query.map(str::trim).filter(|text| !text.is_empty());

        // Exact session-id search reaches any session, listed or not
        // (`planning/live-tables.md` 2.2).
        let exact_session = needle.and_then(|text| ids::session(text).ok());
        let mut rows: Vec<TableRow> = if let Some(session_id) = exact_session {
            state
                .tables
                .get(&session_id)
                .map(|table| to_row(table, state.loop_running))
                .into_iter()
                .collect()
        } else {
            state
                .tables
                .values()
                .filter(|table| is_listed_by_default(table))
                .map(|table| to_row(table, state.loop_running))
                .filter(|row| {
                    if let Some(wanted) = health
                        && row.health != wanted
                    {
                        return false;
                    }
                    if let Some(q) = needle {
                        let q_lower = q.to_ascii_lowercase();
                        return row.session_id.eq_ignore_ascii_case(q)
                            || row.campaign_id.eq_ignore_ascii_case(q)
                            || row.host_account_id.eq_ignore_ascii_case(q)
                            || row.campaign_name.to_ascii_lowercase().contains(&q_lower)
                            || row.host_email.to_ascii_lowercase().contains(&q_lower);
                    }
                    true
                })
                .collect()
        };

        rows.sort_by(|left, right| {
            left.health
                .cmp(&right.health)
                .then_with(|| left.ready_at_ms.cmp(&right.ready_at_ms))
                .then_with(|| left.session_id.cmp(&right.session_id))
        });

        Ok(TableListView {
            now_ms,
            fleet,
            rows,
            truncated: false,
        })
    }

    async fn detail(&self, session: SessionId) -> PortResult<TableDetailView> {
        let now_ms = self.clock.now_ms();
        let state = lock(&self.state);
        let table = state.tables.get(&session).ok_or(PortError::NotFound)?;
        Ok(TableDetailView {
            now_ms,
            row: to_row(table, state.loop_running),
            placements: table.placements.clone(),
            standing_intent: table.standing_intent.clone(),
            intent_id: table.intent_id.clone(),
            intent_age_ms: table.intent_age_ms,
            restart_pending: table.restart_pending,
            start_state: table.start_state.clone(),
            start_attempt: table.start_attempt,
            start_abort_reason: table.start_abort_reason.clone(),
            seated_count: table.seated_count,
            funding_commands: table.funding_commands.clone(),
            end_cause: table.end_cause.clone(),
            offered_actions: offered_actions(table),
        })
    }

    async fn act(
        &self,
        act: OperatorAct,
        session: SessionId,
        action: TableAction,
    ) -> PortResult<ActionOutcome> {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        if let Some(replayed) = state.receipts.replay(act.operator, act.operation) {
            return Ok(replayed);
        }
        let table = state.tables.get_mut(&session).ok_or(PortError::NotFound)?;
        let allowed = offered_actions(table);
        if !allowed.contains(&action) {
            return Err(PortError::NOT_OPENABLE);
        }
        let op_hex = ids::hex(act.operation.as_bytes());
        match action {
            TableAction::Restart => {
                table.generation = table.generation.saturating_add(1);
                table.revision = table.revision.saturating_add(1);
                table.health = TableHealth::Restarting;
                table.standing_intent = Some("restart".to_owned());
                table.intent_id = Some(op_hex.clone());
                table.intent_age_ms = Some(0);
                table.restart_pending = true;
                if let Some(last) = table.placements.last_mut()
                    && last.released_at_ms.is_none()
                {
                    last.state = "draining".to_owned();
                } else {
                    table.placements.push(TablePlacementRow {
                        placement_id: format!(
                            "pl-{}-g{}",
                            &ids::hex(session.as_bytes())[..8],
                            table.generation
                        ),
                        generation: table.generation,
                        state: "placing".to_owned(),
                        machine: Some("host-east-1".to_owned()),
                        slot: Some(3),
                        requested_at_ms: now_ms,
                        ready_at_ms: None,
                        released_at_ms: None,
                        release_cause: None,
                        ended_outcome: None,
                    });
                    table.machine = Some("host-east-1".to_owned());
                    table.slot = Some(3);
                }
            }
            TableAction::Stop => {
                table.revision = table.revision.saturating_add(1);
                table.health = TableHealth::Draining;
                table.standing_intent = Some("stop".to_owned());
                table.intent_id = Some(op_hex.clone());
                table.intent_age_ms = Some(0);
                table.restart_pending = false;
                if let Some(last) = table.placements.last_mut()
                    && last.released_at_ms.is_none()
                {
                    last.state = "released".to_owned();
                    last.released_at_ms = Some(now_ms);
                    last.release_cause = Some("staff_stopped".to_owned());
                    last.ended_outcome = Some("staff_stopped".to_owned());
                }
                table.phase = "asleep".to_owned();
            }
            TableAction::Close => {
                table.revision = table.revision.saturating_add(1);
                table.phase = "ended".to_owned();
                table.queue_position = None;
                table.blocked_reason = None;
                table.end_cause = Some("staff_closed".to_owned());
                table.funding_commands.push(TableFundingCommandRow {
                    seq: table.funding_commands.len() as u64 + 1,
                    operation: op_hex.clone(),
                    state: "queued_close".to_owned(),
                    attempts: 1,
                    age_ms: 0,
                });
            }
        }
        let outcome = ActionOutcome::Done;
        state.receipts.record(act.operator, act.operation, outcome);
        Ok(outcome)
    }
}
