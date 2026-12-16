//! Core domain types for the server-only Campaign Spine, persistent `CharacterLedger`,
//! append-only `ActionChronicle`, complete `StorySpineState` sidecar, and closed-schema
//! `CampaignSpineDelta` updates.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use df_narrative::StoryGenre;

use crate::speech::Speech;

use super::clock::{WorldClock, WorldTimestamp};
use super::pacing::PacingGuard;
use super::schedule::{CastScheduleEntry, LocationPlan};
use super::text_util::{actor_names_match, truncate_chars};

/// Current schema version stored in `story-spine.json`.
const STORY_SPINE_SCHEMA_VERSION: u8 = 1;
/// Maximum milestones tracked per campaign arc.
pub(super) const MAXIMUM_MILESTONES: usize = 6;
/// Maximum durable NPC canon entries persisted in `CharacterLedger`.
pub(super) const MAXIMUM_NPC_CANON: usize = 48;
/// Maximum character length of one action summary or NPC key fact.
pub(super) const MAXIMUM_CANON_SUMMARY_CHARS: usize = 240;
/// Maximum character length of hidden DM bible prose fields (premise, mystery, stakes).
pub(super) const MAXIMUM_SPINE_FIELD_CHARS: usize = 360;
/// Maximum antagonist clock segments (`0..=4`).
pub(super) const MAXIMUM_ANTAGONIST_CLOCK: u8 = 4;
/// Epilogue turns after `ActPhase::Resolution` before rolling over to the next arc.
const EPILOGUE_TURNS_BEFORE_ROLLOVER: u8 = 2;

/// High-level dramatic act phase of the hidden Campaign Spine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActPhase {
    #[default]
    Hook,
    Investigation,
    Escalation,
    Climax,
    Resolution,
}

impl ActPhase {
    pub(crate) const ALL: [Self; 5] = [
        Self::Hook,
        Self::Investigation,
        Self::Escalation,
        Self::Climax,
        Self::Resolution,
    ];

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::Investigation => "investigation",
            Self::Escalation => "escalation",
            Self::Climax => "climax",
            Self::Resolution => "resolution",
        }
    }

    #[must_use]
    pub(crate) const fn rank(self) -> u8 {
        match self {
            Self::Hook => 0,
            Self::Investigation => 1,
            Self::Escalation => 2,
            Self::Climax => 3,
            Self::Resolution => 4,
        }
    }

    /// Returns the more advanced of `self` and `candidate` so late merges never regress phase.
    #[must_use]
    pub(crate) const fn max_phase(self, candidate: Self) -> Self {
        if self.rank() >= candidate.rank() {
            self
        } else {
            candidate
        }
    }
}

/// Completion state of one flexible milestone in the Campaign Spine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MilestoneStatus {
    #[default]
    Pending,
    Active,
    Completed,
    Bypassed,
}

impl MilestoneStatus {
    pub(crate) const ALL: [Self; 4] =
        [Self::Pending, Self::Active, Self::Completed, Self::Bypassed];

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Bypassed => "bypassed",
        }
    }

    #[must_use]
    pub(crate) const fn is_settled(self) -> bool {
        matches!(self, Self::Completed | Self::Bypassed)
    }
}

/// Canonical life/status state of a named NPC tracked across the campaign.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NpcCanonStatus {
    #[default]
    Alive,
    Rescued,
    Captured,
    Hostile,
    Dead,
    Fled,
    Missing,
    Unknown,
}

impl NpcCanonStatus {
    pub(crate) const ALL: [Self; 8] = [
        Self::Alive,
        Self::Rescued,
        Self::Captured,
        Self::Hostile,
        Self::Dead,
        Self::Fled,
        Self::Missing,
        Self::Unknown,
    ];

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Rescued => "rescued",
            Self::Captured => "captured",
            Self::Hostile => "hostile",
            Self::Dead => "dead",
            Self::Fled => "fled",
            Self::Missing => "missing",
            Self::Unknown => "unknown",
        }
    }

    #[must_use]
    pub(crate) const fn is_high_priority(self) -> bool {
        matches!(
            self,
            Self::Rescued | Self::Captured | Self::Dead | Self::Hostile | Self::Missing
        )
    }
}

/// Canonical NPC attitude toward the party.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NpcDisposition {
    Allied,
    Friendly,
    #[default]
    Neutral,
    Wary,
    Hostile,
}

impl NpcDisposition {
    pub(crate) const ALL: [Self; 5] = [
        Self::Allied,
        Self::Friendly,
        Self::Neutral,
        Self::Wary,
        Self::Hostile,
    ];

    #[must_use]
    pub(crate) const fn from_v2_attitude(
        attitude: df_knowledge::memory::Attitude,
        rapport: i16,
    ) -> Self {
        match attitude {
            df_knowledge::memory::Attitude::Friendly => {
                if rapport >= 45 {
                    Self::Allied
                } else {
                    Self::Friendly
                }
            }
            df_knowledge::memory::Attitude::Warm => Self::Friendly,
            df_knowledge::memory::Attitude::Neutral => Self::Neutral,
            df_knowledge::memory::Attitude::Guarded => Self::Wary,
            df_knowledge::memory::Attitude::Hostile => Self::Hostile,
        }
    }

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Allied => "allied",
            Self::Friendly => "friendly",
            Self::Neutral => "neutral",
            Self::Wary => "wary",
            Self::Hostile => "hostile",
        }
    }
}

/// Outcome category for an `ActionRecord` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActionOutcome {
    #[default]
    Success,
    Failure,
    Mixed,
    Discovery,
    Combat,
    Social,
    Travel,
}

impl ActionOutcome {
    pub(crate) const ALL: [Self; 7] = [
        Self::Success,
        Self::Failure,
        Self::Mixed,
        Self::Discovery,
        Self::Combat,
        Self::Social,
        Self::Travel,
    ];

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Mixed => "mixed",
            Self::Discovery => "discovery",
            Self::Combat => "combat",
            Self::Social => "social",
            Self::Travel => "travel",
        }
    }
}

/// Closed semantic tags for `ActionRecord`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActionTag {
    Milestone,
    Rescue,
    Combat,
    Promise,
    Betrayal,
    Discovery,
    Crime,
    Gift,
    Travel,
    VillainMove,
    Loss,
}

impl ActionTag {
    pub(crate) const ALL: [Self; 11] = [
        Self::Milestone,
        Self::Rescue,
        Self::Combat,
        Self::Promise,
        Self::Betrayal,
        Self::Discovery,
        Self::Crime,
        Self::Gift,
        Self::Travel,
        Self::VillainMove,
        Self::Loss,
    ];

    #[must_use]
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Milestone => "milestone",
            Self::Rescue => "rescue",
            Self::Combat => "combat",
            Self::Promise => "promise",
            Self::Betrayal => "betrayal",
            Self::Discovery => "discovery",
            Self::Crime => "crime",
            Self::Gift => "gift",
            Self::Travel => "travel",
            Self::VillainMove => "villain_move",
            Self::Loss => "loss",
        }
    }

    #[must_use]
    pub(crate) const fn auto_pins(self) -> bool {
        matches!(
            self,
            Self::Milestone | Self::Rescue | Self::Betrayal | Self::VillainMove | Self::Loss
        )
    }
}

/// Hidden antagonist or driving force behind the active campaign arc.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AntagonistProfile {
    pub(crate) name: String,
    pub(crate) role_or_species: String,
    pub(crate) goal: String,
    pub(crate) method: String,
    pub(crate) lair_location_hint: String,
    pub(crate) status: NpcCanonStatus,
    pub(crate) clock_progress: u8,
}

/// One flexible milestone situation in the hidden Campaign Spine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CampaignMilestone {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) situation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) location_hint: Option<String>,
    pub(crate) lead_out: String,
    pub(crate) status: MilestoneStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) completed_turn: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) completed_time: Option<WorldTimestamp>,
}

/// Hidden DM Story Bible persisted strictly server-side (never leaked to players or Pass-2 NPCs).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CampaignSpine {
    pub(crate) arc_number: u16,
    pub(crate) campaign_title: String,
    pub(crate) genre: StoryGenre,
    pub(crate) premise: String,
    pub(crate) antagonist: AntagonistProfile,
    pub(crate) central_mystery: String,
    pub(crate) stakes: String,
    pub(crate) act_phase: ActPhase,
    pub(crate) milestones: Vec<CampaignMilestone>,
    pub(crate) epilogue_turns: u8,
}

impl CampaignSpine {
    /// Whether this spine has been populated with a real campaign arc.
    #[must_use]
    pub(crate) fn is_seeded(&self) -> bool {
        !self.campaign_title.trim().is_empty()
            || !self.premise.trim().is_empty()
            || !self.milestones.is_empty()
    }

    /// Advances `act_phase` monotonically so late merges or turn deltas never regress progress.
    pub(crate) fn advance_phase(&mut self, candidate: ActPhase) {
        self.act_phase = self.act_phase.max_phase(candidate);
    }

    /// Whether the spine is in `ActPhase::Resolution` with every tracked milestone settled.
    #[must_use]
    pub(crate) fn is_in_settled_resolution(&self) -> bool {
        self.act_phase == ActPhase::Resolution
            && !self.milestones.is_empty()
            && self.milestones.iter().all(|m| m.status.is_settled())
    }

    /// Whether the active arc is resolved and ready for Season-N rollover.
    #[must_use]
    pub(crate) fn ready_for_arc_rollover(&self) -> bool {
        self.is_seeded()
            && self.is_in_settled_resolution()
            && self.epilogue_turns >= EPILOGUE_TURNS_BEFORE_ROLLOVER
    }

    /// Server-only JSON projection injected ONLY into Pass-1 `build_turn_facts`.
    #[must_use]
    pub(crate) fn to_dm_only_json(&self) -> Value {
        let milestones: Vec<Value> = self
            .milestones
            .iter()
            .take(MAXIMUM_MILESTONES)
            .map(|milestone| {
                let mut entry = json!({
                    "id": milestone.id,
                    "title": milestone.title,
                    "status": milestone.status.key(),
                });
                if let Some(obj) = entry.as_object_mut() {
                    if !milestone.status.is_settled() {
                        obj.insert(
                            "situation".to_owned(),
                            Value::String(truncate_chars(
                                &milestone.situation,
                                MAXIMUM_CANON_SUMMARY_CHARS,
                            )),
                        );
                        if let Some(hint) = milestone
                            .location_hint
                            .as_deref()
                            .filter(|h| !h.trim().is_empty())
                        {
                            obj.insert("location_hint".to_owned(), Value::String(hint.to_owned()));
                        }
                        if !milestone.lead_out.trim().is_empty() {
                            obj.insert(
                                "lead_out".to_owned(),
                                Value::String(truncate_chars(
                                    &milestone.lead_out,
                                    MAXIMUM_CANON_SUMMARY_CHARS,
                                )),
                            );
                        }
                    } else if let Some(turn) = milestone.completed_turn {
                        obj.insert("completed_turn".to_owned(), json!(turn));
                    }
                }
                entry
            })
            .collect();

        json!({
            "arc_number": self.arc_number.max(1),
            "campaign_title": self.campaign_title,
            "genre": self.genre.key(),
            "premise": truncate_chars(&self.premise, MAXIMUM_SPINE_FIELD_CHARS),
            "antagonist": {
                "name": self.antagonist.name,
                "role_or_species": self.antagonist.role_or_species,
                "goal": truncate_chars(&self.antagonist.goal, MAXIMUM_CANON_SUMMARY_CHARS),
                "method": truncate_chars(&self.antagonist.method, MAXIMUM_CANON_SUMMARY_CHARS),
                "lair_location_hint": self.antagonist.lair_location_hint,
                "status": self.antagonist.status.key(),
                "clock_progress": self.antagonist.clock_progress.min(MAXIMUM_ANTAGONIST_CLOCK),
            },
            "central_mystery": truncate_chars(&self.central_mystery, MAXIMUM_SPINE_FIELD_CHARS),
            "stakes": truncate_chars(&self.stakes, MAXIMUM_SPINE_FIELD_CHARS),
            "act_phase": self.act_phase.key(),
            "milestones": milestones,
        })
    }
}

/// Persistent canonical record of every met or named NPC across the entire campaign.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct NpcCanonEntry {
    pub(crate) slug: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) aliases: Vec<String>,
    pub(crate) role: String,
    pub(crate) status: NpcCanonStatus,
    pub(crate) last_seen_place_id: String,
    pub(crate) last_seen_place_name: String,
    pub(crate) last_seen_time: WorldTimestamp,
    pub(crate) attitude_toward_party: NpcDisposition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) promises_or_debts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notable_deeds: Vec<String>,
    pub(crate) key_fact: String,
    pub(crate) last_updated_turn: u64,
}

impl NpcCanonEntry {
    #[must_use]
    pub(crate) fn matches_name(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return false;
        }
        let cand_slug = Speech::npc_voice_slug(trimmed);
        self.name.eq_ignore_ascii_case(trimmed)
            || cand_slug
                .as_deref()
                .is_some_and(|slug| self.slug.eq_ignore_ascii_case(slug))
            || self
                .aliases
                .iter()
                .any(|alias| actor_names_match(alias, trimmed, cand_slug.as_deref()))
    }
}

/// Persistent deeds, promises, and reputation tags for one seated player hero.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct HeroLedgerEntry {
    pub(crate) seat: u64,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notable_deeds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) promises_or_debts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) reputation_tags: Vec<String>,
    pub(crate) last_updated_turn: u64,
}

/// Complete persistent character roster (seated heroes + every met NPC).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CharacterLedger {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) heroes: BTreeMap<u64, HeroLedgerEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) npcs: Vec<NpcCanonEntry>,
}

/// Single durable, time- and place-stamped entry in the append-only Action Chronicle.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ActionRecord {
    pub(crate) turn: u64,
    pub(crate) world_time: WorldTimestamp,
    pub(crate) place_id: String,
    pub(crate) place_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) actors: Vec<String>,
    pub(crate) summary: String,
    pub(crate) outcome: ActionOutcome,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tags: Vec<ActionTag>,
    pub(crate) pinned: bool,
}

impl ActionRecord {
    /// Formats one compact prompt line:
    /// `"T41 | Day 1 08:40 @ Market Lane | [Silvain, Orrin Pike] (rescue): Pulled Orrin out."`
    #[must_use]
    pub(crate) fn format_prompt_line(&self) -> String {
        let place = if self.place_name.trim().is_empty() {
            "Unknown place"
        } else {
            self.place_name.trim()
        };
        let actors = if self.actors.is_empty() {
            "Party".to_owned()
        } else {
            self.actors.join(", ")
        };
        let tag_label = self
            .tags
            .first()
            .map_or_else(|| self.outcome.key(), |tag| tag.key());
        format!(
            "T{} | {} @ {} | [{}] ({}): {}",
            self.turn,
            self.world_time.format_compact(),
            place,
            actors,
            tag_label,
            truncate_chars(self.summary.trim(), MAXIMUM_CANON_SUMMARY_CHARS)
        )
    }

    /// Whether `npc_name` (or its canonical voice slug) is explicitly listed in `self.actors`.
    #[must_use]
    pub(crate) fn involves_actor(&self, npc_name: &str) -> bool {
        let trimmed = npc_name.trim();
        if trimmed.is_empty() {
            return false;
        }
        let target_slug = Speech::npc_voice_slug(trimmed);
        self.actors
            .iter()
            .any(|actor| actor_names_match(actor, trimmed, target_slug.as_deref()))
    }
}

/// Complete atomic server-only sidecar persisted at `<players_dir>/story-spine.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct StorySpineState {
    pub(crate) schema_version: u8,
    pub(crate) spine: CampaignSpine,
    pub(crate) world_clock: WorldClock,
    pub(crate) characters: CharacterLedger,
    pub(crate) action_chronicle: Vec<ActionRecord>,
    pub(crate) pacing: PacingGuard,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) location_plans: Vec<LocationPlan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cast_schedule: Vec<CastScheduleEntry>,
}

impl Default for StorySpineState {
    fn default() -> Self {
        Self {
            schema_version: STORY_SPINE_SCHEMA_VERSION,
            spine: CampaignSpine::default(),
            world_clock: WorldClock::default(),
            characters: CharacterLedger::default(),
            action_chronicle: Vec::new(),
            pacing: PacingGuard::default(),
            location_plans: Vec::new(),
            cast_schedule: Vec::new(),
        }
    }
}

/// Closed-schema milestone status delta emitted by the Storyteller on a turn.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MilestoneUpdate {
    pub(crate) id: String,
    pub(crate) status: MilestoneStatus,
}

/// Closed-schema NPC canon update emitted by the Storyteller on a turn.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NpcCanonUpdate {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) replaces_name: Option<String>,
    #[serde(default)]
    pub(crate) role: Option<String>,
    pub(crate) status: NpcCanonStatus,
    pub(crate) last_seen_place: String,
    pub(crate) attitude_toward_party: NpcDisposition,
    #[serde(default)]
    pub(crate) add_promise_or_debt: Option<String>,
    #[serde(default)]
    pub(crate) add_deed: Option<String>,
    pub(crate) key_fact: String,
    #[serde(default)]
    pub(crate) transition_reason: Option<String>,
}

/// Closed-schema seated hero deed/promise/reputation update emitted on a turn.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HeroLedgerUpdate {
    pub(crate) seat: u64,
    #[serde(default)]
    pub(crate) add_deed: Option<String>,
    #[serde(default)]
    pub(crate) add_promise_or_debt: Option<String>,
    #[serde(default)]
    pub(crate) add_reputation_tag: Option<String>,
}

/// Closed-schema durable action chronicle entry emitted on a turn.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ActionRecordDraft {
    #[serde(default)]
    pub(crate) actors: Vec<String>,
    pub(crate) summary: String,
    pub(crate) outcome: ActionOutcome,
    #[serde(default)]
    pub(crate) tags: Vec<ActionTag>,
    #[serde(default)]
    pub(crate) pinned: bool,
}

/// Closed-schema campaign spine delta returned inside `StorytellerTurn`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CampaignSpineDelta {
    #[serde(default)]
    pub(crate) act_phase: Option<ActPhase>,
    #[serde(default)]
    pub(crate) antagonist_clock_delta: i8,
    #[serde(default)]
    pub(crate) milestone_updates: Vec<MilestoneUpdate>,
    #[serde(default)]
    pub(crate) npc_updates: Vec<NpcCanonUpdate>,
    #[serde(default)]
    pub(crate) hero_updates: Vec<HeroLedgerUpdate>,
    #[serde(default)]
    pub(crate) action_record: Option<ActionRecordDraft>,
    #[serde(default)]
    pub(crate) world_move_injected: bool,
}

/// Structured audit summary returned by [`super::apply_spine_turn_updates`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SpineUpdateReport {
    pub(crate) milestones_changed: usize,
    pub(crate) npc_updates_applied: usize,
    pub(crate) hero_updates_applied: usize,
    pub(crate) action_logged: bool,
    pub(crate) world_move_injected: bool,
    pub(crate) guarded_transitions: Vec<GuardedNpcTransition>,
}

/// Record of an Anti-Retcon Guarded NPC status transition (e.g. `Rescued -> Captured`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GuardedNpcTransition {
    pub(crate) name: String,
    pub(crate) from: NpcCanonStatus,
    pub(crate) to: NpcCanonStatus,
    pub(crate) reason: Option<String>,
    pub(crate) accepted: bool,
}
