//! What the battle dev host sends the battlefield page, and the addresses it answers.

use serde::{Deserialize, Serialize};

/// The routes of the battle dev host. Route patterns use axum's syntax; the page builds addresses
/// with [`level_file_address`] and [`state_address`].
pub mod path {
    /// GET: the battlefield page (`index.html` from the package directory).
    pub const PAGE: &str = "/";
    /// GET: one file of the page's package (its WebAssembly and generated glue).
    pub const PACKAGE_FILE: &str = "/pkg/{file}";
    /// GET: the level list, a [`super::LevelList`].
    pub const LEVELS: &str = "/battle/levels.json";
    /// GET: one file of a level from the catalog, by level id and the file's path in the level.
    pub const LEVEL_FILE: &str = "/battle/levels/{level}/{*file}";
    /// GET: the fight the host holds on a level, a [`super::BattleView`]. The first request for
    /// a level starts its battle.
    pub const STATE: &str = "/battle/state/{level}";
    /// GET `?col=<c>&row=<r>`: one square of a level's battle seen from its active combatant, an
    /// [`super::InspectView`].
    pub const INSPECT: &str = "/battle/inspect/{level}";
    /// POST `?level=<id>`: start that level's battle again from its seed (every running battle
    /// when `level` is not given). Answers a [`super::DevReply`].
    pub const RESET: &str = "/dev/battle/reset";
    /// POST `?level=<id>`: play one whole turn now (every running battle without `level`).
    pub const STEP: &str = "/dev/battle/step";
    /// POST `?level=<id>`: pause or resume the paced ticks (every running battle without
    /// `level`); `&paused=true|false` sets it, without it the pause toggles.
    pub const PAUSE: &str = "/dev/battle/pause";
    /// GET: one file of the battle's effect library (`assets/battle/vfx/`), by its path there:
    /// the manifest ([`super::VFX_MANIFEST_FILE`]) and the sprites it names.
    pub const VFX_FILE: &str = "/battle/vfx/{*file}";
    /// POST: the effects the page played on a level, a [`super::VfxLogReport`]; the host records
    /// each as a `BATTLE vfx` line.
    pub const VFX_LOG: &str = "/battle/vfx-log/{level}";
}

/// The address of dev action `route` (one of [`path::RESET`], [`path::STEP`], [`path::PAUSE`])
/// for `level`.
pub fn dev_address(route: &str, level: &str) -> String {
    format!("{route}?level={level}")
}

/// The address of `file` (a path inside the level, such as `0_0/means_l.webp`) of `level`.
pub fn level_file_address(level: &str, file: &str) -> String {
    format!("/battle/levels/{level}/{file}")
}

/// The address of the fight the host holds on `level`.
pub fn state_address(level: &str) -> String {
    format!("/battle/state/{level}")
}

/// The address of square (`col`, `row`) of `level`'s battle, seen from its active combatant.
pub fn inspect_address(level: &str, col: u16, row: u16) -> String {
    format!("/battle/inspect/{level}?col={col}&row={row}")
}

/// The effect library's manifest, the one file of it the page asks for by name: every recipe,
/// projectile and sprite is found through it by id.
pub const VFX_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` (a path inside the effect library, such as `manifest.json`).
pub fn vfx_file_address(file: &str) -> String {
    format!("/battle/vfx/{file}")
}

/// The address the page reports `level`'s played effects to.
pub fn vfx_log_address(level: &str) -> String {
    format!("/battle/vfx-log/{level}")
}

/// How a level's splats are stored.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum LevelFormat {
    /// One SOG bundle: `meta.json` and its WebP streams in the level folder.
    SingleSog,
    /// A level-of-detail tree: `lod-meta.json` and one SOG bundle per chunk folder.
    StreamedSog,
}

impl LevelFormat {
    pub const ALL: [Self; 2] = [Self::SingleSog, Self::StreamedSog];

    /// The stable key of this format, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::SingleSog => "single_sog",
            Self::StreamedSog => "streamed_sog",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.key() == key)
    }

    /// The level's manifest file: `meta.json` or `lod-meta.json`.
    pub fn manifest_file(self) -> &'static str {
        match self {
            Self::SingleSog => "meta.json",
            Self::StreamedSog => "lod-meta.json",
        }
    }
}

/// The levels the host can show.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LevelList {
    pub levels: Vec<LevelEntry>,
}

/// One level of the catalog.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LevelEntry {
    /// Eight lowercase hexadecimal characters, the level's folder name.
    pub id: String,
    pub name: String,
    pub creator: String,
    pub format: LevelFormat,
    /// Splats of the finest level of detail.
    pub splats: u64,
    /// Whether the scan is turned half a turn about Z into the world (the CounterSplat catalog's
    /// `rotate_z_180`, true unless it says otherwise): world = rotation · splat space.
    pub rotate_z_180: bool,
}

/// Which side a combatant fights for.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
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
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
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

/// Where the rules grid of a level came from.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum GridSource {
    /// The largest open floor of the level's collision voxels.
    Voxels,
    /// A flat grid over the level's bounds: the level has no usable collision voxels.
    Flat,
}

impl GridSource {
    pub const ALL: [Self; 2] = [Self::Voxels, Self::Flat];

    /// The stable key of this source, as it is serialized.
    pub fn key(self) -> &'static str {
        match self {
            Self::Voxels => "voxels",
            Self::Flat => "flat",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.key() == key)
    }
}

/// The five-foot rules grid laid on the level's floor, in world space (metres, Y up).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GridView {
    pub cols: u16,
    pub rows: u16,
    /// The side of one square: five feet, 1.524 m.
    pub square_m: f32,
    /// The world corner of square (0, 0) on the floor: x, floor height, z. Columns run toward +X
    /// and rows toward +Z.
    pub origin_m: [f32; 3],
    /// Each square's floor height in metres, row by row; `None` where it has no open floor.
    pub heights: Vec<Option<f32>>,
    /// The walls between adjacent squares: `[col, row, to_col, to_row]`, each pair once.
    pub walls: Vec<[u16; 4]>,
    pub source: GridSource,
}

impl GridView {
    /// The floor height of square (`col`, `row`) in metres; `None` where it has no open floor and
    /// outside the grid.
    pub fn height_m(&self, col: u16, row: u16) -> Option<f32> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        self.heights
            .get(usize::from(row) * usize::from(self.cols) + usize::from(col))
            .copied()
            .flatten()
    }

    /// Whether square (`col`, `row`) is open floor; outside the grid is not.
    pub fn is_open(&self, col: u16, row: u16) -> bool {
        self.height_m(col, row).is_some()
    }

    /// The world centre of square (`col`, `row`) on its floor (the grid's height where it has
    /// none).
    pub fn square_centre_m(&self, col: u16, row: u16) -> [f32; 3] {
        [
            self.origin_m[0] + (f32::from(col) + 0.5) * self.square_m,
            self.height_m(col, row).unwrap_or(self.origin_m[1]),
            self.origin_m[2] + (f32::from(row) + 0.5) * self.square_m,
        ]
    }
}

/// One combatant as the page draws it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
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
}

/// One battle feed event as a line of text, oldest first.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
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
}

/// The facts of an event the page shows an effect for. The host reads them from the rules'
/// events; the page picks the look from its effect library by them and decides nothing else.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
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
}

/// How an event reaches the battlefield.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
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

/// The effects the page played since its last report, for the host's `BATTLE vfx` lines.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VfxLogReport {
    pub entries: Vec<VfxLogEntry>,
}

/// One effect's start or end on the page's clock.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VfxLogEntry {
    /// The feed line it shows.
    pub seq: u64,
    /// The recipe drawn (`fire_bolt`, `fallback:fire:area`, ...).
    pub recipe: String,
    /// What was drawn: `projectile`, `beam`, `area`, `impact`, `sprite_flash`, ...
    pub part: String,
    pub phase: VfxPhase,
    /// Milliseconds on the page's clock.
    pub at_ms: f64,
    /// How long the part lasts (`Start`) or lasted (`End`), in milliseconds.
    pub duration_ms: f64,
    /// Whether the attack it shows hit, when an attack roll decided it.
    pub hit: Option<bool>,
}

/// The two moments of an effect the page reports.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum VfxPhase {
    Start,
    End,
}

impl VfxPhase {
    pub fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
        }
    }
}

/// Cover between two squares, by the SRD's degrees (the rules' names).
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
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
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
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
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AreaView {
    /// The SRD shape: `cone`, `cube`, `cylinder`, `emanation`, `line` or `sphere`.
    pub shape: String,
    /// The point of origin's square, as (col, row).
    pub origin: [u16; 2],
    /// The point of origin's height in metres above its square's floor.
    pub origin_h_m: f32,
    pub size_ft: u32,
    /// The squares in the area, as (col, row).
    pub squares: Vec<[u16; 2]>,
    /// The damage type the area deals (`fire`, `cold`, ...), when it deals one.
    pub damage_type: Option<String>,
}

/// One square of a battle seen from its active combatant, for the page's inspect mode.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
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
#[derive(Clone, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReloadView {
    pub count: u64,
    pub error: Option<String>,
}

/// What a dev action did.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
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
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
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
}

/// A data file of the battle scripts that failed to load (the rules' `data_slice_failed` event):
/// the battle runs without it.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DataFailureView {
    /// The file, relative to the battle assets (`data/monsters/cr_1_2.lua`).
    pub file: String,
    pub error: String,
}

/// The look of a scene (`assets/battle/scenes/<id>.json`, `resources.battle`): its roof cutaway
/// and post-processing. Missing settings take the page's defaults.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SceneView {
    pub scene_id: String,
    pub cutaway: Option<CutawaySettings>,
    pub tilt_shift: Option<TiltShiftSettings>,
    /// The colour grade (`post.grade`).
    pub grade: Option<GradeSettings>,
    /// The camera's follow (`camera.follow`).
    pub follow: Option<FollowSettings>,
}

/// The camera following the fight: it glides to frame the active combatant with its target or
/// destination, and a manual camera move suspends it for a while.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct FollowSettings {
    pub enabled: bool,
    /// About how long a glide to a new framing takes, in seconds.
    pub glide_s: f32,
    /// How long after a manual camera move the follow resumes, in seconds.
    pub resume_s: f32,
    /// Room kept round the framed combatants, in metres.
    pub margin_m: f32,
}

impl Default for FollowSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            glide_s: 0.8,
            resume_s: 4.0,
            margin_m: 2.0,
        }
    }
}

/// The roof cutaway: splats higher than `clip_height_m` above the grid's floor are cut over the
/// grid and `margin_m` round it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct CutawaySettings {
    pub clip_height_m: f32,
    pub margin_m: f32,
}

impl Default for CutawaySettings {
    fn default() -> Self {
        Self {
            clip_height_m: 2.0,
            margin_m: 1.5,
        }
    }
}

/// The tilt-shift (miniature) look: a sharp band across the screen, blurred more with distance
/// above and below it. Lengths are shares of the screen height.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct TiltShiftSettings {
    pub enabled: bool,
    /// The band's centre, from the top (0) to the bottom (1).
    pub centre: f32,
    /// The sharp band's height.
    pub height: f32,
    /// How far past the band the blur takes to reach its most.
    pub feather: f32,
    /// The most blur, as a radius in screen pixels.
    pub blur_px: f32,
    /// The band's angle in degrees; 0 is level.
    pub angle_deg: f32,
    /// Whether the band follows the active combatant.
    pub auto_focus: bool,
}

impl Default for TiltShiftSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            centre: 0.55,
            height: 0.2,
            feather: 0.15,
            blur_px: 12.0,
            angle_deg: 0.0,
            auto_focus: false,
        }
    }
}

/// The colour grade of the picture, worked in linear light before the screen's sRGB encoding
/// (`post.grade` in a scene manifest). The default is the battlefield's own grade; the
/// identity grade is `GradeSettings::NEUTRAL`.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GradeSettings {
    /// Exposure in stops; 0 leaves the brightness as it is.
    pub exposure_ev: f32,
    /// White balance: below 0 cools, above 0 warms (-100 to 100).
    pub temperature: f32,
    /// White balance: below 0 toward green, above 0 toward magenta (-100 to 100).
    pub tint: f32,
    /// Contrast about middle grey; 1 leaves it as it is.
    pub contrast: f32,
    /// 1 leaves the colours as they are; 0 is grey.
    pub saturation: f32,
    /// Saturation added to the dull colours more than the vivid ones; 0 adds none.
    pub vibrance: f32,
    /// Shadows: added toward black, per channel; 0 leaves them.
    pub lift: [f32; 3],
    /// Midtones: a power per channel; 1 leaves them.
    pub gamma: [f32; 3],
    /// Highlights: a gain per channel; 1 leaves them.
    pub gain: [f32; 3],
    pub tonemap: Tonemap,
    /// How much the corners darken, from 0.
    pub vignette: f32,
    /// Split tone: the shadows' and the highlights' tint (1, 1, 1 leaves them), and where the
    /// split lies (below 0 toward the shadows' tint, above 0 toward the highlights').
    pub split_shadows: [f32; 3],
    pub split_highlights: [f32; 3],
    pub split_balance: f32,
}

impl GradeSettings {
    /// The grade that leaves the picture as it is.
    pub const NEUTRAL: Self = Self {
        exposure_ev: 0.0,
        temperature: 0.0,
        tint: 0.0,
        contrast: 1.0,
        saturation: 1.0,
        vibrance: 0.0,
        lift: [0.0; 3],
        gamma: [1.0; 3],
        gain: [1.0; 3],
        tonemap: Tonemap::None,
        vignette: 0.0,
        split_shadows: [1.0; 3],
        split_highlights: [1.0; 3],
        split_balance: 0.0,
    };
}

impl Default for GradeSettings {
    /// The battlefield's grade: the ACES curve keeps the lit floor from clipping, a touch cooler
    /// and a little more contrast so the blue and red figures stand off the warm splats, blacks
    /// kept black (a lift shows as haze), cool shadows, warm highlights and a vignette that
    /// draws the eye to the middle of the fight.
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            temperature: -6.0,
            tint: 0.0,
            contrast: 1.12,
            saturation: 1.0,
            vibrance: 0.15,
            lift: [0.0, 0.0, 0.002],
            gamma: [1.0; 3],
            gain: [1.0; 3],
            tonemap: Tonemap::Aces,
            vignette: 0.25,
            split_shadows: [0.97, 1.0, 1.04],
            split_highlights: [1.03, 1.0, 0.97],
            split_balance: 0.0,
        }
    }
}

/// The curve that brings the scene's light into the screen's range.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Tonemap {
    /// Clips at white.
    #[default]
    None,
    /// The fitted ACES reference and output transforms (Stephen Hill's fit).
    Aces,
    /// John Hable's filmic curve.
    Filmic,
}

impl Tonemap {
    pub const ALL: [Self; 3] = [Self::None, Self::Aces, Self::Filmic];

    /// Its name in the address and the manifest.
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Aces => "aces",
            Self::Filmic => "filmic",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tonemap| tonemap.key() == key)
    }

    /// Its name in the settings panel.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None (clip)",
            Self::Aces => "ACES (fitted)",
            Self::Filmic => "Filmic (Hable)",
        }
    }
}
