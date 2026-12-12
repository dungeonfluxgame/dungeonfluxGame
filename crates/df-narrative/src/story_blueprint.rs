//! Narrative Engine v2 story blueprint, backstory web, encounters, foreshadowed surprises,
//! plot-steering state, and pure-Rust coherence validation.
//!
//! All types here are pure data and pure validation functions. They serialize cleanly with
//! backward-compatible defaults so existing stored stories continue to load without migration.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

/// The dramatic genre of a generated story.
///
/// Defaults to [`StoryGenre::Mystery`] for backward compatibility with older stored stories that
/// omit a `genre` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryGenre {
    #[default]
    Mystery,
    Romance,
    Heist,
    Quest,
    Intrigue,
    Survival,
    Comedy,
    Drama,
}

impl StoryGenre {
    /// Every supported story genre, in schema order.
    pub const ALL: [Self; 8] = [
        Self::Mystery,
        Self::Romance,
        Self::Heist,
        Self::Quest,
        Self::Intrigue,
        Self::Survival,
        Self::Comedy,
        Self::Drama,
    ];

    /// The closed schema key of this genre.
    pub fn key(self) -> &'static str {
        match self {
            Self::Mystery => "mystery",
            Self::Romance => "romance",
            Self::Heist => "heist",
            Self::Quest => "quest",
            Self::Intrigue => "intrigue",
            Self::Survival => "survival",
            Self::Comedy => "comedy",
            Self::Drama => "drama",
        }
    }

    /// Parses a genre from its closed schema key.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "mystery" => Some(Self::Mystery),
            "romance" => Some(Self::Romance),
            "heist" => Some(Self::Heist),
            "quest" => Some(Self::Quest),
            "intrigue" => Some(Self::Intrigue),
            "survival" => Some(Self::Survival),
            "comedy" => Some(Self::Comedy),
            "drama" => Some(Self::Drama),
            _ => None,
        }
    }

    /// Default closing questions used when a story does not specify custom `closing_questions`.
    pub fn default_closing_questions(self) -> &'static [&'static str] {
        match self {
            Self::Mystery => &[
                "who was behind the scheme and why",
                "what becomes of the one accused or wronged",
                "what becomes of the one behind it",
                "what becomes of the thing at stake",
            ],
            Self::Romance => &[
                "where the hearts and bonds stand now",
                "what becomes of any rival or obstacle",
                "what promise, match, or parting follows",
            ],
            Self::Heist => &[
                "whether the prize was taken or lost",
                "who got away clean and who paid the price",
                "what mark the job leaves behind",
            ],
            Self::Quest => &[
                "whether the goal of the journey was won",
                "what cost or change the party carries away",
                "what becomes of the people they aided or crossed",
            ],
            Self::Intrigue => &[
                "who holds the upper hand when the dust settles",
                "which secrets broke into the open and which stayed buried",
                "what shifts in the balance of power",
            ],
            Self::Survival => &[
                "who made it through and at what cost",
                "whether the threat was stopped, escaped, or merely held off",
                "what remains standing after",
            ],
            Self::Comedy => &[
                "how the tangle or misunderstanding untangled",
                "who came out looking foolish and who came out ahead",
                "what tale the locals will still be laughing over tomorrow",
            ],
            Self::Drama => &[
                "what choice settled the central tension",
                "how the relationships changed for good",
                "what each person walks away with",
            ],
        }
    }
}

/// Structured personal backstory for a story character.
///
/// Fed into persona generation and guided backfill so NPCs know their own history, tastes,
/// priorities, and sore spots instead of refusing ordinary personal conversation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterBackstory {
    /// Concise personal history before the story begins.
    #[serde(default)]
    pub history: String,
    /// Personal tastes, hobbies, loves, or quirks the character can talk about freely.
    #[serde(default)]
    pub interests: Vec<String>,
    /// Core principles, loyalties, or priorities that drive their choices.
    #[serde(default)]
    pub values: Vec<String>,
    /// Flaws, grudges, vulnerabilities, or topics that needle them.
    #[serde(default)]
    pub sore_spots: Vec<String>,
}

impl CharacterBackstory {
    /// Whether no backstory fields are populated.
    pub fn is_empty(&self) -> bool {
        self.history.trim().is_empty()
            && self.interests.is_empty()
            && self.values.is_empty()
            && self.sore_spots.is_empty()
    }
}

/// A prior relationship connecting two characters in the story's cast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterBond {
    /// Source character id.
    pub from: String,
    /// Target character id.
    pub to: String,
    /// Relationship kind (e.g. `rival`, `old_flame`, `debtor`, `wingman`, `patron`, `sibling`).
    pub kind: String,
    /// Concrete shared history between `from` and `to`.
    pub history: String,
    /// Whether this bond is commonly known in the setting (`true`) or private (`false`).
    #[serde(default)]
    pub public: bool,
}

/// The dramatic category of an encounter in a scene or on a travel stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterKind {
    Social,
    Hazard,
    Rival,
    Ambush,
    Bargain,
    Discovery,
    Complication,
}

impl EncounterKind {
    /// Every supported encounter kind, in schema order.
    pub const ALL: [Self; 7] = [
        Self::Social,
        Self::Hazard,
        Self::Rival,
        Self::Ambush,
        Self::Bargain,
        Self::Discovery,
        Self::Complication,
    ];

    /// The closed schema key of this encounter kind.
    pub fn key(self) -> &'static str {
        match self {
            Self::Social => "social",
            Self::Hazard => "hazard",
            Self::Rival => "rival",
            Self::Ambush => "ambush",
            Self::Bargain => "bargain",
            Self::Discovery => "discovery",
            Self::Complication => "complication",
        }
    }

    /// Parses an encounter kind from its closed schema key.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "social" => Some(Self::Social),
            "hazard" => Some(Self::Hazard),
            "rival" => Some(Self::Rival),
            "ambush" => Some(Self::Ambush),
            "bargain" => Some(Self::Bargain),
            "discovery" => Some(Self::Discovery),
            "complication" => Some(Self::Complication),
            _ => None,
        }
    }
}

/// A structured, playable encounter anchored to a scene or travel stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryEncounter {
    /// Plain id unique among the story's encounters.
    pub id: String,
    /// Scene id or way-stage id where the encounter occurs.
    pub where_id: String,
    /// Category of the encounter.
    pub kind: EncounterKind,
    /// What the party sees or hears as the encounter starts.
    pub setup: String,
    /// What can be won, lost, or risked.
    pub stakes: String,
    /// What brings this encounter on in play.
    pub trigger: String,
    /// What happens if the party ignores or mishandles it.
    pub escalation: String,
    /// Distinct ways the party can address or resolve the encounter.
    #[serde(default)]
    pub resolution_paths: Vec<String>,
    /// Character ids involved in this encounter.
    #[serde(default)]
    pub participants: Vec<String>,
    /// Optional tactical battle preset id in `assets/battle/scripts/encounter.lua` when this
    /// encounter launches a live 3D combat scene via `df-battle-host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battle_preset: Option<String>,
}

/// The dramatic category of a foreshadowed surprise or plot twist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurpriseKind {
    Twist,
    Betrayal,
    HiddenAlly,
    SecretIdentity,
    UnexpectedArrival,
    FalseLead,
    LuckyBreak,
    Reversal,
}

impl SurpriseKind {
    /// Every supported surprise kind, in schema order.
    pub const ALL: [Self; 8] = [
        Self::Twist,
        Self::Betrayal,
        Self::HiddenAlly,
        Self::SecretIdentity,
        Self::UnexpectedArrival,
        Self::FalseLead,
        Self::LuckyBreak,
        Self::Reversal,
    ];

    /// The closed schema key of this surprise kind.
    pub fn key(self) -> &'static str {
        match self {
            Self::Twist => "twist",
            Self::Betrayal => "betrayal",
            Self::HiddenAlly => "hidden_ally",
            Self::SecretIdentity => "secret_identity",
            Self::UnexpectedArrival => "unexpected_arrival",
            Self::FalseLead => "false_lead",
            Self::LuckyBreak => "lucky_break",
            Self::Reversal => "reversal",
        }
    }

    /// Parses a surprise kind from its closed schema key.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "twist" => Some(Self::Twist),
            "betrayal" => Some(Self::Betrayal),
            "hidden_ally" => Some(Self::HiddenAlly),
            "secret_identity" => Some(Self::SecretIdentity),
            "unexpected_arrival" => Some(Self::UnexpectedArrival),
            "false_lead" => Some(Self::FalseLead),
            "lucky_break" => Some(Self::LuckyBreak),
            "reversal" => Some(Self::Reversal),
            _ => None,
        }
    }
}

/// A foreshadowed surprise or twist that must be set up before it pays off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorySurprise {
    /// Plain id unique among the story's surprises.
    pub id: String,
    /// Category of the surprise.
    pub kind: SurpriseKind,
    /// Scene id where the foreshadowing clue or sign is planted.
    pub setup_scene: String,
    /// Subtle sign or detail planted at `setup_scene` so the reveal feels earned.
    pub foreshadowing: String,
    /// Scene id where the surprise may spring (must be at or after `setup_scene`).
    pub reveal_scene: String,
    /// What in play triggers the reveal.
    pub trigger_condition: String,
    /// What the reveal changes about the situation, stakes, or cast.
    pub truth_shift: String,
    /// Character ids affected by or involved in the surprise.
    #[serde(default)]
    pub affected_characters: Vec<String>,
}

/// Mutable runtime plot-steering state persisted with a story during play and cleared on reset.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlotSteeringState {
    /// Encounter ids that have already triggered in play.
    #[serde(default)]
    pub triggered_encounters: Vec<String>,
    /// Encounter ids that have been resolved in play.
    #[serde(default)]
    pub resolved_encounters: Vec<String>,
    /// Surprise ids whose foreshadowing has been planted in play.
    #[serde(default)]
    pub foreshadowed_surprises: Vec<String>,
    /// Surprise ids that have already sprung in play.
    #[serde(default)]
    pub sprung_surprises: Vec<String>,
    /// Narrative tension score (0..=100) used to pace escalations and climaxes.
    #[serde(default)]
    pub tension: u8,
}

impl PlotSteeringState {
    /// Marks `encounter_id` as triggered (idempotent).
    pub fn mark_encounter_triggered(&mut self, encounter_id: &str) {
        if !self
            .triggered_encounters
            .iter()
            .any(|id| id == encounter_id)
        {
            self.triggered_encounters.push(encounter_id.to_owned());
        }
    }

    /// Marks `encounter_id` as resolved (also marks it triggered, idempotent).
    pub fn mark_encounter_resolved(&mut self, encounter_id: &str) {
        self.mark_encounter_triggered(encounter_id);
        if !self.resolved_encounters.iter().any(|id| id == encounter_id) {
            self.resolved_encounters.push(encounter_id.to_owned());
        }
    }

    /// Marks `surprise_id` as foreshadowed (idempotent).
    pub fn mark_surprise_foreshadowed(&mut self, surprise_id: &str) {
        if !self
            .foreshadowed_surprises
            .iter()
            .any(|id| id == surprise_id)
        {
            self.foreshadowed_surprises.push(surprise_id.to_owned());
        }
    }

    /// Marks `surprise_id` as sprung (idempotent).
    pub fn mark_surprise_sprung(&mut self, surprise_id: &str) {
        if !self.sprung_surprises.iter().any(|id| id == surprise_id) {
            self.sprung_surprises.push(surprise_id.to_owned());
        }
    }

    /// Whether `encounter_id` has already triggered.
    pub fn is_encounter_triggered(&self, encounter_id: &str) -> bool {
        self.triggered_encounters
            .iter()
            .any(|id| id == encounter_id)
    }

    /// Whether `encounter_id` has been resolved.
    pub fn is_encounter_resolved(&self, encounter_id: &str) -> bool {
        self.resolved_encounters.iter().any(|id| id == encounter_id)
    }

    /// Whether `surprise_id` has been foreshadowed.
    pub fn is_surprise_foreshadowed(&self, surprise_id: &str) -> bool {
        self.foreshadowed_surprises
            .iter()
            .any(|id| id == surprise_id)
    }

    /// Whether `surprise_id` has already sprung.
    pub fn is_surprise_sprung(&self, surprise_id: &str) -> bool {
        self.sprung_surprises.iter().any(|id| id == surprise_id)
    }

    /// Raises tension by `delta`, saturating at 100.
    pub fn bump_tension(&mut self, delta: u8) {
        self.tension = self.tension.saturating_add(delta).min(100);
    }

    /// Decays tension by `delta`, saturating at 0.
    pub fn decay_tension(&mut self, delta: u8) {
        self.tension = self.tension.saturating_sub(delta);
    }

    /// Clears all play-time steering state.
    pub fn clear(&mut self) {
        self.triggered_encounters.clear();
        self.resolved_encounters.clear();
        self.foreshadowed_surprises.clear();
        self.sprung_surprises.clear();
        self.tension = 0;
    }
}

/// Returns encounters anchored at `location_id` (scene or way-stage) that have not yet triggered.
pub fn pending_encounters_at<'a>(
    encounters: &'a [StoryEncounter],
    steering: &PlotSteeringState,
    location_id: &str,
) -> Vec<&'a StoryEncounter> {
    encounters
        .iter()
        .filter(|encounter| {
            encounter.where_id == location_id && !steering.is_encounter_triggered(&encounter.id)
        })
        .collect()
}

/// Returns surprises whose `setup_scene` is `scene_id` and that have neither been foreshadowed nor
/// sprung yet.
pub fn foreshadow_surprises_at<'a>(
    surprises: &'a [StorySurprise],
    steering: &PlotSteeringState,
    scene_id: &str,
) -> Vec<&'a StorySurprise> {
    surprises
        .iter()
        .filter(|surprise| {
            surprise.setup_scene == scene_id
                && !steering.is_surprise_foreshadowed(&surprise.id)
                && !steering.is_surprise_sprung(&surprise.id)
        })
        .collect()
}

/// Returns surprises whose `reveal_scene` is `scene_id` and that have not yet sprung.
pub fn ready_surprises_at<'a>(
    surprises: &'a [StorySurprise],
    steering: &PlotSteeringState,
    scene_id: &str,
) -> Vec<&'a StorySurprise> {
    surprises
        .iter()
        .filter(|surprise| {
            surprise.reveal_scene == scene_id && !steering.is_surprise_sprung(&surprise.id)
        })
        .collect()
}

/// Evidence ordering entry passed to [`validate_story_coherence`].
#[derive(Debug, Clone, Copy)]
pub struct EvidenceOrderEntry<'a> {
    /// Evidence piece id.
    pub id: &'a str,
    /// First scene id where this piece is exhibited, if any.
    pub first_scene: Option<&'a str>,
    /// Evidence ids required to work this piece out.
    pub needs: &'a [String],
}

/// Borrowed view of a story's structural blueprint for coherence validation.
#[derive(Debug, Clone, Copy)]
pub struct StoryBlueprintView<'a> {
    /// Every character id in the cast.
    pub character_ids: &'a [&'a str],
    /// Scene ids in narrative order.
    pub scene_ids: &'a [&'a str],
    /// Travel stage ids across all ways.
    pub way_stage_ids: &'a [&'a str],
    /// Evidence ordering entries for cycle and scene-order checks.
    pub evidence: &'a [EvidenceOrderEntry<'a>],
    /// Cast relationship bonds.
    pub bonds: &'a [CharacterBond],
    /// Scene and travel encounters.
    pub encounters: &'a [StoryEncounter],
    /// Foreshadowed surprises.
    pub surprises: &'a [StorySurprise],
}

/// A structural coherence violation found in a story blueprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoherenceIssue {
    DuplicateId {
        kind: &'static str,
        id: String,
    },
    UnknownCharacter {
        context: String,
        id: String,
    },
    SelfBond {
        id: String,
    },
    EmptyField {
        context: String,
        field: &'static str,
    },
    UnknownLocation {
        context: String,
        id: String,
    },
    MissingResolutionPaths {
        encounter_id: String,
    },
    SurpriseRevealBeforeSetup {
        surprise_id: String,
        setup_scene: String,
        reveal_scene: String,
    },
    CyclicEvidence {
        evidence_id: String,
    },
    EvidenceNeedsLaterScene {
        evidence_id: String,
        needed_id: String,
    },
    UnknownFaction {
        context: String,
        id: String,
    },
    InvalidClockSegments {
        clock_id: String,
        segments: u8,
    },
    MissingFrontPortents {
        front_id: String,
    },
    ProhibitedIpReference {
        context: String,
        term: String,
    },
}

impl fmt::Display for CoherenceIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateId { kind, id } => write!(f, "duplicate {kind} id '{id}'"),
            Self::UnknownCharacter { context, id } => {
                write!(f, "{context} names unknown character '{id}'")
            }
            Self::SelfBond { id } => write!(f, "bond connects character '{id}' to themselves"),
            Self::EmptyField { context, field } => {
                write!(f, "{context} has an empty '{field}'")
            }
            Self::UnknownLocation { context, id } => {
                write!(f, "{context} names unknown scene or way stage '{id}'")
            }
            Self::MissingResolutionPaths { encounter_id } => {
                write!(
                    f,
                    "encounter '{encounter_id}' must offer at least one resolution path"
                )
            }
            Self::SurpriseRevealBeforeSetup {
                surprise_id,
                setup_scene,
                reveal_scene,
            } => write!(
                f,
                "surprise '{surprise_id}' reveals at '{reveal_scene}' \
                 before setup at '{setup_scene}'"
            ),
            Self::CyclicEvidence { evidence_id } => {
                write!(
                    f,
                    "evidence '{evidence_id}' has a cyclic 'needs' dependency"
                )
            }
            Self::EvidenceNeedsLaterScene {
                evidence_id,
                needed_id,
            } => write!(
                f,
                "evidence '{evidence_id}' requires '{needed_id}', \
                 which only appears in a later scene"
            ),
            Self::UnknownFaction { context, id } => {
                write!(f, "{context} names unknown faction '{id}'")
            }
            Self::InvalidClockSegments { clock_id, segments } => {
                write!(
                    f,
                    "clock '{clock_id}' has invalid segments {segments}; expected 4, 6, or 8"
                )
            }
            Self::MissingFrontPortents { front_id } => {
                write!(
                    f,
                    "front '{front_id}' must define at least one grim portent"
                )
            }
            Self::ProhibitedIpReference { context, term } => {
                write!(
                    f,
                    "{context} references prohibited non-SRD product identity '{term}'"
                )
            }
        }
    }
}

impl std::error::Error for CoherenceIssue {}

/// Validates structural coherence across a story's cast bonds, encounters, foreshadowed surprises,
/// and evidence dependency graph.
///
/// Returns `Ok(())` when every invariant holds, or `Err(issues)` with all detected violations.
pub fn validate_story_coherence(view: &StoryBlueprintView<'_>) -> Result<(), Vec<CoherenceIssue>> {
    let mut issues = Vec::new();
    let characters: BTreeSet<&str> = view.character_ids.iter().copied().collect();
    let scene_index: BTreeMap<&str, usize> = view
        .scene_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (*id, index))
        .collect();
    let way_stages: BTreeSet<&str> = view.way_stage_ids.iter().copied().collect();

    validate_bonds(view.bonds, &characters, &mut issues);
    validate_encounters(
        view.encounters,
        &characters,
        &scene_index,
        &way_stages,
        &mut issues,
    );
    validate_surprises(view.surprises, &characters, &scene_index, &mut issues);
    validate_evidence_graph(view.evidence, &scene_index, &mut issues);

    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}

fn validate_bonds(
    bonds: &[CharacterBond],
    characters: &BTreeSet<&str>,
    issues: &mut Vec<CoherenceIssue>,
) {
    for (index, bond) in bonds.iter().enumerate() {
        if bond.from == bond.to {
            issues.push(CoherenceIssue::SelfBond {
                id: bond.from.clone(),
            });
        }
        if !characters.contains(bond.from.as_str()) {
            issues.push(CoherenceIssue::UnknownCharacter {
                context: format!("bond #{index}"),
                id: bond.from.clone(),
            });
        }
        if !characters.contains(bond.to.as_str()) {
            issues.push(CoherenceIssue::UnknownCharacter {
                context: format!("bond #{index}"),
                id: bond.to.clone(),
            });
        }
        if bond.kind.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("bond #{index}"),
                field: "kind",
            });
        }
        if bond.history.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: format!("bond #{index}"),
                field: "history",
            });
        }
    }
}

fn validate_encounters(
    encounters: &[StoryEncounter],
    characters: &BTreeSet<&str>,
    scene_index: &BTreeMap<&str, usize>,
    way_stages: &BTreeSet<&str>,
    issues: &mut Vec<CoherenceIssue>,
) {
    let mut seen_ids = BTreeSet::new();
    for encounter in encounters {
        if encounter.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "encounter".to_owned(),
                field: "id",
            });
        } else if !seen_ids.insert(encounter.id.as_str()) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "encounter",
                id: encounter.id.clone(),
            });
        }
        let where_id = encounter.where_id.as_str();
        if !scene_index.contains_key(where_id) && !way_stages.contains(where_id) {
            issues.push(CoherenceIssue::UnknownLocation {
                context: format!("encounter '{}'", encounter.id),
                id: encounter.where_id.clone(),
            });
        }
        for (field, value) in [
            ("setup", encounter.setup.as_str()),
            ("stakes", encounter.stakes.as_str()),
            ("trigger", encounter.trigger.as_str()),
            ("escalation", encounter.escalation.as_str()),
        ] {
            if value.trim().is_empty() {
                issues.push(CoherenceIssue::EmptyField {
                    context: format!("encounter '{}'", encounter.id),
                    field,
                });
            }
        }
        if encounter
            .resolution_paths
            .iter()
            .all(|path| path.trim().is_empty())
        {
            issues.push(CoherenceIssue::MissingResolutionPaths {
                encounter_id: encounter.id.clone(),
            });
        }
        for participant in &encounter.participants {
            if !characters.contains(participant.as_str()) {
                issues.push(CoherenceIssue::UnknownCharacter {
                    context: format!("encounter '{}'", encounter.id),
                    id: participant.clone(),
                });
            }
        }
    }
}

fn validate_surprises(
    surprises: &[StorySurprise],
    characters: &BTreeSet<&str>,
    scene_index: &BTreeMap<&str, usize>,
    issues: &mut Vec<CoherenceIssue>,
) {
    let mut seen_ids = BTreeSet::new();
    for surprise in surprises {
        if surprise.id.trim().is_empty() {
            issues.push(CoherenceIssue::EmptyField {
                context: "surprise".to_owned(),
                field: "id",
            });
        } else if !seen_ids.insert(surprise.id.as_str()) {
            issues.push(CoherenceIssue::DuplicateId {
                kind: "surprise",
                id: surprise.id.clone(),
            });
        }
        let setup_at = scene_index.get(surprise.setup_scene.as_str()).copied();
        let reveal_at = scene_index.get(surprise.reveal_scene.as_str()).copied();
        if setup_at.is_none() {
            issues.push(CoherenceIssue::UnknownLocation {
                context: format!("surprise '{}' setup_scene", surprise.id),
                id: surprise.setup_scene.clone(),
            });
        }
        if reveal_at.is_none() {
            issues.push(CoherenceIssue::UnknownLocation {
                context: format!("surprise '{}' reveal_scene", surprise.id),
                id: surprise.reveal_scene.clone(),
            });
        }
        if let (Some(setup), Some(reveal)) = (setup_at, reveal_at)
            && reveal < setup
        {
            issues.push(CoherenceIssue::SurpriseRevealBeforeSetup {
                surprise_id: surprise.id.clone(),
                setup_scene: surprise.setup_scene.clone(),
                reveal_scene: surprise.reveal_scene.clone(),
            });
        }
        for (field, value) in [
            ("foreshadowing", surprise.foreshadowing.as_str()),
            ("trigger_condition", surprise.trigger_condition.as_str()),
            ("truth_shift", surprise.truth_shift.as_str()),
        ] {
            if value.trim().is_empty() {
                issues.push(CoherenceIssue::EmptyField {
                    context: format!("surprise '{}'", surprise.id),
                    field,
                });
            }
        }
        for character in &surprise.affected_characters {
            if !characters.contains(character.as_str()) {
                issues.push(CoherenceIssue::UnknownCharacter {
                    context: format!("surprise '{}'", surprise.id),
                    id: character.clone(),
                });
            }
        }
    }
}

fn validate_evidence_graph(
    evidence: &[EvidenceOrderEntry<'_>],
    scene_index: &BTreeMap<&str, usize>,
    issues: &mut Vec<CoherenceIssue>,
) {
    if evidence.is_empty() {
        return;
    }
    let by_id: BTreeMap<&str, usize> = evidence
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.id, index))
        .collect();

    // Detect cycles via 3-color DFS (0 = unvisited, 1 = visiting, 2 = done).
    let mut state = vec![0u8; evidence.len()];
    for entry in evidence {
        if let Some(&canonical) = by_id.get(entry.id)
            && state[canonical] == 0
        {
            dfs_evidence(canonical, evidence, &by_id, &mut state, issues);
        }
    }

    // Verify scene ordering: if piece A is first exhibited at scene S_a and needs piece B
    // whose first scene is S_b, B must not only appear strictly after A's scene.
    for entry in evidence {
        let Some(entry_scene) = entry
            .first_scene
            .and_then(|scene| scene_index.get(scene).copied())
        else {
            continue;
        };
        for needed_id in entry.needs {
            let Some(&needed_index) = by_id.get(needed_id.as_str()) else {
                continue;
            };
            let Some(needed_scene) = evidence[needed_index]
                .first_scene
                .and_then(|scene| scene_index.get(scene).copied())
            else {
                continue;
            };
            if needed_scene > entry_scene {
                issues.push(CoherenceIssue::EvidenceNeedsLaterScene {
                    evidence_id: entry.id.to_owned(),
                    needed_id: needed_id.clone(),
                });
            }
        }
    }
}

fn dfs_evidence(
    index: usize,
    evidence: &[EvidenceOrderEntry<'_>],
    by_id: &BTreeMap<&str, usize>,
    state: &mut [u8],
    issues: &mut Vec<CoherenceIssue>,
) {
    state[index] = 1;
    let entry = &evidence[index];
    for needed in entry.needs {
        let Some(&needed_index) = by_id.get(needed.as_str()) else {
            continue;
        };
        match state[needed_index] {
            1 => issues.push(CoherenceIssue::CyclicEvidence {
                evidence_id: entry.id.to_owned(),
            }),
            0 => dfs_evidence(needed_index, evidence, by_id, state, issues),
            _ => {}
        }
    }
    state[index] = 2;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_encounter(id: &str, where_id: &str) -> StoryEncounter {
        StoryEncounter {
            id: id.to_owned(),
            where_id: where_id.to_owned(),
            kind: EncounterKind::Social,
            setup: "A rival toast interrupts the lantern dance.".to_owned(),
            stakes: "Winning the hostess's attention without losing face.".to_owned(),
            trigger: "The party approaches the cider trestle.".to_owned(),
            escalation: "The rival turns the crowd against the suitor.".to_owned(),
            resolution_paths: vec![
                "Out-wit the rival with a sharper toast.".to_owned(),
                "Have the wingman distract the rival's entourage.".to_owned(),
            ],
            participants: vec!["rival_lord".to_owned(), "hostess".to_owned()],
            battle_preset: None,
        }
    }

    fn sample_surprise(setup: &str, reveal: &str) -> StorySurprise {
        StorySurprise {
            id: "secret_betrothal".to_owned(),
            kind: SurpriseKind::Twist,
            setup_scene: setup.to_owned(),
            foreshadowing:
                "A silver ribbon tied to the hostess's wrist matches the merchant's seal."
                    .to_owned(),
            reveal_scene: reveal.to_owned(),
            trigger_condition: "The suitor wins the fairground wager or presses the merchant."
                .to_owned(),
            truth_shift: "The hostess is testing suitors to break an unwanted family match."
                .to_owned(),
            affected_characters: vec!["hostess".to_owned(), "rival_lord".to_owned()],
        }
    }

    #[test]
    fn valid_romance_blueprint_passes_coherence() {
        let bonds = vec![CharacterBond {
            from: "rival_lord".to_owned(),
            to: "hostess".to_owned(),
            kind: "unwanted_suitor".to_owned(),
            history: "Their families agreed to a match last winter without asking her.".to_owned(),
            public: false,
        }];
        let encounters = vec![sample_encounter("toast_duel", "fairground")];
        let surprises = vec![sample_surprise("tavern", "fairground")];
        let view = StoryBlueprintView {
            character_ids: &["hostess", "rival_lord", "wingman"],
            scene_ids: &["tavern", "fairground", "garden"],
            way_stage_ids: &["lantern_lane"],
            evidence: &[],
            bonds: &bonds,
            encounters: &encounters,
            surprises: &surprises,
        };
        assert_eq!(validate_story_coherence(&view), Ok(()));
    }

    #[test]
    fn rejects_surprise_revealed_before_setup() {
        let surprises = vec![sample_surprise("garden", "tavern")];
        let view = StoryBlueprintView {
            character_ids: &["hostess", "rival_lord"],
            scene_ids: &["tavern", "fairground", "garden"],
            way_stage_ids: &[],
            evidence: &[],
            bonds: &[],
            encounters: &[],
            surprises: &surprises,
        };
        let issues = validate_story_coherence(&view).unwrap_err();
        assert!(issues.iter().any(|issue| matches!(
            issue,
            CoherenceIssue::SurpriseRevealBeforeSetup { surprise_id, .. }
                if surprise_id == "secret_betrothal"
        )));
    }

    #[test]
    fn rejects_self_bond_and_unknown_character() {
        let bonds = vec![
            CharacterBond {
                from: "hostess".to_owned(),
                to: "hostess".to_owned(),
                kind: "self".to_owned(),
                history: "Invalid self bond.".to_owned(),
                public: true,
            },
            CharacterBond {
                from: "hostess".to_owned(),
                to: "ghost".to_owned(),
                kind: "rival".to_owned(),
                history: "Unknown target.".to_owned(),
                public: true,
            },
        ];
        let view = StoryBlueprintView {
            character_ids: &["hostess"],
            scene_ids: &["tavern"],
            way_stage_ids: &[],
            evidence: &[],
            bonds: &bonds,
            encounters: &[],
            surprises: &[],
        };
        let issues = validate_story_coherence(&view).unwrap_err();
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, CoherenceIssue::SelfBond { id } if id == "hostess"))
        );
        assert!(issues.iter().any(|issue| matches!(
            issue,
            CoherenceIssue::UnknownCharacter { id, .. } if id == "ghost"
        )));
    }

    #[test]
    fn rejects_cyclic_evidence_and_future_scene_dependency() {
        let needs_b = vec!["clue_b".to_owned()];
        let needs_a = vec!["clue_a".to_owned()];
        let evidence = vec![
            EvidenceOrderEntry {
                id: "clue_a",
                first_scene: Some("tavern"),
                needs: &needs_b,
            },
            EvidenceOrderEntry {
                id: "clue_b",
                first_scene: Some("garden"),
                needs: &needs_a,
            },
        ];
        let view = StoryBlueprintView {
            character_ids: &["hostess"],
            scene_ids: &["tavern", "garden"],
            way_stage_ids: &[],
            evidence: &evidence,
            bonds: &[],
            encounters: &[],
            surprises: &[],
        };
        let issues = validate_story_coherence(&view).unwrap_err();
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, CoherenceIssue::CyclicEvidence { .. }))
        );
        assert!(issues.iter().any(|issue| matches!(
            issue,
            CoherenceIssue::EvidenceNeedsLaterScene {
                evidence_id,
                needed_id
            } if evidence_id == "clue_a" && needed_id == "clue_b"
        )));
    }

    #[test]
    fn steering_state_tracks_encounters_surprises_and_tension() {
        let mut steering = PlotSteeringState::default();
        let encounters = vec![sample_encounter("toast_duel", "fairground")];
        let surprises = vec![sample_surprise("tavern", "fairground")];

        assert_eq!(
            pending_encounters_at(&encounters, &steering, "fairground").len(),
            1
        );
        assert_eq!(
            foreshadow_surprises_at(&surprises, &steering, "tavern").len(),
            1
        );
        assert_eq!(
            ready_surprises_at(&surprises, &steering, "fairground").len(),
            1
        );

        steering.mark_encounter_triggered("toast_duel");
        steering.mark_surprise_foreshadowed("secret_betrothal");
        steering.bump_tension(35);

        assert!(pending_encounters_at(&encounters, &steering, "fairground").is_empty());
        assert!(foreshadow_surprises_at(&surprises, &steering, "tavern").is_empty());
        assert_eq!(
            ready_surprises_at(&surprises, &steering, "fairground").len(),
            1
        );
        assert_eq!(steering.tension, 35);

        steering.mark_surprise_sprung("secret_betrothal");
        assert!(ready_surprises_at(&surprises, &steering, "fairground").is_empty());

        steering.clear();
        assert_eq!(steering, PlotSteeringState::default());
    }
}
