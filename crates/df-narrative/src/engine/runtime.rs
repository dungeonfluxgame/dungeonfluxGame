//! Unified Narrative Engine v2 runtime state, lossless Turn-0 commit, living world-clock ticks,
//! sequel arc handoff, and public/DM-separated director briefs.
//!
//! Pure deterministic state transitions over [`StoryRuntimeState`] and [`InMemoryFactGraph`] with
//! no I/O, no wall-clock reads, and no model calls.

mod brief;
mod seed;
mod tick;

use serde::{Deserialize, Serialize};

use df_knowledge::memory::{EntityId, InMemoryFactGraph, NewFact};

use crate::story_blueprint::{PlotSteeringState, StoryEncounter, StoryGenre, StorySurprise};

use super::clock::{NpcScheduleSlot, WorldClock};
use super::world_charter::{Faction, Front, NarrativeClock, WorldCharter};

/// Archived canonical outcome of one completed story arc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcSummary {
    pub arc_number: u32,
    pub title: String,
    pub outcome_summary: String,
    #[serde(default)]
    pub surviving_npcs: Vec<EntityId>,
    #[serde(default)]
    pub fallen_npcs: Vec<EntityId>,
    #[serde(default)]
    pub faction_shifts: Vec<String>,
    #[serde(default)]
    pub open_promises: Vec<String>,
    pub world_end_min: u64,
}

/// Sequel handoff packet serialized into Arc N+1's Forge prompt so history and fates carry forward.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcHandoffBrief {
    pub next_arc_number: u32,
    pub region_name: String,
    pub genre: StoryGenre,
    pub world_end_min: u64,
    pub weather: String,
    pub latest_arc: ArcSummary,
    #[serde(default)]
    pub prior_arcs: Vec<ArcSummary>,
    #[serde(default)]
    pub surviving_npc_notes: Vec<String>,
    #[serde(default)]
    pub fallen_npc_notes: Vec<String>,
    #[serde(default)]
    pub active_fronts: Vec<String>,
    #[serde(default)]
    pub unresolved_promises: Vec<String>,
    #[serde(default)]
    pub unresolved_leads: Vec<String>,
}

/// Authoritative narrative runtime state for a session, persisted across saves and arcs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoryRuntimeState {
    pub charter: WorldCharter,
    pub factions: Vec<Faction>,
    pub fronts: Vec<Front>,
    pub clocks: Vec<NarrativeClock>,
    pub world_clock: WorldClock,
    pub npc_schedules: Vec<NpcScheduleSlot>,
    pub encounters: Vec<StoryEncounter>,
    pub surprises: Vec<StorySurprise>,
    pub steering: PlotSteeringState,
    pub closing_questions: Vec<String>,
    pub arc_number: u32,
    pub archived_arcs: Vec<ArcSummary>,
    pub current_turn: u32,
    pub current_place_id: EntityId,
    pub turns_in_place: u32,
    pub turns_since_progress: u32,
    pub epilogue_ready: bool,
}

impl Default for StoryRuntimeState {
    fn default() -> Self {
        Self {
            charter: WorldCharter::default(),
            factions: Vec::new(),
            fronts: Vec::new(),
            clocks: Vec::new(),
            world_clock: WorldClock::default(),
            npc_schedules: Vec::new(),
            encounters: Vec::new(),
            surprises: Vec::new(),
            steering: PlotSteeringState::default(),
            closing_questions: Vec::new(),
            arc_number: 1,
            archived_arcs: Vec::new(),
            current_turn: 0,
            current_place_id: String::new(),
            turns_in_place: 0,
            turns_since_progress: 0,
            epilogue_ready: false,
        }
    }
}

fn assert_fact_safe(graph: &mut InMemoryFactGraph, fact: NewFact) {
    if fact.text.trim().is_empty() || fact.subject_id.trim().is_empty() {
        return;
    }
    // Empty inputs are already guarded above; duplicate digests are merged by `assert_fact`.
    let _ = graph.assert_fact(fact);
}
