//! Configuration and safe environment parsing for the unified Narrative Engine v2 runtime.
//!
//! All numeric parameters clamp into safe bounds on parse and in
//! [`NarrativeEngineConfig::sanitized`] so malformed or extreme values never panic or disable
//! runtime invariants.

use serde::{Deserialize, Serialize};

use df_knowledge::memory::MemoryEngineConfig;

pub const HARVESTER_ENABLED_VARIABLE: &str = "DF_NARRATIVE_HARVESTER_ENABLED";
pub const HARVESTER_MODEL_VARIABLE: &str = "DF_NARRATIVE_HARVESTER_MODEL";
pub const VERIFIER_ENABLED_VARIABLE: &str = "DF_NARRATIVE_VERIFIER_ENABLED";
pub const VERIFIER_MODEL_VARIABLE: &str = "DF_NARRATIVE_VERIFIER_MODEL";
pub const PASS2_TIMEOUT_MS_VARIABLE: &str = "DF_NARRATIVE_PASS2_TIMEOUT_MS";
pub const MAX_EXCHANGE_BEATS_VARIABLE: &str = "DF_NARRATIVE_MAX_EXCHANGE_BEATS";
pub const TRANSCRIPT_TAIL_VARIABLE: &str = "DF_NARRATIVE_TRANSCRIPT_TAIL";
pub const FACTIONS_COUNT_VARIABLE: &str = "DF_NARRATIVE_FACTIONS_COUNT";
pub const FRONTS_COUNT_VARIABLE: &str = "DF_NARRATIVE_FRONTS_COUNT";
pub const HISTORY_ERAS_COUNT_VARIABLE: &str = "DF_NARRATIVE_HISTORY_ERAS_COUNT";
pub const FORGE_PLACES_MIN_VARIABLE: &str = "DF_NARRATIVE_FORGE_PLACES_MIN";
pub const FORGE_PLACES_MAX_VARIABLE: &str = "DF_NARRATIVE_FORGE_PLACES_MAX";
pub const LONG_REST_FRONT_TICKS_VARIABLE: &str = "DF_NARRATIVE_LONG_REST_FRONT_TICKS";
pub const TRAVEL_FRONT_THRESHOLD_MIN_VARIABLE: &str = "DF_NARRATIVE_TRAVEL_FRONT_THRESHOLD_MIN";
pub const STALL_TURNS_WORLD_MOVE_VARIABLE: &str = "DF_NARRATIVE_STALL_TURNS_WORLD_MOVE";
pub const TENSION_DECAY_CALM_TURN_VARIABLE: &str = "DF_NARRATIVE_TENSION_DECAY_CALM_TURN";
pub const WORLD_CLOCK_BRIDGE_VARIABLE: &str = "DF_NARRATIVE_WORLD_CLOCK_BRIDGE";
pub const EXPRESSIVE_TTS_VARIABLE: &str = "DF_NARRATIVE_EXPRESSIVE_TTS";
pub const EMOTION_DECAY_TURNS_VARIABLE: &str = "DF_NARRATIVE_EMOTION_DECAY_TURNS";

pub const MINIMUM_PASS2_TIMEOUT_MS: u64 = 1_500;
pub const MAXIMUM_PASS2_TIMEOUT_MS: u64 = 30_000;
pub const MAXIMUM_EXCHANGE_BEATS: u8 = 6;
pub const MINIMUM_TRANSCRIPT_TAIL: usize = 4;
pub const MAXIMUM_TRANSCRIPT_TAIL: usize = 24;
pub const MINIMUM_FACTIONS_COUNT: u8 = 2;
pub const MAXIMUM_FACTIONS_COUNT: u8 = 5;
pub const MINIMUM_FRONTS_COUNT: u8 = 1;
pub const MAXIMUM_FRONTS_COUNT: u8 = 4;
pub const MINIMUM_HISTORY_ERAS_COUNT: u8 = 2;
pub const MAXIMUM_HISTORY_ERAS_COUNT: u8 = 6;
pub const MINIMUM_FORGE_PLACES_MIN: u8 = 3;
pub const MAXIMUM_FORGE_PLACES_MIN: u8 = 8;
pub const MINIMUM_FORGE_PLACES_MAX: u8 = 4;
pub const MAXIMUM_FORGE_PLACES_MAX: u8 = 12;
pub const MAXIMUM_LONG_REST_FRONT_TICKS: u8 = 3;
pub const MINIMUM_TRAVEL_FRONT_THRESHOLD_MIN: u32 = 30;
pub const MAXIMUM_TRAVEL_FRONT_THRESHOLD_MIN: u32 = 720;
pub const MINIMUM_STALL_TURNS_WORLD_MOVE: u8 = 2;
pub const MAXIMUM_STALL_TURNS_WORLD_MOVE: u8 = 12;
pub const MAXIMUM_TENSION_DECAY_CALM_TURN: u8 = 25;
pub const MINIMUM_EMOTION_DECAY_TURNS: u8 = 1;
pub const MAXIMUM_EMOTION_DECAY_TURNS: u8 = 20;

/// Tunable runtime, forge, verifier, world-clock, and memory settings for Narrative Engine v2.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NarrativeEngineConfig {
    /// Embedded bi-temporal memory and hybrid retrieval configuration.
    pub memory: MemoryEngineConfig,
    /// Whether the post-commit async Canon Harvester extracts improvised prose facts.
    pub harvester_enabled: bool,
    /// Optional model tier override for the async Canon Harvester.
    pub harvester_model: Option<String>,
    /// Whether the targeted fast semantic verifier runs on secret or failed-roll turns.
    pub verifier_enabled: bool,
    /// Optional model tier override for the targeted semantic verifier.
    pub verifier_model: Option<String>,
    /// Deadline in milliseconds for Pass-2 epistemic NPC realization.
    pub pass2_timeout_ms: u64,
    /// Maximum NPC-to-NPC exchange beats permitted in one turn.
    pub max_exchange_beats: u8,
    /// Number of complete recent turns kept in the verbatim working tail.
    pub transcript_tail: usize,
    /// Target number of competing factions forged for a world charter.
    pub factions_count: u8,
    /// Target number of active Fronts forged for a world charter.
    pub fronts_count: u8,
    /// Target number of historical eras seeded into world history.
    pub history_eras_count: u8,
    /// Minimum distinct places forged in a region atlas.
    pub forge_places_min: u8,
    /// Maximum distinct places forged in a region atlas.
    pub forge_places_max: u8,
    /// Number of urgency ticks applied to active Fronts on a long rest.
    pub long_rest_front_ticks: u8,
    /// Travel duration in in-world minutes at or above which active Fronts tick.
    pub travel_front_threshold_min: u32,
    /// Consecutive turns without progress before an off-screen Front advances.
    pub stall_turns_world_move: u8,
    /// Narrative tension points decayed on a calm tick with no fired portents.
    pub tension_decay_calm_turn: u8,
    /// Whether the living world-clock bridge advances NPC schedules and Fronts.
    pub world_clock_bridge: bool,
    /// Whether expressive TTS delivery cues and inline v3 tags are enabled.
    pub expressive_tts: bool,
    /// Calm turns without re-triggering before an NPC's acute emotional spike settles.
    pub emotion_decay_turns: u8,
}

impl Default for NarrativeEngineConfig {
    fn default() -> Self {
        Self {
            memory: MemoryEngineConfig::default(),
            harvester_enabled: true,
            harvester_model: None,
            verifier_enabled: true,
            verifier_model: None,
            pass2_timeout_ms: 8_000,
            max_exchange_beats: 3,
            transcript_tail: 8,
            factions_count: 3,
            fronts_count: 2,
            history_eras_count: 3,
            forge_places_min: 4,
            forge_places_max: 7,
            long_rest_front_ticks: 1,
            travel_front_threshold_min: 120,
            stall_turns_world_move: 4,
            tension_decay_calm_turn: 5,
            world_clock_bridge: true,
            expressive_tts: true,
            emotion_decay_turns: 4,
        }
    }
}

impl NarrativeEngineConfig {
    /// Reads documented `DF_NARRATIVE_*` and `DF_MEMORY_*` environment variables safely.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// Parses configuration from a caller-supplied lookup function without mutating process env.
    #[must_use]
    pub fn from_lookup<F>(lookup: &F) -> Self
    where
        F: Fn(&str) -> Option<String> + ?Sized,
    {
        let defaults = Self::default();
        let forge_places_min = parse_u8_clamped(
            lookup(FORGE_PLACES_MIN_VARIABLE).as_deref(),
            defaults.forge_places_min,
            MINIMUM_FORGE_PLACES_MIN,
            MAXIMUM_FORGE_PLACES_MIN,
        );
        let forge_places_max = parse_u8_clamped(
            lookup(FORGE_PLACES_MAX_VARIABLE).as_deref(),
            defaults.forge_places_max,
            MINIMUM_FORGE_PLACES_MAX,
            MAXIMUM_FORGE_PLACES_MAX,
        )
        .max(forge_places_min);

        Self {
            memory: MemoryEngineConfig::from_lookup(|name| lookup(name)),
            harvester_enabled: parse_bool_default(
                lookup(HARVESTER_ENABLED_VARIABLE).as_deref(),
                defaults.harvester_enabled,
            ),
            harvester_model: parse_optional_non_empty(lookup(HARVESTER_MODEL_VARIABLE)),
            verifier_enabled: parse_bool_default(
                lookup(VERIFIER_ENABLED_VARIABLE).as_deref(),
                defaults.verifier_enabled,
            ),
            verifier_model: parse_optional_non_empty(lookup(VERIFIER_MODEL_VARIABLE)),
            pass2_timeout_ms: parse_u64_clamped(
                lookup(PASS2_TIMEOUT_MS_VARIABLE).as_deref(),
                defaults.pass2_timeout_ms,
                MINIMUM_PASS2_TIMEOUT_MS,
                MAXIMUM_PASS2_TIMEOUT_MS,
            ),
            max_exchange_beats: parse_u8_clamped(
                lookup(MAX_EXCHANGE_BEATS_VARIABLE).as_deref(),
                defaults.max_exchange_beats,
                0,
                MAXIMUM_EXCHANGE_BEATS,
            ),
            transcript_tail: parse_usize_clamped(
                lookup(TRANSCRIPT_TAIL_VARIABLE).as_deref(),
                defaults.transcript_tail,
                MINIMUM_TRANSCRIPT_TAIL,
                MAXIMUM_TRANSCRIPT_TAIL,
            ),
            factions_count: parse_u8_clamped(
                lookup(FACTIONS_COUNT_VARIABLE).as_deref(),
                defaults.factions_count,
                MINIMUM_FACTIONS_COUNT,
                MAXIMUM_FACTIONS_COUNT,
            ),
            fronts_count: parse_u8_clamped(
                lookup(FRONTS_COUNT_VARIABLE).as_deref(),
                defaults.fronts_count,
                MINIMUM_FRONTS_COUNT,
                MAXIMUM_FRONTS_COUNT,
            ),
            history_eras_count: parse_u8_clamped(
                lookup(HISTORY_ERAS_COUNT_VARIABLE).as_deref(),
                defaults.history_eras_count,
                MINIMUM_HISTORY_ERAS_COUNT,
                MAXIMUM_HISTORY_ERAS_COUNT,
            ),
            forge_places_min,
            forge_places_max,
            long_rest_front_ticks: parse_u8_clamped(
                lookup(LONG_REST_FRONT_TICKS_VARIABLE).as_deref(),
                defaults.long_rest_front_ticks,
                0,
                MAXIMUM_LONG_REST_FRONT_TICKS,
            ),
            travel_front_threshold_min: parse_u32_clamped(
                lookup(TRAVEL_FRONT_THRESHOLD_MIN_VARIABLE).as_deref(),
                defaults.travel_front_threshold_min,
                MINIMUM_TRAVEL_FRONT_THRESHOLD_MIN,
                MAXIMUM_TRAVEL_FRONT_THRESHOLD_MIN,
            ),
            stall_turns_world_move: parse_u8_clamped(
                lookup(STALL_TURNS_WORLD_MOVE_VARIABLE).as_deref(),
                defaults.stall_turns_world_move,
                MINIMUM_STALL_TURNS_WORLD_MOVE,
                MAXIMUM_STALL_TURNS_WORLD_MOVE,
            ),
            tension_decay_calm_turn: parse_u8_clamped(
                lookup(TENSION_DECAY_CALM_TURN_VARIABLE).as_deref(),
                defaults.tension_decay_calm_turn,
                0,
                MAXIMUM_TENSION_DECAY_CALM_TURN,
            ),
            world_clock_bridge: parse_bool_default(
                lookup(WORLD_CLOCK_BRIDGE_VARIABLE).as_deref(),
                defaults.world_clock_bridge,
            ),
            expressive_tts: parse_bool_default(
                lookup(EXPRESSIVE_TTS_VARIABLE).as_deref(),
                defaults.expressive_tts,
            ),
            emotion_decay_turns: parse_u8_clamped(
                lookup(EMOTION_DECAY_TURNS_VARIABLE).as_deref(),
                defaults.emotion_decay_turns,
                MINIMUM_EMOTION_DECAY_TURNS,
                MAXIMUM_EMOTION_DECAY_TURNS,
            ),
        }
    }

    /// Returns a clamped copy enforcing all invariants even when constructed programmatically.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let forge_places_min = self
            .forge_places_min
            .clamp(MINIMUM_FORGE_PLACES_MIN, MAXIMUM_FORGE_PLACES_MIN);
        let forge_places_max = self
            .forge_places_max
            .clamp(MINIMUM_FORGE_PLACES_MAX, MAXIMUM_FORGE_PLACES_MAX)
            .max(forge_places_min);

        Self {
            memory: self.memory.sanitized(),
            harvester_enabled: self.harvester_enabled,
            harvester_model: parse_optional_non_empty(self.harvester_model),
            verifier_enabled: self.verifier_enabled,
            verifier_model: parse_optional_non_empty(self.verifier_model),
            pass2_timeout_ms: self
                .pass2_timeout_ms
                .clamp(MINIMUM_PASS2_TIMEOUT_MS, MAXIMUM_PASS2_TIMEOUT_MS),
            max_exchange_beats: self.max_exchange_beats.min(MAXIMUM_EXCHANGE_BEATS),
            transcript_tail: self
                .transcript_tail
                .clamp(MINIMUM_TRANSCRIPT_TAIL, MAXIMUM_TRANSCRIPT_TAIL),
            factions_count: self
                .factions_count
                .clamp(MINIMUM_FACTIONS_COUNT, MAXIMUM_FACTIONS_COUNT),
            fronts_count: self
                .fronts_count
                .clamp(MINIMUM_FRONTS_COUNT, MAXIMUM_FRONTS_COUNT),
            history_eras_count: self
                .history_eras_count
                .clamp(MINIMUM_HISTORY_ERAS_COUNT, MAXIMUM_HISTORY_ERAS_COUNT),
            forge_places_min,
            forge_places_max,
            long_rest_front_ticks: self
                .long_rest_front_ticks
                .min(MAXIMUM_LONG_REST_FRONT_TICKS),
            travel_front_threshold_min: self.travel_front_threshold_min.clamp(
                MINIMUM_TRAVEL_FRONT_THRESHOLD_MIN,
                MAXIMUM_TRAVEL_FRONT_THRESHOLD_MIN,
            ),
            stall_turns_world_move: self.stall_turns_world_move.clamp(
                MINIMUM_STALL_TURNS_WORLD_MOVE,
                MAXIMUM_STALL_TURNS_WORLD_MOVE,
            ),
            tension_decay_calm_turn: self
                .tension_decay_calm_turn
                .min(MAXIMUM_TENSION_DECAY_CALM_TURN),
            world_clock_bridge: self.world_clock_bridge,
            expressive_tts: self.expressive_tts,
            emotion_decay_turns: self
                .emotion_decay_turns
                .clamp(MINIMUM_EMOTION_DECAY_TURNS, MAXIMUM_EMOTION_DECAY_TURNS),
        }
    }
}

fn parse_optional_non_empty(raw: Option<String>) -> Option<String> {
    raw.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

fn parse_u8_clamped(raw: Option<&str>, default: u8, min: u8, max: u8) -> u8 {
    raw.and_then(|value| value.trim().parse::<u8>().ok())
        .map_or(default, |parsed| parsed.clamp(min, max))
}

fn parse_u32_clamped(raw: Option<&str>, default: u32, min: u32, max: u32) -> u32 {
    raw.and_then(|value| value.trim().parse::<u32>().ok())
        .map_or(default, |parsed| parsed.clamp(min, max))
}

fn parse_u64_clamped(raw: Option<&str>, default: u64, min: u64, max: u64) -> u64 {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(default, |parsed| parsed.clamp(min, max))
}

fn parse_usize_clamped(raw: Option<&str>, default: usize, min: usize, max: usize) -> usize {
    raw.and_then(|value| value.trim().parse::<usize>().ok())
        .map_or(default, |parsed| parsed.clamp(min, max))
}

fn parse_bool_default(raw: Option<&str>, default: bool) -> bool {
    let Some(value) = raw else {
        return default;
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}
