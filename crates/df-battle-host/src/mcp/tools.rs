//! MCP tool schemas, argument types, dispatch logic, dev-mode root-jailed Battle Lua script CRUD
//! with atomic rollback verification, and uniform `LogSink` audit logging.
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use df_battle_script::{BattleConfig, BattleRuntime, FlatGrid};

use crate::routes::BattleHost;

use super::JsonRpcResponse;
use super::toggles::ToggleError;

/// Maximum byte size allowed for reading or writing a dev-mode Battle Lua script (`256 KiB`).
const MAX_LUA_SCRIPT_BYTES: usize = 256 * 1024;
/// Maximum number of `.lua` entries returned by `battle_lua_list`.
const MAX_LUA_LIST_FILES: usize = 2_048;
/// Allowlisted top-level directories under `host.assets_directory()` for Battle Lua CRUD.
const ALLOWED_LUA_ROOTS: [&str; 3] = ["scripts", "rules", "data"];
/// Core Lua entrypoints that `battle_lua_delete` refuses to delete.
const PROTECTED_LUA_ENTRYPOINTS: [&str; 3] = [
    "scripts/turns.lua",
    "scripts/encounter.lua",
    "rules/init.lua",
];

/// Monotonic suffix for temporary files written during atomic Lua replacement.
static NEXT_LUA_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Serializes mutating Battle Lua writes/deletes so verification and rollback never interleave.
fn lua_mutation_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Records a uniform `MCP` audit entry into [`crate::mcp::LogSink`].
fn audit_mcp(
    host: &BattleHost,
    level: &str,
    event: &str,
    message: impl Into<String>,
    fields: Map<String, Value>,
) {
    let _ = host.log_sink().record("MCP", level, event, message, fields);
}

pub(super) fn tool_definitions() -> Value {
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
        },
        {
            "name": "battle_lua_list",
            "description": "List .lua script files under battle assets (scripts/, rules/, data/) with byte size and modified_ms.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": {
                        "type": "string",
                        "enum": ["scripts", "rules", "data"],
                        "description": "Optional root subdirectory filter"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "battle_lua_read",
            "description": "Read a root-jailed .lua file under battle assets (scripts/, rules/, data/).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relative POSIX path under scripts/, rules/, or data/ ending in .lua"
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "battle_lua_write",
            "description": concat!(
                "Atomically write a root-jailed .lua file (<= 256 KiB) under scripts/, rules/, ",
                "or data/, verify battle script reload/tick, and roll back if a script_error occurs."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relative POSIX path under scripts/, rules/, or data/ ending in .lua"
                    },
                    "content": {
                        "type": "string",
                        "description": "UTF-8 Lua source text (<= 256 KiB)"
                    },
                    "level": {
                        "type": "string",
                        "description": "Optional level id context for reload/tick verification"
                    }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "battle_lua_delete",
            "description": concat!(
                "Delete a root-jailed .lua file under scripts/, rules/, or data/ (refusing core ",
                "entrypoints scripts/turns.lua, scripts/encounter.lua, rules/init.lua), verifying ",
                "reload/tick and rolling back on script_error."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relative POSIX path under scripts/, rules/, or data/ ending in .lua"
                    },
                    "level": {
                        "type": "string",
                        "description": "Optional level id context for reload/tick verification"
                    }
                },
                "required": ["path"],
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

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct BattleLuaListArgs {
    #[serde(default)]
    directory: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BattleLuaReadArgs {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BattleLuaWriteArgs {
    path: String,
    content: String,
    #[serde(default)]
    level: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BattleLuaDeleteArgs {
    path: String,
    #[serde(default)]
    level: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct LuaFileListing {
    path: String,
    bytes: u64,
    modified_ms: u64,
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

pub(super) async fn dispatch_tool_call(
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
                let requested_key = args.key.clone();
                match host
                    .toggles()
                    .create(args.key, args.enabled, args.category, args.description)
                {
                    Ok(toggle) => {
                        let mut fields = Map::new();
                        fields.insert("key".to_owned(), json!(toggle.key));
                        fields.insert("enabled".to_owned(), json!(toggle.enabled));
                        fields.insert("category".to_owned(), json!(toggle.category));
                        audit_mcp(
                            host,
                            "info",
                            "toggle_create",
                            format!("created toggle {}", toggle.key),
                            fields,
                        );
                        host.notify_state_changed();
                        tool_ok(json!({ "toggle": toggle }))
                    }
                    Err(error) => {
                        let mut fields = Map::new();
                        fields.insert("key".to_owned(), json!(requested_key));
                        fields.insert("error".to_owned(), json!(error.to_string()));
                        audit_mcp(
                            host,
                            "warn",
                            "toggle_create",
                            format!("rejected toggle_create: {error}"),
                            fields,
                        );
                        tool_error(error.to_string())
                    }
                }
            }
            Err(error) => tool_error(error),
        },
        "toggle_update" => match parse_args::<ToggleUpdateArgs>(call.arguments) {
            Ok(args) => {
                let requested_key = args.key.clone();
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
                        audit_mcp(
                            host,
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
                    Err(error) => {
                        let mut fields = Map::new();
                        fields.insert("key".to_owned(), json!(requested_key));
                        fields.insert("error".to_owned(), json!(error.to_string()));
                        audit_mcp(
                            host,
                            "warn",
                            "toggle_update",
                            format!("rejected toggle_update: {error}"),
                            fields,
                        );
                        tool_error(error.to_string())
                    }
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
                    audit_mcp(
                        host,
                        "info",
                        "toggle_delete",
                        format!("deleted toggle {}", deleted.key),
                        fields,
                    );
                    host.notify_state_changed();
                    tool_ok(json!({ "deleted": deleted }))
                }
                Err(error) => {
                    let mut fields = Map::new();
                    fields.insert("key".to_owned(), json!(args.key));
                    fields.insert("error".to_owned(), json!(error.to_string()));
                    audit_mcp(
                        host,
                        "warn",
                        "toggle_delete",
                        format!("rejected toggle_delete: {error}"),
                        fields,
                    );
                    tool_error(error.to_string())
                }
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
        "battle_config_set" => handle_battle_config_set(host, call.arguments).await,
        "battle_control" => handle_battle_control(host, call.arguments).await,
        "battle_combatant_add" => handle_battle_combatant_add(host, call.arguments).await,
        "battle_combatant_remove" => handle_battle_combatant_remove(host, call.arguments).await,
        "battle_player_control" => handle_battle_player_control(host, call.arguments).await,
        "battle_replays" => handle_battle_replays(host, call.arguments).await,
        "battle_lua_list" => handle_battle_lua_list(host, call.arguments).await,
        "battle_lua_read" => handle_battle_lua_read(host, call.arguments).await,
        "battle_lua_write" => handle_battle_lua_write(host, call.arguments).await,
        "battle_lua_delete" => handle_battle_lua_delete(host, call.arguments).await,
        other => {
            return JsonRpcResponse::err(id, -32602, format!("Unknown tool: {other}"));
        }
    };

    JsonRpcResponse::ok(id, result)
}

async fn handle_battle_config_set(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleConfigSetArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let mut switched_level = None;
    if let Some(raw_level) = args.level.as_deref() {
        let trimmed = raw_level.trim();
        let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        if let Err(error) = host.set_active_level(next.clone()) {
            let mut fields = Map::new();
            fields.insert("level".to_owned(), json!(raw_level));
            fields.insert("error".to_owned(), json!(error));
            audit_mcp(
                host,
                "warn",
                "battle_config_set",
                format!("failed to set active level: {error}"),
                fields,
            );
            return tool_error(error);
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
            let active_level = host.active_level();
            let active_preset = host.active_preset();
            let mut fields = Map::new();
            fields.insert("active_level".to_owned(), json!(active_level));
            fields.insert("active_preset".to_owned(), json!(active_preset));
            fields.insert("restarted".to_owned(), json!(restarted));
            audit_mcp(
                host,
                "info",
                "battle_config_set",
                "updated active battle config",
                fields,
            );
            tool_ok(json!({
                "active_level": active_level,
                "active_preset": active_preset,
                "restarted": restarted,
            }))
        }
        Err(error) => {
            let mut fields = Map::new();
            fields.insert("error".to_owned(), json!(error));
            audit_mcp(
                host,
                "warn",
                "battle_config_set",
                format!("battle_config_set restart failed: {error}"),
                fields,
            );
            tool_error(error)
        }
    }
}

async fn handle_battle_control(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleControlArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let (level, arena) = match host.ensure_level_arena(args.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => {
            let mut fields = Map::new();
            fields.insert("action".to_owned(), json!(args.action));
            fields.insert("error".to_owned(), json!(error));
            audit_mcp(
                host,
                "warn",
                "battle_control",
                format!("battle_control failed: {error}"),
                fields,
            );
            return tool_error(error);
        }
    };
    match args.action.as_str() {
        "pause" => {
            let paused = arena.set_paused(Some(true));
            host.notify_state_changed();
            let mut fields = Map::new();
            fields.insert("action".to_owned(), json!("pause"));
            fields.insert("level".to_owned(), json!(level));
            fields.insert("paused".to_owned(), json!(paused));
            audit_mcp(
                host,
                "info",
                "battle_control",
                format!("paused arena {level}"),
                fields,
            );
            tool_ok(json!({ "level": level, "paused": paused }))
        }
        "resume" => {
            let paused = arena.set_paused(Some(false));
            host.notify_state_changed();
            let mut fields = Map::new();
            fields.insert("action".to_owned(), json!("resume"));
            fields.insert("level".to_owned(), json!(level));
            fields.insert("paused".to_owned(), json!(paused));
            audit_mcp(
                host,
                "info",
                "battle_control",
                format!("resumed arena {level}"),
                fields,
            );
            tool_ok(json!({ "level": level, "paused": paused }))
        }
        "step" => match arena.step().await {
            Ok(()) => {
                host.notify_state_changed();
                let mut fields = Map::new();
                fields.insert("action".to_owned(), json!("step"));
                fields.insert("level".to_owned(), json!(level));
                audit_mcp(
                    host,
                    "info",
                    "battle_control",
                    format!("stepped arena {level}"),
                    fields,
                );
                tool_ok(json!({ "level": level, "stepped": true }))
            }
            Err(error) => {
                let mut fields = Map::new();
                fields.insert("action".to_owned(), json!("step"));
                fields.insert("level".to_owned(), json!(level));
                fields.insert("error".to_owned(), json!(error.to_string()));
                audit_mcp(
                    host,
                    "warn",
                    "battle_control",
                    format!("step failed on {level}: {error}"),
                    fields,
                );
                tool_error(error.to_string())
            }
        },
        "reset" => match host.restart_running(Some(&level)).await {
            Ok(levels) => {
                host.notify_state_changed();
                let mut fields = Map::new();
                fields.insert("action".to_owned(), json!("reset"));
                fields.insert("level".to_owned(), json!(level));
                fields.insert("reset".to_owned(), json!(levels));
                audit_mcp(
                    host,
                    "info",
                    "battle_control",
                    format!("reset arena {level}"),
                    fields,
                );
                tool_ok(json!({ "level": level, "reset": levels }))
            }
            Err(error) => {
                let mut fields = Map::new();
                fields.insert("action".to_owned(), json!("reset"));
                fields.insert("level".to_owned(), json!(level));
                fields.insert("error".to_owned(), json!(error));
                audit_mcp(
                    host,
                    "warn",
                    "battle_control",
                    format!("reset failed on {level}: {error}"),
                    fields,
                );
                tool_error(error)
            }
        },
        other => {
            let mut fields = Map::new();
            fields.insert("action".to_owned(), json!(other));
            fields.insert("level".to_owned(), json!(level));
            audit_mcp(
                host,
                "warn",
                "battle_control",
                format!("unknown control action {other:?}"),
                fields,
            );
            tool_error(format!("unknown control action {other:?}"))
        }
    }
}

async fn handle_battle_combatant_add(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleCombatantAddArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let (level, arena) = match host.ensure_level_arena(args.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => return tool_error(error),
    };
    let side = args.side.clone();
    match arena.add_combatant(args.entry, args.side).await {
        Ok(combatant) => {
            host.notify_state_changed();
            let mut fields = Map::new();
            fields.insert("level".to_owned(), json!(level));
            fields.insert("side".to_owned(), json!(side));
            audit_mcp(
                host,
                "info",
                "battle_combatant_add",
                format!("added combatant on {level}"),
                fields,
            );
            tool_ok(json!({ "level": level, "combatant": combatant }))
        }
        Err(error) => {
            let mut fields = Map::new();
            fields.insert("level".to_owned(), json!(level));
            fields.insert("side".to_owned(), json!(side));
            fields.insert("error".to_owned(), json!(error.to_string()));
            audit_mcp(
                host,
                "warn",
                "battle_combatant_add",
                format!("failed to add combatant on {level}: {error}"),
                fields,
            );
            tool_error(error.to_string())
        }
    }
}

async fn handle_battle_combatant_remove(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleCombatantRemoveArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let (level, arena) = match host.ensure_level_arena(args.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => return tool_error(error),
    };
    let combatant_id = args.id.clone();
    match arena.remove_combatant(args.id).await {
        Ok(removed) => {
            host.notify_state_changed();
            let mut fields = Map::new();
            fields.insert("level".to_owned(), json!(level));
            fields.insert("id".to_owned(), json!(combatant_id));
            audit_mcp(
                host,
                "info",
                "battle_combatant_remove",
                format!("removed combatant {combatant_id} on {level}"),
                fields,
            );
            tool_ok(json!({ "level": level, "removed": removed }))
        }
        Err(error) => {
            let mut fields = Map::new();
            fields.insert("level".to_owned(), json!(level));
            fields.insert("id".to_owned(), json!(combatant_id));
            fields.insert("error".to_owned(), json!(error.to_string()));
            audit_mcp(
                host,
                "warn",
                "battle_combatant_remove",
                format!("failed to remove combatant {combatant_id} on {level}: {error}"),
                fields,
            );
            tool_error(error.to_string())
        }
    }
}

async fn handle_battle_player_control(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattlePlayerControlArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let (level, arena) = match host.ensure_level_arena(args.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => return tool_error(error),
    };
    let is_mutating = args.action != "view";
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
    let input = match input {
        Ok(input) => input,
        Err(error) => return tool_error(error),
    };
    let hero_for_log = args.hero.clone();
    match arena.hand(args.hero, input).await {
        Ok(answer) => {
            if answer.outcome.is_ok() {
                host.notify_state_changed();
            }
            if is_mutating {
                let mut fields = Map::new();
                fields.insert("level".to_owned(), json!(level));
                fields.insert("action".to_owned(), json!(args.action));
                if let Some(hero) = hero_for_log {
                    fields.insert("hero".to_owned(), json!(hero));
                }
                match &answer.outcome {
                    Ok(()) => audit_mcp(
                        host,
                        "info",
                        "battle_player_control",
                        format!("player control {} on {level}", args.action),
                        fields,
                    ),
                    Err(error) => {
                        fields.insert("error".to_owned(), json!(error.to_string()));
                        audit_mcp(
                            host,
                            "warn",
                            "battle_player_control",
                            format!("player control {} refused on {level}: {error}", args.action),
                            fields,
                        );
                    }
                }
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
    }
}

async fn handle_battle_replays(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleReplaysArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    match args.action.as_str() {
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
                return tool_error("action=load requires id");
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
                None => return tool_error("no levels available"),
            };
            match host.load_replay_by_id(&level, replay_id).await {
                Ok(arena) => match arena.timeline().await {
                    Ok(view) => {
                        host.notify_state_changed();
                        let mut fields = Map::new();
                        fields.insert("action".to_owned(), json!("load"));
                        fields.insert("level".to_owned(), json!(level));
                        fields.insert("replay_id".to_owned(), json!(replay_id));
                        audit_mcp(
                            host,
                            "info",
                            "battle_replays",
                            format!("loaded replay {replay_id} on {level}"),
                            fields,
                        );
                        tool_ok(json!({ "level": level, "timeline": view }))
                    }
                    Err(error) => tool_error(error.to_string()),
                },
                Err(error) => {
                    let mut fields = Map::new();
                    fields.insert("action".to_owned(), json!("load"));
                    fields.insert("level".to_owned(), json!(level));
                    fields.insert("replay_id".to_owned(), json!(replay_id));
                    fields.insert("error".to_owned(), json!(error));
                    audit_mcp(
                        host,
                        "warn",
                        "battle_replays",
                        format!("failed to load replay {replay_id}: {error}"),
                        fields,
                    );
                    tool_error(error)
                }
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
                return tool_error("action=seek requires step, event, steps, turns, or end=true");
            };
            match host.ensure_level_arena(args.level.as_deref()).await {
                Ok((level, arena)) => match arena.seek(target).await {
                    Ok(view) => {
                        host.notify_state_changed();
                        let mut fields = Map::new();
                        fields.insert("action".to_owned(), json!("seek"));
                        fields.insert("level".to_owned(), json!(level));
                        fields.insert("position".to_owned(), json!(view.position));
                        audit_mcp(
                            host,
                            "info",
                            "battle_replays",
                            format!("sought replay on {level} to step {}", view.position),
                            fields,
                        );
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
                    let mut fields = Map::new();
                    fields.insert("action".to_owned(), json!("resume"));
                    fields.insert("level".to_owned(), json!(level));
                    audit_mcp(
                        host,
                        "info",
                        "battle_replays",
                        format!("resumed live play on {level}"),
                        fields,
                    );
                    tool_ok(json!({ "level": level, "timeline": view }))
                }
                Err(error) => tool_error(error.to_string()),
            },
            Err(error) => tool_error(error),
        },
        other => tool_error(format!("unknown replays action {other:?}")),
    }
}

async fn handle_battle_lua_list(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleLuaListArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let roots: Vec<&'static str> = match args.directory.as_deref() {
        None => ALLOWED_LUA_ROOTS.to_vec(),
        Some(dir) => match ALLOWED_LUA_ROOTS.iter().find(|&&allowed| allowed == dir) {
            Some(&allowed) => vec![allowed],
            None => {
                return tool_error(format!(
                    "directory must be one of scripts, rules, or data (got {dir:?})"
                ));
            }
        },
    };
    let assets_root = host.assets_directory().to_path_buf();
    let listed = tokio::task::spawn_blocking(move || list_lua_files(&assets_root, &roots)).await;
    match listed {
        Ok(Ok(files)) => tool_ok(json!({ "count": files.len(), "files": files })),
        Ok(Err(error)) => tool_error(error),
        Err(error) => tool_error(format!("battle_lua_list interrupted: {error}")),
    }
}

async fn handle_battle_lua_read(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleLuaReadArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let rel_path = match validate_lua_relative_path(&args.path) {
        Ok(path) => path,
        Err(error) => return tool_error(error),
    };
    let assets_root = host.assets_directory().to_path_buf();
    let rel_for_read = rel_path.clone();
    let read =
        tokio::task::spawn_blocking(move || read_jailed_lua(&assets_root, &rel_for_read)).await;
    match read {
        Ok(Ok((content, modified_ms))) => tool_ok(json!({
            "path": rel_path,
            "bytes": content.len(),
            "modified_ms": modified_ms,
            "content": content,
        })),
        Ok(Err(error)) => tool_error(error),
        Err(error) => tool_error(format!("battle_lua_read interrupted: {error}")),
    }
}

async fn handle_battle_lua_write(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleLuaWriteArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let rel_path = match validate_lua_relative_path(&args.path) {
        Ok(path) => path,
        Err(error) => {
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(args.path));
            fields.insert("error".to_owned(), json!(error));
            audit_mcp(
                host,
                "warn",
                "battle_lua_write",
                format!("rejected battle_lua_write: {error}"),
                fields,
            );
            return tool_error(error);
        }
    };
    if args.content.len() > MAX_LUA_SCRIPT_BYTES {
        let error = format!(
            "Lua script exceeds maximum size of {MAX_LUA_SCRIPT_BYTES} bytes ({} bytes)",
            args.content.len()
        );
        let mut fields = Map::new();
        fields.insert("path".to_owned(), json!(rel_path));
        fields.insert("bytes".to_owned(), json!(args.content.len()));
        fields.insert("error".to_owned(), json!(error));
        audit_mcp(
            host,
            "warn",
            "battle_lua_write",
            format!("rejected oversized battle_lua_write for {rel_path}"),
            fields,
        );
        return tool_error(error);
    }

    let _guard = lua_mutation_lock().lock().await;
    let assets_root = host.assets_directory().to_path_buf();
    let verify_level = args
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| host.active_level())
        .unwrap_or_else(|| "verify".to_owned());
    let verify_preset = host.active_preset();
    let byte_len = args.content.len();
    let rel_for_task = rel_path.clone();
    let content = args.content;

    let outcome = tokio::task::spawn_blocking(move || {
        write_and_verify_lua(
            &assets_root,
            &rel_for_task,
            content.as_bytes(),
            verify_level,
            verify_preset,
        )
    })
    .await;

    match outcome {
        Ok(Ok(report)) => {
            host.notify_state_changed();
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(rel_path));
            fields.insert("bytes".to_owned(), json!(byte_len));
            fields.insert("created".to_owned(), json!(report.created));
            fields.insert("rolled_back".to_owned(), json!(false));
            if let Some(ref rev) = report.script_revision {
                fields.insert("script_revision".to_owned(), json!(rev));
            }
            audit_mcp(
                host,
                "info",
                "battle_lua_write",
                format!("wrote {rel_path} ({byte_len} bytes)"),
                fields,
            );
            tool_ok(json!({
                "path": rel_path,
                "bytes": byte_len,
                "created": report.created,
                "reloaded": true,
                "script_revision": report.script_revision,
            }))
        }
        Ok(Err(failure)) => {
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(rel_path));
            fields.insert("bytes".to_owned(), json!(byte_len));
            fields.insert("rolled_back".to_owned(), json!(failure.rolled_back));
            fields.insert("error".to_owned(), json!(failure.error));
            if let Some(ref rollback_err) = failure.rollback_error {
                fields.insert("rollback_error".to_owned(), json!(rollback_err));
            }
            let message = if failure.rolled_back {
                format!(
                    "rolled back {rel_path} after script_error: {}",
                    failure.error
                )
            } else {
                format!("failed battle_lua_write for {rel_path}: {}", failure.error)
            };
            audit_mcp(host, "warn", "battle_lua_write", message.clone(), fields);
            tool_error(message)
        }
        Err(error) => {
            let message = format!("battle_lua_write interrupted: {error}");
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(rel_path));
            fields.insert("error".to_owned(), json!(message));
            audit_mcp(host, "warn", "battle_lua_write", message.clone(), fields);
            tool_error(message)
        }
    }
}

async fn handle_battle_lua_delete(host: &BattleHost, arguments: Value) -> Value {
    let args = match parse_args::<BattleLuaDeleteArgs>(arguments) {
        Ok(args) => args,
        Err(error) => return tool_error(error),
    };
    let rel_path = match validate_lua_relative_path(&args.path) {
        Ok(path) => path,
        Err(error) => {
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(args.path));
            fields.insert("error".to_owned(), json!(error));
            audit_mcp(
                host,
                "warn",
                "battle_lua_delete",
                format!("rejected battle_lua_delete: {error}"),
                fields,
            );
            return tool_error(error);
        }
    };
    if PROTECTED_LUA_ENTRYPOINTS.contains(&rel_path.as_str()) {
        let error = format!("refused to delete protected core entrypoint {rel_path}");
        let mut fields = Map::new();
        fields.insert("path".to_owned(), json!(rel_path));
        fields.insert("protected".to_owned(), json!(true));
        audit_mcp(host, "warn", "battle_lua_delete", error.clone(), fields);
        return tool_error(error);
    }

    let _guard = lua_mutation_lock().lock().await;
    let assets_root = host.assets_directory().to_path_buf();
    let verify_level = args
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| host.active_level())
        .unwrap_or_else(|| "verify".to_owned());
    let verify_preset = host.active_preset();
    let rel_for_task = rel_path.clone();

    let outcome = tokio::task::spawn_blocking(move || {
        delete_and_verify_lua(&assets_root, &rel_for_task, verify_level, verify_preset)
    })
    .await;

    match outcome {
        Ok(Ok(report)) => {
            host.notify_state_changed();
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(rel_path));
            fields.insert("bytes".to_owned(), json!(report.deleted_bytes));
            fields.insert("rolled_back".to_owned(), json!(false));
            if let Some(ref rev) = report.script_revision {
                fields.insert("script_revision".to_owned(), json!(rev));
            }
            audit_mcp(
                host,
                "info",
                "battle_lua_delete",
                format!("deleted {rel_path}"),
                fields,
            );
            tool_ok(json!({
                "path": rel_path,
                "deleted": true,
                "script_revision": report.script_revision,
            }))
        }
        Ok(Err(failure)) => {
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(rel_path));
            fields.insert("rolled_back".to_owned(), json!(failure.rolled_back));
            fields.insert("error".to_owned(), json!(failure.error));
            if let Some(ref rollback_err) = failure.rollback_error {
                fields.insert("rollback_error".to_owned(), json!(rollback_err));
            }
            let message = if failure.rolled_back {
                format!(
                    "rolled back delete of {rel_path} after script_error: {}",
                    failure.error
                )
            } else {
                format!("failed battle_lua_delete for {rel_path}: {}", failure.error)
            };
            audit_mcp(host, "warn", "battle_lua_delete", message.clone(), fields);
            tool_error(message)
        }
        Err(error) => {
            let message = format!("battle_lua_delete interrupted: {error}");
            let mut fields = Map::new();
            fields.insert("path".to_owned(), json!(rel_path));
            fields.insert("error".to_owned(), json!(message));
            audit_mcp(host, "warn", "battle_lua_delete", message.clone(), fields);
            tool_error(message)
        }
    }
}

struct LuaWriteReport {
    created: bool,
    script_revision: Option<String>,
}

struct LuaDeleteReport {
    deleted_bytes: usize,
    script_revision: Option<String>,
}

struct LuaMutationFailure {
    error: String,
    rolled_back: bool,
    rollback_error: Option<String>,
}

impl LuaMutationFailure {
    fn plain(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            rolled_back: false,
            rollback_error: None,
        }
    }
}

#[cfg(unix)]
const O_NOFOLLOW: i32 = {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "arm", target_arch = "aarch64"),
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "arm", target_arch = "aarch64")),
    ))]
    {
        0o400_000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android",
    )))]
    {
        0
    }
};

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn is_symlink_or_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.']);
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

fn system_time_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// Validates and normalizes a relative POSIX Lua path under `scripts/`, `rules/`, or `data/`.
fn validate_lua_relative_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("path must not be empty".to_owned());
    }
    if raw.contains('\\') || raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err("path must use forward slashes without control characters".to_owned());
    }
    if raw.starts_with('/') || raw.ends_with('/') {
        return Err("path must be relative without leading or trailing slashes".to_owned());
    }
    let segments: Vec<&str> = raw.split('/').collect();
    if segments.len() < 2 {
        return Err("path must be inside scripts/, rules/, or data/".to_owned());
    }
    if !ALLOWED_LUA_ROOTS.contains(&segments[0]) {
        return Err(format!(
            "path must start with scripts/, rules/, or data/ (got {raw:?})"
        ));
    }
    for segment in &segments {
        if segment.is_empty()
            || *segment == "."
            || *segment == ".."
            || segment.starts_with('.')
            || segment.contains(':')
            || is_windows_reserved_device_name(segment)
        {
            return Err(format!("invalid path segment {segment:?} in {raw:?}"));
        }
    }
    let file_name = segments.last().copied().unwrap_or_default();
    if !file_name.ends_with(".lua") || file_name.len() <= 4 {
        return Err(format!("path must target a .lua file (got {raw:?})"));
    }
    Ok(segments.join("/"))
}

/// Resolves `rel_path` inside canonicalized `assets_root`, rejecting any symlink/reparse point
/// along the path or any escape outside `assets_root`.
fn resolve_jailed_lua_path(
    assets_root: &Path,
    rel_path: &str,
    must_exist: bool,
) -> Result<(PathBuf, PathBuf), String> {
    let canonical_root = std::fs::canonicalize(assets_root)
        .map_err(|error| format!("battle assets root unavailable: {error}"))?;
    let segments: Vec<&str> = rel_path.split('/').collect();
    let mut current = canonical_root.clone();
    for &dir in &segments[..segments.len() - 1] {
        current.push(dir);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                    return Err(format!(
                        "refused symlink or non-directory ancestor in {rel_path}"
                    ));
                }
                let canonical_dir = std::fs::canonicalize(&current)
                    .map_err(|error| format!("cannot resolve directory for {rel_path}: {error}"))?;
                if !canonical_dir.starts_with(&canonical_root) {
                    return Err(format!("path escapes assets root: {rel_path}"));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if must_exist {
                    return Err(format!("Lua script not found: {rel_path}"));
                }
            }
            Err(error) => return Err(format!("cannot inspect directory for {rel_path}: {error}")),
        }
    }
    let target = current.join(segments[segments.len() - 1]);
    match std::fs::symlink_metadata(&target) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) || !meta.is_file() {
                return Err(format!("refused symlink or non-regular file: {rel_path}"));
            }
            let canonical_target = std::fs::canonicalize(&target)
                .map_err(|error| format!("cannot resolve {rel_path}: {error}"))?;
            if !canonical_target.starts_with(&canonical_root) {
                return Err(format!("path escapes assets root: {rel_path}"));
            }
            Ok((canonical_root, canonical_target))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if must_exist {
                Err(format!("Lua script not found: {rel_path}"))
            } else {
                Ok((canonical_root, target))
            }
        }
        Err(error) => Err(format!("cannot inspect {rel_path}: {error}")),
    }
}

fn open_regular_lua_no_follow(path: &Path) -> Result<File, String> {
    let link_meta = std::fs::symlink_metadata(path)
        .map_err(|error| format!("cannot stat Lua file: {error}"))?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err("refused symlink or non-regular Lua file".to_owned());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        if O_NOFOLLOW != 0 {
            options.custom_flags(O_NOFOLLOW);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("cannot open Lua file: {error}"))?;
    let opened_meta = file
        .metadata()
        .map_err(|error| format!("cannot read Lua file metadata: {error}"))?;
    if is_symlink_or_reparse(&opened_meta) || !opened_meta.file_type().is_file() {
        return Err("refused symlink or non-regular Lua file".to_owned());
    }
    Ok(file)
}

fn read_bounded_lua_bytes(path: &Path) -> Result<(Vec<u8>, u64), String> {
    let max_bytes = u64::try_from(MAX_LUA_SCRIPT_BYTES).unwrap_or(u64::MAX);
    let file = open_regular_lua_no_follow(path)?;
    let meta = file
        .metadata()
        .map_err(|error| format!("cannot inspect Lua file: {error}"))?;
    if meta.len() > max_bytes {
        return Err(format!(
            "Lua file exceeds maximum size of {MAX_LUA_SCRIPT_BYTES} bytes"
        ));
    }
    let modified_ms = meta.modified().map(system_time_ms).unwrap_or(0);
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read Lua file: {error}"))?;
    if bytes.len() > MAX_LUA_SCRIPT_BYTES {
        return Err(format!(
            "Lua file exceeds maximum size of {MAX_LUA_SCRIPT_BYTES} bytes"
        ));
    }
    Ok((bytes, modified_ms))
}

fn read_jailed_lua(assets_root: &Path, rel_path: &str) -> Result<(String, u64), String> {
    let (_canonical_root, target) = resolve_jailed_lua_path(assets_root, rel_path, true)?;
    let (bytes, modified_ms) = read_bounded_lua_bytes(&target)?;
    let content = String::from_utf8(bytes)
        .map_err(|error| format!("Lua file {rel_path} is not valid UTF-8: {error}"))?;
    Ok((content, modified_ms))
}

fn list_lua_files(assets_root: &Path, roots: &[&str]) -> Result<Vec<LuaFileListing>, String> {
    let canonical_root = std::fs::canonicalize(assets_root)
        .map_err(|error| format!("battle assets root unavailable: {error}"))?;
    let mut out = Vec::new();
    for &folder in roots {
        let dir = canonical_root.join(folder);
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if !is_symlink_or_reparse(&meta) && meta.is_dir() => {
                collect_lua_dir(&canonical_root, &dir, folder, &mut out)?;
            }
            _ => continue,
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn collect_lua_dir(
    canonical_root: &Path,
    dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<LuaFileListing>,
) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|error| format!("cannot read {rel_prefix}: {error}"))?;
    for entry in entries.flatten() {
        if out.len() >= MAX_LUA_LIST_FILES {
            break;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let rel = format!("{rel_prefix}/{name}");
        if meta.is_dir() {
            let Ok(canonical_dir) = std::fs::canonicalize(&path) else {
                continue;
            };
            if canonical_dir.starts_with(canonical_root) {
                collect_lua_dir(canonical_root, &canonical_dir, &rel, out)?;
            }
        } else if meta.is_file() && name.ends_with(".lua") {
            let Ok(canonical_file) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !canonical_file.starts_with(canonical_root) {
                continue;
            }
            out.push(LuaFileListing {
                path: rel,
                bytes: meta.len(),
                modified_ms: meta.modified().map(system_time_ms).unwrap_or(0),
            });
        }
    }
    Ok(())
}

/// Atomically writes `bytes` to `target` inside `canonical_root` via a same-directory temporary
/// file and rename.
fn atomic_write_file(canonical_root: &Path, target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "Lua target path has no parent directory".to_owned())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create parent directory: {error}"))?;
    let canonical_parent = std::fs::canonicalize(parent)
        .map_err(|error| format!("cannot resolve parent directory: {error}"))?;
    if !canonical_parent.starts_with(canonical_root) {
        return Err("target parent escapes battle assets root".to_owned());
    }
    if let Ok(existing_meta) = std::fs::symlink_metadata(target)
        && (is_symlink_or_reparse(&existing_meta) || !existing_meta.is_file())
    {
        return Err("refused overwriting symlink or non-regular file".to_owned());
    }

    let seq = NEXT_LUA_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".df-lua-write-{}-{seq}.tmp", std::process::id());
    let tmp_path = canonical_parent.join(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("failed writing temporary Lua file: {error}"));
    }

    if let Err(error) = std::fs::rename(&tmp_path, target) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("failed atomically replacing Lua file: {error}"));
    }
    Ok(())
}

/// Verifies battle Lua scripts under `assets_root` by spinning up a sandboxed [`BattleRuntime`],
/// checking startup `reload.error`/`script_error`, advancing one tick, and re-checking snapshot
/// errors.
fn verify_battle_lua(
    assets_root: &Path,
    level_id: String,
    preset: Option<String>,
) -> Result<Option<String>, String> {
    let runtime = BattleRuntime::new(BattleConfig {
        assets_root: assets_root.to_path_buf(),
        seed: 1,
        grid: Arc::new(FlatGrid::new(20, 14)),
        level_id,
        scene_id: "verify".to_owned(),
        preset,
        party: Vec::new(),
    })
    .map_err(|error| error.to_string())?;

    let initial = runtime.snapshot().map_err(|error| error.to_string())?;
    if let Some(error) = initial.reload.error.or(initial.script_error) {
        return Err(error);
    }

    runtime.tick().map_err(|error| error.to_string())?;
    let after_tick = runtime.snapshot().map_err(|error| error.to_string())?;
    if let Some(error) = after_tick.reload.error.or(after_tick.script_error) {
        return Err(error);
    }

    Ok(runtime.script_revision().ok())
}

fn write_and_verify_lua(
    assets_root: &Path,
    rel_path: &str,
    new_bytes: &[u8],
    level_id: String,
    preset: Option<String>,
) -> Result<LuaWriteReport, LuaMutationFailure> {
    let (canonical_root, target) =
        resolve_jailed_lua_path(assets_root, rel_path, false).map_err(LuaMutationFailure::plain)?;
    let previous_bytes = match std::fs::symlink_metadata(&target) {
        Ok(_) => Some(
            read_bounded_lua_bytes(&target)
                .map_err(LuaMutationFailure::plain)?
                .0,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(LuaMutationFailure::plain(format!(
                "cannot inspect existing Lua file: {error}"
            )));
        }
    };
    let created = previous_bytes.is_none();

    atomic_write_file(&canonical_root, &target, new_bytes).map_err(LuaMutationFailure::plain)?;

    match verify_battle_lua(assets_root, level_id, preset) {
        Ok(script_revision) => Ok(LuaWriteReport {
            created,
            script_revision,
        }),
        Err(error) => {
            let rollback_res = match previous_bytes {
                Some(prev) => atomic_write_file(&canonical_root, &target, &prev),
                None => std::fs::remove_file(&target)
                    .map_err(|err| format!("failed removing newly created Lua file: {err}")),
            };
            match rollback_res {
                Ok(()) => Err(LuaMutationFailure {
                    error,
                    rolled_back: true,
                    rollback_error: None,
                }),
                Err(rollback_err) => Err(LuaMutationFailure {
                    error,
                    rolled_back: false,
                    rollback_error: Some(rollback_err),
                }),
            }
        }
    }
}

fn delete_and_verify_lua(
    assets_root: &Path,
    rel_path: &str,
    level_id: String,
    preset: Option<String>,
) -> Result<LuaDeleteReport, LuaMutationFailure> {
    let (canonical_root, target) =
        resolve_jailed_lua_path(assets_root, rel_path, true).map_err(LuaMutationFailure::plain)?;
    let (previous_bytes, _) = read_bounded_lua_bytes(&target).map_err(LuaMutationFailure::plain)?;
    let deleted_bytes = previous_bytes.len();

    std::fs::remove_file(&target)
        .map_err(|error| LuaMutationFailure::plain(format!("cannot delete {rel_path}: {error}")))?;

    match verify_battle_lua(assets_root, level_id, preset) {
        Ok(script_revision) => Ok(LuaDeleteReport {
            deleted_bytes,
            script_revision,
        }),
        Err(error) => match atomic_write_file(&canonical_root, &target, &previous_bytes) {
            Ok(()) => Err(LuaMutationFailure {
                error,
                rolled_back: true,
                rollback_error: None,
            }),
            Err(rollback_err) => Err(LuaMutationFailure {
                error,
                rolled_back: false,
                rollback_error: Some(rollback_err),
            }),
        },
    }
}

#[cfg(test)]
mod battle_lua_crud_tests {
    use std::time::Duration;

    use super::*;
    use crate::catalog::LevelCatalog;
    use crate::catalog_tests::catalog_directory;
    use crate::hand::seats::OpenSeats;
    use crate::routes::BattleSettings;

    const ENCOUNTER: &str = r#"return {
    { id = "hero", name = "Hero", side = "heroes", col = 0, row = 0 },
    { id = "goblin", name = "Goblin", side = "enemies", col = 4, row = 0 },
}"#;

    const TURNS: &str = r#"local turns = {}
local helper = require("helper")
function turns.start(encounter)
    local order = {}
    for _, spec in ipairs(encounter) do
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = spec.id, name = spec.name, side = spec.side,
            kind = spec.id, size = "medium" })
        ecs.set(entity, "Position", { col = spec.col, row = spec.row })
        ecs.set(entity, "Health", { hp = 10, max = 10, temp = 0 })
        order[#order + 1] = spec.id
    end
    ecs.set_resource("battle.turn", { round = 1, order = order, index = 1, active = "hero" })
    ecs.set_resource("battle.state", { phase = "running" })
end
function turns.tick()
    local turn = ecs.get_resource("battle.turn")
    turn.active = helper.next_actor(turn.active)
    ecs.set_resource("battle.turn", turn)
end
return turns"#;

    const HELPER: &str = r#"return {
    next_actor = function(active)
        return active == "hero" and "goblin" or "hero"
    end
}"#;

    fn write_asset(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }

    fn test_host() -> (BattleHost, [tempfile::TempDir; 3]) {
        let levels = catalog_directory();
        let package = tempfile::tempdir().expect("pkg");
        let assets = tempfile::tempdir().expect("assets");
        write_asset(assets.path(), "scripts/encounter.lua", ENCOUNTER);
        write_asset(assets.path(), "scripts/turns.lua", TURNS);
        write_asset(assets.path(), "scripts/helper.lua", HELPER);
        write_asset(assets.path(), "rules/init.lua", "return {}\n");
        write_asset(assets.path(), "data/notes.lua", "return { ok = true }\n");
        let catalog = LevelCatalog::load(levels.path()).expect("catalog");
        let settings = BattleSettings {
            assets_directory: assets.path().to_owned(),
            seed: 7,
            tick: Duration::from_secs(60),
            preset: None,
            party: None,
            replays_directory: package.path().join("replays"),
        };
        let host = BattleHost::new(
            catalog,
            settings,
            package.path().to_owned(),
            Vec::new(),
            Arc::new(OpenSeats),
        );
        (host, [levels, package, assets])
    }

    #[test]
    fn lua_path_validation_rejects_traversal_and_non_lua_paths() {
        for bad in [
            "",
            "../scripts/turns.lua",
            "scripts/../turns.lua",
            "/scripts/turns.lua",
            "scripts\\turns.lua",
            "scenes/default.json",
            "scripts/turns.txt",
            "scripts/.hidden.lua",
            "scripts/con.lua",
            "scripts/.lua",
        ] {
            assert!(
                validate_lua_relative_path(bad).is_err(),
                "expected invalid path rejection for {bad:?}"
            );
        }
        assert_eq!(
            validate_lua_relative_path("scripts/turns.lua").as_deref(),
            Ok("scripts/turns.lua")
        );
        assert_eq!(
            validate_lua_relative_path("data/monsters/cr_1.lua").as_deref(),
            Ok("data/monsters/cr_1.lua")
        );
    }

    #[tokio::test]
    async fn battle_lua_crud_list_read_write_rollback_and_delete() {
        let (host, [_levels, _pkg, assets]) = test_host();

        // 1. List returns .lua files across scripts/, rules/, data/.
        let listed = handle_battle_lua_list(&host, json!({})).await;
        assert_eq!(listed["isError"], false);
        let paths: Vec<&str> = listed["structuredContent"]["files"]
            .as_array()
            .expect("files array")
            .iter()
            .filter_map(|entry| entry["path"].as_str())
            .collect();
        assert!(paths.contains(&"scripts/turns.lua"));
        assert!(paths.contains(&"scripts/helper.lua"));
        assert!(paths.contains(&"rules/init.lua"));
        assert!(paths.contains(&"data/notes.lua"));

        // 2. Read returns exact content.
        let read = handle_battle_lua_read(&host, json!({ "path": "scripts/helper.lua" })).await;
        assert_eq!(read["isError"], false);
        assert_eq!(read["structuredContent"]["content"], HELPER);

        // 3. Write broken Lua triggers reload/tick verification failure and rolls back content.
        let broken = handle_battle_lua_write(
            &host,
            json!({
                "path": "scripts/helper.lua",
                "content": "return { next_actor = function("
            }),
        )
        .await;
        assert_eq!(broken["isError"], true);
        assert_eq!(
            std::fs::read_to_string(assets.path().join("scripts/helper.lua")).expect("rolled back"),
            HELPER,
            "previous Lua content must be restored on script_error"
        );

        // 4. Write valid update succeeds and persists.
        let updated_helper = r#"return {
    next_actor = function(active)
        if active == "hero" then return "goblin" end
        return "hero"
    end
}"#;
        let ok_write = handle_battle_lua_write(
            &host,
            json!({
                "path": "scripts/helper.lua",
                "content": updated_helper
            }),
        )
        .await;
        assert_eq!(ok_write["isError"], false);
        assert_eq!(
            std::fs::read_to_string(assets.path().join("scripts/helper.lua")).expect("updated"),
            updated_helper
        );

        // 5. Delete refuses core entrypoints.
        for protected in PROTECTED_LUA_ENTRYPOINTS {
            let refused = handle_battle_lua_delete(&host, json!({ "path": protected })).await;
            assert_eq!(refused["isError"], true, "{protected} must not be deleted");
            assert!(assets.path().join(protected).exists());
        }

        // 6. Delete of required helper.lua rolls back when tick fails.
        let rolled_delete =
            handle_battle_lua_delete(&host, json!({ "path": "scripts/helper.lua" })).await;
        assert_eq!(rolled_delete["isError"], true);
        assert_eq!(
            std::fs::read_to_string(assets.path().join("scripts/helper.lua")).expect("restored"),
            updated_helper
        );

        // 7. Delete of unused data/notes.lua succeeds.
        let ok_delete = handle_battle_lua_delete(&host, json!({ "path": "data/notes.lua" })).await;
        assert_eq!(ok_delete["isError"], false);
        assert!(!assets.path().join("data/notes.lua").exists());

        // 8. Uniform MCP audit logs captured both info and warn events.
        let logs = host.log_sink().query(Some("MCP"), None, Some(50));
        assert!(
            logs.iter()
                .any(|e| e.event == "battle_lua_write" && e.level == "warn")
        );
        assert!(
            logs.iter()
                .any(|e| e.event == "battle_lua_write" && e.level == "info")
        );
        assert!(
            logs.iter()
                .any(|e| e.event == "battle_lua_delete" && e.level == "warn")
        );
        assert!(
            logs.iter()
                .any(|e| e.event == "battle_lua_delete" && e.level == "info")
        );
    }
}
