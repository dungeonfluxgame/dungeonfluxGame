//! What `df-battle` sends the battle hand and what the hand sends back. The host writes every word
//! and works out every square; the page shows them and answers with an [`OptionId`].
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The battle hand's routes on `df-battle`.
pub mod path {
    /// GET: the phone page (`hand.html` from the package directory). `?level=<id>` picks the
    /// battle (else the first level), `?hero=<id>` the hero (else the page lists them).
    pub const PAGE: &str = "/hand";
    /// GET `?hero=<id>`: a [`super::HandView`] of a level's battle. The first request for a level
    /// starts its battle.
    pub const VIEW: &str = "/battle/hand/{level}";
    /// POST a [`super::HeroRequest`]: the phone plays this hero from now on. Answers a
    /// [`super::HandReply`].
    pub const CLAIM: &str = "/battle/hand/{level}/claim";
    /// POST a [`super::HeroRequest`]: the hero goes back to the battle's own tactics.
    pub const RELEASE: &str = "/battle/hand/{level}/release";
    /// POST an [`super::ActRequest`]: plays one option the hero is offered.
    pub const ACT: &str = "/battle/hand/{level}/act";
}

/// `route` (one of the [`path`] routes with `{level}`) for `level`.
pub fn level_address(route: &str, level: &str) -> String {
    route.replace("{level}", level)
}

/// The view address of `level`, for `hero` when one is chosen.
pub fn view_address(level: &str, hero: Option<&str>) -> String {
    let address = level_address(path::VIEW, level);
    match hero {
        Some(hero) => format!("{address}?hero={hero}"),
        None => address,
    }
}

/// A battle as one phone sees it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct HandView {
    pub level: String,
    pub phase: HandPhase,
    /// The winning side once the battle has ended (`heroes`, `enemies` or `draw`).
    pub winner: Option<String>,
    pub round: u32,
    /// Whose turn it is.
    pub turn: Option<TurnView>,
    /// The heroes a phone may play.
    pub heroes: Vec<HeroEntry>,
    /// The hero the page asked about.
    pub sheet: Option<HeroSheet>,
    /// The newest lines of the battle, oldest first.
    pub feed: Vec<FeedEntry>,
    /// The battle shows an earlier point of its recording; choices wait until it is live again.
    pub reviewing: bool,
}

/// Where a battle is.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum HandPhase {
    Starting,
    Running,
    Ended,
}

/// Which side a combatant fights for.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum HandSide {
    Heroes,
    Enemies,
}

/// The combatant whose turn it is.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct TurnView {
    pub id: String,
    pub name: String,
    pub side: HandSide,
}

/// A hero in the battle.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct HeroEntry {
    pub id: String,
    pub name: String,
    /// Its class and level in words ("Fighter 3").
    pub summary: String,
    /// A phone plays it.
    pub controlled: bool,
    pub hit_points: i64,
    pub maximum: i64,
}

/// One line of the battle.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct FeedEntry {
    pub seq: u64,
    pub text: String,
}

/// One hero as its player needs it now.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct HeroSheet {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub controlled: bool,
    pub hit_points: i64,
    pub maximum: i64,
    pub temporary: i64,
    pub armor_class: Option<i64>,
    pub speed_ft: Option<i64>,
    /// What is left of this turn's Action, Bonus Action, Reaction and movement.
    pub economy: Economy,
    /// Its conditions in words ("Prone", "Frightened").
    pub conditions: Vec<String>,
    /// The spell it concentrates on, in words.
    pub concentration: Option<String>,
    /// Death saving throws while it is dying.
    pub death_saves: Option<DeathSaves>,
    /// Spell slots by level, lowest first; levels it never had are left out.
    pub slots: Vec<SlotView>,
    /// Limited uses of its features.
    pub uses: Vec<UseView>,
    /// What it is asked to choose now, when it waits for its player.
    pub offer: Option<Offer>,
}

/// What is left of a turn, as the rules count it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
pub struct Economy {
    pub action: u8,
    pub bonus_action: u8,
    pub reaction: u8,
    pub movement_ft: i64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct DeathSaves {
    pub successes: u8,
    pub failures: u8,
}

/// The slots of one spell level.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct SlotView {
    pub level: u8,
    pub left: u32,
    pub maximum: u32,
}

/// A feature's limited uses.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct UseView {
    pub name: String,
    pub left: u32,
    pub maximum: u32,
}

/// The options a waiting hero may choose, grouped as a player thinks of them.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Offer {
    pub kind: OfferKind,
    /// What happened that asks for an answer ("Goblin 2 leaves your reach").
    pub prompt: Option<String>,
    pub groups: Vec<OptionGroup>,
    /// The squares a move may end on, for the hero's own turn.
    pub map: Option<MoveMap>,
}

/// Why a hero waits.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OfferKind {
    /// Its turn.
    Turn,
    /// Another creature's move or action paused for its Reaction.
    Reaction,
}

/// Options of one kind.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct OptionGroup {
    pub kind: OptionGroupKind,
    pub options: Vec<HandOption>,
}

/// The groups a 2024 player sorts a turn's choices into, in the order the page shows them.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum OptionGroupKind {
    Reaction,
    Attack,
    Cast,
    Action,
    BonusAction,
    Feature,
    Turn,
}

/// One option, in words.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct HandOption {
    pub id: OptionId,
    /// What it does ("Longsword at Goblin 2").
    pub label: String,
    /// The facts that set it apart ("5 ft, advantage").
    pub detail: Option<String>,
}

/// The squares around a hero a move may end on, and who stands there.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct MoveMap {
    /// The top-left square shown, as (col, row).
    pub origin: [u16; 2],
    pub cols: u16,
    pub rows: u16,
    /// Squares shown that nobody can stand on.
    pub blocked: Vec<[u16; 2]>,
    pub steps: Vec<MapStep>,
    pub figures: Vec<MapFigure>,
}

/// A square a move may end on.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct MapStep {
    pub col: u16,
    pub row: u16,
    pub cost_ft: u32,
    pub option: OptionId,
    /// The same move dragging the creatures the hero grapples, when it may.
    pub drag: Option<OptionId>,
}

/// A combatant on the map.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct MapFigure {
    pub id: String,
    pub name: String,
    pub side: HandSide,
    pub col: u16,
    pub row: u16,
    /// How many squares a side of its space covers.
    pub squares: u16,
    /// The hero this phone plays.
    pub is_self: bool,
    /// At 0 hit points.
    pub is_down: bool,
}

/// One offered option: the wait it was offered in and its place in the rules' list (from 1). Sent
/// as `<stamp>:<index>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct OptionId {
    pub stamp: u64,
    pub index: u32,
}

/// Text that is not `<stamp>:<index>`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OptionIdError;

impl fmt::Display for OptionIdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an option id is two whole numbers, stamp:index")
    }
}

impl std::error::Error for OptionIdError {}

impl fmt::Display for OptionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.stamp, self.index)
    }
}

impl FromStr for OptionId {
    type Err = OptionIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (stamp, index) = text.split_once(':').ok_or(OptionIdError)?;
        Ok(Self {
            stamp: stamp.parse().map_err(|_| OptionIdError)?,
            index: index.parse().map_err(|_| OptionIdError)?,
        })
    }
}

impl Serialize for OptionId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for OptionId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Which hero a claim or release is for.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HeroRequest {
    pub hero: String,
}

/// The option a hero plays.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ActRequest {
    pub hero: String,
    pub option: OptionId,
}

/// The answer to a claim, a release or a choice.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum HandReply {
    /// Done; the battle as it is now, for the hero asked about.
    Done {
        view: Box<HandView>,
    },
    Rejected {
        error: HandError,
        message: String,
    },
}

/// Why the host turned a hand request down.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum HandError {
    /// No hero of this battle has the id.
    UnknownHero,
    /// No phone plays the hero.
    NotClaimed,
    /// The hero is not waiting for a choice.
    NotWaiting,
    /// The option was offered before the newest offer.
    Stale,
    /// The offer has no option with this index.
    UnknownOption,
    /// The option is no longer what the rules offer.
    Changed,
    /// The rules refused the option when it was played.
    RulesRefused,
    /// The battle shows an earlier point of its recording.
    Reviewing,
    /// The battle has ended.
    BattleOver,
    /// The battle could not be reached or failed.
    BattleFailed,
    /// Another seat plays the hero (the table's seat binding).
    NotYourHero,
}

impl HandError {
    pub const ALL: [Self; 11] = [
        Self::UnknownHero,
        Self::NotClaimed,
        Self::NotWaiting,
        Self::Stale,
        Self::UnknownOption,
        Self::Changed,
        Self::RulesRefused,
        Self::Reviewing,
        Self::BattleOver,
        Self::BattleFailed,
        Self::NotYourHero,
    ];

    /// The stable key of this error, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::UnknownHero => "unknown_hero",
            Self::NotClaimed => "not_claimed",
            Self::NotWaiting => "not_waiting",
            Self::Stale => "stale",
            Self::UnknownOption => "unknown_option",
            Self::Changed => "changed",
            Self::RulesRefused => "rules_refused",
            Self::Reviewing => "reviewing",
            Self::BattleOver => "battle_over",
            Self::BattleFailed => "battle_failed",
            Self::NotYourHero => "not_your_hero",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|error| error.key() == key)
    }

    /// What the player reads.
    pub fn words(self) -> &'static str {
        match self {
            Self::UnknownHero => "That hero is not in this battle.",
            Self::NotClaimed => "Take this hero first.",
            Self::NotWaiting => "It is not your move.",
            Self::Stale | Self::Changed => "The battle moved on. Choose again.",
            Self::UnknownOption => "That choice is not on offer. Choose again.",
            Self::RulesRefused => "The rules refused that. Choose again.",
            Self::Reviewing => "The table is reviewing the replay. Wait until it plays live.",
            Self::BattleOver => "The battle is over.",
            Self::BattleFailed => "The battle is not answering.",
            Self::NotYourHero => "Another player plays this hero.",
        }
    }
}

impl fmt::Display for HandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.words())
    }
}

impl std::error::Error for HandError {}
