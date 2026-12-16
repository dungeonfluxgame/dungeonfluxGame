//! Wire contract structs, enums, and domain conversion helpers for Storyteller turns.

use crate::creation::NarrativeMagicAction;
use crate::narrative::MusicMood;
use crate::narrative::scene_plate::CameraShot;
use crate::narrative::story_spine::{CampaignSpineDelta, MAXIMUM_TIME_ADVANCE_MINUTES};
use crate::speech::{VoiceAge, VoiceDelivery, VoiceGender};
use crate::world::atlas::{
    PlaceDiscovery, PlaceMutation, RoomBlueprint, RoomStateDelta, SpatialUpdate,
};
use df_knowledge::memory::{
    EmotionalTone, EntityStatus, FactDelta, FactKind, FactVisibility, NewFact,
};
use df_narrative::engine::{GateViolationKind, NpcBeatIntent};
use df_playground::seat::wire::SuggestedLine;
use df_rules::roll::{Ability, Skill};
use serde::Deserialize;
use std::fmt;

/// Minimum valid SRD 5.2.1 ability/skill check DC or target AC.
pub(super) const MINIMUM_ROLL_DC: u8 = 5;
/// Maximum valid SRD 5.2.1 ability/skill check DC or target AC.
pub(super) const MAXIMUM_ROLL_DC: u8 = 30;

/// Whether the Storyteller alone spoke or an NPC also delivered 1st-person dialogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum SpeakerKind {
    Storyteller,
    Npc,
}

/// Visual depth plane for a staged NPC on the shared TV scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum StageLayer {
    #[default]
    Foreground,
    Background,
}

impl StageLayer {
    #[must_use]
    pub(in crate::narrative) const fn as_str(self) -> &'static str {
        match self {
            Self::Foreground => "foreground",
            Self::Background => "background",
        }
    }
}

/// Physical damage state of a staged NPC driving on-demand bruised/battered pose strips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum DamageState {
    #[default]
    None,
    Light,
    Heavy,
}

impl DamageState {
    #[must_use]
    pub(in crate::narrative) const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Light => "light",
            Self::Heavy => "heavy",
        }
    }
}

/// Notable NPC currently visible in the scene so SAM3 can identify and anchor them on the live
/// scene plate (`ALPHA-057`, `ALPHA-124`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct SceneNpc {
    pub(in crate::narrative) name: String,
    pub(in crate::narrative) look: String,
    pub(in crate::narrative) voice_gender: VoiceGender,
    #[serde(default)]
    pub(in crate::narrative) voice_age: VoiceAge,
    #[serde(default)]
    pub(in crate::narrative) stage_layer: StageLayer,
    #[serde(default)]
    pub(in crate::narrative) damage_state: DamageState,
}

/// Notable NPC entry parsed from a [`StorytellerTurn`], carrying optional rename reconciliation
/// (`ALPHA-144`), persistent physical wear (`ALPHA-141`), depth layer (`foreground`/`background`),
/// and physical damage state (`none`/`light`/`heavy`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct TurnSceneNpc {
    pub(in crate::narrative) name: String,
    pub(in crate::narrative) look: String,
    pub(in crate::narrative) voice_gender: VoiceGender,
    #[serde(default)]
    pub(in crate::narrative) voice_age: VoiceAge,
    #[serde(default)]
    pub(in crate::narrative) stage_layer: StageLayer,
    #[serde(default)]
    pub(in crate::narrative) damage_state: DamageState,
    #[serde(default)]
    pub(in crate::narrative) replaces_name: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) visual_condition: Option<String>,
}

impl TurnSceneNpc {
    pub(in crate::narrative) fn as_scene_npc(&self) -> SceneNpc {
        SceneNpc {
            name: self.name.clone(),
            look: self.look.clone(),
            voice_gender: self.voice_gender,
            voice_age: self.voice_age,
            stage_layer: self.stage_layer,
            damage_state: self.damage_state,
        }
    }
}

/// Closed target kind for [`VisualConditionUpdate`] (`ALPHA-141`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum VisualConditionTarget {
    Hero,
    Npc,
}

/// Closed-schema physical wear/condition update for a hero or NPC (`ALPHA-141`). Setting
/// `condition` to `None` clears the tracked wear when the character washes, heals, or changes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct VisualConditionUpdate {
    pub(in crate::narrative) target_type: VisualConditionTarget,
    #[serde(default)]
    pub(in crate::narrative) seat: Option<u64>,
    pub(in crate::narrative) name: String,
    #[serde(default)]
    pub(in crate::narrative) condition: Option<String>,
}

/// Closed-schema live emotional shift emitted by an NPC reply when play stirs their wounds,
/// pride, triggers, or rapport.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct NpcEmotionShiftDraft {
    pub(in crate::narrative) primary_emotion: String,
    #[serde(default)]
    pub(in crate::narrative) intensity: u8,
    #[serde(default)]
    pub(in crate::narrative) underlying_feeling: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) triggered_by: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) rapport_delta: i16,
    #[serde(default)]
    pub(in crate::narrative) hero_feeling: Option<String>,
}

impl NpcEmotionShiftDraft {
    pub(in crate::narrative) fn to_fact_delta(
        &self,
        entity_id: String,
        target_hero_id: Option<String>,
        turn: u32,
    ) -> Option<FactDelta> {
        let emotion = EmotionalTone::from_key(&self.primary_emotion)?;
        let clean_opt = |opt: &Option<String>| {
            opt.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Some(FactDelta::UpdateEntityEmotion {
            entity_id,
            emotion,
            intensity: self.intensity.min(100),
            underlying_feeling: clean_opt(&self.underlying_feeling),
            triggered_by: clean_opt(&self.triggered_by),
            rapport_delta: self.rapport_delta,
            target_hero_id,
            hero_feeling: clean_opt(&self.hero_feeling),
            turn,
        })
    }
}

/// Direct 1st-person dialogue delivered by an NPC in their own distinct voice (`ALPHA-040`,
/// `ALPHA-057`, `ALPHA-096`, `ALPHA-114`, `ALPHA-124`, `ALPHA-139`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct NpcSpeech {
    pub(in crate::narrative) speaker: String,
    pub(in crate::narrative) line: String,
    pub(in crate::narrative) voice_gender: VoiceGender,
    #[serde(default)]
    pub(in crate::narrative) voice_age: VoiceAge,
    #[serde(default)]
    pub(in crate::narrative) delivery: VoiceDelivery,
    #[serde(default)]
    pub(in crate::narrative) spoken_performance: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) emotion_shift: Option<NpcEmotionShiftDraft>,
    #[serde(default)]
    pub(in crate::narrative) npc_knows: Vec<String>,
    #[serde(default)]
    pub(in crate::narrative) addressed_npc: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) private_to_acting_hero: bool,
}

/// Closed roll category requested by the Storyteller (`ALPHA-042`, `ALPHA-046`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum TurnRollKind {
    AbilityCheck,
    SkillCheck,
    SavingThrow,
    AttackRoll,
}

impl TurnRollKind {
    pub(in crate::narrative) const fn key(self) -> &'static str {
        match self {
            Self::AbilityCheck => "ability_check",
            Self::SkillCheck => "skill_check",
            Self::SavingThrow => "saving_throw",
            Self::AttackRoll => "attack_roll",
        }
    }
}

fn deserialize_clamped_dc<'de, D>(deserializer: D) -> Result<u8, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = i64::deserialize(deserializer)?;
    let clamped = raw.clamp(i64::from(MINIMUM_ROLL_DC), i64::from(MAXIMUM_ROLL_DC));
    u8::try_from(clamped).map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct TurnRollRequest {
    pub(in crate::narrative) seat: u64,
    pub(in crate::narrative) kind: TurnRollKind,
    pub(in crate::narrative) ability: Ability,
    pub(in crate::narrative) skill: Option<Skill>,
    #[serde(deserialize_with = "deserialize_clamped_dc")]
    pub(in crate::narrative) dc_or_ac: u8,
    pub(in crate::narrative) label: String,
    pub(in crate::narrative) target_name: Option<String>,
    pub(in crate::narrative) weapon_name: Option<String>,
    pub(in crate::narrative) damage_dice: Option<String>,
}

/// Closed tactical encounter preset chosen by the Storyteller when hostile combat erupts
/// (`ALPHA-090`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum BattlePreset {
    Default,
    GoblinAmbush,
    Wolves,
    SkeletonsAndZombie,
    Poisoners,
    BanditCaptain,
    BellBeforeDuskGate,
}

impl BattlePreset {
    pub(in crate::narrative) const ALL: [Self; 7] = [
        Self::Default,
        Self::GoblinAmbush,
        Self::Wolves,
        Self::SkeletonsAndZombie,
        Self::Poisoners,
        Self::BanditCaptain,
        Self::BellBeforeDuskGate,
    ];

    pub(in crate::narrative) const fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::GoblinAmbush => "goblin_ambush",
            Self::Wolves => "wolves",
            Self::SkeletonsAndZombie => "skeletons_and_zombie",
            Self::Poisoners => "poisoners",
            Self::BanditCaptain => "bandit_captain",
            Self::BellBeforeDuskGate => "bell_before_dusk_gate",
        }
    }
}

/// Closed 3D battlefield arena scene selected by the Storyteller (`ALPHA-090`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum BattleScene {
    Church,
    Barn,
}

impl BattleScene {
    pub(in crate::narrative) const ALL: [Self; 2] = [Self::Church, Self::Barn];

    pub(in crate::narrative) const fn key(self) -> &'static str {
        match self {
            Self::Church => "church",
            Self::Barn => "barn",
        }
    }

    pub(in crate::narrative) const fn level_id(self) -> &'static str {
        match self {
            Self::Church => "34eb266d",
            Self::Barn => "58d333ae",
        }
    }
}

/// Closed-schema trigger instructing the host to transition into a live 3D tactical battle
/// (`ALPHA-090`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct CombatTrigger {
    pub(in crate::narrative) preset: BattlePreset,
    pub(in crate::narrative) scene: BattleScene,
    pub(in crate::narrative) title: String,
}

/// Whether this turn represents no arrival, a voluntary arrival, or a Storyteller-forced world
/// event (`ALPHA-062`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum ArrivalMode {
    #[default]
    None,
    Voluntary,
    Forced,
}

/// Whether a discovered note belongs on the durable Macro Clue Board or ephemeral room state
/// (`ALPHA-156`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum LeadScope {
    MacroPlot,
    TacticalDetail,
}

impl LeadScope {
    pub(in crate::narrative) const ALL: [Self; 2] = [Self::MacroPlot, Self::TacticalDetail];

    pub(in crate::narrative) const fn key(self) -> &'static str {
        match self {
            Self::MacroPlot => "macro_plot",
            Self::TacticalDetail => "tactical_detail",
        }
    }
}

/// Closed mutation verb for [`StoryLeadUpdate`] (`ALPHA-156`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::narrative) enum LeadAction {
    Add,
    Update,
    Resolve,
}

impl LeadAction {
    pub(in crate::narrative) const ALL: [Self; 3] = [Self::Add, Self::Update, Self::Resolve];

    pub(in crate::narrative) const fn key(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Update => "update",
            Self::Resolve => "resolve",
        }
    }
}

/// Closed-schema clue/detail update separating durable macro leads from ephemeral room steps
/// (`ALPHA-156`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct StoryLeadUpdate {
    pub(in crate::narrative) scope: LeadScope,
    pub(in crate::narrative) action: LeadAction,
    pub(in crate::narrative) lead_key: String,
    pub(in crate::narrative) title: String,
    pub(in crate::narrative) summary: String,
}

/// Per-seat contextual `Act` prompt and suggested actions tailored to one seated hero
/// (`ALPHA-111`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct SeatAskDraft {
    pub(in crate::narrative) seat: u64,
    pub(in crate::narrative) prompt: String,
    #[serde(default)]
    pub(in crate::narrative) suggested_actions: Vec<SuggestedLine>,
}

fn deserialize_clamped_minutes<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = i64::deserialize(deserializer)?;
    let clamped = raw.clamp(0, i64::from(MAXIMUM_TIME_ADVANCE_MINUTES));
    u16::try_from(clamped).map_err(serde::de::Error::custom)
}

/// One Blades-style clock segment delta emitted by Pass 1.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct TurnClockDelta {
    pub(in crate::narrative) clock_id: String,
    pub(in crate::narrative) delta: i8,
}

/// OpenAI-strict flat fact delta emitted by Pass 1 and mapped into [`FactDelta`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct TurnFactDelta {
    pub(in crate::narrative) op: String,
    #[serde(default)]
    pub(in crate::narrative) kind: Option<FactKind>,
    #[serde(default)]
    pub(in crate::narrative) text: Option<String>,
    pub(in crate::narrative) subject_id: String,
    #[serde(default)]
    pub(in crate::narrative) target_id: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) status: Option<EntityStatus>,
    #[serde(default)]
    pub(in crate::narrative) salience: Option<u8>,
    #[serde(default)]
    pub(in crate::narrative) reason: Option<String>,
}

impl TurnFactDelta {
    pub(in crate::narrative) fn into_fact_delta(
        self,
        turn: u32,
        turn_seq: u64,
        world_min: u64,
        place_id: &str,
        present_entity_ids: &[String],
    ) -> Option<FactDelta> {
        let subject = self.subject_id.trim();
        if subject.is_empty() {
            return None;
        }
        match self.op.trim().to_ascii_lowercase().as_str() {
            "assert_fact" => {
                let text = self.text.as_deref()?.trim();
                if text.is_empty() {
                    return None;
                }
                let kind = self.kind.unwrap_or(FactKind::Event);
                let visibility = if kind == FactKind::Secret {
                    FactVisibility::DmOnly
                } else if present_entity_ids.is_empty() {
                    FactVisibility::Public
                } else {
                    FactVisibility::WitnessedOnly
                };
                Some(FactDelta::AssertFact(NewFact {
                    id: None,
                    kind,
                    text: text.to_owned(),
                    subject_id: subject.to_owned(),
                    related_ids: self.target_id.into_iter().collect(),
                    place_id: (!place_id.trim().is_empty()).then(|| place_id.to_owned()),
                    witness_ids: present_entity_ids.to_vec(),
                    visibility,
                    salience: self.salience.unwrap_or(3).clamp(1, 5),
                    valid_from_world_min: world_min,
                    created_turn: turn,
                    source_turn_seq: turn_seq,
                    reveal_conditions: None,
                    embedding: None,
                }))
            }
            "resolve_fact" => Some(FactDelta::ResolveFact {
                fact_id: subject.to_owned(),
                world_min,
                resolution_note: self.text,
            }),
            "move_entity" => Some(FactDelta::MoveEntity {
                entity_id: subject.to_owned(),
                place_id: self.target_id.unwrap_or_else(|| place_id.to_owned()),
                turn,
            }),
            "set_entity_status" => Some(FactDelta::SetEntityStatus {
                entity_id: subject.to_owned(),
                status: self.status.unwrap_or(EntityStatus::Active),
                reason: self.reason.unwrap_or_default(),
                turn,
                world_min,
            }),
            "reveal_secret" => Some(FactDelta::RevealSecret {
                fact_id: subject.to_owned(),
                to_entity_ids: present_entity_ids.to_vec(),
                turn,
            }),
            _ => None,
        }
    }
}

/// One physical item added to or removed from a hero's authoritative Bag in a narrative turn
/// (`V-STATE01`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct NarrativeInventoryItem {
    pub(in crate::narrative) name: String,
    pub(in crate::narrative) qty: u32,
}

/// Authoritative coin & item delta emitted by the Storyteller when a hero buys, sells, pays a
/// bribe/toll, or receives/hands over physical items in fiction (`V-STATE01`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct NarrativeInventoryChange {
    pub(in crate::narrative) hero_name: String,
    #[serde(default)]
    pub(in crate::narrative) coin_delta_cp: i64,
    #[serde(default)]
    pub(in crate::narrative) add_items: Vec<NarrativeInventoryItem>,
    #[serde(default)]
    pub(in crate::narrative) remove_items: Vec<NarrativeInventoryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::narrative) struct StorytellerTurn {
    pub(in crate::narrative) narration: String,
    #[serde(default)]
    pub(in crate::narrative) narration_delivery: Option<VoiceDelivery>,
    #[serde(default)]
    pub(in crate::narrative) narration_performance: Option<String>,
    pub(in crate::narrative) speaker: String,
    pub(in crate::narrative) speaker_kind: SpeakerKind,
    pub(in crate::narrative) npc_speech: Option<NpcSpeech>,
    #[serde(default)]
    pub(in crate::narrative) npc_beat_intent: Option<NpcBeatIntent>,
    pub(in crate::narrative) scene_npcs: Vec<TurnSceneNpc>,
    #[serde(default)]
    pub(in crate::narrative) visual_condition_updates: Vec<VisualConditionUpdate>,
    pub(in crate::narrative) location: String,
    pub(in crate::narrative) prompt_for_party: String,
    #[serde(default)]
    pub(in crate::narrative) suggested_actions: Vec<SuggestedLine>,
    #[serde(default)]
    pub(in crate::narrative) seat_asks: Vec<SeatAskDraft>,
    #[serde(default)]
    pub(in crate::narrative) story_lead_update: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) lead_update: Option<StoryLeadUpdate>,
    #[serde(default, deserialize_with = "deserialize_clamped_minutes")]
    pub(in crate::narrative) time_advance_minutes: u16,
    #[serde(default)]
    pub(in crate::narrative) weather_update: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) active_obstacle_key: Option<String>,
    #[serde(default)]
    pub(in crate::narrative) spine_delta: Option<CampaignSpineDelta>,
    #[serde(default)]
    pub(in crate::narrative) fact_deltas: Vec<TurnFactDelta>,
    #[serde(default)]
    pub(in crate::narrative) clock_deltas: Vec<TurnClockDelta>,
    pub(in crate::narrative) music_mood: MusicMood,
    pub(in crate::narrative) camera_shot: CameraShot,
    pub(in crate::narrative) render_scene_plate: bool,
    pub(in crate::narrative) scene_visual_prompt: String,
    pub(in crate::narrative) roll_request: Option<TurnRollRequest>,
    #[serde(default)]
    pub(in crate::narrative) magic_action: Option<NarrativeMagicAction>,
    #[serde(default)]
    pub(in crate::narrative) inventory_changes: Vec<NarrativeInventoryChange>,
    #[serde(default)]
    pub(in crate::narrative) combat_trigger: Option<CombatTrigger>,
    pub(in crate::narrative) spatial_update: SpatialUpdate,
    pub(in crate::narrative) discoveries: Vec<PlaceDiscovery>,
    pub(in crate::narrative) place_mutations: Vec<PlaceMutation>,
    pub(in crate::narrative) arrival_mode: ArrivalMode,
    pub(in crate::narrative) room_blueprint: Option<RoomBlueprint>,
    pub(in crate::narrative) room_state_delta: Option<RoomStateDelta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::narrative) enum TurnParseError {
    MalformedJson(String),
    EmptyField(&'static str),
    InvalidRollSeat {
        seat: u64,
    },
    MissingSkillForSkillCheck,
    ObstacleStallCapExceeded {
        obstacle: String,
    },
    CanonContradiction {
        speaker: String,
    },
    CanonGateViolation {
        kind: GateViolationKind,
        detail: String,
    },
}

impl fmt::Display for TurnParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedJson(detail) => {
                write!(
                    formatter,
                    "answer did not match storyteller schema: {detail}"
                )
            }
            Self::EmptyField(field) => write!(formatter, "required field '{field}' was empty"),
            Self::InvalidRollSeat { seat } => {
                write!(formatter, "roll_request named unseated seat {seat}")
            }
            Self::MissingSkillForSkillCheck => {
                formatter.write_str("roll_request of kind skill_check requires a skill")
            }
            Self::ObstacleStallCapExceeded { obstacle } => write!(
                formatter,
                "pacing cap exceeded on obstacle '{obstacle}': set roll_request to null, \
                 active_obstacle_key to null, and resolve the obstacle decisively now"
            ),
            Self::CanonContradiction { speaker } => write!(
                formatter,
                "canon contradiction: '{speaker}' is canonically dead; omit them from live \
                 scene_npcs or provide spine_delta.npc_updates with explicit transition_reason"
            ),
            Self::CanonGateViolation { kind, detail } => {
                let guidance = match kind {
                    GateViolationKind::DeadNpcResurrection => {
                        "omit dead NPCs from live scene_npcs/occupants or provide an explicit \
                         causal revival in spine_delta.npc_updates/fact_deltas with \
                         transition_reason"
                    }
                    GateViolationKind::ForbiddenStatusRegression => {
                        "omit captured, missing, fled, or destroyed entities from live \
                         scene_npcs/occupants or supply an explicit transition_reason explaining \
                         how their status changed"
                    }
                    GateViolationKind::IllegalExit => {
                        "choose an open connected exit from the current place, unlock the \
                         blocking edge in place_mutations, or keep spatial_update as stay"
                    }
                    GateViolationKind::FilledClockStall => {
                        "do not keep ticking an already-filled clock; narrate or advance its \
                         on-fill consequence instead"
                    }
                    GateViolationKind::UnresolvedMechanicalClaim => {
                        "do not claim an unresolved spell, item, damage, or combat outcome; issue \
                         a roll_request or magic_action instead"
                    }
                    GateViolationKind::EmptyNarration => {
                        "provide non-empty narration or direct NPC dialogue for this turn"
                    }
                };
                write!(
                    formatter,
                    "canon gate violation ({}): {detail}; {guidance}",
                    kind.key()
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TurnParseError;
    use df_narrative::engine::GateViolationKind;

    #[test]
    fn canon_gate_violation_display_matches_kind_without_false_dead_npc_guidance() {
        for kind in GateViolationKind::ALL {
            let rendered = TurnParseError::CanonGateViolation {
                kind,
                detail: "test detail".to_owned(),
            }
            .to_string();
            assert!(rendered.contains(kind.key()));
            assert!(rendered.contains("test detail"));
            if kind == GateViolationKind::DeadNpcResurrection {
                assert!(rendered.contains("dead NPCs"));
            } else {
                assert!(!rendered.contains("dead NPCs"));
            }
        }
    }
}
