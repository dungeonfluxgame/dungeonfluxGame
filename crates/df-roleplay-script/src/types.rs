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
    /// A script CRUD filename, size, or protected-entrypoint rule was violated.
    InvalidScript(String),
    /// A requested `.lua` script file does not exist inside `scripts_dir`.
    ScriptNotFound(String),
    /// A script write or delete failed live VM reload and was atomically rolled back.
    ScriptReloadRejected {
        name: String,
        error: String,
        rolled_back: bool,
    },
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
            Self::InvalidScript(msg) => write!(f, "roleplay Lua invalid script: {msg}"),
            Self::ScriptNotFound(name) => write!(f, "roleplay Lua script not found: {name}"),
            Self::ScriptReloadRejected {
                name,
                error,
                rolled_back,
            } => write!(
                f,
                "roleplay Lua reload rejected for '{name}' (rolled_back={rolled_back}): {error}"
            ),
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
    #[serde(default)]
    pub species: Option<String>,
    #[serde(default)]
    pub height_inches: Option<u32>,
    #[serde(default)]
    pub scale_pct: Option<u16>,
    #[serde(default)]
    pub time_of_day_period: Option<String>,
    #[serde(default)]
    pub player_label: Option<String>,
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
    SpawnBattleView(BattleViewSpec),
    TransitionBattleView {
        to: String,
        spec: BattleViewSpec,
    },
    ConfigureBattleView(BattleViewSpec),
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
    pub is_storyteller_clarification: bool,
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

/// Inputs passed to `director.eval_world_clock_policy` (`assets/roleplay/scripts/clock_policy.lua`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldClockPolicyInput {
    pub hour: u8,
    pub minute: u8,
    pub period: String,
    pub weather: String,
    pub role: Option<String>,
    /// Optional dynamic time-dilation mode: `"heavy_interaction"` (30m/hr), `"high_pace"`
    /// (15m/hr), or `"normal"` / `None` (baseline).
    pub pace_mode: Option<String>,
}

/// World-clock dilation, lighting cues, weather plate cues, and NPC circadian feelings returned by
/// `director.eval_world_clock_policy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldClockPolicyOutput {
    pub game_minutes_per_real_minute: f64,
    pub max_time_advance_min: u16,
    pub period: String,
    pub plate_lighting_cue: String,
    pub weather_plate_cue: Option<String>,
    pub time_dilation_label: String,
    pub npc_energy: String,
    pub npc_baseline_feeling: String,
    pub npc_storyteller_cue: String,
    pub npc_role_feeling: String,
}

impl Default for WorldClockPolicyOutput {
    fn default() -> Self {
        Self {
            game_minutes_per_real_minute: 6.0,
            max_time_advance_min: 480,
            period: "morning".to_owned(),
            plate_lighting_cue: "crisp morning sunlight at a low angle, cool clear air".to_owned(),
            weather_plate_cue: None,
            time_dilation_label: "1 in-game hour = 10 real-time minutes (6x realtime)".to_owned(),
            npc_energy: "fresh".to_owned(),
            npc_baseline_feeling: "alert, brisk, focused on morning trade and tasks".to_owned(),
            npc_storyteller_cue: "NPCs are crisp, alert, and busy with morning deliveries, errands, and opening routines.".to_owned(),
            npc_role_feeling: "alert, brisk, focused on morning duties".to_owned(),
        }
    }
}

/// Inputs passed to `director.decide_dialogue_routing`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DialogueRoutingInput {
    pub is_admin_override: bool,
    pub action_kind: String,
    pub target_npc: Option<String>,
    pub target_is_present: bool,
    pub present_npc_count: usize,
    pub pacing_directive: String,
    pub action_text: String,
}

/// Dialogue routing and speculative Pass-2 decision returned by `director.decide_dialogue_routing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DialogueRoutingDecision {
    pub mode: String,
    pub use_direct_fast_path: bool,
    pub is_ambiguous_group: bool,
    pub suppress_dm_narration: bool,
    pub clock_advance_minutes: u16,
    pub max_speculative_npcs: usize,
    pub max_exchange_beats: usize,
    pub is_storyteller_clarification: bool,
}

impl Default for DialogueRoutingDecision {
    fn default() -> Self {
        Self {
            mode: "storyteller_turn".to_owned(),
            use_direct_fast_path: false,
            is_ambiguous_group: false,
            suppress_dm_narration: false,
            clock_advance_minutes: 0,
            max_speculative_npcs: 1,
            max_exchange_beats: 1,
            is_storyteller_clarification: false,
        }
    }
}

/// Inputs passed to `director.eval_social_voice_policy` (`assets/roleplay/scripts/social_voice.lua`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SocialVoicePolicyInput {
    pub attitude: String,
    pub rapport: i16,
    pub primary_emotion: String,
    pub intensity: u8,
    pub requested_delivery: String,
    pub music_mood: String,
    pub expressive_tts: bool,
    pub raw_rapport_delta: i16,
}

/// Disposition, expression key, expressive TTS delivery/intensity, and clamped rapport delta
/// returned by `director.eval_social_voice_policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SocialVoicePolicyOutput {
    pub disposition: String,
    pub expression_key: String,
    pub effective_delivery: String,
    pub intensity: Option<u8>,
    pub narration_delivery: String,
    pub narration_intensity: Option<u8>,
    pub clamped_rapport_delta: i16,
    pub high_drama_intensity_floor: u8,
}

impl Default for SocialVoicePolicyOutput {
    fn default() -> Self {
        Self {
            disposition: "neutral".to_owned(),
            expression_key: "trust".to_owned(),
            effective_delivery: "neutral".to_owned(),
            intensity: None,
            narration_delivery: "neutral".to_owned(),
            narration_intensity: None,
            clamped_rapport_delta: 0,
            high_drama_intensity_floor: 65,
        }
    }
}

/// TV narration dwell, speech queue wait, camera zoom, and private-speech observer policy
/// returned by `director.eval_presentation_timing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresentationTimingPolicy {
    pub dm_done_dwell_ms: u64,
    pub dm_speaker_dwell_ms: u64,
    pub min_player_bubble_dwell_ms: u64,
    pub max_speech_queue_wait_ms: u64,
    pub max_npc_sequencing_delay_ms: u64,
    pub npc_exchange_breath_ms: u64,
    pub grounded_speaker_zoom_percent: u16,
    pub scenery_inspect_zoom_percent: u16,
    pub scenery_inspect_camera_ms: u64,
    pub private_speech_observer_template: String,
}

impl Default for PresentationTimingPolicy {
    fn default() -> Self {
        Self {
            dm_done_dwell_ms: 6_250,
            dm_speaker_dwell_ms: 2_500,
            min_player_bubble_dwell_ms: 3_000,
            max_speech_queue_wait_ms: 45_000,
            max_npc_sequencing_delay_ms: 15_000,
            npc_exchange_breath_ms: 1_200,
            grounded_speaker_zoom_percent: 105,
            scenery_inspect_zoom_percent: 104,
            scenery_inspect_camera_ms: 2_500,
            private_speech_observer_template:
                "{speaker} answers quietly—only {hero} catches the words.".to_owned(),
        }
    }
}

/// Inputs passed to `director.resolve_encounter_route`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EncounterRouteInput {
    pub scene_key: String,
    pub preset_key: String,
    pub location_id: String,
    pub music_mood: String,
}

/// Battle arena level id, encounter preset, and tabletop fallback brawl AC returned by
/// `director.resolve_encounter_route`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EncounterRouteOutput {
    pub level_id: String,
    pub preset: String,
    pub fallback_brawl_ac: u8,
}

impl Default for EncounterRouteOutput {
    fn default() -> Self {
        Self {
            level_id: "34eb266d".to_owned(),
            preset: "bandit_captain".to_owned(),
            fallback_brawl_ac: 10,
        }
    }
}

/// Optional overrides passed to `director.resolve_battle_view` (`assets/roleplay/scripts/battle_view.lua`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BattleViewInput {
    pub arena: Option<String>,
    pub level: Option<String>,
    pub title: Option<String>,
    pub replay_id: Option<String>,
    pub live_only: bool,
    pub preset: Option<String>,
    pub actor_id: Option<String>,
    pub encounter_id: Option<String>,
    pub fixture: Option<String>,
    pub dev_tools: Option<bool>,
    pub paused: Option<bool>,
    pub seek_step: Option<u32>,
    pub resume_live: Option<bool>,
    pub review_only: bool,
    pub round_cap: Option<u32>,
    pub transition_style: Option<String>,
    pub transition_ms: Option<u64>,
    pub aspect_16_9: Option<bool>,
    pub resolution: Option<String>,
}

/// Resolved 3D battle scene view specification returned by `director.resolve_battle_view` and
/// carried by `rp.cmd.spawn_battle_view` / `transition_battle_view` / `configure_battle_view`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BattleViewSpec {
    pub level: String,
    pub title: String,
    pub replay_id: Option<String>,
    pub preset: String,
    pub actor_id: Option<String>,
    pub encounter_id: Option<String>,
    pub fixture: String,
    pub dev_tools: bool,
    pub paused: Option<bool>,
    pub seek_step: Option<u32>,
    pub resume_live: bool,
    pub review_only: bool,
    pub round_cap: Option<u32>,
    pub transition_style: String,
    pub transition_ms: u64,
    pub aspect_16_9: Option<bool>,
    pub resolution: Option<String>,
}

impl Default for BattleViewSpec {
    fn default() -> Self {
        Self {
            level: "74a03f36".to_owned(),
            title: "Slufter Warband Battle".to_owned(),
            replay_id: Some("74a03f36-1797360705498-8".to_owned()),
            preset: "warband".to_owned(),
            actor_id: Some("hero_fighter".to_owned()),
            encounter_id: Some("playground_slufter_warband".to_owned()),
            fixture: "battle_scene.json".to_owned(),
            dev_tools: false,
            paused: None,
            seek_step: None,
            resume_live: true,
            review_only: false,
            round_cap: None,
            transition_style: "fade".to_owned(),
            transition_ms: 600,
            aspect_16_9: None,
            resolution: None,
        }
    }
}

/// Summary metadata for one `.lua` script inside the root-jailed `scripts_dir`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LuaScriptSummary {
    pub name: String,
    pub bytes: u64,
    pub modified_ms: u64,
}

/// Full document payload returned by [`crate::RoleplayLuaEngine::read_script`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LuaScriptDocument {
    pub name: String,
    pub content: String,
    pub bytes: u64,
    pub modified_ms: u64,
}

/// Result returned by [`crate::RoleplayLuaEngine::write_script_and_reload`] and
/// [`crate::RoleplayLuaEngine::delete_script_and_reload`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LuaScriptMutationResult {
    pub name: String,
    pub action: String,
    pub bytes: u64,
    pub status: RoleplayLuaStatus,
}
