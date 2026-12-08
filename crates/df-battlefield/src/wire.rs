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
    /// GET: the fight the host holds on a level, a [`super::BattleView`].
    pub const STATE: &str = "/battle/state/{level}";
}

/// The address of `file` (a path inside the level, such as `0_0/means_l.webp`) of `level`.
pub fn level_file_address(level: &str, file: &str) -> String {
    format!("/battle/levels/{level}/{file}")
}

/// The address of the fight the host holds on `level`.
pub fn state_address(level: &str) -> String {
    format!("/battle/state/{level}")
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
    /// One flag per square, row by row: true when the square is open floor.
    pub open: Vec<bool>,
    pub source: GridSource,
}

impl GridView {
    /// Whether square (`col`, `row`) is open floor; outside the grid is not.
    pub fn is_open(&self, col: u16, row: u16) -> bool {
        col < self.cols
            && row < self.rows
            && self
                .open
                .get(usize::from(row) * usize::from(self.cols) + usize::from(col))
                == Some(&true)
    }

    /// The world centre of square (`col`, `row`) on the floor.
    pub fn square_centre_m(&self, col: u16, row: u16) -> [f32; 3] {
        [
            self.origin_m[0] + (f32::from(col) + 0.5) * self.square_m,
            self.origin_m[1],
            self.origin_m[2] + (f32::from(row) + 0.5) * self.square_m,
        ]
    }
}

/// One combatant as the page draws it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CombatantView {
    pub id: u32,
    pub name: String,
    pub side: Side,
    pub col: u16,
    pub row: u16,
    pub hit_points: u16,
    pub maximum: u16,
    /// The rules' condition keys (`prone`, `unconscious`, `dead`, ...).
    pub conditions: Vec<String>,
}

/// The fight the host holds on one level.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BattleView {
    pub level: String,
    pub grid: GridView,
    pub round: u32,
    /// The combatant whose turn it is.
    pub active: Option<u32>,
    /// Combatant ids in initiative order.
    pub initiative: Vec<u32>,
    pub combatants: Vec<CombatantView>,
}
