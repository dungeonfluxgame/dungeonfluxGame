use serde::{Deserialize, Serialize};

use super::{GradeSettings, PatinaSettings};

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

/// Response payload for [`crate::wire::path::CREATOR_STAGE`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreatorStageList {
    pub stages: Vec<CreatorStageEntry>,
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

/// Fog-of-war cell state constants shared between server LoS calculation and GPU shroud upload.
pub const VIS_UNEXPLORED: u8 = 0;
pub const VIS_EXPLORED: u8 = 128;
pub const VIS_VISIBLE: u8 = 255;

/// Server-authoritative per-square visibility grid (`cols * rows` bytes, row-major) matching
/// [`GridView`]. Unseen enemies are omitted from [`crate::wire::BattleView`] before serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisibilityView {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<u8>,
}
