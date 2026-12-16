//! JSON-RPC 2.0 MCP server (`POST /mcp`), thread-safe `ToggleRegistry`, and bounded
//! `RuntimeLogBuffer` for `df-table-host`.
//!
//! Exposes full CRUD over built-in and custom toggles (synced with live playground controls and
//! event sink level where applicable) plus live structured runtime log querying (`logs_query`).

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::{Arc, RwLock};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use df_playground::controls::{Controls, ControlsChange};
use df_table::ports::Clock;

use crate::observe::{EventLevel, WallClock};
use crate::state::AppState;

/// HTTP path where the JSON-RPC 2.0 MCP server is mounted.
pub const MCP_PATH: &str = "/mcp";

/// Maximum structured runtime log entries kept in memory.
pub const MAX_RUNTIME_LOG_ENTRIES: usize = 500;

/// Default number of entries returned by `logs_query` when `limit` is omitted.
const DEFAULT_LOGS_QUERY_LIMIT: usize = 50;

/// MCP protocol version advertised during `initialize`.
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

// Bounded structured runtime log ring buffer

/// One structured runtime log event captured by `df-table-host`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp_ms: u64,
    pub level: String,
    pub subsystem: String,
    pub message: String,
    pub fields: BTreeMap<String, String>,
}

/// Zero-allocation ASCII case-insensitive substring check (`needle` must be lowercase ASCII).
fn contains_ascii_ignore_case(haystack: &str, needle: &[u8]) -> bool {
    let hay = haystack.as_bytes();
    if needle.is_empty() {
        return true;
    }
    if hay.len() < needle.len() {
        return false;
    }
    hay.windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn classify_audit_level(trimmed: &str) -> &'static str {
    if contains_ascii_ignore_case(trimmed, b"failed")
        || contains_ascii_ignore_case(trimmed, b"error=")
        || contains_ascii_ignore_case(trimmed, b"degraded")
    {
        "error"
    } else if contains_ascii_ignore_case(trimmed, b"refused")
        || contains_ascii_ignore_case(trimmed, b"reject")
        || contains_ascii_ignore_case(trimmed, b"unsaved")
        || contains_ascii_ignore_case(trimmed, b"stall")
    {
        "warn"
    } else {
        "info"
    }
}

enum StoredLogEntry {
    Structured(LogEntry),
    /// Raw audit line stored without eager `BTreeMap` allocation; parsed lazily only when
    /// matched and returned by [`RuntimeLogBuffer::query`].
    AuditText {
        timestamp_ms: u64,
        level: &'static str,
        subsystem_end: usize,
        raw: String,
    },
}

impl StoredLogEntry {
    fn subsystem(&self) -> &str {
        match self {
            Self::Structured(entry) => &entry.subsystem,
            Self::AuditText {
                raw, subsystem_end, ..
            } => {
                if *subsystem_end == 0 {
                    "HOST"
                } else {
                    &raw[..*subsystem_end]
                }
            }
        }
    }

    fn level(&self) -> &str {
        match self {
            Self::Structured(entry) => &entry.level,
            Self::AuditText { level, .. } => level,
        }
    }

    fn to_log_entry(&self) -> LogEntry {
        match self {
            Self::Structured(entry) => entry.clone(),
            Self::AuditText {
                timestamp_ms,
                level,
                raw,
                ..
            } => {
                let mut tokens = raw.split_ascii_whitespace();
                let subsystem = tokens.next().unwrap_or("HOST").to_owned();
                let mut message_parts = Vec::new();
                let mut fields = BTreeMap::new();
                for token in tokens {
                    if let Some((key, value)) = token.split_once('=')
                        && !key.is_empty()
                    {
                        fields.insert(key.to_owned(), value.to_owned());
                        continue;
                    }
                    message_parts.push(token);
                }
                let message = if message_parts.is_empty() {
                    raw.clone()
                } else {
                    message_parts.join(" ")
                };
                LogEntry {
                    timestamp_ms: *timestamp_ms,
                    level: (*level).to_owned(),
                    subsystem,
                    message,
                    fields,
                }
            }
        }
    }
}

/// Thread-safe bounded ring buffer of structured runtime log events.
pub struct RuntimeLogBuffer {
    entries: RwLock<VecDeque<StoredLogEntry>>,
    max_entries: usize,
}

impl fmt::Debug for RuntimeLogBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = self.entries.read().map_or(0, |guard| guard.len());
        formatter
            .debug_struct("RuntimeLogBuffer")
            .field("len", &len)
            .field("max_entries", &self.max_entries)
            .finish()
    }
}

impl Default for RuntimeLogBuffer {
    fn default() -> Self {
        Self::new(MAX_RUNTIME_LOG_ENTRIES)
    }
}

impl RuntimeLogBuffer {
    /// Creates a ring buffer keeping at most `max_entries` entries (clamped to at least 1).
    pub fn new(max_entries: usize) -> Self {
        let bound = max_entries.max(1);
        Self {
            entries: RwLock::new(VecDeque::with_capacity(bound.min(MAX_RUNTIME_LOG_ENTRIES))),
            max_entries: bound,
        }
    }

    /// Maximum capacity of this ring buffer.
    pub fn capacity(&self) -> usize {
        self.max_entries
    }

    /// Current number of buffered entries.
    pub fn len(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Whether the buffer currently holds no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn push_stored(&self, entry: StoredLogEntry) {
        let mut guard = self
            .entries
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while guard.len() >= self.max_entries {
            guard.pop_front();
        }
        guard.push_back(entry);
    }

    /// Appends one entry, evicting the oldest entry if the buffer is full.
    pub fn push(&self, entry: LogEntry) {
        self.push_stored(StoredLogEntry::Structured(entry));
    }

    /// Records a structured event stamped with the current wall clock time.
    pub fn record(
        &self,
        level: &str,
        subsystem: &str,
        message: impl Into<String>,
        fields: BTreeMap<String, String>,
    ) {
        self.push(LogEntry {
            timestamp_ms: WallClock.now_ms(),
            level: level.to_owned(),
            subsystem: subsystem.to_owned(),
            message: message.into(),
            fields,
        });
    }

    /// Records an audit line (`SUBSYSTEM action key=val ...`) into the ring buffer without
    /// allocating a lowercased copy or eagerly parsing its `key=val` map on the hot write path.
    pub fn record_audit_text(&self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let subsystem_end = trimmed
            .bytes()
            .position(|b| b.is_ascii_whitespace())
            .unwrap_or(trimmed.len());
        let level = classify_audit_level(trimmed);
        self.push_stored(StoredLogEntry::AuditText {
            timestamp_ms: WallClock.now_ms(),
            level,
            subsystem_end,
            raw: trimmed.to_owned(),
        });
    }

    /// Returns the most recent entries matching optional `subsystem` and `level` filters
    /// (case-insensitive), ordered oldest-to-newest within the selected tail.
    pub fn query(
        &self,
        subsystem: Option<&str>,
        level: Option<&str>,
        limit: Option<usize>,
    ) -> Vec<LogEntry> {
        let cap = limit
            .unwrap_or(DEFAULT_LOGS_QUERY_LIMIT)
            .min(self.max_entries);
        if cap == 0 {
            return Vec::new();
        }
        let guard = self
            .entries
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut matched: Vec<LogEntry> = guard
            .iter()
            .rev()
            .filter(|entry| {
                subsystem.is_none_or(|wanted| entry.subsystem().eq_ignore_ascii_case(wanted))
                    && level.is_none_or(|wanted| entry.level().eq_ignore_ascii_case(wanted))
            })
            .take(cap)
            .map(StoredLogEntry::to_log_entry)
            .collect();
        matched.reverse();
        matched
    }
}

// Thread-safe ToggleRegistry (built-in + dynamic custom CRUD)

/// One toggle entry managed by [`ToggleRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToggleRecord {
    pub key: String,
    pub name: String,
    pub enabled: bool,
    pub category: String,
    pub description: String,
    pub built_in: bool,
    pub updated_at: u64,
}

/// Outcome of deleting a toggle key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteAction {
    /// A custom toggle was removed from the registry.
    Deleted,
    /// A built-in toggle was reset to its default value and description.
    ResetToDefault,
}

/// Result returned by [`ToggleRegistry::delete`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToggleDeleteResult {
    pub key: String,
    pub action: DeleteAction,
    pub built_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle: Option<ToggleRecord>,
}

/// Maximum number of custom toggles permitted in [`ToggleRegistry`].
pub const MAX_CUSTOM_TOGGLES: usize = 128;
/// Maximum byte length of a toggle key.
pub const MAX_TOGGLE_KEY_LEN: usize = 64;
/// Maximum byte length of a toggle category.
pub const MAX_TOGGLE_CATEGORY_LEN: usize = 64;
/// Maximum byte length of a toggle description.
pub const MAX_TOGGLE_DESC_LEN: usize = 256;

/// Typed errors for toggle CRUD operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToggleError {
    EmptyKey,
    EmptyCategory,
    KeyTooLong { max_len: usize },
    CategoryTooLong { max_len: usize },
    DescriptionTooLong { max_len: usize },
    TooManyCustomToggles { max: usize },
    DuplicateKey { key: String },
    NotFound { key: String },
    NoFieldsToUpdate { key: String },
}

impl ToggleError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyKey => "invalid_toggle_key",
            Self::EmptyCategory => "invalid_toggle_category",
            Self::KeyTooLong { .. } => "toggle_key_too_long",
            Self::CategoryTooLong { .. } => "toggle_category_too_long",
            Self::DescriptionTooLong { .. } => "toggle_description_too_long",
            Self::TooManyCustomToggles { .. } => "too_many_custom_toggles",
            Self::DuplicateKey { .. } => "duplicate_toggle",
            Self::NotFound { .. } => "toggle_not_found",
            Self::NoFieldsToUpdate { .. } => "no_fields_to_update",
        }
    }
}

impl fmt::Display for ToggleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyKey => formatter.write_str("toggle key must not be empty"),
            Self::EmptyCategory => formatter.write_str("toggle category must not be empty"),
            Self::KeyTooLong { max_len } => {
                write!(
                    formatter,
                    "toggle key exceeds maximum length of {max_len} bytes"
                )
            }
            Self::CategoryTooLong { max_len } => {
                write!(
                    formatter,
                    "toggle category exceeds maximum length of {max_len} bytes"
                )
            }
            Self::DescriptionTooLong { max_len } => {
                write!(
                    formatter,
                    "toggle description exceeds maximum length of {max_len} bytes"
                )
            }
            Self::TooManyCustomToggles { max } => {
                write!(
                    formatter,
                    "custom toggle limit reached (maximum {max} custom toggles)"
                )
            }
            Self::DuplicateKey { key } => write!(formatter, "toggle '{key}' already exists"),
            Self::NotFound { key } => write!(formatter, "toggle '{key}' was not found"),
            Self::NoFieldsToUpdate { key } => {
                write!(
                    formatter,
                    "toggle_update for '{key}' requires 'enabled' and/or 'description'"
                )
            }
        }
    }
}

impl std::error::Error for ToggleError {}

#[derive(Debug, Clone)]
struct BuiltinDefault {
    key: &'static str,
    category: &'static str,
    description: &'static str,
    default_enabled: bool,
}

const BUILTIN_TOGGLES: &[BuiltinDefault] = &[
    BuiltinDefault {
        key: "playground.show_unavailable",
        category: "playground",
        description: "Show unavailable controls and fixtures in the playground UI",
        default_enabled: false,
    },
    BuiltinDefault {
        key: "playground.show_grid",
        category: "playground",
        description: "Draw the tactical alignment grid overlay on the playground stage",
        default_enabled: false,
    },
    BuiltinDefault {
        key: "playground.show_sam",
        category: "playground",
        description: "Draw scanned SAM backdrop regions and head points over the plate",
        default_enabled: false,
    },
    BuiltinDefault {
        key: "playground.maintain_aspect_16_9",
        category: "playground",
        description: "Lock the shared TV stage to a strict 16:9 aspect ratio (720p/1080p)",
        default_enabled: false,
    },
    BuiltinDefault {
        key: "audio.tts_on",
        category: "audio",
        description: "Enable text-to-speech voicing for spoken narration and character lines",
        default_enabled: false,
    },
    BuiltinDefault {
        key: "audio.stt_on",
        category: "audio",
        description: "Enable speech-to-text microphone transcription for player seats",
        default_enabled: false,
    },
    BuiltinDefault {
        key: "audio.sound_on",
        category: "audio",
        description: "Enable master sound playback across connected table pages",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "audio.music_on",
        category: "audio",
        description: "Enable background music playback and track composition",
        default_enabled: false,
    },
    BuiltinDefault {
        key: "narration.auto_dwell",
        category: "narration",
        description: "Automatically clear the DM narration box after speech or reading dwell",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "narration.world_experience_ticks",
        category: "world_experience",
        description: "Advance df-world and df-experience state on story narration turns",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "world_experience.spotlight_fairness",
        category: "world_experience",
        description: "Enable voluntary seat spotlight fairness recommendations",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "world_experience.macro_pacing",
        category: "world_experience",
        description: "Enable macro story pacing suggestions during play",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "tabletop.verbose_events",
        category: "tabletop",
        description: "Record verbose class B table events in the host event sink",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "tabletop.battle_bridge_logging",
        category: "tabletop",
        description: "Emit structured audit events for battle bridge wave transitions",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "roleplay.lua_director",
        category: "roleplay",
        description: "Enable hot-reloadable server-side Lua 5.4 roleplay director & policies",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "visuals.composition_stage",
        category: "visuals",
        description: "Use storybook composition stage (layered background + cutouts) instead of \
                      full-screen reference plates",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "visuals.location_prewarm",
        category: "visuals",
        description: "Speculatively prewarm adjacent location background plates in the background",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "visuals.hero_expressions",
        category: "visuals",
        description: "Generate 13-emotion and talking cutout sprites for heroes and NPCs",
        default_enabled: true,
    },
    BuiltinDefault {
        key: "narration.expressive_tts",
        category: "narration",
        description: "Enable expressive TTS audio cues and dynamic emotion delivery scaling",
        default_enabled: true,
    },
];

/// Thread-safe registry of built-in and custom toggles.
pub struct ToggleRegistry {
    toggles: RwLock<BTreeMap<String, ToggleRecord>>,
}

impl fmt::Debug for ToggleRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.toggles.read().map_or(0, |guard| guard.len());
        formatter
            .debug_struct("ToggleRegistry")
            .field("count", &count)
            .finish()
    }
}

impl ToggleRegistry {
    /// Creates a registry pre-populated with all built-in toggles synced to initial live state.
    pub fn with_builtin_defaults(controls: &Controls, verbose_events: bool) -> Self {
        let now = WallClock.now_ms();
        let mut map = BTreeMap::new();
        for spec in BUILTIN_TOGGLES {
            let enabled = initial_enabled_for(spec, controls, verbose_events);
            map.insert(
                spec.key.to_owned(),
                ToggleRecord {
                    key: spec.key.to_owned(),
                    name: spec.key.to_owned(),
                    enabled,
                    category: spec.category.to_owned(),
                    description: spec.description.to_owned(),
                    built_in: true,
                    updated_at: now,
                },
            );
        }
        Self {
            toggles: RwLock::new(map),
        }
    }

    /// Reads whether `key` is currently enabled under a shared read lock without cloning,
    /// returning `default` when `key` is not registered.
    #[must_use]
    pub fn is_enabled(&self, key: &str, default: bool) -> bool {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(key).map_or(default, |record| record.enabled)
    }

    /// Synchronizes live-backed built-in toggle values from current playground controls & sink.
    pub fn sync_from_live(&self, controls: &Controls, verbose_events: bool) {
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (key, record) in guard.iter_mut() {
            if let Some(live) = live_value_for(key, controls, verbose_events) {
                record.enabled = live;
            }
        }
    }

    /// Lists all toggles, optionally filtered by `category`.
    pub fn list(&self, category: Option<&str>) -> Vec<ToggleRecord> {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .values()
            .filter(|record| {
                category.is_none_or(|wanted| record.category.eq_ignore_ascii_case(wanted))
            })
            .cloned()
            .collect()
    }

    /// Reads one toggle by `key`.
    pub fn get(&self, key: &str) -> Result<ToggleRecord, ToggleError> {
        let guard = self
            .toggles
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(key)
            .cloned()
            .ok_or_else(|| ToggleError::NotFound {
                key: key.to_owned(),
            })
    }

    /// Creates a new custom toggle. Rejects empty or oversized fields, duplicates, and growth
    /// beyond [`MAX_CUSTOM_TOGGLES`].
    pub fn create(
        &self,
        key: String,
        enabled: bool,
        category: String,
        description: String,
    ) -> Result<ToggleRecord, ToggleError> {
        let key = key.trim().to_owned();
        if key.is_empty() {
            return Err(ToggleError::EmptyKey);
        }
        if key.len() > MAX_TOGGLE_KEY_LEN {
            return Err(ToggleError::KeyTooLong {
                max_len: MAX_TOGGLE_KEY_LEN,
            });
        }
        let category = category.trim().to_owned();
        if category.is_empty() {
            return Err(ToggleError::EmptyCategory);
        }
        if category.len() > MAX_TOGGLE_CATEGORY_LEN {
            return Err(ToggleError::CategoryTooLong {
                max_len: MAX_TOGGLE_CATEGORY_LEN,
            });
        }
        if description.len() > MAX_TOGGLE_DESC_LEN {
            return Err(ToggleError::DescriptionTooLong {
                max_len: MAX_TOGGLE_DESC_LEN,
            });
        }
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.contains_key(&key) {
            return Err(ToggleError::DuplicateKey { key });
        }
        let custom_count = guard.values().filter(|record| !record.built_in).count();
        if custom_count >= MAX_CUSTOM_TOGGLES {
            return Err(ToggleError::TooManyCustomToggles {
                max: MAX_CUSTOM_TOGGLES,
            });
        }
        let record = ToggleRecord {
            name: key.clone(),
            key: key.clone(),
            enabled,
            category,
            description,
            built_in: false,
            updated_at: WallClock.now_ms(),
        };
        guard.insert(key, record.clone());
        Ok(record)
    }

    /// Updates `enabled` and/or `description` of an existing toggle (built-in or custom).
    pub fn update(
        &self,
        key: &str,
        enabled: Option<bool>,
        description: Option<String>,
    ) -> Result<ToggleRecord, ToggleError> {
        if enabled.is_none() && description.is_none() {
            return Err(ToggleError::NoFieldsToUpdate {
                key: key.to_owned(),
            });
        }
        if let Some(ref next_desc) = description
            && next_desc.len() > MAX_TOGGLE_DESC_LEN
        {
            return Err(ToggleError::DescriptionTooLong {
                max_len: MAX_TOGGLE_DESC_LEN,
            });
        }
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(record) = guard.get_mut(key) else {
            return Err(ToggleError::NotFound {
                key: key.to_owned(),
            });
        };
        if let Some(next_enabled) = enabled {
            record.enabled = next_enabled;
        }
        if let Some(next_desc) = description {
            record.description = next_desc;
        }
        record.updated_at = WallClock.now_ms();
        Ok(record.clone())
    }

    /// Deletes a custom toggle or resets a built-in toggle to its default state.
    pub fn delete(&self, key: &str) -> Result<ToggleDeleteResult, ToggleError> {
        let mut guard = self
            .toggles
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(existing) = guard.get(key) else {
            return Err(ToggleError::NotFound {
                key: key.to_owned(),
            });
        };
        if existing.built_in {
            let spec = BUILTIN_TOGGLES.iter().find(|spec| spec.key == key);
            let default_enabled = spec.is_some_and(|spec| spec.default_enabled);
            let default_desc = spec.map_or("", |spec| spec.description);
            let updated = ToggleRecord {
                key: existing.key.clone(),
                name: existing.name.clone(),
                enabled: default_enabled,
                category: existing.category.clone(),
                description: default_desc.to_owned(),
                built_in: true,
                updated_at: WallClock.now_ms(),
            };
            guard.insert(key.to_owned(), updated.clone());
            Ok(ToggleDeleteResult {
                key: key.to_owned(),
                action: DeleteAction::ResetToDefault,
                built_in: true,
                toggle: Some(updated),
            })
        } else {
            guard.remove(key);
            Ok(ToggleDeleteResult {
                key: key.to_owned(),
                action: DeleteAction::Deleted,
                built_in: false,
                toggle: None,
            })
        }
    }
}

fn initial_enabled_for(spec: &BuiltinDefault, controls: &Controls, verbose_events: bool) -> bool {
    if let Some(live) = live_value_for(spec.key, controls, verbose_events) {
        return live;
    }
    match spec.key {
        "roleplay.lua_director" => crate::creation::model_3d::parse_env_toggle(
            crate::environment::text(crate::narrative::lua_runtime::ROLEPLAY_LUA_ENABLED_VARIABLE)
                .as_deref(),
            spec.default_enabled,
        ),
        "visuals.composition_stage" => crate::narrative::scene_visual_strategy_from_str(
            crate::environment::text(crate::narrative::SCENE_VISUAL_STRATEGY_VARIABLE).as_deref(),
        )
        .is_composition(),
        "visuals.location_prewarm" => crate::creation::model_3d::parse_env_toggle(
            crate::environment::text(crate::narrative::prewarm::LOCATION_PREWARM_VARIABLE)
                .as_deref(),
            spec.default_enabled,
        ),
        "visuals.hero_expressions" => crate::creation::model_3d::parse_env_toggle(
            crate::environment::text(crate::creation::expressions::HERO_EXPRESSIONS_VARIABLE)
                .as_deref(),
            spec.default_enabled,
        ),
        "narration.expressive_tts" => {
            df_narrative::engine::NarrativeEngineConfig::from_env().expressive_tts
        }
        _ => spec.default_enabled,
    }
}

fn live_value_for(key: &str, controls: &Controls, verbose_events: bool) -> Option<bool> {
    match key {
        "playground.show_unavailable" => Some(controls.show_unavailable),
        "playground.show_grid" => Some(controls.show_grid),
        "playground.show_sam" => Some(controls.show_sam),
        "playground.maintain_aspect_16_9" => Some(controls.maintain_aspect_16_9),
        "audio.tts_on" => Some(controls.tts_on),
        "audio.stt_on" => Some(controls.stt_on),
        "audio.sound_on" => Some(controls.audio.sound_on),
        "audio.music_on" => Some(controls.audio.music_on),
        "tabletop.verbose_events" => Some(verbose_events),
        _ => None,
    }
}

/// Propagates a toggle mutation to live runtime subsystems so both MCP (`POST /mcp`) and dev HTTP
/// (`POST /dev/playground/toggles/set`) share the exact same live-wiring path.
pub(crate) fn sync_toggle_to_live_state(state: &AppState, key: &str, enabled: bool) {
    let control_change = match key {
        "playground.show_unavailable" => Some(ControlsChange::ShowUnavailable(enabled)),
        "playground.show_grid" => Some(ControlsChange::ShowGrid(enabled)),
        "playground.show_sam" => Some(ControlsChange::ShowSam(enabled)),
        "playground.maintain_aspect_16_9" => Some(ControlsChange::MaintainAspect16x9(enabled)),
        "audio.tts_on" => Some(ControlsChange::Tts(enabled)),
        "audio.stt_on" => Some(ControlsChange::Stt(enabled)),
        "audio.sound_on" => Some(ControlsChange::Sound(enabled)),
        "audio.music_on" => Some(ControlsChange::Music(enabled)),
        _ => None,
    };
    if let Some(change) = control_change {
        let generation = state.playground().generation();
        if state
            .playground()
            .change_all(vec![change], &[], generation, |_| {})
            .is_ok()
        {
            state.announce_change();
        }
        return;
    }
    match key {
        "tabletop.verbose_events" => {
            state.sink().set_level(if enabled {
                EventLevel::Verbose
            } else {
                EventLevel::Always
            });
        }
        "tabletop.battle_bridge_logging" => {
            crate::battle_bridge::set_battle_bridge_logging_enabled(enabled);
        }
        "roleplay.lua_director" => {
            state.narrative().lua_runtime().set_runtime_enabled(enabled);
        }
        "visuals.hero_expressions" => {
            if let Some(look) = state.look() {
                look.expressions_pipeline().set_runtime_enabled(enabled);
            }
        }
        "visuals.composition_stage" => {
            crate::narrative::set_runtime_composition_stage(enabled);
            if !enabled {
                state.narrative().prewarm_scheduler(state).cancel_all();
            }
        }
        "visuals.location_prewarm" => {
            if !enabled {
                state.narrative().prewarm_scheduler(state).cancel_all();
            }
        }
        "narration.auto_dwell" => {
            if !enabled {
                state.narration_rest().cancel();
            }
        }
        "narration.world_experience_ticks" => {
            crate::persona::world_experience::set_world_experience_ticks_enabled(enabled);
        }
        "world_experience.spotlight_fairness" => {
            crate::persona::world_experience::set_spotlight_fairness_enabled(enabled);
        }
        "world_experience.macro_pacing" => {
            crate::persona::world_experience::set_macro_pacing_enabled(enabled);
        }
        // `narration.expressive_tts` and custom toggles are read live directly from
        // `state.toggles().is_enabled(...)`.
        _ => {}
    }
}

// JSON-RPC 2.0 MCP HTTP Router (`POST /mcp`)

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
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

/// Mounts the JSON-RPC 2.0 MCP endpoint at `POST /mcp`.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(MCP_PATH, post(handle_mcp))
        .with_state(state)
}

async fn handle_mcp(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let request: JsonRpcRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(error) => {
            return Json(JsonRpcResponse::err(
                Value::Null,
                -32700,
                format!("parse error: {error}"),
            ))
            .into_response();
        }
    };
    if request.jsonrpc != "2.0" {
        return Json(JsonRpcResponse::err(
            request.id.unwrap_or(Value::Null),
            -32600,
            "invalid request: jsonrpc must be \"2.0\"",
        ))
        .into_response();
    }

    match request.method.as_str() {
        "initialize" => {
            let id = request.id.unwrap_or(Value::Null);
            let result = json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "df-table-host-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            });
            Json(JsonRpcResponse::ok(id, result)).into_response()
        }
        "notifications/initialized" => match request.id {
            Some(id) => Json(JsonRpcResponse::ok(id, json!({}))).into_response(),
            None => StatusCode::ACCEPTED.into_response(),
        },
        "ping" => {
            let id = request.id.unwrap_or(Value::Null);
            Json(JsonRpcResponse::ok(id, json!({}))).into_response()
        }
        "tools/list" => {
            let id = request.id.unwrap_or(Value::Null);
            Json(JsonRpcResponse::ok(
                id,
                json!({ "tools": tool_definitions() }),
            ))
            .into_response()
        }
        "tools/call" => {
            let id = request.id.unwrap_or(Value::Null);
            let response = dispatch_tool_call(&state, id, &request.params).await;
            Json(response).into_response()
        }
        other => {
            let id = request.id.unwrap_or(Value::Null);
            Json(JsonRpcResponse::err(
                id,
                -32601,
                format!("method not found: {other}"),
            ))
            .into_response()
        }
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "toggle_list",
            "description": "List all built-in and custom toggles in df-table-host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "description": "Optional category filter (playground, audio, narration, \
                                        world_experience, tabletop, roleplay, visuals)."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_get",
            "description": "Read a single toggle by key.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Toggle key to retrieve." }
                },
                "required": ["key"],
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_create",
            "description": "Create a new custom toggle. Rejects duplicate keys.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "category": { "type": "string" },
                    "description": { "type": "string" }
                },
                "required": ["key", "enabled", "category", "description"],
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_update",
            "description": "Update enabled and/or description of any built-in or custom toggle, \
                            syncing live host state.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "description": { "type": "string" }
                },
                "required": ["key"],
                "additionalProperties": false
            }
        },
        {
            "name": "toggle_delete",
            "description": "Delete a custom toggle by key, or reset a built-in toggle to its \
                            default state.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" }
                },
                "required": ["key"],
                "additionalProperties": false
            }
        },
        {
            "name": "logs_query",
            "description": "Read recent structured runtime log entries from the ring buffer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subsystem": { "type": "string", "description": "Optional subsystem filter." },
                    "level": {
                        "type": "string",
                        "description": "Optional level filter (info, warn, error)."
                    },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "pricing_margin_get",
            "description": "Read live profit margin (bps) and session pool enforcement state.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "pricing_margin_set",
            "description": "Update live profit margin (0..=10000 bps) and pool enforcement.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "profit_margin_bps": { "type": "integer", "minimum": 0, "maximum": 10000 },
                    "enforced": { "type": "boolean" }
                },
                "required": ["profit_margin_bps"],
                "additionalProperties": false
            }
        },
        {
            "name": "session_pool_status",
            "description": "Read the session spend and pool ledger snapshot.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "roleplay_lua_status",
            "description": "Read live health, loaded files, and hot-reload status of the server-side roleplay Lua director runtime.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "roleplay_lua_list",
            "description": "List all top-level .lua scripts in the root-jailed roleplay scripts directory.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "roleplay_lua_read",
            "description": "Read one top-level .lua script from the roleplay scripts directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Top-level .lua script filename (for example 'config.lua')."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }
        },
        {
            "name": "roleplay_lua_write",
            "description": "Atomically write a top-level .lua script and immediately hot-reload the Lua VM, rolling back on syntax or load errors.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Top-level .lua script filename (for example 'config.lua')."
                    },
                    "content": {
                        "type": "string",
                        "description": "Complete Lua 5.4 source text to write."
                    }
                },
                "required": ["name", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "roleplay_lua_delete",
            "description": "Delete a non-core top-level .lua script (refusing director.lua) and hot-reload, rolling back if reload fails.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Top-level .lua script filename to delete (for example 'custom.lua')."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }
        },
        {
            "name": "roleplay_lua_reload",
            "description": "Force an immediate hot-reload of the roleplay Lua director scripts.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "roleplay_lua_ui_crud",
            "description": "Apply any live UiCrudRequest JSON mutation to the roleplay UI overlay and return the merged UiPatchDocument.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": [
                            "create_block",
                            "update_block",
                            "delete_block",
                            "create_override",
                            "delete_override",
                            "set_css_var",
                            "delete_css_var",
                            "create_style",
                            "delete_style",
                            "delete_selector",
                            "clear_all"
                        ]
                    }
                },
                "required": ["op"],
                "additionalProperties": true
            }
        },
        {
            "name": "roleplay_lua_battle_view",
            "description": "Spawn, transition, configure, close, or resolve the 3D battle scene view via hot-reloadable battle_view.lua (defaults to the saved Church battle replay with live scene configuration).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["spawn", "transition", "configure", "close", "resolve"]
                    },
                    "to": { "type": "string", "enum": ["battle", "tabletop"] },
                    "arena": { "type": "string" },
                    "level": { "type": "string" },
                    "title": { "type": "string" },
                    "replay_id": { "type": "string" },
                    "live_only": { "type": "boolean" },
                    "preset": { "type": "string" },
                    "dev_tools": { "type": "boolean" },
                    "paused": { "type": "boolean" },
                    "seek_step": { "type": "integer", "minimum": 0 },
                    "resume_live": { "type": "boolean" },
                    "round_cap": { "type": "integer", "minimum": 1 },
                    "transition_style": { "type": "string", "enum": ["cut", "fade", "wipe"] },
                    "transition_ms": { "type": "integer", "minimum": 0, "maximum": 10000 },
                    "aspect_16_9": { "type": "boolean" },
                    "resolution": { "type": "string", "enum": ["720p", "1080p"] },
                    "fixture": { "type": "string" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }
    ])
}

fn tool_ok(payload: Value) -> Value {
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": payload,
        "isError": false
    })
}

fn tool_error(code: &str, message: impl Into<String>) -> Value {
    let message = message.into();
    let payload = json!({
        "error": code,
        "message": message
    });
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": payload,
        "isError": true
    })
}

pub(crate) fn sync_registry_from_state(state: &AppState) {
    let controls = state.playground().snapshot().controls;
    let verbose = state.sink().level() == EventLevel::Verbose;
    state.toggles().sync_from_live(&controls, verbose);
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToggleListArgs {
    #[serde(default)]
    category: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToggleKeyArgs {
    key: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToggleCreateArgs {
    key: String,
    enabled: bool,
    category: String,
    description: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToggleUpdateArgs {
    key: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogsQueryArgs {
    #[serde(default)]
    subsystem: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PricingMarginSetArgs {
    profit_margin_bps: u32,
    #[serde(default)]
    enforced: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleplayLuaNameArgs {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleplayLuaWriteArgs {
    name: String,
    content: String,
}

fn roleplay_lua_error_code(error: &df_roleplay_script::RoleplayLuaError) -> &'static str {
    use df_roleplay_script::RoleplayLuaError;

    match error {
        RoleplayLuaError::InvalidScript(_) => "invalid_script",
        RoleplayLuaError::PathEscape(_) => "path_escape",
        RoleplayLuaError::ScriptNotFound(_) => "script_not_found",
        RoleplayLuaError::ScriptReloadRejected { .. } => "script_reload_rejected",
        RoleplayLuaError::Lua(_) => "lua_error",
        RoleplayLuaError::InvalidOutput(_) => "invalid_output",
        RoleplayLuaError::MissingEntrypoint(_) => "missing_entrypoint",
        RoleplayLuaError::Io(_) => "io_error",
        RoleplayLuaError::Sandbox(_) => "runtime_unavailable",
    }
}

fn is_mutating_tool(name: &str) -> bool {
    matches!(
        name,
        "toggle_create"
            | "toggle_update"
            | "toggle_delete"
            | "pricing_margin_set"
            | "roleplay_lua_write"
            | "roleplay_lua_delete"
            | "roleplay_lua_reload"
            | "roleplay_lua_ui_crud"
            | "roleplay_lua_battle_view"
    )
}

async fn dispatch_tool_call(state: &Arc<AppState>, id: Value, params: &Value) -> JsonRpcResponse {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return JsonRpcResponse::err(id, -32602, "invalid params: missing tool 'name'");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let response = execute_tool_call(state, id, name, arguments).await;
    if is_mutating_tool(name) {
        let mut ok = response.error.is_none()
            && response
                .result
                .as_ref()
                .and_then(|res| res.get("isError"))
                .and_then(Value::as_bool)
                != Some(true);
        if ok && name == "roleplay_lua_reload" {
            ok = response
                .result
                .as_ref()
                .and_then(|res| res.pointer("/structuredContent/last_reload_ok"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        }
        state.record_line(format!("MCP tool_call tool={name} ok={ok}"));
    }
    response
}

async fn execute_tool_call(
    state: &Arc<AppState>,
    id: Value,
    name: &str,
    arguments: Value,
) -> JsonRpcResponse {
    match name {
        "toggle_list" => {
            let args: ToggleListArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            sync_registry_from_state(state);
            let toggles = state.toggles().list(args.category.as_deref());
            JsonRpcResponse::ok(
                id,
                tool_ok(json!({
                    "count": toggles.len(),
                    "toggles": toggles
                })),
            )
        }
        "toggle_get" => {
            let args: ToggleKeyArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            sync_registry_from_state(state);
            match state.toggles().get(&args.key) {
                Ok(toggle) => JsonRpcResponse::ok(id, tool_ok(json!({ "toggle": toggle }))),
                Err(error) => JsonRpcResponse::ok(id, tool_error(error.code(), error.to_string())),
            }
        }
        "toggle_create" => {
            let args: ToggleCreateArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match state
                .toggles()
                .create(args.key, args.enabled, args.category, args.description)
            {
                Ok(toggle) => {
                    state.emit_structured_log(
                        "info",
                        "MCP_TOGGLE",
                        "toggle_created",
                        BTreeMap::from([
                            ("key".to_owned(), toggle.key.clone()),
                            ("enabled".to_owned(), toggle.enabled.to_string()),
                            ("category".to_owned(), toggle.category.clone()),
                            ("built_in".to_owned(), toggle.built_in.to_string()),
                        ]),
                    );
                    JsonRpcResponse::ok(id, tool_ok(json!({ "toggle": toggle })))
                }
                Err(error) => JsonRpcResponse::ok(id, tool_error(error.code(), error.to_string())),
            }
        }
        "toggle_update" => {
            let args: ToggleUpdateArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match state
                .toggles()
                .update(&args.key, args.enabled, args.description)
            {
                Ok(toggle) => {
                    if let Some(enabled) = args.enabled {
                        sync_toggle_to_live_state(state, &toggle.key, enabled);
                        state.record_line(format!(
                            "TOGGLE set key={} enabled={enabled} source=mcp",
                            toggle.key
                        ));
                    }
                    state.emit_structured_log(
                        "info",
                        "MCP_TOGGLE",
                        "toggle_updated",
                        BTreeMap::from([
                            ("key".to_owned(), toggle.key.clone()),
                            ("enabled".to_owned(), toggle.enabled.to_string()),
                            ("category".to_owned(), toggle.category.clone()),
                            ("built_in".to_owned(), toggle.built_in.to_string()),
                        ]),
                    );
                    JsonRpcResponse::ok(id, tool_ok(json!({ "toggle": toggle })))
                }
                Err(error) => JsonRpcResponse::ok(id, tool_error(error.code(), error.to_string())),
            }
        }
        "toggle_delete" => {
            let args: ToggleKeyArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match state.toggles().delete(&args.key) {
                Ok(deleted) => {
                    if let Some(ref reset) = deleted.toggle {
                        sync_toggle_to_live_state(state, &reset.key, reset.enabled);
                        state.record_line(format!(
                            "TOGGLE set key={} enabled={} source=mcp",
                            reset.key, reset.enabled
                        ));
                    }
                    let action_str = match deleted.action {
                        DeleteAction::Deleted => "toggle_deleted",
                        DeleteAction::ResetToDefault => "toggle_reset",
                    };
                    state.emit_structured_log(
                        "info",
                        "MCP_TOGGLE",
                        action_str,
                        BTreeMap::from([
                            ("key".to_owned(), deleted.key.clone()),
                            ("built_in".to_owned(), deleted.built_in.to_string()),
                        ]),
                    );
                    JsonRpcResponse::ok(id, tool_ok(json!(deleted)))
                }
                Err(error) => JsonRpcResponse::ok(id, tool_error(error.code(), error.to_string())),
            }
        }
        "logs_query" => {
            let args: LogsQueryArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            let entries = state.runtime_logs().query(
                args.subsystem.as_deref(),
                args.level.as_deref(),
                args.limit,
            );
            JsonRpcResponse::ok(
                id,
                tool_ok(json!({
                    "count": entries.len(),
                    "total_buffered": state.runtime_logs().len(),
                    "capacity": state.runtime_logs().capacity(),
                    "entries": entries
                })),
            )
        }
        "pricing_margin_get" => JsonRpcResponse::ok(
            id,
            tool_ok(json!({
                "profit_margin_bps": state.spend().profit_margin_bps(),
                "default_margin_bps": df_commerce::margin::DEFAULT_PROFIT_MARGIN_BPS,
                "max_margin_bps": df_commerce::margin::MAX_PROFIT_MARGIN_BPS,
                "enforced": state.spend().enforced(),
                "pool_balance_micro_usd": state.spend().pool_balance_micro_usd(),
            })),
        ),
        "pricing_margin_set" => {
            let args: PricingMarginSetArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match state.spend().set_profit_margin_bps(args.profit_margin_bps) {
                Ok(previous) => {
                    if let Some(enforced) = args.enforced {
                        state.spend().set_enforced(enforced);
                    }
                    state.emit_structured_log(
                        "info",
                        "ADMIN",
                        "margin_updated",
                        BTreeMap::from([
                            ("previous_bps".to_owned(), previous.to_string()),
                            (
                                "profit_margin_bps".to_owned(),
                                args.profit_margin_bps.to_string(),
                            ),
                            ("enforced".to_owned(), state.spend().enforced().to_string()),
                        ]),
                    );
                    JsonRpcResponse::ok(
                        id,
                        tool_ok(json!({
                            "previous_margin_bps": previous,
                            "profit_margin_bps": state.spend().profit_margin_bps(),
                            "enforced": state.spend().enforced(),
                        })),
                    )
                }
                Err(error) => {
                    JsonRpcResponse::ok(id, tool_error("margin_out_of_range", error.to_string()))
                }
            }
        }
        "session_pool_status" => {
            let snapshot = state.spend().snapshot();
            JsonRpcResponse::ok(id, tool_ok(json!(snapshot)))
        }
        "roleplay_lua_status" => {
            let status = state.narrative().lua_runtime().status();
            JsonRpcResponse::ok(id, tool_ok(json!(status)))
        }
        "roleplay_lua_list" => match state.narrative().lua_runtime().list_scripts() {
            Ok(scripts) => JsonRpcResponse::ok(
                id,
                tool_ok(json!({
                    "count": scripts.len(),
                    "scripts": scripts
                })),
            ),
            Err(error) => JsonRpcResponse::ok(
                id,
                tool_error(roleplay_lua_error_code(&error), error.to_string()),
            ),
        },
        "roleplay_lua_read" => {
            let args: RoleplayLuaNameArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match state.narrative().lua_runtime().read_script(&args.name) {
                Ok(doc) => JsonRpcResponse::ok(id, tool_ok(json!(doc))),
                Err(error) => JsonRpcResponse::ok(
                    id,
                    tool_error(roleplay_lua_error_code(&error), error.to_string()),
                ),
            }
        }
        "roleplay_lua_write" => {
            let args: RoleplayLuaWriteArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match state.narrative().lua_runtime().write_script_and_reload(
                &args.name,
                &args.content,
                Some(state),
            ) {
                Ok(result) => JsonRpcResponse::ok(id, tool_ok(json!(result))),
                Err(error) => JsonRpcResponse::ok(
                    id,
                    tool_error(roleplay_lua_error_code(&error), error.to_string()),
                ),
            }
        }
        "roleplay_lua_delete" => {
            let args: RoleplayLuaNameArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match state
                .narrative()
                .lua_runtime()
                .delete_script_and_reload(&args.name, Some(state))
            {
                Ok(result) => JsonRpcResponse::ok(id, tool_ok(json!(result))),
                Err(error) => JsonRpcResponse::ok(
                    id,
                    tool_error(roleplay_lua_error_code(&error), error.to_string()),
                ),
            }
        }
        "roleplay_lua_reload" => {
            let status = state.narrative().lua_runtime().force_reload(Some(state));
            JsonRpcResponse::ok(id, tool_ok(json!(status)))
        }
        "roleplay_lua_ui_crud" => {
            let op: crate::narrative::lua_runtime::UiCrudRequest =
                match serde_json::from_value(arguments) {
                    Ok(op) => op,
                    Err(error) => {
                        return JsonRpcResponse::ok(
                            id,
                            tool_error("invalid_argument", error.to_string()),
                        );
                    }
                };
            let doc = state.narrative().lua_runtime().apply_ui_crud(op);
            JsonRpcResponse::ok(id, tool_ok(json!(doc)))
        }
        "roleplay_lua_battle_view" => {
            #[derive(Deserialize)]
            struct BattleViewToolArgs {
                action: String,
                #[serde(default)]
                to: Option<String>,
                #[serde(flatten)]
                input: df_roleplay_script::BattleViewInput,
            }
            let args: BattleViewToolArgs = match serde_json::from_value(arguments) {
                Ok(args) => args,
                Err(error) => {
                    return JsonRpcResponse::ok(
                        id,
                        tool_error("invalid_argument", error.to_string()),
                    );
                }
            };
            match crate::battle_session::view_control::apply_battle_view_action(
                state,
                &args.action,
                args.to.as_deref(),
                args.input,
            )
            .await
            {
                Ok(result) => JsonRpcResponse::ok(id, tool_ok(result)),
                Err(message) => JsonRpcResponse::ok(id, tool_error("battle_view_failed", message)),
            }
        }
        other => JsonRpcResponse::err(id, -32602, format!("unknown tool: {other}")),
    }
}
