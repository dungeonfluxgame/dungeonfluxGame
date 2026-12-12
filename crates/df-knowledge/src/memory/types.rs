//! Pure bi-temporal entity, canonical fact, belief, world-history, and audience domain types.
//!
//! All types in this module are pure data and deterministic helpers with no I/O, clock reads, or
//! provider dependencies. Audience checks are strictly fail-closed: an entity only observes
//! `WitnessedOnly` or `PrivateTo` records when explicitly listed, and `DmOnly` records never
//! leave `MemoryAudience::Dm`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Stable canonical identifier for an entity in the story graph (e.g. `npc:orrin_pike`).
pub type EntityId = String;

/// Stable canonical identifier for an append-only fact in the story graph.
pub type FactId = String;

/// Canonical classification of an entity tracked in the world graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Hero,
    Npc,
    Place,
    Faction,
    Item,
    Lead,
    Front,
    Clock,
    HistoryEra,
}

impl EntityKind {
    pub const ALL: [Self; 9] = [
        Self::Hero,
        Self::Npc,
        Self::Place,
        Self::Faction,
        Self::Item,
        Self::Lead,
        Self::Front,
        Self::Clock,
        Self::HistoryEra,
    ];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Hero => "hero",
            Self::Npc => "npc",
            Self::Place => "place",
            Self::Faction => "faction",
            Self::Item => "item",
            Self::Lead => "lead",
            Self::Front => "front",
            Self::Clock => "clock",
            Self::HistoryEra => "history_era",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variant| variant.key() == key)
    }
}

/// Canonical lifecycle state of an entity.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EntityStatus {
    Alive,
    Dead,
    Captured,
    Rescued,
    Fled,
    Missing,
    #[default]
    Active,
    Destroyed,
    Resolved,
}

impl EntityStatus {
    pub const ALL: [Self; 9] = [
        Self::Alive,
        Self::Dead,
        Self::Captured,
        Self::Rescued,
        Self::Fled,
        Self::Missing,
        Self::Active,
        Self::Destroyed,
        Self::Resolved,
    ];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Dead => "dead",
            Self::Captured => "captured",
            Self::Rescued => "rescued",
            Self::Fled => "fled",
            Self::Missing => "missing",
            Self::Active => "active",
            Self::Destroyed => "destroyed",
            Self::Resolved => "resolved",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variant| variant.key() == key)
    }
}

/// Coarse social disposition of an NPC or faction toward the party.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Attitude {
    Friendly,
    Warm,
    #[default]
    Neutral,
    Guarded,
    Hostile,
}

impl Attitude {
    pub const ALL: [Self; 5] = [
        Self::Friendly,
        Self::Warm,
        Self::Neutral,
        Self::Guarded,
        Self::Hostile,
    ];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Friendly => "friendly",
            Self::Warm => "warm",
            Self::Neutral => "neutral",
            Self::Guarded => "guarded",
            Self::Hostile => "hostile",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variant| variant.key() == key)
    }
}

/// Persistent vocal style and speech synthesis hints for an NPC or hero.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VoiceProfile {
    #[serde(default)]
    pub rhythm: String,
    #[serde(default)]
    pub diction: String,
    #[serde(default)]
    pub verbal_tics: Vec<String>,
    #[serde(default)]
    pub voice_pack: Option<String>,
    #[serde(default)]
    pub voice_gender: Option<String>,
    #[serde(default)]
    pub voice_age: Option<String>,
}

const DEFAULT_EMOTION_INTENSITY: u8 = 35;
const BASELINE_CALM_INTENSITY: u8 = 25;
const BASELINE_NON_CALM_INTENSITY: u8 = 40;
const HIGH_EMOTION_INTENSITY_THRESHOLD: u8 = 70;
const MAXIMUM_EMOTION_INTENSITY: u8 = 100;
const EMOTION_SETTLE_STEP: u8 = 15;
const EMOTION_SETTLE_FLOOR: u8 = 35;

/// Closed live emotional tone for NPCs and characters, mapping cleanly to voice delivery and cues.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EmotionalTone {
    #[default]
    Calm,
    Warm,
    Amused,
    Hopeful,
    Guarded,
    Weary,
    Anxious,
    Frightened,
    Grieving,
    Bitter,
    Angry,
    Furious,
    Awestruck,
    Conflicted,
    Defiant,
    Remorseful,
}

impl EmotionalTone {
    pub const ALL: [Self; 16] = [
        Self::Calm,
        Self::Warm,
        Self::Amused,
        Self::Hopeful,
        Self::Guarded,
        Self::Weary,
        Self::Anxious,
        Self::Frightened,
        Self::Grieving,
        Self::Bitter,
        Self::Angry,
        Self::Furious,
        Self::Awestruck,
        Self::Conflicted,
        Self::Defiant,
        Self::Remorseful,
    ];

    /// Closed schema key matching the serde wire name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Warm => "warm",
            Self::Amused => "amused",
            Self::Hopeful => "hopeful",
            Self::Guarded => "guarded",
            Self::Weary => "weary",
            Self::Anxious => "anxious",
            Self::Frightened => "frightened",
            Self::Grieving => "grieving",
            Self::Bitter => "bitter",
            Self::Angry => "angry",
            Self::Furious => "furious",
            Self::Awestruck => "awestruck",
            Self::Conflicted => "conflicted",
            Self::Defiant => "defiant",
            Self::Remorseful => "remorseful",
        }
    }

    /// Parses an [`EmotionalTone`] from a trimmed ASCII-lowercase key.
    #[must_use]
    pub fn from_key(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|variant| variant.key() == normalized)
    }

    /// Maps this emotion to one of the 12 closed `VoiceDelivery` keys.
    #[must_use]
    pub const fn default_delivery_key(self) -> &'static str {
        match self {
            Self::Calm => "neutral",
            Self::Warm | Self::Hopeful => "warm",
            Self::Amused => "amused",
            Self::Guarded | Self::Awestruck | Self::Conflicted => "hushed",
            Self::Weary => "weary",
            Self::Anxious => "urgent",
            Self::Frightened => "frightened",
            Self::Grieving | Self::Remorseful => "solemn",
            Self::Bitter => "sarcastic",
            Self::Angry | Self::Defiant => "angry",
            Self::Furious => "shouting",
        }
    }

    /// Returns a natural ElevenLabs v3 inline delivery cue for this emotion and intensity.
    #[must_use]
    pub const fn suggested_v3_cue(self, intensity: u8) -> Option<&'static str> {
        match self {
            Self::Calm => None,
            Self::Warm | Self::Hopeful => Some("[warmly]"),
            Self::Amused => Some("[chuckles softly]"),
            Self::Guarded => Some("[lowers voice]"),
            Self::Weary => Some("[exhales wearily]"),
            Self::Anxious => Some("[urgently]"),
            Self::Frightened => Some("[nervously]"),
            Self::Grieving if intensity >= HIGH_EMOTION_INTENSITY_THRESHOLD => {
                Some("[voice trembling]")
            }
            Self::Grieving => Some("[sighs heavily]"),
            Self::Bitter => Some("[scoffs]"),
            Self::Angry => Some("[angrily]"),
            Self::Furious => Some("[shouts]"),
            Self::Awestruck => Some("[whispers in awe]"),
            Self::Conflicted => Some("[hesitates]"),
            Self::Defiant => Some("[firmly]"),
            Self::Remorseful => Some("[softly]"),
        }
    }
}

/// Structured character backstory profile capturing emotional triggers, drives, and baseline mood.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CharacterBackstoryProfile {
    pub formative_wound_or_loss: String,
    pub core_drive_or_pride: String,
    pub emotional_triggers: Vec<String>,
    pub coping_style: String,
    pub speech_cadence: String,
    pub baseline_mood: EmotionalTone,
}

impl CharacterBackstoryProfile {
    /// Returns true when no descriptive fields are set and baseline mood is the default calm state.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.formative_wound_or_loss.trim().is_empty()
            && self.core_drive_or_pride.trim().is_empty()
            && self
                .emotional_triggers
                .iter()
                .all(|trigger| trigger.trim().is_empty())
            && self.coping_style.trim().is_empty()
            && self.speech_cadence.trim().is_empty()
            && self.baseline_mood == EmotionalTone::Calm
    }
}

/// Persistent live emotional state tracked per character across turns and settled on calm ticks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmotionalState {
    pub primary_emotion: EmotionalTone,
    /// Emotional intensity clamped to `0..=100` (default `35`).
    pub intensity: u8,
    pub underlying_feeling: Option<String>,
    pub triggered_by: Option<String>,
    pub toward_heroes: BTreeMap<EntityId, String>,
    pub last_shift_turn: u32,
}

impl Default for EmotionalState {
    fn default() -> Self {
        Self {
            primary_emotion: EmotionalTone::Calm,
            intensity: DEFAULT_EMOTION_INTENSITY,
            underlying_feeling: None,
            triggered_by: None,
            toward_heroes: BTreeMap::new(),
            last_shift_turn: 0,
        }
    }
}

impl EmotionalState {
    /// Constructs a resting emotional state seeded from a character's backstory baseline mood.
    #[must_use]
    pub fn from_baseline(baseline: EmotionalTone) -> Self {
        let intensity = if baseline == EmotionalTone::Calm {
            BASELINE_CALM_INTENSITY
        } else {
            BASELINE_NON_CALM_INTENSITY
        };
        Self {
            primary_emotion: baseline,
            intensity,
            ..Self::default()
        }
    }

    /// Applies a live emotional shift, clamping intensity to `0..=100` and recording hero feelings.
    pub fn apply_shift(
        &mut self,
        emotion: EmotionalTone,
        intensity: u8,
        underlying_feeling: Option<String>,
        triggered_by: Option<String>,
        hero_feeling: Option<(&str, &str)>,
        turn: u32,
    ) {
        self.primary_emotion = emotion;
        self.intensity = intensity.min(MAXIMUM_EMOTION_INTENSITY);
        if let Some(feeling) = underlying_feeling {
            let trimmed = feeling.trim();
            if !trimmed.is_empty() {
                self.underlying_feeling = Some(trimmed.to_owned());
            }
        }
        if let Some(trigger) = triggered_by {
            let trimmed = trigger.trim();
            if !trimmed.is_empty() {
                self.triggered_by = Some(trimmed.to_owned());
            }
        }
        if let Some((hero_id, feeling)) = hero_feeling {
            let normalized_hero = normalize_entity_id(hero_id);
            let trimmed_feeling = feeling.trim();
            if !normalized_hero.is_empty() && !trimmed_feeling.is_empty() {
                self.toward_heroes
                    .insert(normalized_hero, trimmed_feeling.to_owned());
            }
        }
        self.last_shift_turn = turn;
    }

    /// Gently decays acute emotional spikes toward `baseline` once `decay_turns` have elapsed.
    ///
    /// Returns true when intensity, primary emotion, or trigger changed.
    pub fn settle_toward_baseline(
        &mut self,
        baseline: EmotionalTone,
        current_turn: u32,
        decay_turns: u8,
    ) -> bool {
        let eligible_turn = self
            .last_shift_turn
            .saturating_add(u32::from(decay_turns.max(1)));
        if current_turn < eligible_turn {
            return false;
        }
        let mut changed = false;
        if self.intensity > EMOTION_SETTLE_FLOOR {
            self.intensity = self
                .intensity
                .saturating_sub(EMOTION_SETTLE_STEP)
                .max(EMOTION_SETTLE_FLOOR);
            changed = true;
        }
        if self.intensity <= EMOTION_SETTLE_FLOOR && self.primary_emotion != baseline {
            self.primary_emotion = baseline;
            self.triggered_by = None;
            changed = true;
        }
        changed
    }
}

/// Single canonical record for any persistent hero, NPC, place, faction, item, or story anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityCard {
    pub id: EntityId,
    pub kind: EntityKind,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub status: EntityStatus,
    #[serde(default)]
    pub location_id: Option<EntityId>,
    #[serde(default)]
    pub faction_id: Option<EntityId>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub look: Option<String>,
    #[serde(default)]
    pub visual_condition: Option<String>,
    #[serde(default)]
    pub voice: Option<VoiceProfile>,
    #[serde(default)]
    pub motivations: Vec<String>,
    #[serde(default)]
    pub flaws_or_sore_spots: Vec<String>,
    #[serde(default)]
    pub backstory: Option<String>,
    #[serde(default)]
    pub backstory_profile: Option<CharacterBackstoryProfile>,
    #[serde(default)]
    pub emotional_state: EmotionalState,
    #[serde(default)]
    pub attitude: Attitude,
    #[serde(default)]
    pub rapport: i16,
    #[serde(default)]
    pub created_turn: u32,
    #[serde(default)]
    pub updated_turn: u32,
}

/// Semantic category of an append-only canonical fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    Event,
    History,
    Lore,
    Relationship,
    Promise,
    Lead,
    RoomFeature,
    TradeOrPrice,
    Condition,
    Ruling,
    Secret,
}

impl FactKind {
    pub const ALL: [Self; 11] = [
        Self::Event,
        Self::History,
        Self::Lore,
        Self::Relationship,
        Self::Promise,
        Self::Lead,
        Self::RoomFeature,
        Self::TradeOrPrice,
        Self::Condition,
        Self::Ruling,
        Self::Secret,
    ];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Event => "event",
            Self::History => "history",
            Self::Lore => "lore",
            Self::Relationship => "relationship",
            Self::Promise => "promise",
            Self::Lead => "lead",
            Self::RoomFeature => "room_feature",
            Self::TradeOrPrice => "trade_or_price",
            Self::Condition => "condition",
            Self::Ruling => "ruling",
            Self::Secret => "secret",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variant| variant.key() == key)
    }
}

/// Lifecycle state of a canonical fact. Old truths transition rather than being deleted.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FactStatus {
    #[default]
    Active,
    Superseded,
    Resolved,
}

impl FactStatus {
    pub const ALL: [Self; 3] = [Self::Active, Self::Superseded, Self::Resolved];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Resolved => "resolved",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variant| variant.key() == key)
    }
}

/// Epistemic disclosure ceiling governing who may observe a fact, beat, or history entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactVisibility {
    #[default]
    Public,
    Party,
    WitnessedOnly,
    PrivateTo(Vec<EntityId>),
    DmOnly,
}

/// Append-only bi-temporal canonical proposition linked to entities, place, and witnesses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalFact {
    pub id: FactId,
    pub kind: FactKind,
    #[serde(default)]
    pub status: FactStatus,
    pub text: String,
    pub subject_id: EntityId,
    #[serde(default)]
    pub related_ids: Vec<EntityId>,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    #[serde(default)]
    pub witness_ids: Vec<EntityId>,
    #[serde(default)]
    pub visibility: FactVisibility,
    /// Narrative importance clamped to `1..=5` (`5` = pinned campaign canon).
    pub salience: u8,
    /// In-world clock minute when this truth became valid.
    #[serde(default)]
    pub valid_from_world_min: u64,
    /// In-world clock minute when this truth stopped being valid (exclusive upper bound).
    #[serde(default)]
    pub valid_until_world_min: Option<u64>,
    #[serde(default)]
    pub created_turn: u32,
    #[serde(default)]
    pub superseded_by: Option<FactId>,
    #[serde(default)]
    pub source_turn_seq: u64,
    #[serde(default)]
    pub reveal_conditions: Option<String>,
    pub body_digest: String,
    #[serde(default)]
    pub embedding: Option<Vec<f32>>,
}

impl CanonicalFact {
    /// Returns true when the fact is currently active and has not been superseded or resolved.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self.status, FactStatus::Active) && self.valid_until_world_min.is_none()
    }

    /// Returns true when the fact held at `world_min` under half-open `[from, until)` validity.
    #[must_use]
    pub fn is_valid_at(&self, world_min: u64) -> bool {
        self.valid_from_world_min <= world_min
            && self
                .valid_until_world_min
                .is_none_or(|until| world_min < until)
    }
}

/// Input payload for asserting a new canonical fact into the memory graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewFact {
    #[serde(default)]
    pub id: Option<FactId>,
    pub kind: FactKind,
    pub text: String,
    pub subject_id: EntityId,
    #[serde(default)]
    pub related_ids: Vec<EntityId>,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    #[serde(default)]
    pub witness_ids: Vec<EntityId>,
    #[serde(default)]
    pub visibility: FactVisibility,
    /// Narrative importance; clamped to `1..=5` on commit.
    pub salience: u8,
    #[serde(default)]
    pub valid_from_world_min: u64,
    #[serde(default)]
    pub created_turn: u32,
    #[serde(default)]
    pub source_turn_seq: u64,
    #[serde(default)]
    pub reveal_conditions: Option<String>,
    #[serde(default)]
    pub embedding: Option<Vec<f32>>,
}

/// Provenance explaining how an NPC came to hold a belief.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeliefSource {
    Witnessed(FactId),
    ToldBy { speaker_id: EntityId, turn: u32 },
    Rumor,
    OwnSecret,
    Deduction,
}

/// Strength and epistemic accuracy of an NPC's belief.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BeliefConfidence {
    #[default]
    Certain,
    Suspects,
    Mistaken,
}

impl BeliefConfidence {
    pub const ALL: [Self; 3] = [Self::Certain, Self::Suspects, Self::Mistaken];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Certain => "certain",
            Self::Suspects => "suspects",
            Self::Mistaken => "mistaken",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variant| variant.key() == key)
    }
}

/// Subjective belief held by one NPC, kept strictly separate from canonical world truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcBelief {
    pub id: String,
    pub holder_id: EntityId,
    pub claim: String,
    #[serde(default)]
    pub about_ids: Vec<EntityId>,
    pub source: BeliefSource,
    #[serde(default)]
    pub confidence: BeliefConfidence,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default)]
    pub created_turn: u32,
    #[serde(default)]
    pub source_turn_seq: u64,
}

/// Historical era or past event whose lingering effects echo into present scenes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldHistoryEntry {
    pub id: String,
    pub era: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub years_ago: Option<u32>,
    #[serde(default)]
    pub affected_place_ids: Vec<EntityId>,
    #[serde(default)]
    pub affected_faction_ids: Vec<EntityId>,
    #[serde(default)]
    pub lingering_effects: Vec<String>,
    #[serde(default)]
    pub hooks_into_present: Vec<String>,
    #[serde(default)]
    pub visibility: FactVisibility,
    pub salience: u8,
}

/// One spoken or observed room beat tagged with the exact set of present witnesses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitnessedBeat {
    pub id: String,
    pub place_id: EntityId,
    pub turn: u32,
    #[serde(default)]
    pub source_turn_seq: u64,
    pub speaker_id: EntityId,
    pub speaker_name: String,
    pub text: String,
    #[serde(default)]
    pub present_entity_ids: Vec<EntityId>,
    #[serde(default = "default_witnessed_only")]
    pub visibility: FactVisibility,
}

/// Rolling compressed summary of an entity's facts scoped to one audience tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityDossier {
    pub entity_id: EntityId,
    pub audience_tier: String,
    pub event_set_hash: String,
    pub covered_fact_count: u32,
    pub summary: String,
    pub updated_turn: u32,
}

/// Observer scope applied strictly before scoring or ranking any memory record.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAudience {
    Dm,
    Public,
    Party,
    Member(EntityId),
    Npc(EntityId),
}

impl MemoryAudience {
    /// Returns true if this audience is permitted to observe `fact`.
    #[must_use]
    pub fn allows(&self, fact: &CanonicalFact) -> bool {
        self.allows_visibility(&fact.visibility, &fact.witness_ids)
    }

    /// Returns true if this audience is permitted to observe `beat`.
    #[must_use]
    pub fn allows_beat(&self, beat: &WitnessedBeat) -> bool {
        self.allows_visibility(&beat.visibility, &beat.present_entity_ids)
    }

    /// Returns true if this audience is permitted to observe `entry`.
    #[must_use]
    pub fn allows_history(&self, entry: &WorldHistoryEntry) -> bool {
        self.allows_visibility(&entry.visibility, &[])
    }

    /// Evaluates visibility rules against an explicit witness list without widening access.
    #[must_use]
    pub fn allows_visibility(&self, visibility: &FactVisibility, witnesses: &[EntityId]) -> bool {
        match (self, visibility) {
            (Self::Dm, _) => true,
            (_, FactVisibility::DmOnly) => false,
            (_, FactVisibility::Public) => true,
            (Self::Public, _) => false,
            (Self::Party, FactVisibility::Party) => true,
            (Self::Party, FactVisibility::WitnessedOnly | FactVisibility::PrivateTo(_)) => false,
            (Self::Member(_), FactVisibility::Party) => true,
            (Self::Member(member_id), FactVisibility::WitnessedOnly) => {
                contains_entity_id(witnesses, member_id)
            }
            (Self::Member(member_id), FactVisibility::PrivateTo(recipients)) => {
                contains_entity_id(recipients, member_id)
            }
            (Self::Npc(_), FactVisibility::Party) => false,
            (Self::Npc(npc_id), FactVisibility::WitnessedOnly) => {
                contains_entity_id(witnesses, npc_id)
            }
            (Self::Npc(npc_id), FactVisibility::PrivateTo(recipients)) => {
                contains_entity_id(recipients, npc_id)
            }
        }
    }

    /// Returns the audience tier key used to isolate cached [`EntityDossier`] records.
    #[must_use]
    pub fn dossier_tier(&self) -> String {
        match self {
            Self::Dm => "dm".to_owned(),
            Self::Public => "public".to_owned(),
            Self::Party | Self::Member(_) => "party".to_owned(),
            Self::Npc(npc_id) => format!("npc:{}", normalize_entity_id(npc_id)),
        }
    }

    /// Returns a stable human-readable label matching the persistence layer's audience grammar.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Dm => "dm".to_owned(),
            Self::Public => "public".to_owned(),
            Self::Party => "party".to_owned(),
            Self::Member(member_id) => format!("member:{}", normalize_entity_id(member_id)),
            Self::Npc(npc_id) => format!("npc:{}", normalize_entity_id(npc_id)),
        }
    }
}

/// Atomic state mutation emitted by world generation, director turns, or aftermath handlers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "UpsertEntity preserves unboxed EntityCard for public API compatibility"
)]
pub enum FactDelta {
    UpsertEntity(EntityCard),
    AssertFact(NewFact),
    SupersedeFact {
        old_fact_id: FactId,
        new_fact: NewFact,
        world_min: u64,
    },
    ResolveFact {
        fact_id: FactId,
        world_min: u64,
        #[serde(default)]
        resolution_note: Option<String>,
    },
    MoveEntity {
        entity_id: EntityId,
        place_id: EntityId,
        turn: u32,
    },
    SetEntityStatus {
        entity_id: EntityId,
        status: EntityStatus,
        reason: String,
        turn: u32,
        world_min: u64,
    },
    UpdateEntityEmotion {
        entity_id: EntityId,
        emotion: EmotionalTone,
        intensity: u8,
        #[serde(default)]
        underlying_feeling: Option<String>,
        #[serde(default)]
        triggered_by: Option<String>,
        #[serde(default)]
        rapport_delta: i16,
        #[serde(default)]
        target_hero_id: Option<EntityId>,
        #[serde(default)]
        hero_feeling: Option<String>,
        turn: u32,
    },
    AddBelief(NpcBelief),
    InvalidateBelief {
        belief_id: String,
    },
    RevealSecret {
        fact_id: FactId,
        to_entity_ids: Vec<EntityId>,
        turn: u32,
    },
    RecordHistory(WorldHistoryEntry),
    RecordBeat(WitnessedBeat),
}

/// Normalizes an entity or lookup key by trimming whitespace and folding ASCII/Unicode case.
#[must_use]
pub fn normalize_entity_id(raw: &str) -> String {
    raw.trim().to_lowercase()
}

/// Returns true when `list` contains `candidate` under normalized entity-id matching.
#[must_use]
pub fn contains_entity_id(list: &[EntityId], candidate: &str) -> bool {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.is_ascii() {
        return list.iter().any(|entry| {
            let entry_trimmed = entry.trim();
            entry_trimmed.is_ascii() && entry_trimmed.eq_ignore_ascii_case(trimmed)
        });
    }
    let target = trimmed.to_lowercase();
    list.iter()
        .any(|entry| normalize_entity_id(entry) == target)
}

/// Computes the deterministic SHA-256 hex digest used for fact deduplication and dossier hashes.
#[must_use]
pub fn compute_fact_digest(
    kind: FactKind,
    subject_id: &str,
    text: &str,
    place_id: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.key().as_bytes());
    hasher.update(b"\x1f");
    hasher.update(normalize_entity_id(subject_id).as_bytes());
    hasher.update(b"\x1f");
    if let Some(place) = place_id {
        hasher.update(normalize_entity_id(place).as_bytes());
    }
    hasher.update(b"\x1f");
    let collapsed = collapse_whitespace(text);
    hasher.update(collapsed.to_lowercase().as_bytes());
    hex_lower(&hasher.finalize())
}

/// Computes a deterministic SHA-256 hex hash over a sorted list of fact body digests.
#[must_use]
pub fn compute_digest_set_hash(digests: &[&str]) -> String {
    let mut sorted: Vec<&str> = digests.to_vec();
    sorted.sort_unstable();
    let mut hasher = Sha256::new();
    for digest in sorted {
        hasher.update(digest.as_bytes());
        hasher.update(b"\n");
    }
    hex_lower(&hasher.finalize())
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = true;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

const fn default_true() -> bool {
    true
}

const fn default_witnessed_only() -> FactVisibility {
    FactVisibility::WitnessedOnly
}
