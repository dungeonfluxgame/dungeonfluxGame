//! World Charter, competing Factions, Dungeon-World Fronts, Blades-style Clocks, and
//! lossless Two-Pass World & Story Forge validation.
//!
//! Pure data and deterministic validation only; no I/O, no model calls, and strict SRD 5.2.1
//! IP safety enforcement.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use df_knowledge::memory::{
    EntityCard, EntityId, EntityKind, FactId, WorldHistoryEntry, normalize_entity_id,
};

use crate::story_blueprint::{
    CharacterBond, CoherenceIssue, StoryBlueprintView, StoryEncounter, StoryGenre, StorySurprise,
    validate_story_coherence,
};

use super::clock::NpcScheduleSlot;

/// Shared SRD 5.2.1 open-content, zero Wizards of the Coast Product Identity, and zero
/// sexually explicit / NSFW content directive embedded in generative storyteller prompts.
pub const CONTENT_SAFETY_DIRECTIVE: &str = concat!(
    "Use only original fantasy elements or SRD 5.2.1 open content; never include Wizards ",
    "of the Coast Product Identity (such as Beholders, Mind Flayers, Illithids, Displacer ",
    "Beasts, Forgotten Realms, Eberron, Ravenloft, Strahd, Vecna, Mordenkainen, Tasha, ",
    "or Xanathar). Keep all content strictly free of sexually explicit or NSFW material. "
);

const _: () = assert!(!CONTENT_SAFETY_DIRECTIVE.is_empty());

/// Prohibited Wizards of the Coast Product Identity terms excluded from forged worlds (legal
/// compliance rule in `AGENTS.md`, not a gameplay decision).
const PROHIBITED_IP_TERMS: &[&str] = &[
    "beholder",
    "mind flayer",
    "illithid",
    "displacer beast",
    "carrion crawler",
    "githyanki",
    "umber hulk",
    "yuan-ti",
    "forgotten realms",
    "waterdeep",
    "baldur's gate",
    "eberron",
    "ravenloft",
    "planescape",
    "strahd",
    "vecna",
    "mordenkainen",
    "tasha",
    "xanathar",
];

/// Grounded-wonder setting charter establishing regional identity, wonder, norms, and history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldCharter {
    pub region_name: String,
    pub genre: StoryGenre,
    pub tone: String,
    pub unmistakable_wonder: String,
    pub mundane_consequences: Vec<String>,
    pub active_tension: String,
    pub cultural_norms: Vec<String>,
    pub world_rules: Vec<String>,
    pub history: Vec<WorldHistoryEntry>,
    pub starting_weather: String,
    pub starting_hour: u8,
    pub starting_minute: u8,
}

impl Default for WorldCharter {
    fn default() -> Self {
        Self {
            region_name: String::new(),
            genre: StoryGenre::Mystery,
            tone: String::new(),
            unmistakable_wonder: String::new(),
            mundane_consequences: Vec::new(),
            active_tension: String::new(),
            cultural_norms: Vec::new(),
            world_rules: Vec::new(),
            history: Vec::new(),
            starting_weather: "clear".to_owned(),
            starting_hour: 8,
            starting_minute: 0,
        }
    }
}

/// Directed diplomatic or covert stance between two competing factions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactionRelationKind {
    Allied,
    Rival,
    ColdWar,
    Dependent,
    SecretlyInfiltrated,
}

impl FactionRelationKind {
    pub const ALL: [Self; 5] = [
        Self::Allied,
        Self::Rival,
        Self::ColdWar,
        Self::Dependent,
        Self::SecretlyInfiltrated,
    ];

    /// Closed schema key matching the serde wire name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Allied => "allied",
            Self::Rival => "rival",
            Self::ColdWar => "cold_war",
            Self::Dependent => "dependent",
            Self::SecretlyInfiltrated => "secretly_infiltrated",
        }
    }

    /// Parses a [`FactionRelationKind`] from its closed schema key.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        let normalized = key.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|variant| variant.key() == normalized)
    }
}

/// One directed relationship from a faction to another faction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactionRelation {
    pub target_faction_id: EntityId,
    pub kind: FactionRelationKind,
    #[serde(default)]
    pub note: String,
}

/// Competing regional faction with concrete desires, methods, leverage, and aesthetic tells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Faction {
    pub id: EntityId,
    pub name: String,
    pub desire: String,
    pub method: String,
    pub leverage: String,
    #[serde(default)]
    pub aesthetic_tell: String,
    #[serde(default)]
    pub voice_pack: Option<String>,
    #[serde(default)]
    pub home_place_id: Option<EntityId>,
    #[serde(default)]
    pub influence: u8,
    #[serde(default)]
    pub relations: Vec<FactionRelation>,
}

/// Escalating visible sign emitted when an active [`Front`] advances off-screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrimPortent {
    pub stage: u8,
    pub sign: String,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    #[serde(default)]
    pub fired: bool,
}

/// Event record emitted when a [`GrimPortent`] fires during [`Front::advance`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FiredPortent {
    pub front_id: EntityId,
    pub front_name: String,
    pub faction_id: EntityId,
    pub stage: u8,
    pub sign: String,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    pub doom_triggered: bool,
}

/// Off-screen threat or faction campaign that escalates via [`GrimPortent`]s if unchecked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Front {
    pub id: EntityId,
    pub name: String,
    pub faction_id: EntityId,
    #[serde(default)]
    pub urgency: u8,
    #[serde(default)]
    pub portents: Vec<GrimPortent>,
    pub impending_doom: String,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default)]
    pub resolved_note: Option<String>,
}

impl Front {
    /// Advances this Front by `ticks`, firing every unfired portent with `stage <= urgency`.
    pub fn advance(&mut self, ticks: u8) -> Vec<FiredPortent> {
        if !self.active || ticks == 0 || self.portents.is_empty() {
            return Vec::new();
        }
        let max_stage = self
            .portents
            .iter()
            .map(|portent| portent.stage)
            .max()
            .unwrap_or(0);
        let cap = max_stage.max(u8::try_from(self.portents.len()).unwrap_or(u8::MAX));
        self.urgency = self.urgency.saturating_add(ticks).min(cap);

        let mut ready_indices: Vec<usize> = self
            .portents
            .iter()
            .enumerate()
            .filter(|(_, portent)| !portent.fired && portent.stage <= self.urgency)
            .map(|(index, _)| index)
            .collect();
        ready_indices.sort_by_key(|&index| (self.portents[index].stage, index));

        let mut fired = Vec::with_capacity(ready_indices.len());
        for index in ready_indices {
            if let Some(portent) = self.portents.get_mut(index) {
                portent.fired = true;
                let sign = portent.sign.clone();
                let stage = portent.stage;
                let place_id = portent.place_id.clone();
                let doom_triggered = self.portents.iter().all(|item| item.fired);
                fired.push(FiredPortent {
                    front_id: self.id.clone(),
                    front_name: self.name.clone(),
                    faction_id: self.faction_id.clone(),
                    stage,
                    sign,
                    place_id,
                    doom_triggered,
                });
            }
        }
        fired
    }
}

/// Role of a segmented [`NarrativeClock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockKind {
    Danger,
    Progress,
    Race,
}

impl ClockKind {
    pub const ALL: [Self; 3] = [Self::Danger, Self::Progress, Self::Race];

    /// Closed schema key matching the serde wire name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Danger => "danger",
            Self::Progress => "progress",
            Self::Race => "race",
        }
    }

    /// Parses a [`ClockKind`] from its closed schema key.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        let normalized = key.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|variant| variant.key() == normalized)
    }
}

/// Consequence payload emitted when a [`NarrativeClock`] reaches its final segment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockFilled {
    pub clock_id: EntityId,
    pub name: String,
    pub kind: ClockKind,
    pub segments: u8,
    pub on_fill_consequence: String,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    #[serde(default)]
    pub linked_front_id: Option<EntityId>,
}

/// Blades-in-the-Dark style segmented tension or progress tracker (`4`, `6`, or `8` segments).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarrativeClock {
    pub id: EntityId,
    pub name: String,
    pub kind: ClockKind,
    /// Total segments required to fill this clock (`4`, `6`, or `8`).
    pub segments: u8,
    #[serde(default)]
    pub filled: u8,
    pub on_fill_consequence: String,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    #[serde(default)]
    pub linked_front_id: Option<EntityId>,
    #[serde(default)]
    pub completed: bool,
}

impl NarrativeClock {
    /// Returns true when `segments` is one of the legal Blades-style counts (`4`, `6`, or `8`).
    #[must_use]
    pub const fn is_valid_segment_count(segments: u8) -> bool {
        matches!(segments, 4 | 6 | 8)
    }

    /// Returns true when the clock has completed or reached its segment cap.
    #[must_use]
    pub const fn is_filled(&self) -> bool {
        self.completed || (self.segments > 0 && self.filled >= self.segments)
    }

    /// Applies a signed segment delta, returning [`ClockFilled`] once when the clock fills.
    pub fn tick(&mut self, delta: i8) -> Option<ClockFilled> {
        if self.completed || self.segments == 0 {
            return None;
        }
        let magnitude = delta.unsigned_abs();
        if delta >= 0 {
            self.filled = self.filled.saturating_add(magnitude).min(self.segments);
        } else {
            self.filled = self.filled.saturating_sub(magnitude);
        }
        if self.filled >= self.segments {
            self.completed = true;
            Some(ClockFilled {
                clock_id: self.id.clone(),
                name: self.name.clone(),
                kind: self.kind,
                segments: self.segments,
                on_fill_consequence: self.on_fill_consequence.clone(),
                place_id: self.place_id.clone(),
                linked_front_id: self.linked_front_id.clone(),
            })
        } else {
            None
        }
    }
}

/// Hidden secret generated by the Forge with explicit holders and reveal trigger conditions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgedSecret {
    pub id: FactId,
    pub subject_id: EntityId,
    pub text: String,
    #[serde(default)]
    pub known_by: Vec<EntityId>,
    pub reveal_conditions: String,
    #[serde(default)]
    pub place_id: Option<EntityId>,
    #[serde(default = "default_secret_salience")]
    pub salience: u8,
}

/// Unified lossless output of the Two-Pass World & Story Forge committed at Turn 0.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ForgedWorldBlueprint {
    pub charter: WorldCharter,
    pub factions: Vec<Faction>,
    pub fronts: Vec<Front>,
    pub clocks: Vec<NarrativeClock>,
    pub cast: Vec<EntityCard>,
    pub secrets: Vec<ForgedSecret>,
    pub bonds: Vec<CharacterBond>,
    pub schedules: Vec<NpcScheduleSlot>,
    pub encounters: Vec<StoryEncounter>,
    pub surprises: Vec<StorySurprise>,
    pub closing_questions: Vec<String>,
    /// Optional ordered scene/place ids; merged with any `EntityKind::Place` cards in `cast`.
    pub place_ids: Vec<EntityId>,
}

/// Validates structural, referential, clock, secret, storylet, and SRD 5.2.1 IP invariants.
#[must_use]
pub fn validate_forged_world(blueprint: &ForgedWorldBlueprint) -> Vec<CoherenceIssue> {
    let mut issues = Vec::new();

    validate_charter(&blueprint.charter, &mut issues);

    let faction_ids = collect_and_validate_factions(&blueprint.factions, &mut issues);
    let front_ids = collect_and_validate_fronts(&blueprint.fronts, &faction_ids, &mut issues);
    validate_clocks(&blueprint.clocks, &front_ids, &mut issues);

    let (character_ids, place_ids) =
        collect_and_validate_cast(blueprint, &faction_ids, &mut issues);
    let character_set: BTreeSet<&str> = character_ids.iter().map(String::as_str).collect();
    let place_set: BTreeSet<&str> = place_ids.iter().map(String::as_str).collect();

    validate_faction_homes(&blueprint.factions, &place_set, &mut issues);
    validate_secrets(&blueprint.secrets, &character_set, &mut issues);
    validate_schedules(
        &blueprint.schedules,
        &character_set,
        &place_set,
        &mut issues,
    );

    let char_refs: Vec<&str> = character_ids.iter().map(String::as_str).collect();
    let scene_refs: Vec<&str> = place_ids.iter().map(String::as_str).collect();
    let view = StoryBlueprintView {
        character_ids: &char_refs,
        scene_ids: &scene_refs,
        way_stage_ids: &[],
        evidence: &[],
        bonds: &blueprint.bonds,
        encounters: &blueprint.encounters,
        surprises: &blueprint.surprises,
    };
    if let Err(story_issues) = validate_story_coherence(&view) {
        issues.extend(story_issues);
    }

    validate_srd_ip_safety(blueprint, &mut issues);
    issues
}

fn validate_charter(charter: &WorldCharter, issues: &mut Vec<CoherenceIssue>) {
    for (field, value) in [
        ("region_name", charter.region_name.as_str()),
        ("unmistakable_wonder", charter.unmistakable_wonder.as_str()),
        ("active_tension", charter.active_tension.as_str()),
    ] {
        if value.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "world_charter".to_owned(),
                field,
            });
        }
    }

    let mut seen_history = BTreeSet::new();
    for entry in &charter.history {
        if entry.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "world_history".to_owned(),
                field: "id",
            });
        } else if !seen_history.insert(normalize_entity_id(&entry.id)) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "world_history",
                id: entry.id.clone(),
            });
        }
        if entry.title.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("world_history '{}'", entry.id),
                field: "title",
            });
        }
        if entry.summary.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("world_history '{}'", entry.id),
                field: "summary",
            });
        }
    }
}

fn collect_and_validate_factions(
    factions: &[Faction],
    issues: &mut Vec<CoherenceIssue>,
) -> BTreeSet<String> {
    let mut faction_ids = BTreeSet::new();
    for faction in factions {
        if faction.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "faction".to_owned(),
                field: "id",
            });
        } else if !faction_ids.insert(normalize_entity_id(&faction.id)) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "faction",
                id: faction.id.clone(),
            });
        }
        for (field, value) in [
            ("name", faction.name.as_str()),
            ("desire", faction.desire.as_str()),
            ("method", faction.method.as_str()),
        ] {
            if value.trim().is_empty() {
                issues.push(CoherenceIssue::EmptyField {
                    context: format!("faction '{}'", faction.id),
                    field,
                });
            }
        }
    }

    for faction in factions {
        let self_norm = normalize_entity_id(&faction.id);
        for relation in &faction.relations {
            let target_norm = normalize_entity_id(&relation.target_faction_id);
            if target_norm.is_empty() || !faction_ids.contains(&target_norm) {
                issues.push(CoherenceIssue::UnknownFaction {
                    context: format!("faction '{}' relation", faction.id),
                    id: relation.target_faction_id.clone(),
                });
            } else if target_norm == self_norm {
                issues.push(CoherenceIssue::SelfBond {
                    id: faction.id.clone(),
                });
            }
        }
    }
    faction_ids
}

fn collect_and_validate_fronts(
    fronts: &[Front],
    faction_ids: &BTreeSet<String>,
    issues: &mut Vec<CoherenceIssue>,
) -> BTreeSet<String> {
    let mut front_ids = BTreeSet::new();
    for front in fronts {
        if front.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "front".to_owned(),
                field: "id",
            });
        } else if !front_ids.insert(normalize_entity_id(&front.id)) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "front",
                id: front.id.clone(),
            });
        }
        if front.name.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("front '{}'", front.id),
                field: "name",
            });
        }
        if front.impending_doom.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("front '{}'", front.id),
                field: "impending_doom",
            });
        }
        let faction_norm = normalize_entity_id(&front.faction_id);
        if faction_norm.is_empty() || !faction_ids.contains(&faction_norm) {
            issues.push(CoherenceIssue::UnknownFaction {
                context: format!("front '{}'", front.id),
                id: front.faction_id.clone(),
            });
        }
        if front.portents.is_empty() {
            issues.push(CoherenceIssue::MissingFrontPortents {
                front_id: front.id.clone(),
            });
        }
        for (index, portent) in front.portents.iter().enumerate() {
            if portent.sign.trim().is_empty() {
                issues.push(CoherenceIssue::EmptyField {
                    context: format!("front '{}' portent #{index}", front.id),
                    field: "sign",
                });
            }
        }
    }
    front_ids
}

fn validate_clocks(
    clocks: &[NarrativeClock],
    front_ids: &BTreeSet<String>,
    issues: &mut Vec<CoherenceIssue>,
) {
    let mut seen_clocks = BTreeSet::new();
    for clock in clocks {
        if clock.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "clock".to_owned(),
                field: "id",
            });
        } else if !seen_clocks.insert(normalize_entity_id(&clock.id)) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "clock",
                id: clock.id.clone(),
            });
        }
        if clock.name.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("clock '{}'", clock.id),
                field: "name",
            });
        }
        if clock.on_fill_consequence.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("clock '{}'", clock.id),
                field: "on_fill_consequence",
            });
        }
        if !NarrativeClock::is_valid_segment_count(clock.segments) {
            issues.push(CoherenceIssue::InvalidClockSegments {
                clock_id: clock.id.clone(),
                segments: clock.segments,
            });
        }
        if let Some(front_id) = &clock.linked_front_id
            && !front_ids.contains(&normalize_entity_id(front_id))
        {
            issues.push(CoherenceIssue::UnknownFaction {
                context: format!("clock '{}' linked_front_id", clock.id),
                id: front_id.clone(),
            });
        }
    }
}

fn collect_and_validate_cast(
    blueprint: &ForgedWorldBlueprint,
    faction_ids: &BTreeSet<String>,
    issues: &mut Vec<CoherenceIssue>,
) -> (Vec<String>, Vec<String>) {
    let mut seen_cast = BTreeSet::new();
    let mut character_ids = Vec::new();
    let mut place_ids = Vec::new();
    let mut seen_places = BTreeSet::new();

    for place_id in &blueprint.place_ids {
        let trimmed = place_id.trim();
        if !trimmed.is_empty() && seen_places.insert(normalize_entity_id(trimmed)) {
            place_ids.push(trimmed.to_owned());
        }
    }

    for card in &blueprint.cast {
        if card.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "cast".to_owned(),
                field: "id",
            });
            continue;
        }
        if !seen_cast.insert(normalize_entity_id(&card.id)) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "cast",
                id: card.id.clone(),
            });
        }
        if card.display_name.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("cast '{}'", card.id),
                field: "display_name",
            });
        }
        if let Some(faction_id) = &card.faction_id
            && !faction_ids.contains(&normalize_entity_id(faction_id))
        {
            issues.push(CoherenceIssue::UnknownFaction {
                context: format!("cast '{}'", card.id),
                id: faction_id.clone(),
            });
        }
        match card.kind {
            EntityKind::Npc | EntityKind::Hero => character_ids.push(card.id.clone()),
            EntityKind::Place if seen_places.insert(normalize_entity_id(&card.id)) => {
                place_ids.push(card.id.clone());
            }
            _ => {}
        }
    }

    // Preserve deterministic place lookup when callers only put places on cast/encounters.
    if place_ids.is_empty() {
        let mut inferred = BTreeMap::new();
        for card in &blueprint.cast {
            if let Some(loc) = &card.location_id
                && !loc.trim().is_empty()
            {
                inferred
                    .entry(normalize_entity_id(loc))
                    .or_insert_with(|| loc.trim().to_owned());
            }
        }
        place_ids.extend(inferred.into_values());
    }

    (character_ids, place_ids)
}

fn validate_faction_homes(
    factions: &[Faction],
    place_set: &BTreeSet<&str>,
    issues: &mut Vec<CoherenceIssue>,
) {
    if place_set.is_empty() {
        return;
    }
    let place_norms: BTreeSet<String> =
        place_set.iter().map(|id| normalize_entity_id(id)).collect();
    for faction in factions {
        if let Some(home_place_id) = &faction.home_place_id
            && !place_norms.contains(&normalize_entity_id(home_place_id))
        {
            issues.push(CoherenceIssue::UnknownLocation {
                context: format!("faction '{}' home_place_id", faction.id),
                id: home_place_id.clone(),
            });
        }
    }
}

fn validate_secrets(
    secrets: &[ForgedSecret],
    character_set: &BTreeSet<&str>,
    issues: &mut Vec<CoherenceIssue>,
) {
    let char_norms: BTreeSet<String> = character_set
        .iter()
        .map(|id| normalize_entity_id(id))
        .collect();
    let mut seen_secrets = BTreeSet::new();

    for secret in secrets {
        if secret.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "secret".to_owned(),
                field: "id",
            });
        } else if !seen_secrets.insert(normalize_entity_id(&secret.id)) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "secret",
                id: secret.id.clone(),
            });
        }
        if secret.subject_id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("secret '{}'", secret.id),
                field: "subject_id",
            });
        }
        if secret.text.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("secret '{}'", secret.id),
                field: "text",
            });
        }
        if secret.reveal_conditions.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("secret '{}'", secret.id),
                field: "reveal_conditions",
            });
        }
        if secret.known_by.is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("secret '{}'", secret.id),
                field: "known_by",
            });
        }
        for holder in &secret.known_by {
            if !char_norms.contains(&normalize_entity_id(holder)) {
                issues.push(CoherenceIssue::UnknownCharacter {
                    context: format!("secret '{}'", secret.id),
                    id: holder.clone(),
                });
            }
        }
    }
}

fn validate_schedules(
    schedules: &[NpcScheduleSlot],
    character_set: &BTreeSet<&str>,
    place_set: &BTreeSet<&str>,
    issues: &mut Vec<CoherenceIssue>,
) {
    let char_norms: BTreeSet<String> = character_set
        .iter()
        .map(|id| normalize_entity_id(id))
        .collect();
    let place_norms: BTreeSet<String> =
        place_set.iter().map(|id| normalize_entity_id(id)).collect();

    for (index, slot) in schedules.iter().enumerate() {
        if !char_norms.contains(&normalize_entity_id(&slot.npc_id)) {
            issues.push(CoherenceIssue::UnknownCharacter {
                context: format!("schedule #{index}"),
                id: slot.npc_id.clone(),
            });
        }
        if slot.place_id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("schedule #{index}"),
                field: "place_id",
            });
        } else if !place_norms.is_empty()
            && !place_norms.contains(&normalize_entity_id(&slot.place_id))
        {
            issues.push(CoherenceIssue::UnknownLocation {
                context: format!("schedule #{index}"),
                id: slot.place_id.clone(),
            });
        }
    }
}

fn validate_srd_ip_safety(blueprint: &ForgedWorldBlueprint, issues: &mut Vec<CoherenceIssue>) {
    check_text_ip(
        "world_charter.region_name",
        &blueprint.charter.region_name,
        issues,
    );
    check_text_ip("world_charter.tone", &blueprint.charter.tone, issues);
    check_text_ip(
        "world_charter.unmistakable_wonder",
        &blueprint.charter.unmistakable_wonder,
        issues,
    );
    check_text_ip(
        "world_charter.active_tension",
        &blueprint.charter.active_tension,
        issues,
    );
    for text in &blueprint.charter.mundane_consequences {
        check_text_ip("world_charter.mundane_consequences", text, issues);
    }
    for text in &blueprint.charter.cultural_norms {
        check_text_ip("world_charter.cultural_norms", text, issues);
    }
    for text in &blueprint.charter.world_rules {
        check_text_ip("world_charter.world_rules", text, issues);
    }
    for entry in &blueprint.charter.history {
        let context = format!("world_history '{}'", entry.id);
        check_text_ip(&context, &entry.era, issues);
        check_text_ip(&context, &entry.title, issues);
        check_text_ip(&context, &entry.summary, issues);
        for effect in &entry.lingering_effects {
            check_text_ip(&context, effect, issues);
        }
        for hook in &entry.hooks_into_present {
            check_text_ip(&context, hook, issues);
        }
    }
    for faction in &blueprint.factions {
        let context = format!("faction '{}'", faction.id);
        check_text_ip(&context, &faction.name, issues);
        check_text_ip(&context, &faction.desire, issues);
        check_text_ip(&context, &faction.method, issues);
        check_text_ip(&context, &faction.leverage, issues);
        check_text_ip(&context, &faction.aesthetic_tell, issues);
    }
    for front in &blueprint.fronts {
        let context = format!("front '{}'", front.id);
        check_text_ip(&context, &front.name, issues);
        check_text_ip(&context, &front.impending_doom, issues);
        for portent in &front.portents {
            check_text_ip(&context, &portent.sign, issues);
        }
    }
    for clock in &blueprint.clocks {
        let context = format!("clock '{}'", clock.id);
        check_text_ip(&context, &clock.name, issues);
        check_text_ip(&context, &clock.on_fill_consequence, issues);
    }
    for card in &blueprint.cast {
        let context = format!("cast '{}'", card.id);
        check_text_ip(&context, &card.display_name, issues);
        check_text_ip(&context, &card.summary, issues);
        if let Some(look) = &card.look {
            check_text_ip(&context, look, issues);
        }
        if let Some(backstory) = &card.backstory {
            check_text_ip(&context, backstory, issues);
        }
    }
    for secret in &blueprint.secrets {
        let context = format!("secret '{}'", secret.id);
        check_text_ip(&context, &secret.text, issues);
        check_text_ip(&context, &secret.reveal_conditions, issues);
    }
    for bond in &blueprint.bonds {
        check_text_ip("bond", &bond.history, issues);
    }
    for encounter in &blueprint.encounters {
        let context = format!("encounter '{}'", encounter.id);
        check_text_ip(&context, &encounter.setup, issues);
        check_text_ip(&context, &encounter.stakes, issues);
        check_text_ip(&context, &encounter.trigger, issues);
        check_text_ip(&context, &encounter.escalation, issues);
    }
    for surprise in &blueprint.surprises {
        let context = format!("surprise '{}'", surprise.id);
        check_text_ip(&context, &surprise.foreshadowing, issues);
        check_text_ip(&context, &surprise.trigger_condition, issues);
        check_text_ip(&context, &surprise.truth_shift, issues);
    }
    for question in &blueprint.closing_questions {
        check_text_ip("closing_questions", question, issues);
    }
}

fn check_text_ip(context: &str, text: &str, issues: &mut Vec<CoherenceIssue>) {
    if text.trim().is_empty() {
        return;
    }
    let lowered = text.to_ascii_lowercase();
    for &term in PROHIBITED_IP_TERMS {
        if contains_bounded_phrase(&lowered, term) {
            issues.push(CoherenceIssue::ProhibitedIpReference {
                context: context.to_owned(),
                term: term.to_owned(),
            });
        }
    }
}

fn contains_bounded_phrase(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(needle) {
        let idx = start + offset;
        let end = idx + needle.len();
        let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let after_ok = end >= bytes.len()
            || !bytes[end].is_ascii_alphanumeric()
            || (bytes[end] == b's'
                && (end + 1 >= bytes.len() || !bytes[end + 1].is_ascii_alphanumeric()));
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

const fn default_true() -> bool {
    true
}

const fn default_secret_salience() -> u8 {
    4
}
