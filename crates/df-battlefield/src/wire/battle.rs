use serde::{Deserialize, Serialize};

use super::{GridView, MusicView, NarrationView, SceneView, VisibilityView};

/// Which side a combatant fights for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Heroes,
    Enemies,
}

impl Side {
    pub const ALL: [Self; 2] = [Self::Heroes, Self::Enemies];

    /// The stable key of this side, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Heroes => "heroes",
            Self::Enemies => "enemies",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|side| side.key() == key)
    }
}

/// A creature's size (SRD 5.2.1 "Creature Size"): how many squares a side its space covers and
/// how tall its stand-in figure is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreatureSize {
    Tiny,
    Small,
    Medium,
    Large,
    Huge,
    Gargantuan,
}

impl CreatureSize {
    pub const ALL: [Self; 6] = [
        Self::Tiny,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::Huge,
        Self::Gargantuan,
    ];

    /// The stable key of this size, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
            Self::Huge => "huge",
            Self::Gargantuan => "gargantuan",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.key() == key)
    }

    /// Squares along each side of the creature's space, from its (col, row) square toward +col
    /// and +row (the rules' `grid.cells`).
    pub fn squares(self) -> u16 {
        match self {
            Self::Tiny | Self::Small | Self::Medium => 1,
            Self::Large => 2,
            Self::Huge => 3,
            Self::Gargantuan => 4,
        }
    }
}

/// Closed per-combatant weapon, shield, and spellcasting-focus loadout for 3D bone-socket
/// attachment and dynamic combat stowing (`planning/battle-weapon-rigging-architecture.md`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponLoadout {
    /// Canonical snake_case SRD 5.2.1 main-hand melee weapon id (`"longsword"`, `"greataxe"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_hand: Option<String>,
    /// Canonical snake_case off-hand weapon or `"shield"` id (`"shield"`, `"shortsword"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_hand: Option<String>,
    /// Canonical snake_case ranged weapon id (`"longbow"`, `"light_crossbow"`, `"javelin"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranged: Option<String>,
    /// Canonical snake_case spellcasting focus or tome id (`"arcane_focus_wand"`, `"spellbook"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    /// True when a `versatile` `main_hand` weapon is gripped two-handed (empty `off_hand`).
    #[serde(default)]
    pub versatile_two_handed: bool,
}

impl WeaponLoadout {
    /// Whether no weapon, shield, or focus slot is populated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.main_hand.is_none()
            && self.off_hand.is_none()
            && self.ranged.is_none()
            && self.focus.is_none()
    }
}

/// Optional per-combatant presentation override supplied on launch (`ALPHA-153`, `ALPHA-154`).
/// Never influences Lua rules; drives TV 3D rigged models, cutout standees, animation profiles,
/// HUD portraits, and Phone Hand cards.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CombatantVisual {
    /// Same-origin URL to a square headshot for Initiative ladder, Intro cards, and Phone Hand.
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
    /// Closed SRD 5.2.1 weapon, shield, and focus loadout for 3D bone-socket attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loadout: Option<WeaponLoadout>,
}

impl CombatantVisual {
    /// Whether every optional visual and animation override field is unset.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.portrait_url.is_none()
            && self.standee_url.is_none()
            && self.visual_condition.is_none()
            && self.model_url.is_none()
            && self.class_id.is_none()
            && self.species_id.is_none()
            && self.anim_style.is_none()
            && self.loadout.as_ref().is_none_or(WeaponLoadout::is_empty)
    }
}

/// One combatant as the page draws it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatantView {
    /// The rules' id (`hero_fighter`, `goblin_1`, ...).
    pub id: String,
    /// The name shown, numbered when several combatants share one (`Goblin 2`).
    pub name: String,
    pub side: Side,
    /// The rules' creature kind (`goblin`, `fighter_melee`, ...): a scene's figure slots pick
    /// art by it.
    pub kind: String,
    pub size: CreatureSize,
    /// The corner square of its space (the lowest column and row).
    pub col: u16,
    pub row: u16,
    pub hit_points: i64,
    pub maximum: i64,
    pub temporary: i64,
    /// The rules' condition keys (`prone`, `unconscious`, `dead`, ...), sorted.
    pub conditions: Vec<String>,
    /// Death-save successes and failures, while the combatant is making them.
    pub death_saves: Option<(u8, u8)>,
    /// Optional custom portrait and standee cutout URLs supplied by the tabletop host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<CombatantVisual>,
}

/// One battle feed event as a line of text, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedLine {
    /// Counts from 1 after each reset.
    pub seq: u64,
    /// The rules' event name (`attack_roll`, `damage`, `move`, ...).
    pub kind: String,
    pub text: String,
    /// The combatant the event is by (attacker, caster, mover, ...), when it names one.
    pub actor: Option<String>,
    /// The combatant the event is aimed at, when it names one.
    pub target: Option<String>,
    /// The squares a move went through, in order, as (col, row); empty for other events.
    pub path: Vec<[u16; 2]>,
    /// The lines of fire of an attack or a spell, from the actor to each target; empty for other
    /// events.
    pub shots: Vec<ShotView>,
    /// The area of effect the event covered, when it names one.
    pub area: Option<AreaView>,
    /// What the event looks like on the battlefield (a spell, a missile, a blow, a summoning...),
    /// for the page's effects; `None` for an event with nothing to show.
    pub cue: Option<CueView>,
    /// The motions the battle scripts cued for the event (`host.motion`), in their order. A
    /// figure with a cue here plays it and not the act the page would read from the event.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motions: Vec<MotionCueView>,
}

/// One motion the battle scripts cued for a figure (`host.motion.play` and `host.motion.stop`,
/// planning/battle-lua.md "Motion cues"): a move of the motion database, chosen and checked on
/// the server, so every screen plays the same take. The page plays it and decides nothing; times
/// are milliseconds of its play clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionCueView {
    /// The cue's number, counting from 1 after each reset: a cue is played once.
    pub id: u64,
    /// The combatant that moves.
    pub actor: String,
    /// The move's key in the motion database (`strike_right_to_left`, `death_collapse`); `None`
    /// on a stop.
    #[serde(rename = "move", default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<String>,
    /// The key of the weapon class the move was answered for (`one_handed_blade`); `None`
    /// unarmed, and on a stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon_class: Option<String>,
    /// The id of the database clip that answered, in the database's index: what to fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// Which take of the move plays, from 0.
    pub variation: u64,
    /// Whether the move plays round until a stop cue.
    #[serde(rename = "loop")]
    pub looped: bool,
    /// Whether the cue ends the actor's looping move instead of starting one.
    pub stop: bool,
    /// How long after the event's own moment the move starts.
    pub delay_ms: u32,
    /// How long the move plays (one round of a looping one); 0 on a stop.
    pub duration_ms: u32,
    /// When the blow lands, the spell leaves or a defence's evasion peaks, from the move's
    /// start; `None` for a move with no such moment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_ms: Option<u32>,
    /// The combatant the move is aimed at, when the scripts named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// The facts of an event the page shows an effect for. The host reads them from the rules'
/// events; the page picks the look from its effect library by them and decides nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CueView {
    pub kind: CueKind,
    /// The spell's id (`fire_bolt`), when a spell made the event.
    pub spell: Option<String>,
    /// The weapon or stat-block action's id (`longbow`, `bite`), when one made the event.
    pub attack: Option<String>,
    /// The damage type it deals (`fire`, `piercing`, ...), when the events say one.
    pub damage_type: Option<String>,
    /// The condition put on the event's combatant (`frightened`), for a condition cue.
    pub condition: Option<String>,
    /// Where it starts, as (col, row): a teleport's square of departure.
    pub from: Option<[u16; 2]>,
    /// Where it lands, as (col, row): a teleport's destination, a summoned creature's square.
    pub to: Option<[u16; 2]>,
    /// An attack roll made by throwing its weapon (the rules' weapon data, `attack_roll`'s
    /// `thrown`).
    #[serde(default)]
    pub thrown: bool,
    /// An attack roll with a heavy or two-handed weapon (`attack_roll`'s `heavy`).
    #[serde(default)]
    pub heavy: bool,
    /// The class or species feature that made the event (`rage`, `sneak_attack`), by its event
    /// name.
    #[serde(default)]
    pub feature: Option<String>,
}

/// How an event reaches the battlefield.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueKind {
    /// A ranged attack roll: a missile or a spell attack flying at its target.
    Ranged,
    /// A melee attack roll, weapon or spell.
    Melee,
    /// An area of effect (`FeedLine::area`).
    Area,
    /// A spell or action on its targets without an attack roll (a save, a buff, a heal).
    Target,
    /// A spell on its caster alone, or the casting of a spell whose attack rolls follow.
    Caster,
    /// A condition put on a combatant.
    Condition,
    Teleport,
    Summon,
    /// A lasting area left on the battlefield (`FeedLine::area`).
    Zone,
}

impl CueKind {
    pub const ALL: [Self; 9] = [
        Self::Ranged,
        Self::Melee,
        Self::Area,
        Self::Target,
        Self::Caster,
        Self::Condition,
        Self::Teleport,
        Self::Summon,
        Self::Zone,
    ];

    /// The stable key of this kind, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Ranged => "ranged",
            Self::Melee => "melee",
            Self::Area => "area",
            Self::Target => "target",
            Self::Caster => "caster",
            Self::Condition => "condition",
            Self::Teleport => "teleport",
            Self::Summon => "summon",
            Self::Zone => "zone",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// Cover between two squares, by the SRD's degrees (the rules' names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverView {
    None,
    Half,
    ThreeQuarters,
    Total,
}

impl CoverView {
    /// The rules' name of the degree (`none`, `half`, `three_quarters`, `total`).
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Half => "half",
            Self::ThreeQuarters => "three_quarters",
            Self::Total => "total",
        }
    }

    /// The degree named `key`, if it is one.
    pub fn from_key(key: &str) -> Option<Self> {
        [Self::None, Self::Half, Self::ThreeQuarters, Self::Total]
            .into_iter()
            .find(|cover| cover.key() == key)
    }
}

/// One line of fire: the combatant aimed at, the cover it had and whether the attack hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShotView {
    pub target: String,
    pub cover: CoverView,
    /// Whether the attack hit, when an attack roll decided it (`None` for a spell's target
    /// without one).
    pub hit: Option<bool>,
    pub critical: bool,
}

/// An area of effect as the rules' event gives it (`area = { shape, origin = {col, row, h},
/// size_ft, squares }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaView {
    /// The SRD shape: `cone`, `cube`, `cylinder`, `emanation`, `line` or `sphere`.
    pub shape: String,
    /// The point of origin's square, as (col, row).
    pub origin: [u16; 2],
    /// World altitude in metres of the Lua area origin.
    pub origin_h_m: f32,
    pub size_ft: u32,
    /// The squares in the area, as (col, row).
    pub squares: Vec<[u16; 2]>,
    /// The damage type the area deals (`fire`, `cold`, ...), when it deals one.
    pub damage_type: Option<String>,
}

impl AreaView {
    /// The rules count every occupied square, including the far side of a large body.
    pub fn intersects(&self, body: &CombatantView) -> bool {
        let span = body.size.squares();
        self.squares
            .iter()
            .any(|&[x, y]| x.wrapping_sub(body.col) < span && y.wrapping_sub(body.row) < span)
    }
}

/// One square of a battle seen from its active combatant, for the page's inspect mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectView {
    pub col: u16,
    pub row: u16,
    /// The square's floor height in world metres; `None` where it has no floor.
    pub height_m: Option<f32>,
    /// Whether a creature can stand on it.
    pub open: bool,
    /// The active combatant it is seen from, when one is acting.
    pub from: Option<String>,
    /// The terrain cover a Medium creature on the square has from the active combatant.
    pub cover: Option<CoverView>,
    /// The grid distance from the active combatant's space, in feet.
    pub distance_ft: Option<u32>,
}

/// Live reload of the battle scripts: files reloaded and the newest error still standing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReloadView {
    pub count: u64,
    pub error: Option<String>,
}

/// What a dev action did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevReply {
    /// The levels whose battles it reached.
    pub levels: Vec<String>,
    /// Whether their paced ticks are paused now.
    pub paused: bool,
    /// The errors of the battles it failed on, as `level: error`.
    pub errors: Vec<String>,
}

/// The fight the host holds on one level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BattleView {
    pub level: String,
    pub grid: GridView,
    pub round: u32,
    /// The combatant whose turn it is.
    pub active: Option<String>,
    /// Combatant ids in initiative order.
    pub initiative: Vec<String>,
    pub combatants: Vec<CombatantView>,
    /// `setup`, `running` or `ended` (`battle.state`), or `starting` before the rules set it.
    pub phase: String,
    pub winner: Option<String>,
    pub reason: Option<String>,
    /// The newest feed events, oldest first.
    pub feed: Vec<FeedLine>,
    pub reload: ReloadView,
    /// The last error a script raised starting or advancing the battle.
    pub script_error: Option<String>,
    /// Combatant entities the page cannot draw (a missing or unreadable `Combatant`, `Position`
    /// or `Health`), with why.
    pub unreadable: Vec<String>,
    /// Whether the paced ticks are paused.
    pub paused: bool,
    /// Milliseconds between paced ticks: the page polls at this pace.
    pub tick_ms: u32,
    /// The look the level's scene manifest sets, when one names this level.
    pub scene: Option<SceneView>,
    /// The data files that failed to load and still stand, by file.
    pub data_failures: Vec<DataFailureView>,
    /// The music the host's tempo engine directs for this fight; `None` without a battle music
    /// table.
    #[serde(default)]
    pub music: Option<MusicView>,
    /// The battle's opening while the host holds the first turn for it (`crate::intro`); `None`
    /// once the hold has ended.
    #[serde(default)]
    pub opening: Option<crate::intro::OpeningView>,
    /// Each combatant's place in the turn order, in initiative order (`crate::turn_order`).
    #[serde(default)]
    pub turn_order: Vec<crate::turn_order::TurnSlot>,
    /// The hero waiting for its player's move on a phone, when one is.
    #[serde(default)]
    pub waiting_on: Option<String>,
    /// The newest rolls with their thrown dice, for the dice tray (`crate::dice_roll`).
    #[serde(default)]
    pub dice_rolls: Vec<crate::dice_roll::RollView>,
    /// The DM's newest narrated line while it plays (the host's `narration`); `None` when none.
    #[serde(default)]
    pub narration: Option<NarrationView>,
    /// Active multi-wave gauntlet wave & boss summary for the TV HUD; `None` outside a gauntlet.
    #[serde(default)]
    pub gauntlet: Option<GauntletHudView>,
    /// Server-authoritative party line-of-sight & fog-of-war grid (`0` unexplored, `128` explored
    /// out-of-LoS shroud, `255` live visible); `None` when fog-of-war is disabled or unavailable.
    #[serde(default)]
    pub visibility: Option<VisibilityView>,
}

/// Active gauntlet wave context shown on the TV battlefield banner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GauntletHudView {
    pub wave_number: usize,
    pub total_waves: usize,
    pub wave_title: String,
    pub boss_name: String,
    pub tension: u8,
}

/// A data file of the battle scripts that failed to load (the rules' `data_slice_failed` event):
/// the battle runs without it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataFailureView {
    /// The file, relative to the battle assets (`data/monsters/cr_1_2.lua`).
    pub file: String,
    pub error: String,
}
