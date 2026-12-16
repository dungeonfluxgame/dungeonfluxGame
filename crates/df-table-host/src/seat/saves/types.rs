//! Persisted saved-adventure schema types, constants, and summary projections.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use df_playground::seat::wire::SavedAdventureSummary;

use crate::persona::story::Story;
use crate::seat::talk::SavedLine;
use crate::world::document::SavedWorld;

/// The version of the saved-adventure file format.
pub(crate) const SAVED_ADVENTURE_SCHEMA: u32 = 1;

/// Maximum number of saved adventures retained on disk; oldest saves beyond this bound are pruned.
pub(crate) const MAXIMUM_SAVED_ADVENTURES: usize = 32;

/// Maximum number of per-turn rewind snapshots kept per saved adventure for dev rewind.
pub(crate) const MAXIMUM_REWIND_STEPS: usize = 25;

/// Subdirectory beside `players/` where saved adventures live.
pub(super) const SAVES_DIRECTORY: &str = "saves";
/// Sidecar filename for the narrative story spine persisted beside `live-state.json`.
pub(super) const STORY_SPINE_FILE: &str = "story-spine.json";
/// Sidecar filename for local JSON story-memory facts persisted beside `live-state.json`.
pub(super) const STORY_MEMORY_FILE: &str = "story-memory.json";
/// Sidecar filename for Narrative Engine v2 runtime state persisted beside `live-state.json`.
pub(super) const STORY_RUNTIME_V2_FILE: &str = "story-runtime-v2.json";

/// Summary of one historical turn snapshot available for dev rewind.
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, reason = "dev-only rewind")
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RewindPoint {
    pub(crate) step: u64,
    pub(crate) saved_at_ms: u64,
    pub(crate) scene_index: usize,
    pub(crate) scene_count: usize,
    pub(crate) place_id: String,
    pub(crate) clues_found: usize,
    pub(crate) lines_heard: usize,
}

/// How far back a dev rewind goes: a relative number of turns back, or an exact step number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindTarget {
    StepsBack(usize),
    Step(u64),
}

/// One hero of the saved party, including live stats/vitals, backstory & campaign enhancements,
/// build picks and media artifacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedHero {
    pub(crate) hero_id: u64,
    pub(crate) persona: String,
    pub(crate) name: String,
    pub(crate) species: String,
    pub(crate) class: String,
    #[serde(default)]
    pub(crate) look_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reference_sheet: Option<String>,
    /// Live HP, temp HP, Hit Point Dice, limited feature uses and spell slots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vitals: Option<df_rules::hero::HeroVitals>,
    /// Live campaign backstory (including any enhancements made during play).
    #[serde(default)]
    pub(crate) backstory: df_playground::pages::creation::HeroBackstory,
    /// Canonical base backstory snapshot.
    #[serde(default)]
    pub(crate) base_backstory: df_playground::pages::creation::HeroBackstory,
    /// Canonical level-1 build picks.
    #[serde(default)]
    pub(crate) base_picks: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) hero_revision: u64,
}

/// One examined item or close-up visual artifact kept in the saved session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedArtifactRef {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) picture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) evidence: Option<String>,
}

/// Historical visual and media artifacts produced or referenced during this adventure.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedArtifacts {
    /// Scene plates and way plates generated for this story and party.
    #[serde(default)]
    pub(crate) scene_plates: Vec<String>,
    /// Close-up pictures of examined items and evidence.
    #[serde(default)]
    pub(crate) item_closeups: Vec<SavedArtifactRef>,
    /// Painting / gallery sheet pictures kept in world memory.
    #[serde(default)]
    pub(crate) gallery_sheets: Vec<String>,
    /// Hero reference sheets and portraits by persona id.
    #[serde(default)]
    pub(crate) hero_sheets: BTreeMap<String, String>,
}

/// Cumulative session statistics tracked across pauses and resumes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionStats {
    #[serde(default)]
    pub(crate) started_at_ms: u64,
    #[serde(default)]
    pub(crate) elapsed_ms: u64,
    #[serde(default)]
    pub(crate) pause_count: u32,
    #[serde(default)]
    pub(crate) turns_played: u64,
    #[serde(default)]
    pub(crate) lines_heard: usize,
    #[serde(default)]
    pub(crate) clues_seen: usize,
    #[serde(default)]
    pub(crate) clues_worked_out: usize,
    #[serde(default)]
    pub(crate) places_visited: usize,
    #[serde(default)]
    pub(crate) dangers_faced: usize,
    #[serde(default)]
    pub(crate) items_examined: usize,
    #[serde(default)]
    pub(crate) companions_gained: usize,
}

/// The runner's in-flight flow state so `development/market-thread.sh` resumes at the exact turn
/// and with the full conversation history (`HISTORY`) intact.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunnerResumeState {
    #[serde(default)]
    pub(crate) history: Vec<String>,
    #[serde(default)]
    pub(crate) arrived: usize,
    #[serde(default)]
    pub(crate) step: u64,
    #[serde(default)]
    pub(crate) opening: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) story_struck: Option<String>,
    #[serde(default)]
    pub(crate) place_presence: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stage_number: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stage_look: Option<String>,
}

pub(super) fn empty_story() -> Story {
    Story {
        genre: Default::default(),
        title: String::new(),
        hook: String::new(),
        truth: String::new(),
        culprit: String::new(),
        motive: String::new(),
        closing_questions: Vec::new(),
        scenes: Vec::new(),
        characters: Vec::new(),
        bonds: Vec::new(),
        evidence: Vec::new(),
        beats: Vec::new(),
        encounters: Vec::new(),
        surprises: Vec::new(),
        ways: Vec::new(),
        items: Vec::new(),
        narration: Vec::new(),
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Default::default(),
        phase: None,
        company: Default::default(),
        steering: Default::default(),
        world_experience: Default::default(),
    }
}

/// Complete, self-contained snapshot of a story or Free Roam adventure in progress.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedAdventure {
    pub(crate) schema: u32,
    pub(crate) id: String,
    pub(crate) saved_at_ms: u64,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) hook: String,
    pub(crate) scene_index: usize,
    pub(crate) scene_count: usize,
    pub(crate) place_id: String,
    #[serde(default)]
    pub(crate) place_label: String,
    pub(crate) clues_found: usize,
    #[serde(default)]
    pub(crate) party: Vec<SavedHero>,
    #[serde(default = "empty_story")]
    pub(crate) story: Story,
    #[serde(default)]
    pub(crate) transcript: Vec<SavedLine>,
    #[serde(default)]
    pub(crate) runner: RunnerResumeState,
    #[serde(default)]
    pub(crate) world: SavedWorld,
    #[serde(default)]
    pub(crate) artifacts: SavedArtifacts,
    #[serde(default)]
    pub(crate) stats: SessionStats,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) story_spine: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) live_checkpoint: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) clues_state: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) story_memory: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) story_runtime_v2: Option<serde_json::Value>,
    #[serde(default)]
    pub(crate) free_roam: bool,
}

impl SavedAdventure {
    /// Compact summary sent to the host's phone for the Continue screen.
    pub(crate) fn summary(&self) -> SavedAdventureSummary {
        SavedAdventureSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            hook: self.hook.clone(),
            scene_index: self.scene_index,
            scene_count: self.scene_count,
            place_label: self.place_label.clone(),
            clues_found: self.clues_found,
            saved_at_ms: self.saved_at_ms,
            party_names: self.party.iter().map(|hero| hero.name.clone()).collect(),
        }
    }
}
