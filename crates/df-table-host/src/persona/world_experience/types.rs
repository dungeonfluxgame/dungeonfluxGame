//! Persisted world-experience state, prompt cue contracts, constants, and typed bridge errors.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use df_experience::cooldown::RefusalError;
use df_experience::pacing::PacingError;
use df_experience::spotlight::SpotlightError;
use df_experience::window::WindowError;
use df_model::checkpoint::CheckpointError;
use df_world::{DueSelectionError, EnvironmentalDeltaError, ScheduleAdvancementError};

/// Logical seconds advanced per story narration beat when no explicit duration is supplied.
pub(crate) const BEAT_DURATION_TICKS: u64 = 60;

/// Rolling spotlight activity horizon in logical seconds (30 minutes of story clock).
pub(crate) const SPOTLIGHT_HORIZON_SECS: u64 = 1_800;

/// Cooldown duration after a player explicitly declines a voluntary spotlight opportunity.
pub(crate) const SPOTLIGHT_DECLINE_COOLDOWN_SECS: u64 = 300;

/// Suggested rest threshold in logical seconds (45 minutes of active story clock).
pub(crate) const PACING_REST_AFTER_SECS: u64 = 2_700;

/// Tension threshold (`story.steering.tension`) at which macro pacing suggests lowering intensity.
pub(crate) const PACING_LOWER_INTENSITY_AT: i64 = 70;

/// Beat fatigue count at which macro pacing suggests lowering intensity.
pub(crate) const PACING_LOWER_AFTER_FATIGUE: u64 = 8;

pub(super) const SPOTLIGHT_TTL_SECS: u64 = 120;
pub(super) const DUE_SELECTION_DEADLINE_SECS: u64 = 5;
pub(super) const MAX_WORLD_RECORDS: usize = 512;
pub(super) const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
pub(super) const PACKAGE_LABEL: &str = "df-table-host-story";

fn default_true() -> bool {
    true
}

fn default_one() -> u64 {
    1
}

/// A scheduled world event evaluated by `df_world::select_due_events` and (when `npc_id` and
/// `to_place` are present) `df_world::stage_schedule_advancement`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryWorldEvent {
    pub id: String,
    pub label: String,
    pub due_tick: u64,
    #[serde(default)]
    pub npc_id: Option<String>,
    #[serde(default)]
    pub from_place: Option<String>,
    #[serde(default)]
    pub to_place: Option<String>,
    #[serde(default)]
    pub fired: bool,
}

/// A scheduled environmental condition change at a scene, evaluated by
/// `df_world::stage_environmental_delta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryEnvDelta {
    pub place: String,
    pub condition: String,
    pub due_tick: u64,
    #[serde(default)]
    pub applied: bool,
}

/// One committed player seat turn recorded for `df_experience::window::ActivityWindow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatActivityRecord {
    pub seat_id: String,
    pub tick: u64,
    pub event_seq: u64,
}

/// One explicit voluntary spotlight decline recorded for `df_experience::cooldown::RefusalMemory`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatDeclineRecord {
    pub seat_id: String,
    pub opportunity_seq: u64,
    pub declined_at_tick: u64,
}

/// Per-seat voluntary spotlight and pacing accessibility preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatExperiencePrefs {
    #[serde(default = "default_true")]
    pub opted_in: bool,
    #[serde(default = "default_true")]
    pub allow_pacing: bool,
    #[serde(default)]
    pub quiet: bool,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default)]
    pub away: bool,
    #[serde(default = "default_one")]
    pub consent_generation: u64,
}

impl Default for SeatExperiencePrefs {
    fn default() -> Self {
        Self {
            opted_in: true,
            allow_pacing: true,
            quiet: false,
            reduced_motion: false,
            away: false,
            consent_generation: 1,
        }
    }
}

/// Play-time world clock, off-screen schedules, environmental conditions, and seat experience
/// state persisted alongside a [`Story`] and cleared on story reset.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldExperienceState {
    #[serde(default)]
    pub logical_ticks: u64,
    #[serde(default)]
    pub revision_sequence: u64,
    #[serde(default)]
    pub presentation_ticks: u64,
    #[serde(default)]
    pub fatigue_beats: u64,
    #[serde(default)]
    pub world_events: Vec<StoryWorldEvent>,
    #[serde(default)]
    pub npc_locations: BTreeMap<String, String>,
    #[serde(default)]
    pub environments: BTreeMap<String, String>,
    #[serde(default)]
    pub pending_env_deltas: Vec<StoryEnvDelta>,
    #[serde(default)]
    pub seat_activity: Vec<SeatActivityRecord>,
    #[serde(default)]
    pub seat_declines: Vec<SeatDeclineRecord>,
    #[serde(default)]
    pub seat_preferences: BTreeMap<String, SeatExperiencePrefs>,
}

impl WorldExperienceState {
    /// Schedules a world event (optionally carrying an off-screen NPC schedule movement).
    pub fn schedule_event(&mut self, event: StoryWorldEvent) {
        self.world_events.push(event);
    }

    /// Schedules an environmental condition transition for a scene.
    pub fn schedule_env_delta(&mut self, delta: StoryEnvDelta) {
        self.pending_env_deltas.push(delta);
    }

    /// Records a committed interaction turn for a player seat at the current logical tick.
    pub fn record_seat_turn(&mut self, seat_id: impl Into<String>) {
        let next_seq = self
            .seat_activity
            .iter()
            .map(|record| record.event_seq)
            .max()
            .unwrap_or(0)
            + 1;
        self.seat_activity.push(SeatActivityRecord {
            seat_id: seat_id.into(),
            tick: self.logical_ticks,
            event_seq: next_seq,
        });
    }

    /// Records an explicit voluntary spotlight decline for a seat at the current logical tick.
    pub fn record_spotlight_decline(&mut self, seat_id: impl Into<String>, opportunity_seq: u64) {
        self.seat_declines.push(SeatDeclineRecord {
            seat_id: seat_id.into(),
            opportunity_seq,
            declined_at_tick: self.logical_ticks,
        });
    }
}

/// One due world event selected by `df_world::select_due_events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DueWorldEventCue {
    pub id: String,
    pub label: String,
    pub due_tick: u64,
}

/// One off-screen NPC movement staged by `df_world::stage_schedule_advancement`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcMovementCue {
    pub event_id: String,
    pub npc_id: String,
    pub from_place: Option<String>,
    pub to_place: String,
}

/// One scene environmental delta staged by `df_world::stage_environmental_delta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentalChangeCue {
    pub place: String,
    pub previous_condition: String,
    pub condition: String,
}

/// Macro pacing cue produced by `df_experience::pacing::recommend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacingCue {
    pub suggestion: String,
    pub quiet: bool,
    pub reduced_motion: bool,
}

/// Voluntary spotlight cue produced by `df_experience::spotlight::recommend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpotlightCue {
    pub recommended_seat: Option<String>,
    pub accepted_activity: Option<usize>,
    pub cooling_down: Vec<String>,
}

/// Concise, structured world + experience cue injected into Jev's story prompt context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldExperienceCue {
    pub logical_tick: u64,
    pub due_events: Vec<DueWorldEventCue>,
    pub remaining_due_events: usize,
    pub npc_movements: Vec<NpcMovementCue>,
    pub environmental_changes: Vec<EnvironmentalChangeCue>,
    pub pacing: PacingCue,
    pub spotlight: SpotlightCue,
}

impl WorldExperienceCue {
    /// Renders a compact JSON object suitable for Jev's story prompt context (`world_experience`).
    pub fn to_prompt_json(&self) -> Value {
        json!({
            "logical_tick": self.logical_tick,
            "due_events": self.due_events,
            "remaining_due_events": self.remaining_due_events,
            "npc_movements": self.npc_movements,
            "environmental_changes": self.environmental_changes,
            "pacing": self.pacing,
            "spotlight": self.spotlight,
        })
    }
}

/// Typed evaluation failures from the `df-world` / `df-experience` bridge.
#[derive(Debug, PartialEq, Eq)]
pub enum WorldExperienceError {
    BuildIdentity,
    Checkpoint(CheckpointError),
    DueSelection(DueSelectionError),
    ScheduleAdvancement(ScheduleAdvancementError),
    EnvironmentalDelta(EnvironmentalDeltaError),
    Pacing(PacingError),
    Spotlight(SpotlightError),
    ActivityWindow(WindowError),
    RefusalMemory(RefusalError),
}
