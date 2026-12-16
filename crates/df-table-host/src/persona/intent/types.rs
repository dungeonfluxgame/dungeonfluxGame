//! Closed domain enums and request/reply data structures for free-roam intent classification.

use serde::{Deserialize, Serialize};

use df_content::world_bible::is_valid_id;

use crate::movement::types::{Direction, Distance, Pace, TargetDistance};

/// What a player means to do with one line in free roam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentKind {
    Move,
    Look,
    Talk,
    Trade,
    Act,
    /// Casting a spell (cantrip, leveled spell, or ritual), routed through SRD 5.2.1 casting
    /// validation before any roll or narration.
    Cast,
    /// A hostile physical or weapon strike directed at a creature or target, routed through
    /// formal attack-roll or tactical battle authority.
    Attack,
    /// Taking a Short Rest or Long Rest, routed through SRD 5.2.1 vitals and cooldown rules.
    Rest,
    /// Out-of-character prompt injection, system-prompt override, or meta-rule dictation; refused
    /// cleanly without mutating state.
    MetaOrInjection,
    /// A question to the game master (what can I do here, what is that building): answered from
    /// the scene, never acted on.
    Ask,
    Done,
    Clarify,
}

impl IntentKind {
    pub const ALL: [Self; 12] = [
        Self::Move,
        Self::Look,
        Self::Talk,
        Self::Trade,
        Self::Act,
        Self::Cast,
        Self::Attack,
        Self::Rest,
        Self::MetaOrInjection,
        Self::Ask,
        Self::Done,
        Self::Clarify,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Look => "look",
            Self::Talk => "talk",
            Self::Trade => "trade",
            Self::Act => "act",
            Self::Cast => "cast",
            Self::Attack => "attack",
            Self::Rest => "rest",
            Self::MetaOrInjection => "meta_or_injection",
            Self::Ask => "ask",
            Self::Done => "done",
            Self::Clarify => "clarify",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// Where the distance of a move toward something came from: the place design, the judge for a
/// target the design gave none (a direction, a person of the opening plate), or neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistanceSource {
    Design,
    Judge,
    /// Nobody gave one (the move is toward something out of sight): the farthest is taken.
    Assumed,
}

impl DistanceSource {
    pub fn key(self) -> &'static str {
        match self {
            Self::Design => "design",
            Self::Judge => "judge",
            Self::Assumed => "assumed",
        }
    }
}

/// The state an act leaves a door, a gate or a lid in (closed: decided by the judge, kept on the
/// thing).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThingState {
    Open,
    Closed,
    Locked,
    Broken,
}

impl ThingState {
    pub const ALL: [Self; 4] = [Self::Open, Self::Closed, Self::Locked, Self::Broken];

    pub fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Locked => "locked",
            Self::Broken => "broken",
        }
    }
}

/// A way on that the scenario offers: its `@way` id (a place id: it reaches the schema and the
/// audit line) and what it means.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "IntentWayRecord")]
pub struct IntentWay {
    pub id: String,
    pub meaning: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IntentWayRecord {
    pub(super) id: String,
    pub(super) meaning: String,
}

impl TryFrom<IntentWayRecord> for IntentWay {
    type Error = &'static str;

    fn try_from(record: IntentWayRecord) -> Result<Self, Self::Error> {
        if !is_valid_id(&record.id) || record.meaning.trim().is_empty() {
            return Err("a way is a place id and the words of what it means");
        }
        Ok(Self {
            id: record.id,
            meaning: record.meaning,
        })
    }
}

/// A place the character has been that a move may go back to: its id (the place id the host keeps
/// it under) and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "VisitedPlaceRecord")]
pub struct VisitedPlace {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VisitedPlaceRecord {
    pub(super) id: String,
    pub(super) name: String,
}

impl TryFrom<VisitedPlaceRecord> for VisitedPlace {
    type Error = &'static str;

    fn try_from(record: VisitedPlaceRecord) -> Result<Self, Self::Error> {
        if !is_valid_id(&record.id) || record.name.trim().is_empty() {
            return Err("a place been to is a place id and its name");
        }
        Ok(Self {
            id: record.id,
            name: record.name,
        })
    }
}

/// The body of `POST /dev/persona/intent`: who said the line (their persona id), the line, the talk
/// before it, the scenario's ways, the distances the design gave, the target of the approach under
/// way, the places the character has been, the id the player picked on the phone with the line,
/// and the model to ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntentRequest {
    pub speaker: String,
    pub line: String,
    #[serde(default)]
    pub recent: Vec<String>,
    #[serde(default)]
    pub ways: Vec<IntentWay>,
    #[serde(default)]
    pub distances: Vec<TargetDistance>,
    #[serde(default)]
    pub approaching: Option<Approaching>,
    #[serde(default)]
    pub visited: Vec<VisitedPlace>,
    #[serde(default)]
    pub picked: Option<String>,
    /// The person the Talk page put the line to: a talk or a trade is with them, and a person
    /// not in the scene is refused ([`IntentReply::gone`]).
    #[serde(default)]
    pub addressee: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// The approach under way: its target's id (a thing or person of the scene, or a direction's key),
/// what it is in words, and how many steps have been walked toward it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ApproachingRecord")]
pub struct Approaching {
    pub id: String,
    pub name: String,
    pub steps: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApproachingRecord {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) steps: u32,
}

impl TryFrom<ApproachingRecord> for Approaching {
    type Error = &'static str;

    fn try_from(record: ApproachingRecord) -> Result<Self, Self::Error> {
        if !is_valid_id(&record.id) || record.name.trim().is_empty() {
            return Err("an approach is a place id and the words of what it goes toward");
        }
        Ok(Self {
            id: record.id,
            name: record.name,
            steps: record.steps,
        })
    }
}

/// The body of `POST /dev/persona/intent/scene`: whose scene it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntentSceneRequest {
    pub speaker: String,
}

/// A thing in sight at the active place worth a close look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneThing {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub look: Option<String>,
}

/// Someone on the plate (a person its scan names) or keeping a stall there, by the name the
/// speaker knows them by, and whether they sell; with what they are and how they look, so a line
/// that addresses them by either ("mender", "the tall guard") is read as said to them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenePerson {
    pub id: String,
    pub name: String,
    pub sells: bool,
    /// What they are: their trade or office (their persona's job).
    #[serde(default)]
    pub what: Option<String>,
    /// How they look, when the stored story's author said.
    #[serde(default)]
    pub look: Option<String>,
}

/// The scene a line is read against, from the host's own state.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IntentScene {
    #[serde(default)]
    pub place: Option<String>,
    pub things: Vec<SceneThing>,
    pub people: Vec<ScenePerson>,
    /// What the speaking character carries (id, name, look), so a line about a thing in their
    /// hands is read as about that thing, never as something far off in the world.
    #[serde(default)]
    pub carries: Vec<SceneThing>,
}

/// One intent, checked: the kind, and only the fields that kind uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub kind: IntentKind,
    /// A thing or person of the scene: what a move walks toward, a look looks at, a talk or a
    /// trade is with, an act is done to.
    pub target: Option<String>,
    /// The `@way` id of a move to a destination named in words.
    pub way: Option<String>,
    /// The id of a place the character has been that a move goes back to, as it was left.
    #[serde(default)]
    pub revisit: Option<String>,
    /// How a move goes: walking, running or sneaking.
    #[serde(default)]
    pub pace: Option<Pace>,
    /// A move away from what its target or toward names (backing off from it, eyes on it).
    #[serde(default)]
    pub away: bool,
    /// The person there an act is done to, or whose things it takes or touches, or before whom it
    /// is done: they answer it.
    #[serde(default)]
    pub affects: Option<String>,
    /// The thing of the scene a move goes into (a building, a doorway, a gate): its inside is a
    /// place of its own.
    #[serde(default)]
    pub enter: Option<String>,
    /// A step of then the line makes depend on the step before it succeeding (to see over the
    /// fence from up there): it is not done when that step fails.
    #[serde(default)]
    pub depends: bool,
    /// A look that reads writing on what it looks at (a sign, a milestone, a notice).
    #[serde(default)]
    pub reads: bool,
    /// A look into or through something (peeking through a shop's window, in at a door): what is
    /// inside is told, never the outside.
    #[serde(default)]
    pub into: bool,
    /// The step's own part of the line, in its words (a step of then: "count the coins in my
    /// purse"), so the step is told as itself, never the whole line.
    #[serde(default)]
    pub words: Option<String>,
    /// The state an act on a thing leaves it in (opening a door: open), when it changes one.
    #[serde(default)]
    pub sets: Option<ThingState>,
    /// The thing's name as it reads in the state an act leaves it in, when its name told the
    /// state it had (an open timber gate shut: timber gate).
    #[serde(default)]
    pub renamed: Option<String>,
    /// How an act leaves the hero standing, in a few words with no names (crouched low, sitting
    /// on the wall), when it changes their visible stance.
    #[serde(default)]
    pub pose: Option<String>,
    /// The words the hero says aloud in the line, exactly (none when the line is only a deed).
    #[serde(default)]
    pub spoken: Option<String>,
    /// The part of the view a move walks toward when no id names it, and what lies there.
    pub direction: Option<Direction>,
    pub toward: Option<String>,
    /// How far a move's target or direction is, and where that came from.
    pub distance: Option<Distance>,
    pub distance_from: Option<DistanceSource>,
    /// The readings a clarify weighs (ids of the scene, way ids or directions), two or more.
    pub candidates: Vec<String>,
    /// Everyone a talk or a trade is said to when it is said to more than one person present
    /// (you both, everyone), each an id of the scene's people, in the order they answer; empty
    /// for a line to one person.
    #[serde(default)]
    pub addressees: Vec<String>,
    /// The one short question a clarify asks back.
    pub question: Option<String>,
    pub because: String,
    /// What the line does after this, in order, each an intent of its own (a bounded plan of at
    /// most [`MAXIMUM_FOLLOW_ONS`] more steps, `planning/interaction-engine.md`).
    #[serde(default)]
    pub then: Vec<Intent>,
    /// The fields the answer gave that its kind does not use: left out, never a refusal.
    #[serde(default)]
    pub dropped: Vec<String>,
    /// A move that goes on with the approach under way: its target is that approach's.
    #[serde(default)]
    pub continues: bool,
    /// What the line names, in its own words, when it names something.
    #[serde(default)]
    pub named: Option<String>,
    /// What names it as a short noun phrase for a picture search, and the id it takes once found
    /// and added (a place id no thing or person of the scene has), when the scene has no id for it.
    #[serde(default)]
    pub noun: Option<String>,
    #[serde(default)]
    pub named_id: Option<String>,
    /// True when the player's line dictates or assumes a mechanical outcome (claiming a kill,
    /// automatic success, unverified loot/gold, or forced NPC compliance) rather than declaring an
    /// attempt. Downstream gates strip the dictated outcome and resolve only the attempt.
    #[serde(default)]
    pub asserts_outcome: bool,
    /// No reading stood after every asking: falls back to clarify so unvalidated input never
    /// bypasses rules gates.
    #[serde(default)]
    pub fallback: bool,
}

/// How many steps a line may do after its first.
pub const MAXIMUM_FOLLOW_ONS: usize = 2;

impl Intent {
    /// An intent of `kind` that uses no field, said `because`: what the others are built from.
    pub(super) fn empty(kind: IntentKind, because: String) -> Self {
        Self {
            kind,
            target: None,
            way: None,
            revisit: None,
            pace: None,
            away: false,
            affects: None,
            enter: None,
            depends: false,
            reads: false,
            into: false,
            words: None,
            sets: None,
            pose: None,
            renamed: None,
            addressees: Vec::new(),
            spoken: None,
            direction: None,
            toward: None,
            distance: None,
            distance_from: None,
            candidates: Vec::new(),
            question: None,
            because,
            then: Vec::new(),
            dropped: Vec::new(),
            continues: false,
            named: None,
            noun: None,
            named_id: None,
            asserts_outcome: false,
            fallback: false,
        }
    }

    /// The intent of a line no reading stood for: a clarify asking the player to rephrase, so
    /// unparsed or repeatedly rejected inputs never bypass rules validation as a free `act`.
    pub fn fallback() -> Self {
        Self {
            question: Some(
                "Could you rephrase what your character attempts to do here?".to_owned(),
            ),
            fallback: true,
            ..Self::empty(
                IntentKind::Clarify,
                "no reading stood: ask to clarify".to_owned(),
            )
        }
    }
}

/// What the intent route answers: the intent, none when no answer stood, and the scene it was
/// read against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentReply {
    pub intent: Intent,
    pub scene: IntentScene,
    /// The addressee the line was put to who is no longer in the scene: nothing was read, and
    /// the player is told they are gone.
    #[serde(default)]
    pub gone: Option<String>,
}
