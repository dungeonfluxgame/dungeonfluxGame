//! Closed JSON schema definitions, contract types, and strict parser for Storyteller turns.

use crate::creation::{NarrativeMagicAction, narrative_magic_action_schema};
use crate::narrative::MusicMood;
use crate::narrative::scene_plate::CameraShot;
use crate::narrative::story_spine::{
    CampaignSpineDelta, MAXIMUM_TIME_ADVANCE_MINUTES, MAXIMUM_WEATHER_CHARS,
    normalize_obstacle_key, spine_delta_schema, truncate_chars,
};
use crate::speech::{Speech, VoiceAge, VoiceDelivery, VoiceGender};
use crate::world::atlas::{
    CompassDir, EdgeKind, PlaceDiscovery, PlaceKind, PlaceMutation, PlaceScale, RoomBlueprint,
    RoomStateDelta, ScreenPosition, SpatialUpdate,
};
use df_knowledge::memory::{
    EmotionalTone, EntityStatus, FactDelta, FactKind, FactVisibility, NewFact,
};
use df_narrative::engine::NpcBeatIntent;
use df_playground::seat::wire::SuggestedLine;
use df_providers::{has_v3_audio_tags, strip_v3_audio_tags};
use df_rules::roll::{Ability, DiceExpression, Skill};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt;
use std::str::FromStr;

use super::clues::{MAXIMUM_NPC_KNOWS, lead_stable_id};
use super::speech_timing::truncate_condition;

/// Minimum valid SRD 5.2.1 ability/skill check DC or target AC.
const MINIMUM_ROLL_DC: u8 = 5;
/// Maximum valid SRD 5.2.1 ability/skill check DC or target AC.
const MAXIMUM_ROLL_DC: u8 = 30;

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
    InvalidRollSeat { seat: u64 },
    MissingSkillForSkillCheck,
    ObstacleStallCapExceeded { obstacle: String },
    CanonContradiction { speaker: String },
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
        }
    }
}

/// Strict closed JSON schema accepted by OpenAI Responses structured outputs (`strict: true`).
pub(in crate::narrative) fn storyteller_turn_schema() -> Value {
    let moods: Vec<&str> = MusicMood::ALL.iter().map(|mood| mood.key()).collect();
    let deliveries: Vec<&str> = VoiceDelivery::ALL.iter().map(|d| d.as_str()).collect();
    let shots: Vec<&str> = CameraShot::ALL.iter().map(|shot| shot.key()).collect();
    let battle_presets: Vec<&str> = BattlePreset::ALL.iter().map(|p| p.key()).collect();
    let battle_scenes: Vec<&str> = BattleScene::ALL.iter().map(|s| s.key()).collect();
    let mut properties = serde_json::Map::new();
    properties.insert("narration".to_owned(), json!({ "type": "string" }));
    properties.insert(
        "narration_delivery".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string", "enum": deliveries }] }),
    );
    properties.insert(
        "narration_performance".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert("speaker".to_owned(), json!({ "type": "string" }));
    properties.insert(
        "speaker_kind".to_owned(),
        json!({ "type": "string", "enum": ["storyteller", "npc"] }),
    );
    properties.insert("npc_speech".to_owned(), npc_speech_schema());
    properties.insert("npc_beat_intent".to_owned(), npc_beat_intent_schema());
    properties.insert("scene_npcs".to_owned(), scene_npcs_schema());
    properties.insert(
        "visual_condition_updates".to_owned(),
        visual_condition_updates_schema(),
    );
    properties.insert("location".to_owned(), json!({ "type": "string" }));
    properties.insert("prompt_for_party".to_owned(), json!({ "type": "string" }));
    properties.insert("suggested_actions".to_owned(), suggested_actions_schema());
    properties.insert("seat_asks".to_owned(), seat_asks_schema());
    properties.insert(
        "story_lead_update".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert("lead_update".to_owned(), lead_update_schema());
    properties.insert(
        "time_advance_minutes".to_owned(),
        json!({ "type": "integer" }),
    );
    properties.insert(
        "weather_update".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert(
        "active_obstacle_key".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert(
        "spine_delta".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, spine_delta_schema()] }),
    );
    properties.insert(
        "fact_deltas".to_owned(),
        json!({ "type": "array", "items": turn_fact_delta_schema() }),
    );
    properties.insert(
        "clock_deltas".to_owned(),
        json!({ "type": "array", "items": turn_clock_delta_schema() }),
    );
    properties.insert(
        "music_mood".to_owned(),
        json!({ "type": "string", "enum": moods }),
    );
    properties.insert(
        "camera_shot".to_owned(),
        json!({ "type": "string", "enum": shots }),
    );
    properties.insert(
        "render_scene_plate".to_owned(),
        json!({ "type": "boolean" }),
    );
    properties.insert(
        "scene_visual_prompt".to_owned(),
        json!({ "type": "string" }),
    );
    properties.insert("roll_request".to_owned(), roll_request_schema());
    properties.insert(
        "magic_action".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, narrative_magic_action_schema()] }),
    );
    properties.insert("inventory_changes".to_owned(), inventory_changes_schema());
    properties.insert(
        "combat_trigger".to_owned(),
        json!({
            "anyOf": [
                { "type": "null" },
                {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["preset", "scene", "title"],
                    "properties": {
                        "preset": { "type": "string", "enum": battle_presets },
                        "scene": { "type": "string", "enum": battle_scenes },
                        "title": { "type": "string" }
                    }
                }
            ]
        }),
    );
    properties.insert("spatial_update".to_owned(), spatial_update_schema());
    properties.insert(
        "discoveries".to_owned(),
        json!({ "type": "array", "items": place_discovery_schema() }),
    );
    properties.insert(
        "place_mutations".to_owned(),
        json!({ "type": "array", "items": place_mutation_schema() }),
    );
    properties.insert(
        "arrival_mode".to_owned(),
        json!({ "type": "string", "enum": ["none", "voluntary", "forced"] }),
    );
    properties.insert(
        "room_blueprint".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, room_blueprint_schema()] }),
    );
    properties.insert(
        "room_state_delta".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, room_state_delta_schema()] }),
    );
    let required: Vec<Value> = properties
        .keys()
        .map(|key| Value::String(key.clone()))
        .collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": Value::Object(properties),
    })
}

fn inventory_changes_schema() -> Value {
    let item_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "qty"],
        "properties": {
            "name": { "type": "string", "minLength": 1 },
            "qty": { "type": "integer", "minimum": 1 }
        }
    });
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["hero_name", "coin_delta_cp", "add_items", "remove_items"],
            "properties": {
                "hero_name": { "type": "string", "minLength": 1 },
                "coin_delta_cp": { "type": "integer" },
                "add_items": { "type": "array", "items": item_schema },
                "remove_items": { "type": "array", "items": item_schema }
            }
        }
    })
}

fn npc_beat_intent_schema() -> Value {
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "speaker_id",
                    "addressee_id",
                    "communicative_goal",
                    "emotional_beat",
                    "granted_new_info"
                ],
                "properties": {
                    "speaker_id": { "type": "string" },
                    "addressee_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "communicative_goal": { "type": "string" },
                    "emotional_beat": { "type": "string" },
                    "granted_new_info": { "type": "array", "items": { "type": "string" } }
                }
            }
        ]
    })
}

fn turn_clock_delta_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["clock_id", "delta"],
        "properties": {
            "clock_id": { "type": "string" },
            "delta": { "type": "integer" }
        }
    })
}

fn turn_fact_delta_schema() -> Value {
    let kinds: Vec<&str> = FactKind::ALL.iter().map(|k| k.key()).collect();
    let statuses: Vec<&str> = EntityStatus::ALL.iter().map(|s| s.key()).collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "op",
            "kind",
            "text",
            "subject_id",
            "target_id",
            "status",
            "salience",
            "reason"
        ],
        "properties": {
            "op": {
                "type": "string",
                "enum": [
                    "assert_fact",
                    "resolve_fact",
                    "move_entity",
                    "set_entity_status",
                    "reveal_secret"
                ]
            },
            "kind": { "anyOf": [{ "type": "null" }, { "type": "string", "enum": kinds }] },
            "text": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "subject_id": { "type": "string" },
            "target_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "status": { "anyOf": [{ "type": "null" }, { "type": "string", "enum": statuses }] },
            "salience": { "anyOf": [{ "type": "null" }, { "type": "integer" }] },
            "reason": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
        }
    })
}

pub(super) fn emotion_shift_schema() -> Value {
    let tones: Vec<&str> = EmotionalTone::ALL.iter().map(|t| t.key()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "primary_emotion",
                    "intensity",
                    "underlying_feeling",
                    "triggered_by",
                    "rapport_delta",
                    "hero_feeling"
                ],
                "properties": {
                    "primary_emotion": { "type": "string", "enum": tones },
                    "intensity": { "type": "integer" },
                    "underlying_feeling": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "triggered_by": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "rapport_delta": { "type": "integer" },
                    "hero_feeling": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
                }
            }
        ]
    })
}

fn npc_speech_schema() -> Value {
    let genders = ["female", "male", "neutral"];
    let ages = ["child", "adult", "elder"];
    let deliveries: Vec<&str> = VoiceDelivery::ALL.iter().map(|d| d.as_str()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "speaker",
                    "line",
                    "voice_gender",
                    "voice_age",
                    "delivery",
                    "spoken_performance",
                    "emotion_shift",
                    "npc_knows",
                    "addressed_npc",
                    "private_to_acting_hero"
                ],
                "properties": {
                    "speaker": { "type": "string" },
                    "line": { "type": "string" },
                    "voice_gender": { "type": "string", "enum": genders },
                    "voice_age": { "type": "string", "enum": ages },
                    "delivery": { "type": "string", "enum": deliveries },
                    "spoken_performance": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "emotion_shift": emotion_shift_schema(),
                    "npc_knows": { "type": "array", "items": { "type": "string" } },
                    "addressed_npc": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "private_to_acting_hero": { "type": "boolean" }
                }
            }
        ]
    })
}

fn scene_npcs_schema() -> Value {
    let genders = ["female", "male", "neutral"];
    let ages = ["child", "adult", "elder"];
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "name",
                "look",
                "voice_gender",
                "voice_age",
                "stage_layer",
                "damage_state",
                "replaces_name",
                "visual_condition"
            ],
            "properties": {
                "name": { "type": "string" },
                "look": { "type": "string" },
                "voice_gender": { "type": "string", "enum": genders },
                "voice_age": { "type": "string", "enum": ages },
                "stage_layer": { "type": "string", "enum": ["foreground", "background"] },
                "damage_state": { "type": "string", "enum": ["none", "light", "heavy"] },
                "replaces_name": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                "visual_condition": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
            }
        }
    })
}

fn visual_condition_updates_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["target_type", "seat", "name", "condition"],
            "properties": {
                "target_type": { "type": "string", "enum": ["hero", "npc"] },
                "seat": { "anyOf": [{ "type": "null" }, { "type": "integer" }] },
                "name": { "type": "string" },
                "condition": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
            }
        }
    })
}

pub(super) fn suggested_actions_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["label", "line"],
            "properties": {
                "label": { "type": "string" },
                "line": { "type": "string" }
            }
        }
    })
}

fn seat_asks_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["seat", "prompt", "suggested_actions"],
            "properties": {
                "seat": { "type": "integer" },
                "prompt": { "type": "string" },
                "suggested_actions": suggested_actions_schema()
            }
        }
    })
}

fn lead_update_schema() -> Value {
    let lead_scopes: Vec<&str> = LeadScope::ALL.iter().map(|s| s.key()).collect();
    let lead_actions: Vec<&str> = LeadAction::ALL.iter().map(|a| a.key()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["scope", "action", "lead_key", "title", "summary"],
                "properties": {
                    "scope": { "type": "string", "enum": lead_scopes },
                    "action": { "type": "string", "enum": lead_actions },
                    "lead_key": { "type": "string" },
                    "title": { "type": "string" },
                    "summary": { "type": "string" }
                }
            }
        ]
    })
}

fn roll_request_schema() -> Value {
    let abilities: Vec<&str> = Ability::ALL.iter().map(|ability| ability.key()).collect();
    let skills: Vec<&str> = Skill::ALL.iter().map(|skill| skill.key()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "seat",
                    "kind",
                    "ability",
                    "skill",
                    "dc_or_ac",
                    "label",
                    "target_name",
                    "weapon_name",
                    "damage_dice"
                ],
                "properties": {
                    "seat": { "type": "integer" },
                    "kind": {
                        "type": "string",
                        "enum": [
                            "ability_check",
                            "skill_check",
                            "saving_throw",
                            "attack_roll"
                        ]
                    },
                    "ability": { "type": "string", "enum": abilities },
                    "skill": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": skills }
                        ]
                    },
                    "dc_or_ac": { "type": "integer" },
                    "label": { "type": "string" },
                    "target_name": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "weapon_name": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "damage_dice": {
                        "description": "For an Unarmed Strike set damage_dice to null or \"1d1\".",
                        "anyOf": [{ "type": "null" }, { "type": "string" }]
                    }
                }
            }
        ]
    })
}

fn spatial_update_schema() -> Value {
    let place_kinds: Vec<&str> = PlaceKind::ALL.iter().map(|kind| kind.key()).collect();
    let place_scales: Vec<&str> = PlaceScale::ALL.iter().map(|scale| scale.key()).collect();
    let edge_kinds: Vec<&str> = EdgeKind::ALL.iter().map(|kind| kind.key()).collect();
    let compass_dirs: Vec<&str> = CompassDir::ALL.iter().map(|dir| dir.key()).collect();
    json!({
        "anyOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["stay"] }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action", "place_id", "edge_id"],
                "properties": {
                    "action": { "type": "string", "enum": ["move_to_known"] },
                    "place_id": { "type": "string" },
                    "edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "action",
                    "id",
                    "name",
                    "kind",
                    "scale",
                    "parent_id",
                    "edge_label",
                    "edge_kind",
                    "compass",
                    "summary"
                ],
                "properties": {
                    "action": { "type": "string", "enum": ["discover_and_move"] },
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": place_kinds },
                    "scale": { "type": "string", "enum": place_scales },
                    "parent_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "edge_label": { "type": "string" },
                    "edge_kind": { "type": "string", "enum": edge_kinds },
                    "compass": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": compass_dirs }
                        ]
                    },
                    "summary": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action", "target_place_id", "edge_id", "reason"],
                "properties": {
                    "action": { "type": "string", "enum": ["travel_blocked"] },
                    "target_place_id": { "type": "string" },
                    "edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "reason": { "type": "string" }
                }
            }
        ]
    })
}

fn place_discovery_schema() -> Value {
    let place_kinds: Vec<&str> = PlaceKind::ALL.iter().map(|kind| kind.key()).collect();
    let place_scales: Vec<&str> = PlaceScale::ALL.iter().map(|scale| scale.key()).collect();
    let edge_kinds: Vec<&str> = EdgeKind::ALL.iter().map(|kind| kind.key()).collect();
    let compass_dirs: Vec<&str> = CompassDir::ALL.iter().map(|dir| dir.key()).collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "id",
            "name",
            "kind",
            "scale",
            "parent_id",
            "from_place_id",
            "edge_label",
            "edge_kind",
            "compass",
            "visibility",
            "rumor_note"
        ],
        "properties": {
            "id": { "type": "string" },
            "name": { "type": "string" },
            "kind": { "type": "string", "enum": place_kinds },
            "scale": { "type": "string", "enum": place_scales },
            "parent_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "from_place_id": { "type": "string" },
            "edge_label": { "type": "string" },
            "edge_kind": { "type": "string", "enum": edge_kinds },
            "compass": {
                "anyOf": [
                    { "type": "null" },
                    { "type": "string", "enum": compass_dirs }
                ]
            },
            "visibility": { "type": "string", "enum": ["rumored", "seen"] },
            "rumor_note": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
        }
    })
}

fn place_mutation_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "place_id",
            "mark_cleared",
            "plate_dirty",
            "add_hook",
            "remove_hook",
            "unlock_edge_id",
            "lock_edge_id",
            "lock_reason"
        ],
        "properties": {
            "place_id": { "type": "string" },
            "mark_cleared": { "type": "boolean" },
            "plate_dirty": { "type": "boolean" },
            "add_hook": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "remove_hook": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "unlock_edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "lock_edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "lock_reason": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
        }
    })
}

fn room_blueprint_schema() -> Value {
    let positions: Vec<&str> = ScreenPosition::ALL.iter().map(|pos| pos.key()).collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "architecture",
            "lighting",
            "palette",
            "entry_threshold",
            "zones"
        ],
        "properties": {
            "architecture": { "type": "string" },
            "lighting": { "type": "string" },
            "palette": { "type": "string" },
            "entry_threshold": { "type": "string" },
            "zones": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "name", "screen_position", "description"],
                    "properties": {
                        "id": { "type": "string" },
                        "name": { "type": "string" },
                        "screen_position": { "type": "string", "enum": positions },
                        "description": { "type": "string" }
                    }
                }
            }
        }
    })
}

fn room_state_delta_schema() -> Value {
    let genders = ["female", "male", "neutral"];
    let ages = ["child", "adult", "elder"];
    let party_staging = json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "entrance"],
                "properties": {
                    "kind": { "type": "string", "enum": ["threshold"] },
                    "entrance": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "zone_id", "posture"],
                "properties": {
                    "kind": { "type": "string", "enum": ["in_zone"] },
                    "zone_id": { "type": "string" },
                    "posture": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "description"],
                "properties": {
                    "kind": { "type": "string", "enum": ["forced_event"] },
                    "description": { "type": "string" }
                }
            }
        ]
    });
    let occupant_delta = json!({
        "anyOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "action",
                    "name",
                    "look",
                    "voice_gender",
                    "voice_age",
                    "zone_id",
                    "activity"
                ],
                "properties": {
                    "action": { "type": "string", "enum": ["upsert"] },
                    "name": { "type": "string" },
                    "look": { "type": "string" },
                    "voice_gender": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": genders }
                        ]
                    },
                    "voice_age": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": ages }
                        ]
                    },
                    "zone_id": { "type": "string" },
                    "activity": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action", "name"],
                "properties": {
                    "action": { "type": "string", "enum": ["remove"] },
                    "name": { "type": "string" }
                }
            }
        ]
    });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "party_staging",
            "occupant_updates",
            "state_changes_added",
            "plate_dirty"
        ],
        "properties": {
            "party_staging": party_staging,
            "occupant_updates": {
                "type": "array",
                "items": occupant_delta
            },
            "state_changes_added": {
                "type": "array",
                "items": { "type": "string" }
            },
            "plate_dirty": { "type": "boolean" }
        }
    })
}

/// Validates a model JSON candidate against [`StorytellerTurn`] and the active seated `seat_ids`.
pub(in crate::narrative) fn parse_turn_response(
    value: &Value,
    active_seats: &[u64],
) -> Result<StorytellerTurn, TurnParseError> {
    let mut parsed: StorytellerTurn = serde_json::from_value(value.clone())
        .map_err(|error| TurnParseError::MalformedJson(error.to_string()))?;
    parsed.narration_performance = parsed
        .narration_performance
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let raw_narration = parsed.narration.trim();
    if parsed.narration_performance.is_none() && has_v3_audio_tags(raw_narration) {
        parsed.narration_performance = Some(raw_narration.to_owned());
    }
    let clean_narration = strip_v3_audio_tags(raw_narration);
    parsed.narration = if clean_narration.is_empty() {
        parsed
            .narration_performance
            .as_deref()
            .map(strip_v3_audio_tags)
            .unwrap_or_default()
    } else {
        clean_narration
    };
    parsed.speaker = parsed.speaker.trim().to_owned();
    parsed.location = parsed.location.trim().to_owned();
    parsed.prompt_for_party = parsed.prompt_for_party.trim().to_owned();
    parsed.scene_visual_prompt = parsed.scene_visual_prompt.trim().to_owned();
    if let Some(npc) = &mut parsed.npc_speech {
        npc.speaker = npc.speaker.trim().to_owned();
        npc.spoken_performance = npc
            .spoken_performance
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let raw_line = npc.line.trim();
        if npc.spoken_performance.is_none() && has_v3_audio_tags(raw_line) {
            npc.spoken_performance = Some(raw_line.to_owned());
        }
        let clean_line = strip_v3_audio_tags(raw_line);
        npc.line = if clean_line.is_empty() {
            npc.spoken_performance
                .as_deref()
                .map(strip_v3_audio_tags)
                .unwrap_or_default()
        } else {
            clean_line
        };
        npc.npc_knows = npc
            .npc_knows
            .iter()
            .map(|fact| fact.trim())
            .filter(|fact| !fact.is_empty())
            .take(MAXIMUM_NPC_KNOWS)
            .map(str::to_owned)
            .collect();
        npc.addressed_npc = npc
            .addressed_npc
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        if npc.speaker.is_empty() {
            return Err(TurnParseError::EmptyField("npc_speech.speaker"));
        }
        if npc.line.is_empty() {
            return Err(TurnParseError::EmptyField("npc_speech.line"));
        }
    }
    let direct_npc_reply = parsed.speaker_kind == SpeakerKind::Npc && parsed.npc_speech.is_some();
    if parsed.narration.is_empty() && !direct_npc_reply {
        return Err(TurnParseError::EmptyField("narration"));
    }
    if parsed.speaker.is_empty() {
        return Err(TurnParseError::EmptyField("speaker"));
    }
    if parsed.location.is_empty() {
        return Err(TurnParseError::EmptyField("location"));
    }
    if parsed.prompt_for_party.is_empty() {
        return Err(TurnParseError::EmptyField("prompt_for_party"));
    }
    parsed.suggested_actions = parsed
        .suggested_actions
        .into_iter()
        .filter_map(|mut card| {
            card.label = card.label.trim().to_owned();
            card.line = card.line.trim().to_owned();
            (!card.label.is_empty() && !card.line.is_empty()).then_some(card)
        })
        .take(3)
        .collect();
    parsed.story_lead_update = parsed
        .story_lead_update
        .as_deref()
        .map(str::trim)
        .filter(|lead| !lead.is_empty())
        .map(str::to_owned);
    parsed.lead_update = parsed.lead_update.and_then(|mut update| {
        update.lead_key = normalize_obstacle_key(&update.lead_key).unwrap_or_default();
        update.title = crate::seat::live_state::truncate_clue_text(
            update.title.trim(),
            crate::seat::live_state::MAXIMUM_CLUE_TITLE_CHARS,
        );
        update.summary = crate::seat::live_state::truncate_clue_text(
            update.summary.trim(),
            crate::seat::live_state::MAXIMUM_CLUE_DETAIL_CHARS,
        );
        if update.title.is_empty() && update.summary.is_empty() {
            return None;
        }
        if update.lead_key.is_empty() {
            update.lead_key = normalize_obstacle_key(&update.title)
                .unwrap_or_else(|| lead_stable_id(&update.summary));
        }
        Some(update)
    });
    parsed.time_advance_minutes = parsed
        .time_advance_minutes
        .min(MAXIMUM_TIME_ADVANCE_MINUTES);
    parsed.weather_update = parsed
        .weather_update
        .as_deref()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(|w| truncate_chars(w, MAXIMUM_WEATHER_CHARS));
    parsed.active_obstacle_key = parsed
        .active_obstacle_key
        .as_deref()
        .and_then(normalize_obstacle_key);
    parsed.seat_asks = parsed
        .seat_asks
        .into_iter()
        .filter_map(|mut draft| {
            if !active_seats.contains(&draft.seat) {
                return None;
            }
            draft.prompt = draft.prompt.trim().to_owned();
            draft.suggested_actions = draft
                .suggested_actions
                .into_iter()
                .filter_map(|mut card| {
                    card.label = card.label.trim().to_owned();
                    card.line = card.line.trim().to_owned();
                    (!card.label.is_empty() && !card.line.is_empty()).then_some(card)
                })
                .take(3)
                .collect();
            (!draft.prompt.is_empty() || !draft.suggested_actions.is_empty()).then_some(draft)
        })
        .collect();
    for npc in &mut parsed.scene_npcs {
        npc.name = npc.name.trim().to_owned();
        npc.look = npc.look.trim().to_owned();
        if npc.name.is_empty() {
            return Err(TurnParseError::EmptyField("scene_npcs.name"));
        }
        let name_slug = Speech::npc_voice_slug(&npc.name);
        npc.replaces_name = npc
            .replaces_name
            .as_deref()
            .map(str::trim)
            .filter(|old| {
                !old.is_empty()
                    && !old.eq_ignore_ascii_case(&npc.name)
                    && name_slug.as_deref().is_none_or(|slug| {
                        Speech::npc_voice_slug(old)
                            .as_deref()
                            .is_none_or(|old_slug| !old_slug.eq_ignore_ascii_case(slug))
                    })
            })
            .map(str::to_owned);
        npc.visual_condition = npc
            .visual_condition
            .as_deref()
            .map(str::trim)
            .filter(|cond| !cond.is_empty())
            .map(truncate_condition);
    }
    parsed.visual_condition_updates = parsed
        .visual_condition_updates
        .into_iter()
        .filter_map(|mut update| {
            update.name = update.name.trim().to_owned();
            update.condition = update
                .condition
                .as_deref()
                .map(str::trim)
                .filter(|cond| !cond.is_empty())
                .map(truncate_condition);
            let has_target = !update.name.is_empty()
                || (update.target_type == VisualConditionTarget::Hero && update.seat.is_some());
            has_target.then_some(update)
        })
        .collect();
    if !parsed.render_scene_plate {
        parsed.scene_visual_prompt.clear();
    }
    if let Some(roll) = &mut parsed.roll_request {
        roll.label = roll.label.trim().to_owned();
        roll.dc_or_ac = roll.dc_or_ac.clamp(MINIMUM_ROLL_DC, MAXIMUM_ROLL_DC);
        roll.target_name = roll
            .target_name
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        roll.weapon_name = roll
            .weapon_name
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        roll.damage_dice = roll
            .damage_dice
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        if roll.label.is_empty() {
            return Err(TurnParseError::EmptyField("roll_request.label"));
        }
        if !active_seats.contains(&roll.seat) {
            return Err(TurnParseError::InvalidRollSeat { seat: roll.seat });
        }
        if roll.kind == TurnRollKind::SkillCheck && roll.skill.is_none() {
            return Err(TurnParseError::MissingSkillForSkillCheck);
        }
        // Validate damage_dice without stripping valid flat integers ("1", "2") or "1d1" syntax,
        // and never print via raw `eprintln!` (invalid strings are logged cleanly via
        // `app.record_line` when the roll executes).
        if let Some(dice) = roll.damage_dice.as_deref() {
            let trimmed = dice.trim();
            if parse_damage_dice_expression(trimmed).is_some() {
                roll.damage_dice = Some(trimmed.to_owned());
            }
        }
    }
    if let Some(trigger) = &mut parsed.combat_trigger {
        trigger.title = trigger.title.trim().to_owned();
        if trigger.title.is_empty() {
            return Err(TurnParseError::EmptyField("combat_trigger.title"));
        }
    }
    Ok(parsed)
}

/// Parses a model-supplied damage dice string into a [`DiceExpression`], accepting standard
/// `NdS[+/-M]` dice, flat positive integers (`"1"`, `"3"`), and `"Nd1[+/-M]"` flat-damage syntax
/// (mapped to `count = 0, die = DieSize::D4, modifier = flat` matching `sheet::unarmed_strike`).
pub(super) fn parse_damage_dice_expression(raw: &str) -> Option<DiceExpression> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(expr) = DiceExpression::from_str(trimmed) {
        return Some(expr);
    }
    if let Ok(flat) = trimmed.parse::<i16>()
        && flat > 0
    {
        return Some(DiceExpression {
            count: 0,
            die: df_rules::roll::DieSize::D4,
            modifier: flat,
        });
    }
    if let Some((count_str, rest)) = trimmed.split_once(['d', 'D']) {
        let count: i16 = if count_str.is_empty() {
            1
        } else {
            count_str.parse::<i16>().ok()?
        };
        if count <= 0 {
            return None;
        }
        let (sides_str, bonus) = match rest.find(['+', '-']) {
            Some(split) => {
                let (s, m) = rest.split_at(split);
                let parsed_mod = m.parse::<i16>().ok()?;
                (s, parsed_mod)
            }
            None => (rest, 0),
        };
        if sides_str == "1" {
            let total = count.saturating_add(bonus).max(1);
            return Some(DiceExpression {
                count: 0,
                die: df_rules::roll::DieSize::D4,
                modifier: total,
            });
        }
    }
    None
}
