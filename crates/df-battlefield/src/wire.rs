//! What the battle dev host sends the battlefield page, and the addresses it answers.

use serde::{Deserialize, Serialize};

use crate::audio::Bus;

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
    /// GET: one music track by id ([`super::MusicCueView::track`], [`super::StingerView::track`]),
    /// from the battle music table or the composed pool.
    pub const MUSIC_FILE: &str = "/battle/music/{track}";
    /// GET: one voiced clip of the DM's narration by file name ([`super::NarrationView::clip`]),
    /// from the host's narration cache.
    pub const NARRATION_FILE: &str = "/battle/narration/{clip}";
    /// GET: one file of the battle's sound library (`assets/battle/audio/`): the manifest
    /// ([`super::AUDIO_MANIFEST_FILE`]) and the files it lists, by `<source>/<file>`.
    pub const AUDIO_FILE: &str = "/battle/audio/{*file}";
    /// POST: the sounds the page played on a level, an [`super::AudioLogReport`]; the host
    /// records each as a `BATTLE audio` line.
    pub const AUDIO_LOG: &str = "/battle/audio-log/{level}";
    /// POST (development): a level's sound mix, an [`super::AudioMix`], written into its scene
    /// manifest as `resources.battle.audio.mix`. Answers 204, or 400/404/409 with why as text.
    pub const AUDIO_MIX: &str = "/dev/battle/audio-mix/{level}";
    /// GET: one file of the battle's rigged figures (`assets/battle/models/`), by its path there:
    /// the manifest ([`super::MODELS_MANIFEST_FILE`]) and the convention table, models and clips
    /// it lists.
    pub const MODEL_FILE: &str = "/battle/models/{*file}";
    /// GET: one file of the battle's weapon library (`assets/battle/weapons/`), by its path there:
    /// the manifest ([`super::WEAPON_MANIFEST_FILE`]) and the normalized `.glb` meshes it lists.
    pub const WEAPON_FILE: &str = "/battle/weapons/{*file}";
    /// GET: one file of the battle's HDRI skybox library (`assets/battle/environments/`), by its
    /// path there: the manifest ([`super::ENVIRONMENT_MANIFEST_FILE`]) and the `.hdr` panoramas it
    /// lists.
    pub const ENVIRONMENT_FILE: &str = "/battle/environments/{*file}";
    /// GET/POST: a custom `256x384` RGBA standee cutout for one combatant (`ALPHA-153`).
    pub const STANDEE: &str = "/battle/standee/{level}/{combatant}";
    /// GET/POST: a custom Mixamo-rigged 3D `.glb` model for one combatant (`ALPHA-154`).
    pub const CUSTOM_MODEL: &str = "/battle/model/{level}/{combatant}";
    /// GET: the Character Creator & NeDO Cloth Sim demo page (`creator.html`).
    pub const CREATOR_PAGE: &str = "/creator";
    /// GET: lightweight splat stage list (floor point + look settings) for the Character Creator
    /// without starting any battle gameplay arena.
    pub const CREATOR_STAGE: &str = "/battle/creator/stage.json";
    /// GET: one file of the NeDO cloth assets (`assets/battle/cloth/`): manifest and packed
    /// WebGPU weights (`nedo-2026-12-08.bin`).
    pub const CLOTH_FILE: &str = "/battle/cloth/{*file}";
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

/// The rigged figures' manifest (`models::ModelManifest`), the one file of them the page asks for
/// by name: every model, clip and the convention table are found through it.
pub const MODELS_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` (a path inside the models folder, such as `manifest.json`).
pub fn model_file_address(file: &str) -> String {
    format!("/battle/models/{file}")
}

/// The HDRI skybox library's manifest (`assets/battle/environments/manifest.json`).
pub const ENVIRONMENT_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` (a path inside the environments folder, such as `manifest.json` or an
/// `.hdr` skybox).
pub fn environment_file_address(file: &str) -> String {
    format!("/battle/environments/{file}")
}

/// The weapon library's manifest (`weapons::WeaponManifest`), the one file of it the page asks for
/// by name: every starter mesh and SRD 5.2.1 weapon alias is found through it.
pub const WEAPON_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` (a path inside the weapons folder, such as `manifest.json`).
pub fn weapon_file_address(file: &str) -> String {
    format!("/battle/weapons/{file}")
}

/// The NeDO cloth assets manifest (`assets/battle/cloth/manifest.json`).
pub const CLOTH_MANIFEST_FILE: &str = "manifest.json";

/// Default converted NeDO WebGPU weight binary (`assets/battle/cloth/nedo-2026-12-08.bin`).
pub const CLOTH_WEIGHTS_FILE: &str = "nedo-2026-12-08.bin";

/// The address of `file` inside the cloth assets folder (`assets/battle/cloth/`).
pub fn cloth_file_address(file: &str) -> String {
    format!("/battle/cloth/{file}")
}

/// One Gaussian-splat stage entry for the Character Creator (no battle arena started).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreatorStageEntry {
    pub level: LevelEntry,
    /// Open floor centre `[x, y, z]` in world metres where the character stands.
    pub stage_point: [f32; 3],
    #[serde(default)]
    pub grade: GradeSettings,
    #[serde(default)]
    pub patina: PatinaSettings,
}

/// Response payload for [`path::CREATOR_STAGE`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreatorStageList {
    pub stages: Vec<CreatorStageEntry>,
}

/// The address of a custom `256x384` RGBA standee PNG for `combatant` on `level`.
pub fn standee_address(level: &str, combatant: &str) -> String {
    format!("/battle/standee/{level}/{combatant}.png")
}

/// The address of a custom Mixamo-rigged 3D `.glb` model for `combatant` on `level`.
pub fn custom_model_address(level: &str, combatant: &str) -> String {
    format!("/battle/model/{level}/{combatant}.glb")
}

/// The address of `file` (a path inside the effect library, such as `manifest.json`).
pub fn vfx_file_address(file: &str) -> String {
    format!("/battle/vfx/{file}")
}

/// The address the page reports `level`'s played effects to.
pub fn vfx_log_address(level: &str) -> String {
    format!("/battle/vfx-log/{level}")
}

/// The address of music track `track`.
pub fn music_address(track: &str) -> String {
    format!("/battle/music/{track}")
}

/// Where the page fetches narration clip `clip` (`path::NARRATION_FILE`).
pub fn narration_address(clip: &str) -> String {
    format!("/battle/narration/{clip}")
}

/// The sound library's manifest, the one file of it the page asks for by name: every sound is
/// found through it by id.
pub const AUDIO_MANIFEST_FILE: &str = "manifest.json";

/// The address of `file` of the sound library (`manifest.json`, or a manifest's
/// `<source>/<file>`).
pub fn audio_file_address(file: &str) -> String {
    format!("/battle/audio/{file}")
}

/// The address the page reports `level`'s played sounds to.
pub fn audio_log_address(level: &str) -> String {
    format!("/battle/audio-log/{level}")
}

/// The address the page saves `level`'s sound mix to (development).
pub fn audio_mix_address(level: &str) -> String {
    format!("/dev/battle/audio-mix/{level}")
}

/// A scene's sound mix (`resources.battle.audio.mix` in its manifest): each fader's level in
/// decibels, 0 the files' own level. [`AudioMix::SILENT_DB`] or below is silent. A scene without
/// one plays the [`Default`] mix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioMix {
    pub master: f32,
    pub music: f32,
    pub ambience: f32,
    pub sfx: f32,
    pub voice: f32,
    pub ui: f32,
}

impl AudioMix {
    /// A fader at or below this is silent.
    pub const SILENT_DB: f32 = -60.0;
    /// The loudest a fader goes.
    pub const LOUDEST_DB: f32 = 6.0;

    /// Whether every level is a number from [`Self::SILENT_DB`] to [`Self::LOUDEST_DB`].
    pub fn is_valid(&self) -> bool {
        self.levels()
            .iter()
            .all(|level| (Self::SILENT_DB..=Self::LOUDEST_DB).contains(level))
    }

    /// The levels in fader order: master, music, ambience, effects, voices, cues.
    pub fn levels(&self) -> [f32; 6] {
        [
            self.master,
            self.music,
            self.ambience,
            self.sfx,
            self.voice,
            self.ui,
        ]
    }

    /// The mix of `levels` in fader order (as [`Self::levels`] gives them).
    pub fn from_levels(levels: [f32; 6]) -> Self {
        let [master, music, ambience, sfx, voice, ui] = levels;
        Self {
            master,
            music,
            ambience,
            sfx,
            voice,
            ui,
        }
    }
}

impl Default for AudioMix {
    /// The house mix: effects and voices in front, the music under them and the ambience a quiet
    /// bed far below.
    fn default() -> Self {
        Self {
            master: -3.0,
            music: -8.0,
            ambience: -3.0,
            sfx: -2.0,
            voice: -1.0,
            ui: -6.0,
        }
    }
}

/// How a level's splats are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelList {
    pub levels: Vec<LevelEntry>,
}

/// One level of the catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// The drape of the level's battle grid ([`GridView::drape_cm`]), sent once here instead of
    /// with every battle state: it never changes during a battle. Empty when the grid is flat or
    /// the level has no battle grid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drape_cm: Vec<i8>,
}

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

/// Where the rules grid of a level came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

/// Points along each side of a square at which its floor surface is given
/// ([`GridView::drape_cm`]): its two corners and the thirds between them.
pub const DRAPE_POINTS: u16 = 4;

/// The five-foot rules grid laid on the level's floor, in world space (metres, Y up).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// The floor surface across each square, so the grid lies on slopes and rubble: for each
    /// square (row by row), `DRAPE_POINTS` by `DRAPE_POINTS` points evenly spaced from its
    /// (col, row) corner to the opposite one, rows of points toward +Z, each in centimetres above
    /// (negative: below) the square's floor height; 0 for squares without a floor. Empty when
    /// every square is flat at its floor height. The battle state sends it empty: the page fills
    /// it from the level's [`LevelEntry::drape_cm`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drape_cm: Vec<i8>,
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

    /// The floor surface of square (`col`, `row`) at its drape point (`x`, `z`), each below
    /// `DRAPE_POINTS`, in metres: its floor height where the grid has no drape; `None` where the
    /// square has no open floor and outside the grid.
    pub fn surface_m(&self, col: u16, row: u16, x: u16, z: u16) -> Option<f32> {
        let floor = self.height_m(col, row)?;
        let points = usize::from(DRAPE_POINTS);
        let square = usize::from(row) * usize::from(self.cols) + usize::from(col);
        let index = square * points * points + usize::from(z) * points + usize::from(x);
        let offset_cm = self.drape_cm.get(index).copied().unwrap_or(0);
        Some(floor + f32::from(offset_cm) / 100.0)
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

/// The effects the page played since its last report, for the host's `BATTLE vfx` lines.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxLogReport {
    pub entries: Vec<VfxLogEntry>,
}

/// One effect's start or end on the page's clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxLogEntry {
    /// The feed line it shows.
    pub seq: u64,
    /// The recipe drawn (`fire_bolt`, `fallback:fire:area`, ...).
    pub recipe: String,
    /// What was drawn: `projectile`, `beam`, `area`, `impact`, `sprite_flash`, ...
    pub part: String,
    pub phase: VfxPhase,
    /// Milliseconds on the page's clock (wall time, which runs on through a pause), the one clock
    /// every `BATTLE` page line is timed on.
    pub at_ms: f64,
    /// How long the part lasts (`Start`) or lasted (`End`), in milliseconds.
    pub duration_ms: f64,
    /// Whether the attack it shows hit, when an attack roll decided it.
    pub hit: Option<bool>,
    /// For a part timed by the battle's own clock, which stands still while paused (the play
    /// clock, or the stage's that a hit-stop also slows): when it happened on that clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_ms: Option<f64>,
}

impl VfxLogEntry {
    /// The moment it happened on the clock that timed it: `play_ms` when the battle's clock did,
    /// else `at_ms`.
    pub fn timed_ms(&self) -> f64 {
        self.play_ms.unwrap_or(self.at_ms)
    }

    /// Puts `entries`, timed on a battle clock reading `clock_ms` while the page's read
    /// `page_ms`, on the page's clock, keeping their battle times as `play_ms`.
    pub fn onto_page_clock(entries: &mut [Self], page_ms: f64, clock_ms: f64) {
        for entry in entries {
            let timed_ms = entry.timed_ms();
            entry.play_ms = Some(timed_ms);
            entry.at_ms = timed_ms + (page_ms - clock_ms);
        }
    }
}

/// The two moments of an effect the page reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VfxPhase {
    Start,
    End,
    /// A die of the dice tray came to rest.
    Settle,
    /// The dice tray's number slammed in.
    Reveal,
}

impl VfxPhase {
    pub fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
            Self::Settle => "settle",
            Self::Reveal => "reveal",
        }
    }
}

/// The sounds the page started, stopped, ducked under or dropped since its last report, for the
/// host's `BATTLE audio` lines.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioLogReport {
    pub entries: Vec<AudioLogEntry>,
}

/// One sound's start, stop, duck or drop on the page's clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioLogEntry {
    pub verb: AudioVerb,
    /// The sound's id in the library's manifest, or a music track's id.
    pub sound: String,
    /// The feed line it sounds, when one caused it.
    pub seq: Option<u64>,
    /// What it sounds: a vfx part (`impact`, `blow`), a landing, a feed event or `ambience`.
    pub cause: String,
    /// When it reaches the speakers (its start plus the output latency), in milliseconds on the
    /// page's clock.
    pub at_ms: f64,
    /// When the visual it goes with starts, on the same clock; `None` for a sound without one.
    pub visual_ms: Option<f64>,
    /// Its length (`Play`) or the duck's hold (`Duck`), in milliseconds.
    pub duration_ms: f64,
    /// Its stereo place, -1 (left) to 1 (right).
    pub pan: f32,
    /// The bus it plays on (`Play`, `Stop`); `None` for a duck or a drop.
    #[serde(default)]
    pub bus: Option<Bus>,
    /// Its gain from the file to the speakers as it starts, in decibels: its own (a music
    /// track's with its loudness matched), its bus fader's and the master's; ducks are their
    /// own lines. `None` when not played or silenced.
    #[serde(default)]
    pub gain_db: Option<f32>,
}

/// What happened to a sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioVerb {
    Play,
    Stop,
    /// The ambience and music went down under it.
    Duck,
    /// Not played: its bus was full, it repeated too soon, or its file did not load.
    Drop,
}

impl AudioVerb {
    pub const ALL: [Self; 4] = [Self::Play, Self::Stop, Self::Duck, Self::Drop];

    /// Its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Stop => "stop",
            Self::Duck => "duck",
            Self::Drop => "drop",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.key() == key)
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

/// Fog-of-war cell state constants shared between server LoS calculation and GPU shroud upload.
pub const VIS_UNEXPLORED: u8 = 0;
pub const VIS_EXPLORED: u8 = 128;
pub const VIS_VISIBLE: u8 = 255;

/// Server-authoritative per-square visibility grid (`cols * rows` bytes, row-major) matching
/// [`GridView`]. Unseen enemies are omitted from [`BattleView`] before serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisibilityView {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<u8>,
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

/// One line the DM speaks over the battle: played once per `number` on the voice bus, the music
/// and ambience ducked under it, its words captioned for `caption_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NarrationView {
    /// Counts the battle's narrated lines.
    pub number: u64,
    /// What it narrates (`battle_start`, `big_hit`, `critical`, `kill`, `down`, `battle_end`).
    pub moment: String,
    pub text: String,
    /// The clip's file name and where the page fetches it ([`narration_address`]).
    pub clip: String,
    pub address: String,
    /// How long the clip plays and how long its caption stays, in milliseconds.
    pub duration_ms: u32,
    pub caption_ms: u32,
    /// Milliseconds since the host made it ready, when the view was built.
    pub age_ms: u64,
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

/// The look of a scene (`assets/battle/scenes/<id>.json`, `resources.battle`): its roof cutaway
/// and post-processing. Missing settings take the page's defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneView {
    pub scene_id: String,
    /// Whether the encounter takes place outside. Unclassified scenes
    /// stay quiet at initiative, including older replay data.
    #[serde(default)]
    pub outdoors: bool,
    pub cutaway: Option<CutawaySettings>,
    pub tilt_shift: Option<TiltShiftSettings>,
    /// The colour grade (`post.grade`).
    pub grade: Option<GradeSettings>,
    /// The picture's patina (`post.patina`).
    #[serde(default)]
    pub patina: Option<PatinaSettings>,
    /// The camera's follow (`camera.follow`).
    pub follow: Option<FollowSettings>,
    /// The scene's ambience set in the sound library (`audio.ambience`).
    #[serde(default)]
    pub ambience: Option<String>,
    /// The scene's sound mix (`audio.mix`).
    #[serde(default)]
    pub mix: Option<AudioMix>,
    /// The dust the walkers kick up (`footsteps`).
    #[serde(default)]
    pub footsteps: Option<FootstepSettings>,
}

/// The dust figures kick up as they walk (`footsteps`): `strength` from 0 (none) to 1 (bare
/// earth), about half on grass.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FootstepSettings {
    pub strength: f32,
}

impl Default for FootstepSettings {
    fn default() -> Self {
        Self { strength: 1.0 }
    }
}

/// The camera following the fight: it glides to frame the active combatant with its target or
/// destination, and a manual camera move suspends it for a while.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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
/// grid and `margin_m` round it. A development option, off unless `on` (C toggles it with the
/// tool panels): the view cutaway (`view_cut`) is how the camera sees the fight, and the ruins
/// above it stay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CutawaySettings {
    pub clip_height_m: f32,
    pub margin_m: f32,
    #[serde(default)]
    pub on: bool,
}

impl Default for CutawaySettings {
    fn default() -> Self {
        Self {
            clip_height_m: 2.0,
            margin_m: 1.5,
            on: false,
        }
    }
}

/// The tilt-shift (miniature) look: a sharp band across the screen, blurred more with distance
/// above and below it. Lengths are shares of the screen height.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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

/// The picture's patina (`post.patina`), drawn in the post pass over the scene and under the
/// page's words: dust motes drifting in the light, soft shafts from the sun's side, a fine film
/// grain and a warm lens falloff at the edges. Each amount is 0 (none) to about 1; the motes,
/// shafts and grain stay off the figures (`focus::clear_of_figures`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PatinaSettings {
    pub enabled: bool,
    /// How many motes drift and how brightly they catch the light.
    pub dust: f32,
    /// A near mote's size on a 1080-line screen, in pixels (far ones are smaller).
    pub dust_px: f32,
    /// The light shafts' strength.
    pub rays: f32,
    /// The direction the sunlight comes from, in the level's space (toward the sun).
    pub sun: [f32; 3],
    /// The film grain's strength, as a share of a mid-grey.
    pub grain: f32,
    /// The lens falloff toward the corners, and its tint there (linear RGB gains).
    pub vignette: f32,
    pub edge_tint: [f32; 3],
    /// How much a pause deepens the falloff.
    pub pause_vignette: f32,
}

impl Default for PatinaSettings {
    /// A light patina: a few motes, no shafts, faint grain and a warm edge.
    fn default() -> Self {
        Self {
            enabled: true,
            dust: 0.5,
            dust_px: 5.0,
            rays: 0.0,
            sun: [-0.4, 0.8, -0.45],
            grain: 0.03,
            vignette: 0.2,
            edge_tint: [1.0, 0.88, 0.74],
            pause_vignette: 0.35,
        }
    }
}

/// The curve that brings the scene's light into the screen's range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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

/// The battle's music as the host's tempo engine directs it. The page plays it and decides
/// nothing: the cue to hold, when it changed and the one-shots to fire once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicView {
    /// The run of the tempo: a new battle, a restart, a seek or a loaded replay starts a new one;
    /// the page drops the cue and stingers of an older epoch.
    pub epoch: u64,
    pub phase: MusicPhase,
    /// The tempo's intensity, 0 to 1.
    pub intensity: f32,
    /// What plays now; `None` is silence.
    pub cue: Option<MusicCueView>,
    /// The one-shots fired in the last few seconds, oldest first.
    pub stingers: Vec<StingerView>,
}

/// The tempo engine's phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MusicPhase {
    Calm,
    Build,
    Anticipation,
    Peak,
    Release,
}

impl MusicPhase {
    pub const ALL: [Self; 5] = [
        Self::Calm,
        Self::Build,
        Self::Anticipation,
        Self::Peak,
        Self::Release,
    ];

    /// Its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Build => "build",
            Self::Anticipation => "anticipation",
            Self::Peak => "peak",
            Self::Release => "release",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|phase| phase.key() == key)
    }
}

/// The music cue that plays now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicCueView {
    /// Counts the cue changes of the epoch: the same `seq` keeps playing, never restarts.
    pub seq: u64,
    /// The music table's profile, such as `combat`.
    pub profile: String,
    /// The track's id.
    pub track: String,
    /// Where the page fetches the track ([`music_address`]).
    pub address: String,
    /// Where in the track the cue starts, in milliseconds.
    pub offset_ms: u32,
    /// How long the cue had played on the host when the view was built: the page plays from
    /// `(offset_ms + elapsed_ms) % loop_ms`, which also resyncs a reconnected page.
    pub elapsed_ms: u64,
    /// The loop's length in milliseconds; 0 is the file's length.
    pub loop_ms: u32,
    pub looping: bool,
    /// The old cue fades out and this one in over this many milliseconds.
    pub crossfade_ms: u32,
    /// The music bus gain, 0 to 1.
    pub gain: f32,
    /// The newest feed event heard when the cue was chosen: the page starts it once the dice
    /// that decide that event have landed, so the music never tells an outcome first.
    #[serde(default)]
    pub at_seq: u64,
}

/// A one-shot music sting: played once per `seq`, never replayed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StingerView {
    /// Counts the stingers of the epoch.
    pub seq: u64,
    /// The music table's stinger kind, such as `victory`.
    pub kind: String,
    pub track: String,
    /// Where the page fetches the track ([`music_address`]).
    pub address: String,
    /// The gain, 0 to 1.
    pub gain: f32,
    /// Milliseconds since it fired, when the view was built.
    pub age_ms: u64,
    /// How long the music bus ducks under it, in milliseconds.
    pub duck_ms: u32,
    /// The feed event it marks (a hero's fall, a kill, a critical hit, the battle's end): the page
    /// plays it once the dice that decide that event have landed.
    #[serde(default)]
    pub at_seq: u64,
}
