use serde::{Deserialize, Serialize};

// Live tables (admin controls phase D, `planning/live-tables.md`).

/// Health of a live table row, ordered worst first (`planning/live-tables.md` section 2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableHealth {
    LoopDown,
    Unresponsive,
    Stopping,
    Crashed,
    WaitingOnFunding,
    Restarting,
    Starting,
    Draining,
    Running,
}

impl TableHealth {
    pub const ALL: [Self; 9] = [
        Self::LoopDown,
        Self::Unresponsive,
        Self::Stopping,
        Self::Crashed,
        Self::WaitingOnFunding,
        Self::Restarting,
        Self::Starting,
        Self::Draining,
        Self::Running,
    ];

    pub const fn query_value(self) -> &'static str {
        match self {
            Self::LoopDown => "loop_down",
            Self::Unresponsive => "unresponsive",
            Self::Stopping => "stopping",
            Self::Crashed => "crashed",
            Self::WaitingOnFunding => "waiting_on_funding",
            Self::Restarting => "restarting",
            Self::Starting => "starting",
            Self::Draining => "draining",
            Self::Running => "running",
        }
    }

    pub fn from_query(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|health| health.query_value() == value)
    }
}

/// Slot occupancy of one table-host machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableMachineFleet {
    pub machine: String,
    pub slots_used: u32,
    pub slots_total: u32,
}

/// Fleet header computed over all rows (`planning/live-tables.md` section 2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableFleet {
    pub placer_holder: Option<String>,
    pub lease_until_ms: Option<u64>,
    pub loop_running: bool,
    pub machines: Vec<TableMachineFleet>,
    pub queue_length: u32,
    pub oldest_wait_ms: Option<u64>,
    pub blocked_count: u32,
}

/// One row of the Live tables list (`planning/live-tables.md` section 2.2).
/// Never carries game content, secrets, ports, fences, or player names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRow {
    pub session_id: String,
    pub campaign_id: String,
    pub campaign_name: String,
    pub host_account_id: String,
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
}

/// `GET /app/api/admin/tables`: fleet header plus bounded, sorted table rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableListView {
    pub now_ms: u64,
    pub fleet: TableFleet,
    pub rows: Vec<TableRow>,
    pub truncated: bool,
}

/// One placement history row for a session (`planning/live-tables.md` section 2.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablePlacementRow {
    pub placement_id: String,
    pub generation: u32,
    pub state: String,
    pub machine: Option<String>,
    pub slot: Option<u32>,
    pub requested_at_ms: u64,
    pub ready_at_ms: Option<u64>,
    pub released_at_ms: Option<u64>,
    pub release_cause: Option<String>,
    pub ended_outcome: Option<String>,
}

/// One funding command row for a session (no amounts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableFundingCommandRow {
    pub seq: u64,
    pub operation: String,
    pub state: String,
    pub attempts: u32,
    pub age_ms: u64,
}

/// Staff actions on a live table (`planning/live-tables.md` section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableAction {
    Restart,
    Stop,
    Close,
}

impl TableAction {
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Restart => "restart",
            Self::Stop => "stop",
            Self::Close => "close",
        }
    }
}

/// `GET /app/api/admin/tables/{session_id}`: full diagnostic state for one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDetailView {
    pub now_ms: u64,
    pub row: TableRow,
    pub placements: Vec<TablePlacementRow>,
    pub standing_intent: Option<String>,
    pub intent_id: Option<String>,
    pub intent_age_ms: Option<u64>,
    pub restart_pending: bool,
    pub start_state: Option<String>,
    pub start_attempt: Option<u32>,
    pub start_abort_reason: Option<String>,
    pub seated_count: Option<u32>,
    pub funding_commands: Vec<TableFundingCommandRow>,
    pub end_cause: Option<String>,
    pub offered_actions: Vec<TableAction>,
}

/// `POST /app/api/admin/tables/{session_id}/{restart|stop|close}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableActionRequest {
    pub reason: String,
    pub operation: String,
    #[serde(default)]
    pub code: Option<String>,
}
