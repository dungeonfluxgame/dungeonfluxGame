//! Typed contracts exchanged between the Rust roleplay host and the server-side Lua 5.4
//! director scripts.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

/// Errors produced while creating, loading, reloading, or calling the roleplay Lua engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoleplayLuaError {
    /// Filesystem I/O failure when reading scripts or canonicalizing paths.
    Io(String),
    /// Failure while constructing or hardening the Lua sandbox.
    Sandbox(String),
    /// Runtime, syntax, memory-limit, or instruction-limit error raised by Lua.
    Lua(String),
    /// A Lua director function returned a value that did not match the expected typed schema.
    InvalidOutput(String),
    /// A module lookup attempted to escape the configured scripts root directory.
    PathEscape(String),
    /// The required `director` entrypoint or a required director function was not found.
    MissingEntrypoint(String),
}

impl fmt::Display for RoleplayLuaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "roleplay Lua I/O error: {msg}"),
            Self::Sandbox(msg) => write!(f, "roleplay Lua sandbox error: {msg}"),
            Self::Lua(msg) => write!(f, "roleplay Lua error: {msg}"),
            Self::InvalidOutput(msg) => write!(f, "roleplay Lua invalid output: {msg}"),
            Self::PathEscape(msg) => write!(f, "roleplay Lua path escape rejected: {msg}"),
            Self::MissingEntrypoint(msg) => write!(f, "roleplay Lua missing entrypoint: {msg}"),
        }
    }
}

impl std::error::Error for RoleplayLuaError {}

/// Live health and hot-reload status of the roleplay Lua director engine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleplayLuaStatus {
    pub enabled: bool,
    pub scripts_dir: String,
    pub loaded_files: Vec<String>,
    pub reload_count: u64,
    pub last_reload_ok: bool,
    pub last_error: Option<String>,
    pub last_changed_file: Option<String>,
}

/// Inputs passed to `director.decide_visual_strategy`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualStrategyInput {
    pub configured_override: Option<String>,
    pub location_id: String,
    pub pov_id: Option<String>,
    pub lighting_band: String,
    pub room_changed: bool,
    pub pov_changed: bool,
    pub lighting_changed: bool,
    pub room_dirty: bool,
    pub turn_render_requested: bool,
}

/// Decision returned by `director.decide_visual_strategy`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualStrategyDecision {
    pub strategy: String,
    pub should_render_plate: bool,
    pub selected_pov: String,
    pub lighting_band: String,
}

/// Per-actor input for `director.compose_storybook_stage`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageActorInput {
    pub actor_key: String,
    pub display_name: String,
    pub dominant_emotion: String,
    pub speaking: bool,
    pub speech_beat: usize,
    pub is_party_hero: bool,
    pub ready_emotions: Vec<String>,
    pub has_talking_frames: bool,
    pub fallback_picture: Option<String>,
    /// Depth layer (`"foreground"` | `"background"`).
    #[serde(default)]
    pub layer: String,
    /// Physical damage state (`"none"` | `"light"` | `"heavy"`).
    #[serde(default)]
    pub damage_state: String,
}

/// Inputs passed to `director.compose_storybook_stage`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageComposeInput {
    pub location_id: String,
    pub pov_id: String,
    pub actors: Vec<StageActorInput>,
}

/// Positioned figure returned as part of `StageComposeOutput`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageFigureOutput {
    pub actor_key: String,
    pub display_name: String,
    pub mood_key: String,
    pub use_talking: bool,
    pub frame_index: usize,
    pub speaking: bool,
    pub facing: String,
    pub x_percent: f32,
    pub y_percent: f32,
    pub scale: f32,
    pub z_index: u16,
    /// Depth layer (`"foreground"` | `"background"`).
    #[serde(default)]
    pub layer: String,
}

/// Composed stage output returned by `director.compose_storybook_stage`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageComposeOutput {
    pub location_id: String,
    pub pov_id: String,
    pub figures: Vec<StageFigureOutput>,
}

/// Inputs passed to `director.evaluate_pacing`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PacingInput {
    pub turns_in_room: u16,
    pub obstacle_checks: u8,
    pub obstacle_turns: u8,
    pub turns_since_world_move: u64,
    pub requested_time_advance_min: u16,
    pub turns_since_emotion_shift: u8,
}

/// Decision returned by `director.evaluate_pacing`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PacingDecision {
    pub force_obstacle_resolution: bool,
    pub inject_world_move: bool,
    pub clamped_time_advance_min: u16,
    pub settle_emotions: bool,
}

/// Per-actor schedule entry for `director.evaluate_cast_schedule`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleActorInput {
    pub actor_key: String,
    pub location_id: String,
    pub role: String,
    pub from_minute: Option<u64>,
    pub until_minute: Option<u64>,
    pub next_location_id: Option<String>,
}

/// Per-location adjacency and lighting input for `director.evaluate_cast_schedule`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleLocationInput {
    pub location_id: String,
    pub adjacent_locations: Vec<String>,
    pub lighting_mode: String,
}

/// Inputs passed to `director.evaluate_cast_schedule`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleInput {
    pub current_location_id: String,
    pub now_minute: u64,
    pub locations: Vec<ScheduleLocationInput>,
    pub cast: Vec<ScheduleActorInput>,
}

/// Decision returned by `director.evaluate_cast_schedule`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleDecision {
    pub active_actors: Vec<String>,
    pub departed_actors: Vec<String>,
    pub prewarm_locations: Vec<String>,
    pub prewarm_actors: Vec<String>,
    pub upcoming_bosses: Vec<String>,
}

/// Lifecycle hook kind passed to `director.run_director_hook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectorHookKind {
    SceneOpen,
    PreTurn,
    PostTurn,
    ClockTick,
    CastChange,
}

impl DirectorHookKind {
    /// Returns the snake_case string name passed to Lua hooks.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SceneOpen => "scene_open",
            Self::PreTurn => "pre_turn",
            Self::PostTurn => "post_turn",
            Self::ClockTick => "clock_tick",
            Self::CastChange => "cast_change",
        }
    }
}

/// Inputs passed to `director.run_director_hook`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DirectorHookInput {
    pub location_id: String,
    pub pov_id: String,
    pub turn_index: u64,
    pub world_minute: u64,
    pub payload: serde_json::Value,
}

/// Output returned by `director.run_director_hook`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DirectorHookOutput {
    pub pov_override: Option<String>,
    pub lighting_hint: Option<String>,
    pub tempo_hint: Option<String>,
    pub notes: Vec<String>,
}

/// Snapshot of the current in-world clock exposed to Lua via `rp.clock()`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleplayClockView {
    pub day: u32,
    pub hour: u8,
    pub minute: u8,
    pub total_minutes: u64,
    pub period: String,
}

/// Snapshot of a roleplay location exposed to Lua via `rp.location()` and `rp.locations()`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleplayLocationView {
    pub location_id: String,
    pub name: String,
    pub pov_id: String,
    pub lighting_mode: String,
    pub style_anchor: String,
    pub adjacent_locations: Vec<String>,
    pub povs: Vec<String>,
}

/// Snapshot of a party hero or NPC actor exposed to Lua via `rp.party()`, `rp.npcs()`, and
/// `rp.actor(actor_key)`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleplayActorView {
    pub actor_key: String,
    pub display_name: String,
    pub is_party_hero: bool,
    pub location_id: String,
    pub role: String,
    pub dominant_emotion: String,
    pub speaking: bool,
    pub speech_beat: usize,
    pub from_minute: Option<u64>,
    pub until_minute: Option<u64>,
    pub next_location_id: Option<String>,
    pub ready_emotions: Vec<String>,
    pub has_talking_frames: bool,
    pub fallback_picture: Option<String>,
    /// Depth layer (`"foreground"` | `"background"`).
    #[serde(default)]
    pub layer: String,
    /// Physical damage state (`"none"` | `"light"` | `"heavy"`).
    #[serde(default)]
    pub damage_state: String,
    /// Maps pose/mood keys (for example `"talking"` or `"joy"`) to ordered frame media paths so
    /// `rp.pose(actor_key, mood, speaking, beat)` resolves deterministically with zero disk I/O.
    pub pose_map: BTreeMap<String, Vec<String>>,
}

/// Immutable point-in-time host state exposed through the read-only `rp.*` Lua capability API.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleplayHostSnapshot {
    pub clock: RoleplayClockView,
    pub current_location: RoleplayLocationView,
    pub locations: Vec<RoleplayLocationView>,
    pub party: Vec<RoleplayActorView>,
    pub npcs: Vec<RoleplayActorView>,
    /// Cached POV keys formatted as `"location_id:pov_id:lighting_band"`.
    pub cached_povs: Vec<String>,
    pub configured_strategy: Option<String>,
    pub turns_in_room: u16,
    pub obstacle_checks: u8,
    pub obstacle_turns: u8,
    pub turns_since_world_move: u64,
    pub turns_since_emotion_shift: u8,
}

/// Event payload delivered to `director.handle_event(event)`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleplayEvent {
    pub kind: String,
    pub turn_index: u64,
    pub location_id: String,
    pub pov_id: String,
    pub room_changed: bool,
    pub pov_changed: bool,
    pub lighting_changed: bool,
    pub room_dirty: bool,
    pub turn_render_requested: bool,
    pub requested_time_advance_min: u16,
    pub active_speaker: Option<String>,
    pub payload: serde_json::Value,
}

/// Typed, validated host command emitted by Lua scripts via `rp.cmd.*` or `rp.log(...)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RoleplayCommand {
    StageFigure {
        actor_key: String,
        display_name: String,
        picture: Option<String>,
        mood: String,
        speaking: bool,
        facing: String,
        x_percent: f32,
        y_percent: f32,
        scale: f32,
        z_index: u16,
        /// Depth layer (`"foreground"` | `"background"`).
        #[serde(default)]
        layer: String,
    },
    ClearStaleFigures {
        keep_actor_keys: Vec<String>,
    },
    SetBackdrop {
        location_id: String,
        pov_id: String,
        lighting_band: String,
        render_if_missing: bool,
        strategy: String,
    },
    Prewarm {
        locations: Vec<String>,
        actors: Vec<String>,
        bosses: Vec<String>,
    },
    AdvanceClock {
        minutes: u16,
    },
    SetEmotion {
        actor_key: String,
        emotion: String,
        reason: String,
    },
    EmitPacing {
        force_obstacle_resolution: bool,
        inject_world_move: bool,
        settle_emotions: bool,
    },
    CueTempo {
        intensity_hint: Option<String>,
        lighting_hint: Option<String>,
        note: Option<String>,
    },
    Log {
        level: String,
        message: String,
    },
}

/// Aggregated result returned by [`crate::RoleplayLuaEngine::dispatch_event`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleplayDispatchResult {
    pub commands: Vec<RoleplayCommand>,
    pub logs: Vec<(String, String)>,
}

/// One scheduled character expression or talking strip slot returned by
/// `director.plan_expressions()`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExpressionSlotPlan {
    pub key: String,
    pub label: String,
    pub tier: u8,
    pub cues: [String; 3],
    pub fallback_key: String,
}

/// Full 14-slot character expression schedule returned by `director.plan_expressions()`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExpressionSchedulePlan {
    pub slots: Vec<ExpressionSlotPlan>,
}

/// Context passed to `assets/roleplay/scripts/prompts.lua` policy builders.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptPolicyInput {
    pub location_id: String,
    pub location_name: String,
    pub lighting_band: String,
    pub weather: String,
    pub is_indoor: bool,
    pub is_admin: bool,
    pub music_mood: String,
    pub active_speaker: Option<String>,
    pub departed_npcs: Vec<String>,
    pub is_continuing_beat: bool,
}

/// Aggregated prompt craft, scene-plate, and escalation directives returned by
/// `assets/roleplay/scripts/prompts.lua`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptPolicyOutput {
    pub storyteller_addendum: String,
    pub npc_dialogue_addendum: String,
    pub scene_plate_direction: String,
    pub scene_plate_avoid_terms: Vec<String>,
    pub exchange_escalation_directive: String,
}

/// Context passed to `turn_policy.evaluate_turn_policy` in `assets/roleplay/scripts/turn_policy.lua`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TurnPolicyInput {
    pub has_roll: bool,
    pub music_mood: String,
    pub speech_playing: bool,
    pub is_admin: bool,
    pub is_escalated: bool,
    pub has_world_move: bool,
    pub has_fact_deltas: bool,
    pub has_lead_update: bool,
    pub has_room_changes: bool,
    pub location_changed: bool,
    pub is_composition: bool,
    pub speaker_was_in_departure_scene: bool,
    pub has_substantive_beat: bool,
    pub card_history_window: Option<usize>,
}

/// Turn-loop, exchange pacing, settle-delay, and roll-UX decisions returned by
/// `turn_policy.evaluate_turn_policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TurnPolicyOutput {
    pub max_exchange_beats: usize,
    pub pre_unlock_exchange_beats: bool,
    pub post_roll_settle_delay_ms: u64,
    pub allow_suppress_dm_narration: bool,
    pub preserve_travel_speech: bool,
    pub card_history_window: usize,
    pub turn_watchdog_timeout_secs: u64,
    pub roll_needs_intent_template: String,
}

impl Default for TurnPolicyOutput {
    fn default() -> Self {
        Self {
            max_exchange_beats: 3,
            pre_unlock_exchange_beats: true,
            post_roll_settle_delay_ms: 1_200,
            allow_suppress_dm_narration: true,
            preserve_travel_speech: false,
            card_history_window: 15,
            turn_watchdog_timeout_secs: 120,
            roll_needs_intent_template: "Say what you're trying to learn or do in Act first (or include what you're checking), and the Storyteller will call for the {check}.".to_owned(),
        }
    }
}

/// Clue normalization, deduplication, and lead-bridging policy returned by
/// `journal_policy.clue_policy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JournalPolicyOutput {
    pub max_clue_chars: usize,
    pub dedup_token_overlap_ratio: f64,
    pub keep_distinct_documents_separate: bool,
    pub bridge_open_clues_to_leads: bool,
    pub multi_hop_via_prefix: String,
}

impl Default for JournalPolicyOutput {
    fn default() -> Self {
        Self {
            max_clue_chars: 480,
            dedup_token_overlap_ratio: 0.75,
            keep_distinct_documents_separate: true,
            bridge_open_clues_to_leads: true,
            multi_hop_via_prefix: "Via ".to_owned(),
        }
    }
}
