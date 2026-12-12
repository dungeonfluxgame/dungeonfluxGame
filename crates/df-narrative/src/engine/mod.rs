//! Unified Narrative Engine v2 pure core: configuration, World Charter, Factions/Fronts/Clocks,
//! Living World Clock, Turn-0 lossless runtime state, sequel arc handoff, and Fail-Closed Canon
//! Gate.
//!
//! Pure, deterministic, and `wasm32`-compatible: performs zero I/O, zero wall-clock reads, and
//! zero network or model calls.

pub mod clock;
pub mod config;
pub mod gate;
pub mod runtime;
pub mod world_charter;

#[cfg(test)]
mod tests;

pub use clock::{
    ClockAdvance, DayPeriod, HOURS_PER_DAY, LONG_REST_MINUTES, MINUTES_PER_DAY, MINUTES_PER_HOUR,
    NpcScheduleMove, NpcScheduleSlot, SECONDS_PER_MINUTE, WorldClock, WorldTickOutcome,
};
pub use config::{
    EMOTION_DECAY_TURNS_VARIABLE, EXPRESSIVE_TTS_VARIABLE, FACTIONS_COUNT_VARIABLE,
    FORGE_PLACES_MAX_VARIABLE, FORGE_PLACES_MIN_VARIABLE, FRONTS_COUNT_VARIABLE,
    HARVESTER_ENABLED_VARIABLE, HARVESTER_MODEL_VARIABLE, HISTORY_ERAS_COUNT_VARIABLE,
    LONG_REST_FRONT_TICKS_VARIABLE, MAX_EXCHANGE_BEATS_VARIABLE, MAXIMUM_EMOTION_DECAY_TURNS,
    MINIMUM_EMOTION_DECAY_TURNS, NarrativeEngineConfig, PASS2_TIMEOUT_MS_VARIABLE,
    STALL_TURNS_WORLD_MOVE_VARIABLE, TENSION_DECAY_CALM_TURN_VARIABLE, TRANSCRIPT_TAIL_VARIABLE,
    TRAVEL_FRONT_THRESHOLD_MIN_VARIABLE, VERIFIER_ENABLED_VARIABLE, VERIFIER_MODEL_VARIABLE,
    WORLD_CLOCK_BRIDGE_VARIABLE,
};
pub use gate::{
    CanonGate, DirectorProposal, GateVerdict, GateViolation, GateViolationKind, NpcBeatIntent,
    build_safe_npc_fallback,
};
pub use runtime::{ArcHandoffBrief, ArcSummary, StoryRuntimeState};
pub use world_charter::{
    CONTENT_SAFETY_DIRECTIVE, ClockFilled, ClockKind, Faction, FactionRelation,
    FactionRelationKind, FiredPortent, ForgedSecret, ForgedWorldBlueprint, GrimPortent,
    NarrativeClock, WorldCharter, validate_forged_world,
};
