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
    /// POST a [`super::RollRequest`]: the hero rolls the dice it is asked to roll
    /// ([`super::HeroSheet::roll`]); the battle goes on with the server's faces.
    pub const ROLL: &str = "/battle/hand/{level}/roll";
    /// POST: advances an active multi-wave gauntlet to its next wave once the heroes have won.
    pub const NEXT_WAVE: &str = "/battle/gauntlet/{level}/next";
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

/// Closed per-combatant weapon, shield, and focus loadout mirrored from `df-battlefield`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponLoadout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_hand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_hand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default)]
    pub versatile_two_handed: bool,
}

/// Optional per-combatant presentation override supplied on launch (`ALPHA-153`, `ALPHA-154`).
/// Never influences Lua rules; drives Phone Hand portraits, visual condition hints, and animation
/// profile metadata.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CombatantVisual {
    /// Same-origin URL to a square headshot for Phone Hand headers, hero pickers, and turn order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_url: Option<String>,
    /// Same-origin URL to a `256x384` alpha-cutout standee for the 3D battlefield billboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standee_url: Option<String>,
    /// Optional visual condition badge or tint hint carried from tabletop narrative (`ALPHA-141`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_condition: Option<String>,
    /// Same-origin URL to a custom Mixamo-rigged 3D `.glb`
    /// (`/battle/model/{level}/{combatant}.glb`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_url: Option<String>,
    /// Closed SRD 5.2.1 class key (`"barbarian"`, `"bard"`, ..., `"wizard"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_id: Option<String>,
    /// Closed SRD 5.2.1 species key (`"human"`, `"elf"`, ..., `"tiefling"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub species_id: Option<String>,
    /// Closed animation style key (`"heavy_knight"`, `"berserker"`, ..., `"bard_flair"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_style: Option<String>,
    /// Closed SRD 5.2.1 weapon, shield, and focus loadout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loadout: Option<WeaponLoadout>,
}

/// A battle as one phone sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// The table is playing the battle's opening; claims and choices wait until it ends.
    #[serde(default)]
    pub opening: bool,
    /// Who acts in what order this round, first first, once initiative is rolled.
    #[serde(default)]
    pub turn_order: Vec<OrderEntry>,
    /// Next gauntlet wave ready to launch once the heroes win the current wave.
    #[serde(default)]
    pub next_wave: Option<NextWaveOffer>,
    /// Optional custom visual metadata for the active hero sheet on this phone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<CombatantVisual>,
}

/// The next gauntlet wave offered on the Phone Hand victory screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextWaveOffer {
    pub wave_number: usize,
    pub total_waves: usize,
    pub wave_title: String,
    pub boss_name: String,
}

/// One place in the turn order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderEntry {
    pub id: String,
    pub name: String,
    pub side: HandSide,
    /// Its initiative total, when it rolled one.
    pub initiative: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<CombatantVisual>,
}

/// Where a battle is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandPhase {
    Starting,
    Running,
    Ended,
}

/// Which side a combatant fights for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandSide {
    Heroes,
    Enemies,
}

/// The combatant whose turn it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnView {
    pub id: String,
    pub name: String,
    pub side: HandSide,
}

/// A hero in the battle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeroEntry {
    pub id: String,
    pub name: String,
    /// Its class and level in words ("Fighter 3").
    pub summary: String,
    /// A phone plays it.
    pub controlled: bool,
    pub hit_points: i64,
    pub maximum: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<CombatantVisual>,
}

/// One line of the battle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedEntry {
    pub seq: u64,
    pub text: String,
}

/// One hero as its player needs it now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// The dice it is asked to roll now; nothing else waits on its phone meanwhile.
    #[serde(default)]
    pub roll: Option<RollAsk>,
    /// Its newest roll in the battle's feed, explained.
    #[serde(default)]
    pub last_roll: Option<RollResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<CombatantVisual>,
}

/// Dice a hero's player rolls from the phone. The server draws the faces; the tap only lets the
/// battle go on, and the table shows the roll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollAsk {
    /// The ask this is; a [`RollRequest`] names it.
    pub stamp: u64,
    /// What the roll is for, in words ("Attack roll", "Saving throw").
    pub label: String,
    /// The dice, in words ("1d20", "2d20").
    pub dice: String,
}

/// One roll explained in a few words, as the table's dice tray explains it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollResult {
    /// The feed event it is.
    pub seq: u64,
    /// Who rolls what: "Vex attacks Goblin 2".
    pub headline: String,
    /// The sum: "d20 14 + 5 Longsword = 19".
    pub sum: String,
    /// The number needed and why: "15 to hit: Goblin 2's AC".
    pub need: Option<String>,
    /// How it ended: "Hit!", "Saved!".
    pub outcome: Option<String>,
    /// Whether the outcome is good for the roller.
    pub favourable: Option<bool>,
}

/// What is left of a turn, as the rules count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Economy {
    pub action: u8,
    pub bonus_action: u8,
    pub reaction: u8,
    pub movement_ft: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeathSaves {
    pub successes: u8,
    pub failures: u8,
}

/// The slots of one spell level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotView {
    pub level: u8,
    pub left: u32,
    pub maximum: u32,
}

/// A feature's limited uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UseView {
    pub name: String,
    pub left: u32,
    pub maximum: u32,
}

/// The options a waiting hero may choose, grouped as a player thinks of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub kind: OfferKind,
    /// What happened that asks for an answer ("Goblin 2 leaves your reach").
    pub prompt: Option<String>,
    pub groups: Vec<OptionGroup>,
    /// The squares a move may end on, for the hero's own turn.
    pub map: Option<MoveMap>,
}

/// Why a hero waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfferKind {
    /// Its turn.
    Turn,
    /// Another creature's move or action paused for its Reaction.
    Reaction,
}

/// Options of one kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionGroup {
    pub kind: OptionGroupKind,
    pub options: Vec<HandOption>,
}

/// The groups a 2024 player sorts a turn's choices into, in the order the page shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandOption {
    pub id: OptionId,
    /// What it does ("Longsword at Goblin 2").
    pub label: String,
    /// The facts that set it apart ("5 ft, advantage").
    pub detail: Option<String>,
}

/// The squares around a hero a move may end on, and who stands there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapStep {
    pub col: u16,
    pub row: u16,
    pub cost_ft: u32,
    pub option: OptionId,
    /// The same move dragging the creatures the hero grapples, when it may.
    pub drag: Option<OptionId>,
    /// The extra feet its path climbs (0: none).
    #[serde(default)]
    pub climb_ft: u32,
    /// The feet it falls at the end, when the move ends in a fall.
    #[serde(default)]
    pub fall_ft: Option<u32>,
    /// The confirm button's words: "Move here (25 ft, climb +5)", "Drop here: fall 10 ft (1d6
    /// per 10 ft, prone)".
    #[serde(default)]
    pub words: String,
}

/// A combatant on the map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OptionId {
    pub stamp: u64,
    pub index: u32,
}

/// Text that is not `<stamp>:<index>`.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        struct OptionIdVisitor;

        impl serde::de::Visitor<'_> for OptionIdVisitor {
            type Value = OptionId;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an option id string formatted as stamp:index")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                text.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_str(OptionIdVisitor)
    }
}

/// Which hero a claim or release is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroRequest {
    pub hero: String,
    /// Optional idempotency key so transient mobile retries return the cached reply once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// The option a hero plays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActRequest {
    pub hero: String,
    pub option: OptionId,
    /// Optional idempotency key so transient mobile retries never double-fire a turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// The dice a hero rolls: the ask's stamp ([`RollAsk::stamp`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollRequest {
    pub hero: String,
    pub stamp: u64,
    /// Optional idempotency key so transient mobile retries never double-roll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// The answer to a claim, a release, a choice or a roll.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The table is playing the battle's opening.
    Opening,
    /// The battle has ended.
    BattleOver,
    /// The battle could not be reached or failed.
    BattleFailed,
    /// Another seat plays the hero (the table's seat binding).
    NotYourHero,
    /// The hero must roll the dice it is asked for before it chooses.
    RollFirst,
    /// The hero is not asked to roll.
    NothingToRoll,
}

impl HandError {
    pub const ALL: [Self; 14] = [
        Self::UnknownHero,
        Self::NotClaimed,
        Self::NotWaiting,
        Self::Stale,
        Self::UnknownOption,
        Self::Changed,
        Self::RulesRefused,
        Self::Reviewing,
        Self::Opening,
        Self::BattleOver,
        Self::BattleFailed,
        Self::NotYourHero,
        Self::RollFirst,
        Self::NothingToRoll,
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
            Self::Opening => "opening",
            Self::BattleOver => "battle_over",
            Self::BattleFailed => "battle_failed",
            Self::NotYourHero => "not_your_hero",
            Self::RollFirst => "roll_first",
            Self::NothingToRoll => "nothing_to_roll",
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
            Self::Opening => "The battle is about to begin. Wait until the first turn.",
            Self::BattleOver => "The battle is over.",
            Self::BattleFailed => "The battle is not answering.",
            Self::NotYourHero => "Another player plays this hero.",
            Self::RollFirst => "Roll your dice first.",
            Self::NothingToRoll => "There is nothing to roll now.",
        }
    }
}

impl fmt::Display for HandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.words())
    }
}

impl std::error::Error for HandError {}
