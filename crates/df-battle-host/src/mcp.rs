//! Structured battle log ring buffer ([`LogSink`]), live toggle registry ([`ToggleRegistry`]),
//! and JSON-RPC 2.0 MCP server (`POST /mcp`) for `df-battle-host`.
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::routes::BattleHost;

/// Route where the MCP JSON-RPC 2.0 server is mounted on [`crate::routes::play_router`].
pub const MCP_PATH: &str = "/mcp";

/// Maximum structured log entries retained in [`LogSink`]'s ring buffer.
pub const MAX_LOG_ENTRIES: usize = 500;
/// Maximum number of custom (non-built-in) toggles allowed in [`ToggleRegistry`].
pub const MAX_CUSTOM_TOGGLES: usize = 128;
/// Maximum byte length of a toggle key.
pub const MAX_TOGGLE_KEY_LEN: usize = 64;
/// Maximum byte length of a toggle category.
pub const MAX_TOGGLE_CATEGORY_LEN: usize = 64;
/// Maximum byte length of a toggle description.
pub const MAX_TOGGLE_DESCRIPTION_LEN: usize = 256;

/// Default number of log entries returned by `logs_query` when `limit` is omitted.
const DEFAULT_LOGS_LIMIT: usize = 100;

/// MCP protocol version advertised in `initialize`.
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// One structured battle log entry captured in [`LogSink`] and forwarded to `df_observe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleLogEntry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub subsystem: String,
    pub level: String,
    pub event: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub fields: Map<String, Value>,
}

struct LogSinkState {
    next_seq: u64,
    entries: VecDeque<BattleLogEntry>,
}

/// Bounded structured log ring buffer that forwards every event to `df_observe::record_audit_line`
/// while retaining the most recent [`MAX_LOG_ENTRIES`] entries for live MCP inspection.
pub struct LogSink {
    state: Mutex<LogSinkState>,
}

impl Default for LogSink {
    fn default() -> Self {
        Self::new()
    }
}

impl LogSink {
    /// Creates an empty log ring buffer with capacity [`MAX_LOG_ENTRIES`].
    pub fn new() -> Self {
        Self {
            state: Mutex::new(LogSinkState {
                next_seq: 1,
                entries: VecDeque::with_capacity(MAX_LOG_ENTRIES),
            }),
        }
    }

    /// Records a structured battle event into the ring buffer and forwards it to `df_observe`.
    pub fn record(
        &self,
        subsystem: &str,
        level: &str,
        event: &str,
        message: impl Into<String>,
        fields: Map<String, Value>,
    ) -> BattleLogEntry {
        let message = message.into();
        let timestamp_ms = now_unix_ms();
        let entry = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let seq = state.next_seq;
            state.next_seq = state.next_seq.saturating_add(1);
            let entry = BattleLogEntry {
                seq,
                timestamp_ms,
                subsystem: subsystem.to_owned(),
                level: level.to_owned(),
                event: event.to_owned(),
                message,
                fields,
            };
            if state.entries.len() >= MAX_LOG_ENTRIES {
                state.entries.pop_front();
            }
            state.entries.push_back(entry.clone());
            entry
        };
        df_observe::record_audit_line("BATTLE", format_audit_line(&entry));
        entry
    }

    /// Records a structured battle event without cloning the stored entry for the caller.
    pub(crate) fn record_event(
        &self,
        subsystem: &str,
        level: &str,
        event: &str,
        message: impl Into<String>,
        fields: Map<String, Value>,
    ) {
        let message = message.into();
        let timestamp_ms = now_unix_ms();
        let audit_line = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let seq = state.next_seq;
            state.next_seq = state.next_seq.saturating_add(1);
            let entry = BattleLogEntry {
                seq,
                timestamp_ms,
                subsystem: subsystem.to_owned(),
                level: level.to_owned(),
                event: event.to_owned(),
                message,
                fields,
            };
            let line = format_audit_line(&entry);
            if state.entries.len() >= MAX_LOG_ENTRIES {
                state.entries.pop_front();
            }
            state.entries.push_back(entry);
            line
        };
        df_observe::record_audit_line("BATTLE", audit_line);
    }

    /// Queries retained log entries filtered by optional `subsystem` and `level`, returning up to
    /// `limit` most recent entries in chronological order.
    pub fn query(
        &self,
        subsystem: Option<&str>,
        level: Option<&str>,
        limit: Option<usize>,
    ) -> Vec<BattleLogEntry> {
        let max_items = limit.unwrap_or(DEFAULT_LOGS_LIMIT).min(MAX_LOG_ENTRIES);
        if max_items == 0 {
            return Vec::new();
        }
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut matched: Vec<BattleLogEntry> = state
            .entries
            .iter()
            .rev()
            .filter(|entry| {
                subsystem.is_none_or(|sub| entry.subsystem.eq_ignore_ascii_case(sub))
                    && level.is_none_or(|lvl| entry.level.eq_ignore_ascii_case(lvl))
            })
            .take(max_items)
            .cloned()
            .collect();
        matched.reverse();
        matched
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

fn format_audit_line(entry: &BattleLogEntry) -> String {
    let mut line = String::with_capacity(96 + entry.message.len());
    let _ = write!(
        line,
        "BATTLE subsystem={} level={} event={} seq={}",
        crate::routes::sanitize_log_token(&entry.subsystem),
        crate::routes::sanitize_log_token(&entry.level),
        crate::routes::sanitize_log_token(&entry.event),
        entry.seq
    );
    for (key, value) in &entry.fields {
        let safe_key = crate::routes::sanitize_log_token(key);
        match value {
            Value::String(text) => {
                let _ = write!(line, " {safe_key}={text:?}");
            }
            other => {
                let _ = write!(line, " {safe_key}={other}");
            }
        }
    }
    if !entry.message.is_empty() {
        let _ = write!(line, " message={:?}", entry.message);
    }
    line
}

/// One feature/runtime toggle stored in [`ToggleRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToggleEntry {
    pub key: String,
    pub enabled: bool,
    pub category: String,
    pub description: String,
    pub built_in: bool,
}

/// Why a [`ToggleRegistry`] mutation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToggleError {
    InvalidKey,
    TooLong { field: &'static str, max: usize },
    InvalidField(&'static str),
    LimitReached(usize),
    AlreadyExists(String),
    NotFound(String),
}

impl std::fmt::Display for ToggleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidKey => {
                formatter.write_str("toggle key must be non-empty without whitespace")
            }
            Self::TooLong { field, max } => {
                write!(formatter, "toggle {field} exceeds maximum length of {max}")
            }
            Self::InvalidField(field) => {
                write!(
                    formatter,
                    "toggle {field} contains invalid control characters"
                )
            }
            Self::LimitReached(max) => {
                write!(formatter, "custom toggle limit reached ({max})")
            }
            Self::AlreadyExists(key) => write!(formatter, "toggle '{key}' already exists"),
            Self::NotFound(key) => write!(formatter, "toggle '{key}' not found"),
        }
    }
}

impl std::error::Error for ToggleError {}

/// Thread-safe registry of live battle toggles and dynamic user/agent toggles.
pub struct ToggleRegistry {
    toggles: RwLock<BTreeMap<String, ToggleEntry>>,
}

impl Default for ToggleRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToggleRegistry {
    /// Creates the registry pre-populated with all built-in live battle toggles.
    pub fn new() -> Self {
        let mut map = BTreeMap::new();
        for (key, enabled, category, description) in [
            (
                "paused",
                false,
                "battle",
                "Pause or resume paced ticks across active battle arenas",
            ),
            (
                "narration_enabled",
                true,
                "narration",
                "Enable DM narration cues during live combat",
            ),
            (
                "grpc_streaming",
                true,
                "transport",
                "Enable live gRPC-over-WebSocket WatchBattle and WatchHand streams",
            ),
            (
                "audio_enabled",
                true,
                "audio",
                "Enable battle music and audio cue playback",
            ),
            (
                "fog_of_war",
                true,
                "battle",
                "Enforce server-authoritative 3D line-of-sight fog of war and enemy hiding",
            ),
            (
                "gauntlet_auto_advance",
                false,
                "gauntlet",
                "Automatically advance to the next gauntlet wave on hero victory",
            ),
            (
                "show_debug_telemetry",
                false,
                "diagnostics",
                "Expose verbose debug telemetry in battle views and logs",
            ),
        ] {
            map.insert(
                key.to_owned(),
                ToggleEntry {
                    key: key.to_owned(),
                    enabled,
                    category: category.to_owned(),
                    description: description.to_owned(),
                    built_in: true,
                },
            );
        }
        Self {
            toggles: RwLock::new(map),
        }
    }

    /// Lists all toggles sorted by key, optionally filtered by `category`.
    pub fn list(&self, category: Option<&str>) -> Vec<ToggleEntry> {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .values()
            .filter(|entry| category.is_none_or(|cat| entry.category.eq_ignore_ascii_case(cat)))
            .cloned()
            .collect()
    }

    /// Reads one toggle by `key`.
    pub fn get(&self, key: &str) -> Option<ToggleEntry> {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(key).cloned()
    }

    /// Returns whether `key` exists and is enabled.
    pub fn is_enabled(&self, key: &str) -> bool {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(key).is_some_and(|entry| entry.enabled)
    }

    /// Creates a new custom toggle; rejects empty, duplicate, oversized, or excessive keys.
    pub fn create(
        &self,
        key: String,
        enabled: bool,
        category: String,
        description: String,
    ) -> Result<ToggleEntry, ToggleError> {
        let key = key.trim().to_owned();
        if key.is_empty() || key.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
            return Err(ToggleError::InvalidKey);
        }
        if key.len() > MAX_TOGGLE_KEY_LEN {
            return Err(ToggleError::TooLong {
                field: "key",
                max: MAX_TOGGLE_KEY_LEN,
            });
        }
        let category_trimmed = category.trim();
        if category_trimmed.len() > MAX_TOGGLE_CATEGORY_LEN {
            return Err(ToggleError::TooLong {
                field: "category",
                max: MAX_TOGGLE_CATEGORY_LEN,
            });
        }
        if category_trimmed.chars().any(char::is_control) {
            return Err(ToggleError::InvalidField("category"));
        }
        if description.len() > MAX_TOGGLE_DESCRIPTION_LEN {
            return Err(ToggleError::TooLong {
                field: "description",
                max: MAX_TOGGLE_DESCRIPTION_LEN,
            });
        }
        if description.chars().any(char::is_control) {
            return Err(ToggleError::InvalidField("description"));
        }
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.contains_key(&key) {
            return Err(ToggleError::AlreadyExists(key));
        }
        let custom_count = guard.values().filter(|entry| !entry.built_in).count();
        if custom_count >= MAX_CUSTOM_TOGGLES {
            return Err(ToggleError::LimitReached(MAX_CUSTOM_TOGGLES));
        }
        let entry = ToggleEntry {
            key: key.clone(),
            enabled,
            category: if category_trimmed.is_empty() {
                "custom".to_owned()
            } else {
                category_trimmed.to_owned()
            },
            description,
            built_in: false,
        };
        guard.insert(key, entry.clone());
        Ok(entry)
    }

    /// Updates `enabled`, `description`, and/or `category` of an existing toggle.
    /// Returns `(updated_entry, previous_enabled)`.
    pub fn update(
        &self,
        key: &str,
        enabled: Option<bool>,
        description: Option<String>,
        category: Option<String>,
    ) -> Result<(ToggleEntry, bool), ToggleError> {
        if let Some(ref desc) = description {
            if desc.len() > MAX_TOGGLE_DESCRIPTION_LEN {
                return Err(ToggleError::TooLong {
                    field: "description",
                    max: MAX_TOGGLE_DESCRIPTION_LEN,
                });
            }
            if desc.chars().any(char::is_control) {
                return Err(ToggleError::InvalidField("description"));
            }
        }
        if let Some(ref cat) = category {
            let trimmed = cat.trim();
            if trimmed.len() > MAX_TOGGLE_CATEGORY_LEN {
                return Err(ToggleError::TooLong {
                    field: "category",
                    max: MAX_TOGGLE_CATEGORY_LEN,
                });
            }
            if trimmed.chars().any(char::is_control) {
                return Err(ToggleError::InvalidField("category"));
            }
        }
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = guard.get_mut(key) else {
            return Err(ToggleError::NotFound(key.to_owned()));
        };
        let previous = entry.enabled;
        if let Some(enabled) = enabled {
            entry.enabled = enabled;
        }
        if let Some(description) = description {
            entry.description = description;
        }
        if let Some(category) = category
            && !category.trim().is_empty()
        {
            entry.category = category.trim().to_owned();
        }
        Ok((entry.clone(), previous))
    }

    /// Updates a toggle's `enabled` state silently when driven from non-MCP routes (for example,
    /// dev pause).
    pub fn set_enabled_if_present(&self, key: &str, enabled: bool) {
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.get_mut(key) {
            entry.enabled = enabled;
        }
    }

    /// Deletes a toggle by `key`, returning the removed entry.
    pub fn delete(&self, key: &str) -> Result<ToggleEntry, ToggleError> {
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .remove(key)
            .ok_or_else(|| ToggleError::NotFound(key.to_owned()))
    }
}

#[derive(Deserialize)]
pub(crate) struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Axum handler for `POST /mcp`, serving JSON-RPC 2.0 MCP requests.
pub(crate) async fn handle_mcp(
    State(host): State<std::sync::Arc<BattleHost>>,
    Json(request): Json<JsonRpcRequest>,
) -> Response {
    if request.jsonrpc != "2.0" {
        let id = request.id.unwrap_or(Value::Null);
        return Json(JsonRpcResponse::err(
            id,
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ))
        .into_response();
    }

    // Notifications carry no `id` and require no JSON-RPC response body.
    if request.method == "notifications/initialized" || request.method.starts_with("notifications/")
    {
        if let Some(id) = request.id {
            return Json(JsonRpcResponse::ok(id, json!({}))).into_response();
        }
        return StatusCode::ACCEPTED.into_response();
    }

    let id = request.id.unwrap_or(Value::Null);
    let response = match request.method.as_str() {
        "initialize" => JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "df-battle-host",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(id, json!({ "tools": tool_definitions() })),
        "tools/call" => dispatch_tool_call(&host, id, request.params).await,
        other => JsonRpcResponse::err(id, -32601, format!("Method not found: {other}")),
    };
    Json(response).into_response()
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "toggle_list",
            "description": concat!(
                "List all battle host toggles with key, enabled state, category, ",
                "description, and built_in flag."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "description": "Optional category filter"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_get",
            "description": "Get a single battle host toggle by key.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Toggle key" }
                },
                "required": ["key"],
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_create",
            "description": "Create a new custom toggle; rejects duplicate or empty keys.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Unique toggle key" },
                    "enabled": { "type": "boolean", "description": "Initial enabled state" },
                    "category": { "type": "string", "description": "Toggle category" },
                    "description": { "type": "string", "description": "Human-readable description" }
                },
                "required": ["key", "enabled"],
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_update",
            "description": concat!(
                "Update an existing toggle's enabled state, description, or category, ",
                "propagating live battle state changes and notifying gRPC watchers."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Toggle key to update" },
                    "enabled": { "type": "boolean", "description": "New enabled state" },
                    "description": { "type": "string", "description": "Updated description" },
                    "category": { "type": "string", "description": "Updated category" }
                },
                "required": ["key"],
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_delete",
            "description": "Delete a toggle by key.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Toggle key to delete" }
                },
                "required": ["key"],
                "additionalProperties": false
            }
        },
        {
            "name": "logs_query",
            "description": "Query recent structured battle logs from the host ring buffer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subsystem": {
                        "type": "string",
                        "description": concat!(
                            "Optional subsystem filter ",
                            "(arena, grpc, hand, gauntlet, narration, mcp)"
                        )
                    },
                    "level": {
                        "type": "string",
                        "description": "Optional log level filter (debug, info, warn, error)"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Maximum number of entries to return"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "pricing_margin_get",
            "description": "Read the live battle-host profit margin in basis points.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "pricing_margin_set",
            "description": "Update the live battle-host profit margin in basis points (0..=10000).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "profit_margin_bps": { "type": "integer", "minimum": 0, "maximum": 10000 }
                },
                "required": ["profit_margin_bps"],
                "additionalProperties": false
            }
        },
        {
            "name": "battle_state",
            "description": "Inspect live runtime battle state: active map, preset, available maps, running arenas, turn order, and combatants.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "level": { "type": "string", "description": "Optional level id (defaults to active level)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "battle_config_set",
            "description": "Switch active map (level) and/or encounter preset at runtime without restarting df-battle.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "level": { "type": "string", "description": "Level id to make active (e.g. b0ff3cb9, fb3b5ed5, 34eb266d, 58d333ae, 942c5f7e)" },
                    "preset": { "type": "string", "description": "Encounter preset name (e.g. duel_1v1, warband, spell_duel, default); empty string clears to script default" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "battle_control",
            "description": "Control live battle playback: pause, resume, step one turn, or reset.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["pause", "resume", "step", "reset"] },
                    "level": { "type": "string", "description": "Optional level id (defaults to active level)" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "battle_combatant_add",
            "description": "Spawn a hero or enemy into a running battle at runtime and splice it into initiative order.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "level": { "type": "string", "description": "Optional level id (defaults to active level)" },
                    "side": { "type": "string", "enum": ["heroes", "enemies"] },
                    "entry": { "type": "object", "description": "Combatant entry ({ id, name, class/level or kind, optional col/row })" }
                },
                "required": ["side", "entry"],
                "additionalProperties": false
            }
        },
        {
            "name": "battle_combatant_remove",
            "description": "Remove any combatant from a running battle at runtime.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "level": { "type": "string", "description": "Optional level id (defaults to active level)" },
                    "id": { "type": "string", "description": "Combatant id to remove" }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        },
        {
            "name": "battle_player_control",
            "description": "Claim, release, inspect legal choices, act, or roll for any hero at runtime.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "level": { "type": "string", "description": "Optional level id (defaults to active level)" },
                    "action": { "type": "string", "enum": ["view", "claim", "release", "act", "roll"] },
                    "hero": { "type": "string", "description": "Hero id (optional for view)" },
                    "option": { "description": "OptionId for action=act (from view's legal choices)" },
                    "roll": { "type": "integer", "description": "Roll stamp for action=roll" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "battle_replays",
            "description": "List saved test replays, load a replay onto a level, seek by step/event/turns/end, or resume live play.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "load", "seek", "resume"] },
                    "level": { "type": "string", "description": "Optional level id (defaults to active level)" },
                    "id": { "type": "string", "description": "Replay id for action=load" },
                    "step": { "type": "integer", "minimum": 0 },
                    "event": { "type": "integer", "minimum": 0 },
                    "steps": { "type": "integer" },
                    "turns": { "type": "integer" },
                    "end": { "type": "boolean" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }
    ])
}

#[derive(Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Deserialize)]
struct ToggleListArgs {
    #[serde(default)]
    category: Option<String>,
}

#[derive(Deserialize)]
struct ToggleKeyArgs {
    key: String,
}

#[derive(Deserialize)]
struct ToggleCreateArgs {
    key: String,
    enabled: bool,
    #[serde(default)]
    category: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
struct ToggleUpdateArgs {
    key: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Deserialize)]
struct LogsQueryArgs {
    #[serde(default)]
    subsystem: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PricingMarginSetArgs {
    profit_margin_bps: u32,
}

#[derive(Default, Deserialize)]
struct BattleStateArgs {
    #[serde(default)]
    level: Option<String>,
}

#[derive(Default, Deserialize)]
struct BattleConfigSetArgs {
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    preset: Option<String>,
}

#[derive(Deserialize)]
struct BattleControlArgs {
    action: String,
    #[serde(default)]
    level: Option<String>,
}

#[derive(Deserialize)]
struct BattleCombatantAddArgs {
    #[serde(default)]
    level: Option<String>,
    side: String,
    entry: Value,
}

#[derive(Deserialize)]
struct BattleCombatantRemoveArgs {
    #[serde(default)]
    level: Option<String>,
    id: String,
}

#[derive(Deserialize)]
struct BattlePlayerControlArgs {
    #[serde(default)]
    level: Option<String>,
    action: String,
    #[serde(default)]
    hero: Option<String>,
    #[serde(default)]
    option: Option<df_battle_hand::wire::OptionId>,
    #[serde(default)]
    roll: Option<u64>,
}

#[derive(Deserialize)]
struct BattleReplaysArgs {
    action: String,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    step: Option<u32>,
    #[serde(default)]
    event: Option<u64>,
    #[serde(default)]
    steps: Option<i32>,
    #[serde(default)]
    turns: Option<i32>,
    #[serde(default)]
    end: Option<bool>,
}

fn tool_ok(payload: Value) -> Value {
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": payload,
        "isError": false
    })
}

fn tool_error(message: impl Into<String>) -> Value {
    let message = message.into();
    json!({
        "content": [{ "type": "text", "text": message }],
        "structuredContent": { "error": message },
        "isError": true
    })
}

fn parse_args<T: for<'de> Deserialize<'de>>(arguments: Value) -> Result<T, String> {
    let value = if arguments.is_null() {
        Value::Object(Map::new())
    } else {
        arguments
    };
    serde_json::from_value(value).map_err(|error| format!("invalid arguments: {error}"))
}

async fn dispatch_tool_call(
    host: &BattleHost,
    id: Value,
    params: Option<Value>,
) -> JsonRpcResponse {
    let Some(params) = params else {
        return JsonRpcResponse::err(id, -32602, "Invalid params: missing tool call params");
    };
    let call: ToolCallParams = match serde_json::from_value(params) {
        Ok(call) => call,
        Err(error) => {
            return JsonRpcResponse::err(id, -32602, format!("Invalid params: {error}"));
        }
    };

    let result = match call.name.as_str() {
        "toggle_list" => match parse_args::<ToggleListArgs>(call.arguments) {
            Ok(args) => {
                let toggles = host.toggles().list(args.category.as_deref());
                tool_ok(json!({ "toggles": toggles }))
            }
            Err(error) => tool_error(error),
        },
        "toggle_get" => match parse_args::<ToggleKeyArgs>(call.arguments) {
            Ok(args) => match host.toggles().get(&args.key) {
                Some(toggle) => tool_ok(json!({ "toggle": toggle })),
                None => tool_error(ToggleError::NotFound(args.key).to_string()),
            },
            Err(error) => tool_error(error),
        },
        "toggle_create" => match parse_args::<ToggleCreateArgs>(call.arguments) {
            Ok(args) => {
                match host
                    .toggles()
                    .create(args.key, args.enabled, args.category, args.description)
                {
                    Ok(toggle) => {
                        let mut fields = Map::new();
                        fields.insert("key".to_owned(), json!(toggle.key));
                        fields.insert("enabled".to_owned(), json!(toggle.enabled));
                        fields.insert("category".to_owned(), json!(toggle.category));
                        host.log_structured(
                            "mcp",
                            "info",
                            "toggle_create",
                            format!("created toggle {}", toggle.key),
                            fields,
                        );
                        host.notify_state_changed();
                        tool_ok(json!({ "toggle": toggle }))
                    }
                    Err(error) => tool_error(error.to_string()),
                }
            }
            Err(error) => tool_error(error),
        },
        "toggle_update" => match parse_args::<ToggleUpdateArgs>(call.arguments) {
            Ok(args) => {
                match host.toggles().update(
                    &args.key,
                    args.enabled,
                    args.description,
                    args.category,
                ) {
                    Ok((toggle, previous_enabled)) => {
                        let affected_arenas = host.apply_live_toggle(&toggle).await;
                        let mut fields = Map::new();
                        fields.insert("key".to_owned(), json!(toggle.key));
                        fields.insert("enabled".to_owned(), json!(toggle.enabled));
                        fields.insert("previous_enabled".to_owned(), json!(previous_enabled));
                        fields.insert("category".to_owned(), json!(toggle.category));
                        fields.insert("affected_arenas".to_owned(), json!(affected_arenas));
                        host.log_structured(
                            "mcp",
                            "info",
                            "toggle_update",
                            format!("updated toggle {}={}", toggle.key, toggle.enabled),
                            fields,
                        );
                        host.notify_state_changed();
                        tool_ok(json!({
                            "toggle": toggle,
                            "affected_arenas": affected_arenas
                        }))
                    }
                    Err(error) => tool_error(error.to_string()),
                }
            }
            Err(error) => tool_error(error),
        },
        "toggle_delete" => match parse_args::<ToggleKeyArgs>(call.arguments) {
            Ok(args) => match host.toggles().delete(&args.key) {
                Ok(deleted) => {
                    let mut fields = Map::new();
                    fields.insert("key".to_owned(), json!(deleted.key));
                    fields.insert("built_in".to_owned(), json!(deleted.built_in));
                    host.log_structured(
                        "mcp",
                        "info",
                        "toggle_delete",
                        format!("deleted toggle {}", deleted.key),
                        fields,
                    );
                    host.notify_state_changed();
                    tool_ok(json!({ "deleted": deleted }))
                }
                Err(error) => tool_error(error.to_string()),
            },
            Err(error) => tool_error(error),
        },
        "logs_query" => match parse_args::<LogsQueryArgs>(call.arguments) {
            Ok(args) => {
                let entries = host.log_sink().query(
                    args.subsystem.as_deref(),
                    args.level.as_deref(),
                    args.limit,
                );
                let count = entries.len();
                tool_ok(json!({ "count": count, "entries": entries }))
            }
            Err(error) => tool_error(error),
        },
        "pricing_margin_get" => tool_ok(json!({
            "profit_margin_bps": crate::spend::profit_margin_bps(),
            "default_margin_bps": df_commerce::margin::DEFAULT_PROFIT_MARGIN_BPS,
            "max_margin_bps": df_commerce::margin::MAX_PROFIT_MARGIN_BPS,
        })),
        "pricing_margin_set" => match parse_args::<PricingMarginSetArgs>(call.arguments) {
            Ok(args) => match crate::spend::set_profit_margin_bps(args.profit_margin_bps) {
                Ok(previous) => {
                    let mut fields = Map::new();
                    fields.insert("previous_bps".to_owned(), json!(previous));
                    fields.insert(
                        "profit_margin_bps".to_owned(),
                        json!(args.profit_margin_bps),
                    );
                    host.log_structured(
                        "admin",
                        "info",
                        "margin_updated",
                        format!(
                            "updated profit margin from {previous} bps to {} bps",
                            args.profit_margin_bps
                        ),
                        fields,
                    );
                    tool_ok(json!({
                        "previous_margin_bps": previous,
                        "profit_margin_bps": crate::spend::profit_margin_bps(),
                    }))
                }
                Err(error) => tool_error(error.to_string()),
            },
            Err(error) => tool_error(error),
        },
        "battle_state" => match parse_args::<BattleStateArgs>(call.arguments) {
            Ok(args) => {
                let catalog_levels: Vec<Value> = host
                    .catalog()
                    .list()
                    .levels
                    .into_iter()
                    .map(|l| json!({ "id": l.id, "name": l.name }))
                    .collect();
                let running_levels = host.running_level_ids().await;
                match host.ensure_level_arena(args.level.as_deref()).await {
                    Ok((level, arena)) => match arena.snapshot().await {
                        Ok(snap) => tool_ok(json!({
                            "active_level": host.active_level(),
                            "active_preset": host.active_preset(),
                            "levels": catalog_levels,
                            "running_levels": running_levels,
                            "level": level,
                            "paused": arena.paused(),
                            "preset": arena.preset(),
                            "snapshot": snap,
                        })),
                        Err(error) => tool_error(error.to_string()),
                    },
                    Err(error) => tool_error(error),
                }
            }
            Err(error) => tool_error(error),
        },
        "battle_config_set" => match parse_args::<BattleConfigSetArgs>(call.arguments) {
            Ok(args) => {
                let mut switched_level = None;
                if let Some(raw_level) = args.level.as_deref() {
                    let trimmed = raw_level.trim();
                    let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                    if let Err(error) = host.set_active_level(next.clone()) {
                        return JsonRpcResponse::ok(id, tool_error(error));
                    }
                    switched_level = next;
                }
                if let Some(raw_preset) = args.preset.as_deref() {
                    let trimmed = raw_preset.trim();
                    host.set_active_preset((!trimmed.is_empty()).then(|| trimmed.to_owned()));
                }
                let restarted = if let Some(level) = switched_level.as_deref() {
                    host.restart_running(Some(level)).await
                } else if args.preset.is_some() {
                    host.restart_running(None).await
                } else {
                    Ok(Vec::new())
                };
                match restarted {
                    Ok(restarted) => {
                        host.notify_state_changed();
                        tool_ok(json!({
                            "active_level": host.active_level(),
                            "active_preset": host.active_preset(),
                            "restarted": restarted,
                        }))
                    }
                    Err(error) => tool_error(error),
                }
            }
            Err(error) => tool_error(error),
        },
        "battle_control" => match parse_args::<BattleControlArgs>(call.arguments) {
            Ok(args) => match host.ensure_level_arena(args.level.as_deref()).await {
                Ok((level, arena)) => match args.action.as_str() {
                    "pause" => {
                        let paused = arena.set_paused(Some(true));
                        host.notify_state_changed();
                        tool_ok(json!({ "level": level, "paused": paused }))
                    }
                    "resume" => {
                        let paused = arena.set_paused(Some(false));
                        host.notify_state_changed();
                        tool_ok(json!({ "level": level, "paused": paused }))
                    }
                    "step" => match arena.step().await {
                        Ok(()) => {
                            host.notify_state_changed();
                            tool_ok(json!({ "level": level, "stepped": true }))
                        }
                        Err(error) => tool_error(error.to_string()),
                    },
                    "reset" => match host.restart_running(Some(&level)).await {
                        Ok(levels) => {
                            host.notify_state_changed();
                            tool_ok(json!({ "level": level, "reset": levels }))
                        }
                        Err(error) => tool_error(error),
                    },
                    other => tool_error(format!("unknown control action {other:?}")),
                },
                Err(error) => tool_error(error),
            },
            Err(error) => tool_error(error),
        },
        "battle_combatant_add" => match parse_args::<BattleCombatantAddArgs>(call.arguments) {
            Ok(args) => match host.ensure_level_arena(args.level.as_deref()).await {
                Ok((level, arena)) => match arena.add_combatant(args.entry, args.side).await {
                    Ok(combatant) => {
                        host.notify_state_changed();
                        tool_ok(json!({ "level": level, "combatant": combatant }))
                    }
                    Err(error) => tool_error(error.to_string()),
                },
                Err(error) => tool_error(error),
            },
            Err(error) => tool_error(error),
        },
        "battle_combatant_remove" => {
            match parse_args::<BattleCombatantRemoveArgs>(call.arguments) {
                Ok(args) => match host.ensure_level_arena(args.level.as_deref()).await {
                    Ok((level, arena)) => match arena.remove_combatant(args.id).await {
                        Ok(removed) => {
                            host.notify_state_changed();
                            tool_ok(json!({ "level": level, "removed": removed }))
                        }
                        Err(error) => tool_error(error.to_string()),
                    },
                    Err(error) => tool_error(error),
                },
                Err(error) => tool_error(error),
            }
        }
        "battle_player_control" => match parse_args::<BattlePlayerControlArgs>(call.arguments) {
            Ok(args) => match host.ensure_level_arena(args.level.as_deref()).await {
                Ok((level, arena)) => {
                    let input = match args.action.as_str() {
                        "view" => Ok(None),
                        "claim" => Ok(Some(crate::hand::HandInput::Claim)),
                        "release" => Ok(Some(crate::hand::HandInput::Release)),
                        "act" => args
                            .option
                            .map(|opt| Some(crate::hand::HandInput::Act(opt)))
                            .ok_or_else(|| "action=act requires option".to_owned()),
                        "roll" => args
                            .roll
                            .map(|stamp| Some(crate::hand::HandInput::Roll(stamp)))
                            .ok_or_else(|| "action=roll requires roll".to_owned()),
                        other => Err(format!("unknown player control action {other:?}")),
                    };
                    match input {
                        Ok(input) => match arena.hand(args.hero, input).await {
                            Ok(answer) => {
                                if answer.outcome.is_ok() {
                                    host.notify_state_changed();
                                }
                                let outcome = match answer.outcome {
                                    Ok(()) => json!("ok"),
                                    Err(error) => json!({ "error": error.to_string() }),
                                };
                                tool_ok(json!({
                                    "level": level,
                                    "outcome": outcome,
                                    "view": answer.view,
                                }))
                            }
                            Err(error) => tool_error(error.to_string()),
                        },
                        Err(error) => tool_error(error),
                    }
                }
                Err(error) => tool_error(error),
            },
            Err(error) => tool_error(error),
        },
        "battle_replays" => match parse_args::<BattleReplaysArgs>(call.arguments) {
            Ok(args) => match args.action.as_str() {
                "list" => {
                    let dir = host.replays_directory();
                    let level = args.level.clone();
                    match tokio::task::spawn_blocking(move || {
                        crate::replay::list_replays(&dir, level.as_deref())
                    })
                    .await
                    {
                        Ok(list) => tool_ok(json!({ "replays": list })),
                        Err(error) => tool_error(error.to_string()),
                    }
                }
                "load" => {
                    let Some(replay_id) = args.id.as_deref().filter(|s| !s.is_empty()) else {
                        return JsonRpcResponse::ok(id, tool_error("action=load requires id"));
                    };
                    let level = match args
                        .level
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .or_else(|| host.active_level())
                        .or_else(|| {
                            host.catalog()
                                .list()
                                .levels
                                .into_iter()
                                .next()
                                .map(|l| l.id)
                        }) {
                        Some(level) => level,
                        None => return JsonRpcResponse::ok(id, tool_error("no levels available")),
                    };
                    match host.load_replay_by_id(&level, replay_id).await {
                        Ok(arena) => match arena.timeline().await {
                            Ok(view) => {
                                host.notify_state_changed();
                                tool_ok(json!({ "level": level, "timeline": view }))
                            }
                            Err(error) => tool_error(error.to_string()),
                        },
                        Err(error) => tool_error(error),
                    }
                }
                "seek" => {
                    let target = if args.end == Some(true) {
                        Some(df_battlefield::timeline::SeekTarget::End)
                    } else if let Some(step) = args.step {
                        Some(df_battlefield::timeline::SeekTarget::Step(step))
                    } else if let Some(event) = args.event {
                        Some(df_battlefield::timeline::SeekTarget::Event(event))
                    } else if let Some(steps) = args.steps {
                        Some(df_battlefield::timeline::SeekTarget::Steps(steps))
                    } else {
                        args.turns.map(df_battlefield::timeline::SeekTarget::Turns)
                    };
                    let Some(target) = target else {
                        return JsonRpcResponse::ok(
                            id,
                            tool_error(
                                "action=seek requires step, event, steps, turns, or end=true",
                            ),
                        );
                    };
                    match host.ensure_level_arena(args.level.as_deref()).await {
                        Ok((level, arena)) => match arena.seek(target).await {
                            Ok(view) => {
                                host.notify_state_changed();
                                tool_ok(json!({ "level": level, "timeline": view }))
                            }
                            Err(error) => tool_error(error.to_string()),
                        },
                        Err(error) => tool_error(error),
                    }
                }
                "resume" => match host.ensure_level_arena(args.level.as_deref()).await {
                    Ok((level, arena)) => match arena.resume().await {
                        Ok(view) => {
                            host.notify_state_changed();
                            tool_ok(json!({ "level": level, "timeline": view }))
                        }
                        Err(error) => tool_error(error.to_string()),
                    },
                    Err(error) => tool_error(error),
                },
                other => tool_error(format!("unknown replays action {other:?}")),
            },
            Err(error) => tool_error(error),
        },
        other => {
            return JsonRpcResponse::err(id, -32602, format!("Unknown tool: {other}"));
        }
    };

    JsonRpcResponse::ok(id, result)
}
