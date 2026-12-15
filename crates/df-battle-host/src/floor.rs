//! The five-foot rules grid of a level: the largest open floor of its collision voxels
//! (`scene.voxel.json` and `scene.voxel.bin`, read by the vendored `countersplat-assets`, whose
//! types stay in this module), or a flat grid over the level's bounds when it has none.
//!
//! Voxel files of version 1.1 and later are in world space (Y up), the space the page draws the
//! grid in. A square is open when most of its area is one floor with headroom above; each square
//! keeps its own floor height (steps, platforms, split levels) and the surface across it (slopes
//! and rubble, which the page drapes its lines over), and a wall stands between two adjacent
//! squares where solid voxels lie between their centres at body height.
//!
//! The battlefield is fitted to the place (`GridFit`, from the level's scene manifest): a window
//! of the floor about 24 squares a side, on the part with the most structure (walls, rubble,
//! steps) unless the scene pins its centre, with its squares shifted to line up with the floor's
//! walls and steps.
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::Arc;

use serde::Deserialize;

use countersplat_assets::svo::{self, Octree};
use df_battlefield::wire::{DRAPE_POINTS, GridSource, GridView};

use crate::limits::{
    ALIGNMENT_OFFSETS, BATTLEFIELD_SIDE_SQUARES, BODY_HIGH_M, BODY_LOW_M, CLEARANCE_M,
    DRAPE_BAND_M, FLOOR_BAND_M, FLOOR_BIN_M, LINKED_RISE_M, MAXIMUM_SIDE_SQUARES,
    MINIMUM_FIELD_OPEN_PERCENT, MINIMUM_WALL_STEP_M, OPEN_SHARE_PERCENT, SQUARE_M, STEP_M,
    STRUCTURE_RELIEF_CAP_M, UNSCANNED_SQUARE_SCORE,
};

/// Whether a world point (metres) is inside solid voxels.
pub type Solids = Arc<dyn Fn([f32; 3]) -> bool + Send + Sync>;

/// How a level's battlefield is fitted to its voxel floor: its scene manifest's
/// `resources.battle.grid` (`scene::grid_fit_for`). Settings left out take the defaults:
/// `BATTLEFIELD_SIDE_SQUARES` along each side, centred where the floor has the most structure.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridFit {
    /// Squares along X, at most `MAXIMUM_SIDE_SQUARES` (and the floor's own extent).
    pub cols: Option<u16>,
    /// Squares along Z, the same.
    pub rows: Option<u16>,
    /// The world point `[x, z]` (metres) the battlefield is centred on.
    pub centre_m: Option<[f32; 2]>,
}

/// A battlefield's rules grid on a level's floor, in world space.
#[derive(Clone)]
pub struct FloorGrid {
    cols: u16,
    rows: u16,
    origin_m: [f32; 3],
    /// Each square's floor height in metres, row by row; `None` where it has no open floor.
    heights: Vec<Option<f32>>,
    /// Each square's floor surface at its `DRAPE_POINTS` by `DRAPE_POINTS` points, metres above
    /// its floor (`GridView::drape_cm`); empty on a flat grid.
    drape_m: Vec<f32>,
    /// Each square's walls toward its `FORWARD` neighbours, one bit per direction.
    walls: Vec<u8>,
    source: GridSource,
    /// The level's solid voxels and their cell size, for walls, sight and cover; none on a flat
    /// grid, which sees across its squares only.
    solids: Option<(Solids, f32)>,
    /// World-space `[min, max]` AABB of the solid voxels, when known (from `from_voxels`).
    solids_bounds: Option<([f32; 3], [f32; 3])>,
}

impl fmt::Debug for FloorGrid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FloorGrid")
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("origin_m", &self.origin_m)
            .field("source", &self.source)
            .field("voxels", &self.solids.is_some())
            .finish_non_exhaustive()
    }
}

/// The neighbours a square records its walls toward, as (column, row) steps: east, south-east,
/// south and south-west. The other four are their neighbours' forward directions.
const FORWARD: [(i32, i32); 4] = [(1, 0), (1, 1), (0, 1), (-1, 1)];

/// Why no grid could be laid from the given voxels or bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloorError {
    /// `scene.voxel.json` is not voxel metadata of a supported version.
    InvalidVoxelMetadata,
    /// The voxel metadata uses the legacy (version 1.0) splat-space axes.
    LegacyVoxels,
    /// `scene.voxel.bin` does not match its metadata.
    InvalidVoxelTree,
    /// The voxels hold no floor with headroom large enough for one square.
    NoFloor,
    /// The level bounds are not finite.
    InvalidBounds,
}

impl fmt::Display for FloorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidVoxelMetadata => "the voxel metadata is invalid",
            Self::LegacyVoxels => "the voxels use the legacy splat-space axes",
            Self::InvalidVoxelTree => "the voxel tree does not match its metadata",
            Self::NoFloor => "the voxels hold no open floor",
            Self::InvalidBounds => "the level bounds are not finite",
        })
    }
}

impl std::error::Error for FloorError {}

impl FloorError {
    /// The stable key of this error, for log lines.
    pub fn key(self) -> &'static str {
        match self {
            Self::InvalidVoxelMetadata => "invalid_voxel_metadata",
            Self::LegacyVoxels => "legacy_voxels",
            Self::InvalidVoxelTree => "invalid_voxel_tree",
            Self::NoFloor => "no_floor",
            Self::InvalidBounds => "invalid_bounds",
        }
    }
}

impl FloorGrid {
    /// The battlefield on a level's collision voxels, fitted by `fit`, with the walls between its
    /// squares.
    pub fn from_voxels(json: &[u8], bin: &[u8], fit: &GridFit) -> Result<Self, FloorError> {
        let metadata: serde_json::Value =
            serde_json::from_slice(json).map_err(|_| FloorError::InvalidVoxelMetadata)?;
        if svo::uses_legacy_coordinates(&metadata).map_err(|_| FloorError::InvalidVoxelMetadata)? {
            return Err(FloorError::LegacyVoxels);
        }
        let octree =
            Octree::from_json_and_bin(json, bin).map_err(|_| FloorError::InvalidVoxelTree)?;
        let meta = &octree.meta;
        let cell_m = meta.resolution;
        // Clearance in whole cells, at least one; the resolution is positive (checked by the tree).
        let clearance_cells = (CLEARANCE_M / cell_m).ceil().max(1.0) as u32;
        // A Gaussian splat ground plane marks the voxel containing its upper tail solid, so the
        // voxel's top face `(y + 1.0) * cell_m` sits ~0.75 voxels above the visual splat surface.
        // Place the floor inside the lower quarter of the top solid voxel so boots plant flush
        // against the rendered ground on every voxelized map.
        const VOXEL_SURFACE_FRACTION: f32 = 0.25;
        let columns: Vec<[f32; 3]> = octree
            .floor_cells(clearance_cells)
            .into_iter()
            .map(|[x, y, z]| {
                [
                    meta.grid_min[0] + (x as f32 + 0.5) * cell_m,
                    meta.grid_min[1] + (y as f32 + VOXEL_SURFACE_FRACTION) * cell_m,
                    meta.grid_min[2] + (z as f32 + 0.5) * cell_m,
                ]
            })
            .collect();
        let grid = Self::from_floor_columns(&columns, cell_m, fit)?;
        let (grid_min, grid_max, octree) = (meta.grid_min, meta.grid_max, Arc::new(octree));
        // Points far outside the voxels saturate to cells outside them, which are empty.
        let solid = move |point: [f32; 3]| {
            octree.is_solid(std::array::from_fn(|axis| {
                ((point[axis] - grid_min[axis]) / cell_m).floor() as i32
            }))
        };
        let mut grid = grid.with_solids(Arc::new(solid), cell_m);
        grid.solids_bounds = Some((grid_min, grid_max));
        Ok(grid)
    }

    /// The grid over floor columns `[x, top of floor, z]` (world metres), each `column_m` wide,
    /// fitted by `fit`, without walls. A square has a floor at the height most of its columns
    /// stand at when at least `OPEN_SHARE_PERCENT` of its area is there.
    ///
    /// The battlefield is a window of `fit`'s size (no larger than the floor) centred on
    /// `fit.centre_m`, else the window with the most structure (`structure_scores`) among those
    /// with at least `MINIMUM_FIELD_OPEN_PERCENT` of their squares open. Its squares are then
    /// shifted by up to one square along each axis, in `ALIGNMENT_OFFSETS` steps, to where the
    /// most are open: walls and steps fall on square edges rather than across squares. What is
    /// kept is the largest run of squares in it joined by rises of at most `LINKED_RISE_M`,
    /// cropped to its bounds; each of its squares keeps its floor surface (`drape`). The grid's
    /// own height is the floor most of the battlefield stands on.
    pub fn from_floor_columns(
        columns: &[[f32; 3]],
        column_m: f32,
        fit: &GridFit,
    ) -> Result<Self, FloorError> {
        let columns: Vec<[f32; 3]> = columns
            .iter()
            .filter(|column| column.iter().all(|value| value.is_finite()))
            .copied()
            .collect();
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for column in &columns {
            for (axis, value) in [column[0], column[2]].into_iter().enumerate() {
                min[axis] = min[axis].min(value);
                max[axis] = max[axis].max(value);
            }
        }
        if columns.is_empty() {
            return Err(FloorError::NoFloor);
        }
        // The extents are finite (the columns are), so the counts fit.
        let squares =
            |axis: usize| (((max[axis] - min[axis] + column_m) / SQUARE_M).ceil() as usize).max(1);
        let whole = Squares {
            corner: [min[0] - column_m * 0.5, min[1] - column_m * 0.5],
            cols: squares(0),
            rows: squares(1),
        };
        let window = whole.window(fit, &columns, column_m);
        let nearby: Vec<[f32; 3]> = columns
            .into_iter()
            .filter(|column| window.reaches(column, SQUARE_M))
            .collect();
        let window = window.aligned(&nearby, column_m);
        let heights = floor_heights(&window.bin(&nearby), column_m);
        let field = battlefield(&heights, window.cols, window.rows).ok_or(FloorError::NoFloor)?;
        let corner = [
            window.corner[0] + field.first_col as f32 * SQUARE_M,
            window.corner[1] + field.first_row as f32 * SQUARE_M,
        ];
        let drape_m = drape(&nearby, corner, &field);
        let floors: Vec<f32> = field.heights.iter().flatten().copied().collect();
        let floor_y = main_floor_height(&floors).ok_or(FloorError::NoFloor)?;
        Ok(Self {
            cols: field.cols as u16,
            rows: field.rows as u16,
            origin_m: [corner[0], floor_y, corner[1]],
            walls: vec![0; field.heights.len()],
            heights: field.heights,
            drape_m,
            source: GridSource::Voxels,
            solids: None,
            solids_bounds: None,
        })
    }

    /// The grid with `solids` (cells `cell_m` wide) for its sight and cover, and a wall between
    /// each pair of adjacent squares with floors where the solids hold at a point between their
    /// centres at body height (`BODY_LOW_M` to `BODY_HIGH_M` above the higher floor).
    pub fn with_solids(mut self, solids: Solids, cell_m: f32) -> Self {
        self.find_walls(&*solids, cell_m);
        self.solids = Some((solids, cell_m));
        self
    }

    /// The solids and their cell size, when the grid has voxels.
    pub(crate) fn solids(&self) -> Option<&(Solids, f32)> {
        self.solids.as_ref()
    }

    /// World-space `[min, max]` AABB covering this grid's solid voxels (the octree's exact bounds
    /// when loaded from voxels, or the floor's footprint with generous vertical bounds otherwise).
    pub(crate) fn solids_aabb(&self) -> ([f32; 3], [f32; 3]) {
        if let Some(bounds) = self.solids_bounds {
            return bounds;
        }
        let (low_y, high_y) = self
            .height_range()
            .unwrap_or((self.origin_m[1], self.origin_m[1]));
        (
            [self.origin_m[0], low_y - 32.0, self.origin_m[2]],
            [
                self.origin_m[0] + f32::from(self.cols) * SQUARE_M,
                high_y + 64.0,
                self.origin_m[2] + f32::from(self.rows) * SQUARE_M,
            ],
        )
    }

    /// The world point `height_m` above the floor of square (`col`, `row`) at (`x`, `z`) in
    /// squares from the grid's corner (the grid's own height where the square has no floor).
    pub(crate) fn point(&self, col: u16, row: u16, x: f32, z: f32, height_m: f32) -> [f32; 3] {
        let floor = self.floor_height(col, row).unwrap_or(self.origin_m[1]);
        [
            self.origin_m[0] + x * SQUARE_M,
            floor + height_m,
            self.origin_m[2] + z * SQUARE_M,
        ]
    }

    /// The square under world point `point`, if it is on the grid.
    pub(crate) fn square_at(&self, point: [f32; 3]) -> Option<(u16, u16)> {
        let col = ((point[0] - self.origin_m[0]) / SQUARE_M).floor();
        let row = ((point[2] - self.origin_m[2]) / SQUARE_M).floor();
        let inside = (0.0..f32::from(self.cols)).contains(&col)
            && (0.0..f32::from(self.rows)).contains(&row);
        inside.then_some((col as u16, row as u16))
    }

    /// Marks the walls `solid` makes (see `with_solids`), sampling `step_m` apart.
    fn find_walls(&mut self, solid: &dyn Fn([f32; 3]) -> bool, step_m: f32) {
        let step_m = step_m.max(MINIMUM_WALL_STEP_M);
        for row in 0..self.rows {
            for col in 0..self.cols {
                let Some(here) = self.floor_height(col, row) else {
                    continue;
                };
                for (bit, (col_step, row_step)) in FORWARD.into_iter().enumerate() {
                    let next = (i32::from(col) + col_step, i32::from(row) + row_step);
                    let (Ok(next_col), Ok(next_row)) =
                        (u16::try_from(next.0), u16::try_from(next.1))
                    else {
                        continue;
                    };
                    let Some(there) = self.floor_height(next_col, next_row) else {
                        continue;
                    };
                    let floor = here.max(there);
                    let (start, end) = (self.centre(col, row), self.centre(next_col, next_row));
                    let length = (end[0] - start[0]).hypot(end[1] - start[1]);
                    let along = (length / step_m).ceil() as u32;
                    let up = ((BODY_HIGH_M - BODY_LOW_M) / step_m).ceil() as u32;
                    let blocked = (0..=along).any(|step| {
                        let t = step as f32 / along as f32;
                        let (x, z) = (
                            start[0] + (end[0] - start[0]) * t,
                            start[1] + (end[1] - start[1]) * t,
                        );
                        (0..=up).any(|level| {
                            let y = floor
                                + BODY_LOW_M
                                + (level as f32 * step_m).min(BODY_HIGH_M - BODY_LOW_M);
                            solid([x, y, z])
                        })
                    });
                    if blocked {
                        let index = self.index(col, row);
                        self.walls[index] |= 1 << bit;
                    }
                }
            }
        }
    }

    /// A flat, fully open grid at the bottom of a level's world bounds, centred on them and at
    /// most `MAXIMUM_SIDE_SQUARES` along each side, without walls.
    pub fn flat(bounds_min_m: [f32; 3], bounds_max_m: [f32; 3]) -> Result<Self, FloorError> {
        let finite = bounds_min_m
            .iter()
            .chain(&bounds_max_m)
            .all(|value| value.is_finite());
        if !finite || (0..3).any(|axis| bounds_min_m[axis] > bounds_max_m[axis]) {
            return Err(FloorError::InvalidBounds);
        }
        let squares = |axis: usize| {
            let extent = bounds_max_m[axis] - bounds_min_m[axis];
            ((extent / SQUARE_M).ceil() as u16).clamp(1, MAXIMUM_SIDE_SQUARES)
        };
        let (cols, rows) = (squares(0), squares(2));
        let count = usize::from(cols) * usize::from(rows);
        let centre = |axis: usize| (bounds_min_m[axis] + bounds_max_m[axis]) * 0.5;
        Ok(Self {
            cols,
            rows,
            origin_m: [
                centre(0) - f32::from(cols) * SQUARE_M * 0.5,
                bounds_min_m[1],
                centre(2) - f32::from(rows) * SQUARE_M * 0.5,
            ],
            heights: vec![Some(bounds_min_m[1]); count],
            drape_m: Vec::new(),
            walls: vec![0; count],
            source: GridSource::Flat,
            solids: None,
            solids_bounds: None,
        })
    }

    pub fn dimensions(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub fn source(&self) -> GridSource {
        self.source
    }

    /// The index of square (`col`, `row`), which is inside the grid.
    fn index(&self, col: u16, row: u16) -> usize {
        usize::from(row) * usize::from(self.cols) + usize::from(col)
    }

    /// The world centre of square (`col`, `row`) as `[x, z]`.
    fn centre(&self, col: u16, row: u16) -> [f32; 2] {
        [
            self.origin_m[0] + (f32::from(col) + 0.5) * SQUARE_M,
            self.origin_m[2] + (f32::from(row) + 0.5) * SQUARE_M,
        ]
    }

    /// The floor height of square (`col`, `row`) in metres; `None` where it has no open floor and
    /// outside the grid.
    pub fn floor_height(&self, col: u16, row: u16) -> Option<f32> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        self.heights[self.index(col, row)]
    }

    /// Whether square (`col`, `row`) is open floor (has a floor); outside the grid is not.
    pub fn is_open(&self, col: u16, row: u16) -> bool {
        self.floor_height(col, row).is_some()
    }

    /// Whether a wall stands between adjacent squares `from` and `to` (orthogonal or diagonal);
    /// false for squares that are not adjacent or have no floor.
    pub fn wall_between(&self, from: (u16, u16), to: (u16, u16)) -> bool {
        let step = (
            i32::from(to.0) - i32::from(from.0),
            i32::from(to.1) - i32::from(from.1),
        );
        let (start, step) = if FORWARD.contains(&step) {
            (from, step)
        } else {
            (to, (-step.0, -step.1))
        };
        let Some(bit) = FORWARD.iter().position(|forward| *forward == step) else {
            return false;
        };
        start.0 < self.cols
            && start.1 < self.rows
            && self.walls[self.index(start.0, start.1)] & (1 << bit) != 0
    }

    /// Every open square as (column, row), row by row.
    pub fn open_squares(&self) -> Vec<(u16, u16)> {
        (0..self.rows)
            .flat_map(|row| (0..self.cols).map(move |col| (col, row)))
            .filter(|&(col, row)| self.is_open(col, row))
            .collect()
    }

    pub fn open_count(&self) -> usize {
        self.heights.iter().flatten().count()
    }

    pub fn blocked_count(&self) -> usize {
        self.heights.len() - self.open_count()
    }

    /// The lowest and highest floor of the grid; `None` when no square has one.
    pub fn height_range(&self) -> Option<(f32, f32)> {
        let mut floors = self.heights.iter().flatten();
        let first = *floors.next()?;
        Some(floors.fold((first, first), |(low, high), &floor| {
            (low.min(floor), high.max(floor))
        }))
    }

    /// How many floor levels the grid has: runs of floor heights each within `STEP_M` of the
    /// next.
    pub fn level_count(&self) -> usize {
        let mut floors: Vec<f32> = self.heights.iter().flatten().copied().collect();
        floors.sort_by(f32::total_cmp);
        if floors.is_empty() {
            return 0;
        }
        1 + floors
            .windows(2)
            .filter(|pair| pair[1] - pair[0] > STEP_M)
            .count()
    }

    /// How many pairs of adjacent squares have a wall between them.
    pub fn wall_count(&self) -> usize {
        self.walls
            .iter()
            .map(|bits| bits.count_ones() as usize)
            .sum()
    }

    /// The grid as the page draws it, without its drape: that never changes during a battle, so
    /// it goes to the page once, in the level list (`drape_cm`).
    pub fn view(&self) -> GridView {
        let mut walls = Vec::new();
        for row in 0..self.rows {
            for col in 0..self.cols {
                for (bit, (col_step, row_step)) in FORWARD.into_iter().enumerate() {
                    if self.walls[self.index(col, row)] & (1 << bit) != 0 {
                        // A wall is only marked toward a square inside the grid.
                        let to_col = (i32::from(col) + col_step) as u16;
                        let to_row = (i32::from(row) + row_step) as u16;
                        walls.push([col, row, to_col, to_row]);
                    }
                }
            }
        }
        GridView {
            cols: self.cols,
            rows: self.rows,
            square_m: SQUARE_M,
            origin_m: self.origin_m,
            heights: self.heights.clone(),
            walls,
            source: self.source,
            drape_cm: Vec::new(),
        }
    }

    /// The floor surface across each square, as `GridView::drape_cm` lays it out; empty on a flat
    /// grid.
    pub fn drape_cm(&self) -> Vec<i8> {
        // Centimetres within the drape band, which is far inside an `i8`.
        self.drape_m
            .iter()
            .map(|offset| (offset * 100.0).round().clamp(-127.0, 127.0) as i8)
            .collect()
    }
}

/// The height most of `tops` stand at: the fullest `FLOOR_BIN_M` bin (the lowest of equals),
/// refined to the median of the tops within `FLOOR_BAND_M` of its centre. `None` when no top is
/// finite.
fn main_floor_height(tops: &[f32]) -> Option<f32> {
    let mut bins: BTreeMap<i64, usize> = BTreeMap::new();
    for top in tops.iter().filter(|top| top.is_finite()) {
        *bins.entry((top / FLOOR_BIN_M).floor() as i64).or_default() += 1;
    }
    let mut fullest: Option<(i64, usize)> = None;
    for (&bin, &count) in &bins {
        if fullest.is_none_or(|(_, most)| count > most) {
            fullest = Some((bin, count));
        }
    }
    let centre = (fullest?.0 as f32 + 0.5) * FLOOR_BIN_M;
    let mut near: Vec<f32> = tops
        .iter()
        .copied()
        .filter(|top| (top - centre).abs() <= FLOOR_BAND_M)
        .collect();
    near.sort_by(f32::total_cmp);
    near.get(near.len() / 2).copied()
}

/// A rectangle of a larger grid of squares, with its floor heights row by row.
struct Field {
    first_col: usize,
    first_row: usize,
    cols: usize,
    rows: usize,
    heights: Vec<Option<f32>>,
}

/// The battlefield in a window's floor heights: the largest run of joined squares (see
/// `largest_run`), cropped to its own bounds. `None` when no square has a floor.
fn battlefield(heights: &[Option<f32>], cols: usize, rows: usize) -> Option<Field> {
    let kept = largest_run(heights, cols, rows);
    let (first, last) = bounds(&kept)?;
    let (field_cols, field_rows) = (last[0] - first[0] + 1, last[1] - first[1] + 1);
    let mut field = vec![None; field_cols * field_rows];
    for &[col, row] in &kept {
        field[(row - first[1]) * field_cols + (col - first[0])] = heights[row * cols + col];
    }
    Some(Field {
        first_col: first[0],
        first_row: first[1],
        cols: field_cols,
        rows: field_rows,
        heights: field,
    })
}

/// A rectangle of squares on the floor: its world corner `[x, z]` (the least of both) and its
/// size.
#[derive(Debug, Clone, Copy)]
struct Squares {
    corner: [f32; 2],
    cols: usize,
    rows: usize,
}

impl Squares {
    /// `columns` by the square they stand in, row by row; columns outside are left out.
    fn bin(&self, columns: &[[f32; 3]]) -> Vec<Vec<[f32; 3]>> {
        let mut squares = vec![Vec::new(); self.cols * self.rows];
        for column in columns {
            let col = ((column[0] - self.corner[0]) / SQUARE_M).floor();
            let row = ((column[2] - self.corner[1]) / SQUARE_M).floor();
            if col >= 0.0 && row >= 0.0 && (col as usize) < self.cols && (row as usize) < self.rows
            {
                squares[row as usize * self.cols + col as usize].push(*column);
            }
        }
        squares
    }

    /// Whether `column` stands within `margin_m` of the rectangle.
    fn reaches(&self, column: &[f32; 3], margin_m: f32) -> bool {
        let inside = |value: f32, start: f32, count: usize| {
            (start - margin_m..start + count as f32 * SQUARE_M + margin_m).contains(&value)
        };
        inside(column[0], self.corner[0], self.cols) && inside(column[2], self.corner[1], self.rows)
    }

    /// The window of this floor (all of it) the battlefield is laid in: `fit`'s size, no larger
    /// than the floor, centred on `fit.centre_m` or where `structure_scores` sum highest among
    /// windows at least `MINIMUM_FIELD_OPEN_PERCENT` open (of all windows when none is).
    fn window(&self, fit: &GridFit, columns: &[[f32; 3]], column_m: f32) -> Self {
        let side = |wanted: Option<u16>, whole: usize| {
            let wanted = wanted
                .unwrap_or(BATTLEFIELD_SIDE_SQUARES)
                .clamp(1, MAXIMUM_SIDE_SQUARES);
            usize::from(wanted).min(whole)
        };
        let (cols, rows) = (side(fit.cols, self.cols), side(fit.rows, self.rows));
        let (first_col, first_row) = match fit.centre_m {
            Some(centre) => {
                let first = |axis: usize, count: usize, whole: usize| {
                    let start = (centre[axis] - self.corner[axis]) / SQUARE_M - count as f32 * 0.5;
                    // Rounded and clamped into the floor: a far centre is its nearest window.
                    (start.round().max(0.0) as usize).min(whole - count)
                };
                (first(0, cols, self.cols), first(1, rows, self.rows))
            }
            None => self.most_structure(columns, column_m, cols, rows),
        };
        Self {
            corner: [
                self.corner[0] + first_col as f32 * SQUARE_M,
                self.corner[1] + first_row as f32 * SQUARE_M,
            ],
            cols,
            rows,
        }
    }

    /// The first square (column, row) of the `cols` by `rows` window whose `structure_scores`
    /// sum highest, among windows with at least `MINIMUM_FIELD_OPEN_PERCENT` of their squares
    /// open when any has (the first found of equals), then moved to centre on the structure in it
    /// (the middle of its squares weighted by their positive scores): a place smaller than the
    /// window lies in its middle, not at an edge.
    fn most_structure(
        &self,
        columns: &[[f32; 3]],
        column_m: f32,
        cols: usize,
        rows: usize,
    ) -> (usize, usize) {
        let squares = self.bin(columns);
        let open: Vec<f32> = floor_heights(&squares, column_m)
            .iter()
            .map(|floor| if floor.is_some() { 1.0 } else { 0.0 })
            .collect();
        let scores = structure_scores(&squares, self.cols, self.rows, column_m);
        let (score_sums, open_sums) = (
            summed_area(&scores, self.cols, self.rows),
            summed_area(&open, self.cols, self.rows),
        );
        let sum = |sums: &[f64], col: usize, row: usize| {
            let at = |col: usize, row: usize| sums[row * (self.cols + 1) + col];
            at(col + cols, row + rows) - at(col, row + rows) - at(col + cols, row) + at(col, row)
        };
        let mut best: Option<(f64, (usize, usize))> = None;
        let mut best_open: Option<(f64, (usize, usize))> = None;
        for row in 0..=self.rows - rows {
            for col in 0..=self.cols - cols {
                let score = sum(&score_sums, col, row);
                if best.is_none_or(|(most, _)| score > most) {
                    best = Some((score, (col, row)));
                }
                let open_percent = sum(&open_sums, col, row) * 100.0 / (cols * rows) as f64;
                if open_percent >= f64::from(MINIMUM_FIELD_OPEN_PERCENT)
                    && best_open.is_none_or(|(most, _)| score > most)
                {
                    best_open = Some((score, (col, row)));
                }
            }
        }
        let (first_col, first_row) = best_open.or(best).map_or((0, 0), |(_, first)| first);
        let (mut weight, mut middle) = (0.0, [0.0, 0.0]);
        for row in first_row..first_row + rows {
            for col in first_col..first_col + cols {
                let score = f64::from(scores[row * self.cols + col].max(0.0));
                weight += score;
                middle[0] += score * (col as f64 + 0.5);
                middle[1] += score * (row as f64 + 0.5);
            }
        }
        if weight <= 0.0 {
            return (first_col, first_row);
        }
        // Rounded and clamped into the floor; the middle lies inside the window.
        let centred = |middle: f64, count: usize, whole: usize| {
            ((middle / weight - count as f64 * 0.5).round().max(0.0) as usize).min(whole - count)
        };
        (
            centred(middle[0], cols, self.cols),
            centred(middle[1], rows, self.rows),
        )
    }

    /// This window shifted by up to one square toward -X, then toward -Z, in steps of a share of
    /// a square (`ALIGNMENT_OFFSETS`, no finer than a column), to where the most `columns` stand
    /// on the floor of an open square (unshifted among equals): squares split by a wall or a step
    /// are closed or hold columns off their floor, so walls and steps come to lie on edges.
    fn aligned(self, columns: &[[f32; 3]], column_m: f32) -> Self {
        let step_m = column_m.max(SQUARE_M / f32::from(ALIGNMENT_OFFSETS));
        let offsets = ((SQUARE_M / step_m).round() as u16).clamp(1, ALIGNMENT_OFFSETS);
        let open = |window: &Self| {
            let squares = window.bin(columns);
            floor_heights(&squares, column_m)
                .iter()
                .zip(&squares)
                .filter_map(|(floor, columns)| {
                    let floor = (*floor)?;
                    Some(
                        columns
                            .iter()
                            .filter(|column| (column[1] - floor).abs() <= FLOOR_BAND_M)
                            .count(),
                    )
                })
                .sum::<usize>()
        };
        let mut best = self;
        for axis in 0..2 {
            let unshifted = best;
            let mut most = open(&unshifted);
            for offset in 1..offsets {
                let mut shifted = unshifted;
                shifted.corner[axis] -= f32::from(offset) * step_m;
                let count = open(&shifted);
                if count > most {
                    (most, best) = (count, shifted);
                }
            }
        }
        best
    }
}

/// Each square's floor height from the columns standing in it (`Squares::bin`): the height most
/// of them stand at (`main_floor_height`) when at least `OPEN_SHARE_PERCENT` of the square's area
/// is within `FLOOR_BAND_M` of it, else `None`.
fn floor_heights(squares: &[Vec<[f32; 3]>], column_m: f32) -> Vec<Option<f32>> {
    let columns_per_square = (SQUARE_M / column_m).powi(2);
    let mut tops = Vec::new();
    squares
        .iter()
        .map(|columns| {
            tops.clear();
            tops.extend(columns.iter().map(|column| column[1]));
            let floor = main_floor_height(&tops)?;
            let on_floor = tops
                .iter()
                .filter(|top| (*top - floor).abs() <= FLOOR_BAND_M)
                .count();
            (on_floor as f32 * 100.0 >= OPEN_SHARE_PERCENT as f32 * columns_per_square)
                .then_some(floor)
        })
        .collect()
}

/// How much structure each square of a `cols` by `rows` floor has, for choosing where the
/// battlefield goes: the relief over it and its eight neighbours (the highest less the lowest
/// column top), up to `STRUCTURE_RELIEF_CAP_M`; `UNSCANNED_SQUARE_SCORE` where less than half the
/// square has columns.
fn structure_scores(
    squares: &[Vec<[f32; 3]>],
    cols: usize,
    rows: usize,
    column_m: f32,
) -> Vec<f32> {
    let half_square = (SQUARE_M / column_m).powi(2) * 0.5;
    let ranges: Vec<Option<(f32, f32)>> = squares
        .iter()
        .map(|columns| {
            columns.iter().fold(None, |range, column| {
                let (low, high) = range.unwrap_or((column[1], column[1]));
                Some((low.min(column[1]), high.max(column[1])))
            })
        })
        .collect();
    (0..rows)
        .flat_map(|row| (0..cols).map(move |col| (col, row)))
        .map(|(col, row)| {
            if (squares[row * cols + col].len() as f32) < half_square {
                return UNSCANNED_SQUARE_SCORE;
            }
            let mut relief: Option<(f32, f32)> = None;
            for near_row in row.saturating_sub(1)..(row + 2).min(rows) {
                for near_col in col.saturating_sub(1)..(col + 2).min(cols) {
                    if let Some((low, high)) = ranges[near_row * cols + near_col] {
                        let (least, most) = relief.unwrap_or((low, high));
                        relief = Some((least.min(low), most.max(high)));
                    }
                }
            }
            relief.map_or(0.0, |(low, high)| (high - low).min(STRUCTURE_RELIEF_CAP_M))
        })
        .collect()
}

/// The summed-area table of `values` (`cols` by `rows`, row by row): entry (col, row) of the
/// `cols + 1` by `rows + 1` table is the sum of the values above and left of it.
fn summed_area(values: &[f32], cols: usize, rows: usize) -> Vec<f64> {
    let mut sums = vec![0.0; (cols + 1) * (rows + 1)];
    for row in 0..rows {
        for col in 0..cols {
            sums[(row + 1) * (cols + 1) + col + 1] = f64::from(values[row * cols + col])
                + sums[row * (cols + 1) + col + 1]
                + sums[(row + 1) * (cols + 1) + col]
                - sums[row * (cols + 1) + col];
        }
    }
    sums
}

/// The floor surface of each open square of `field` (whose square (0, 0) has world corner
/// `corner`) at its `DRAPE_POINTS` by `DRAPE_POINTS` drape points, in metres above its floor
/// (`GridView::drape_cm`'s layout): the median top of the `columns` within half a point spacing
/// of the point, each way, and within `DRAPE_BAND_M` of the floor; 0 where there are none.
fn drape(columns: &[[f32; 3]], corner: [f32; 2], field: &Field) -> Vec<f32> {
    let points = usize::from(DRAPE_POINTS);
    let spacing_m = SQUARE_M / (points - 1) as f32;
    let reach_m = spacing_m * 0.5;
    // The columns by square, with one square of margin around the field.
    let around = Squares {
        corner: [corner[0] - SQUARE_M, corner[1] - SQUARE_M],
        cols: field.cols + 2,
        rows: field.rows + 2,
    };
    let by_square = around.bin(columns);
    // The squares of `around` whose area comes within `reach_m` of `value` along one axis.
    let touching = |value: f32, start: f32, count: usize| {
        let square = |value: f32| ((value - start) / SQUARE_M).floor().max(0.0) as usize;
        square(value - reach_m)..=square(value + reach_m).min(count - 1)
    };
    let mut drape = vec![0.0; field.heights.len() * points * points];
    let mut near = Vec::new();
    for row in 0..field.rows {
        for col in 0..field.cols {
            let square = row * field.cols + col;
            let Some(floor) = field.heights[square] else {
                continue;
            };
            for z in 0..points {
                for x in 0..points {
                    let point = [
                        corner[0] + (col as f32 + x as f32 / (points - 1) as f32) * SQUARE_M,
                        corner[1] + (row as f32 + z as f32 / (points - 1) as f32) * SQUARE_M,
                    ];
                    near.clear();
                    for near_row in touching(point[1], around.corner[1], around.rows) {
                        for near_col in touching(point[0], around.corner[0], around.cols) {
                            near.extend(
                                by_square[near_row * around.cols + near_col]
                                    .iter()
                                    .filter(|column| {
                                        (column[0] - point[0]).abs() <= reach_m
                                            && (column[2] - point[1]).abs() <= reach_m
                                            && (column[1] - floor).abs() <= DRAPE_BAND_M
                                    })
                                    .map(|column| column[1]),
                            );
                        }
                    }
                    if near.is_empty() {
                        continue;
                    }
                    let middle = near.len() / 2;
                    let (_, median, _) = near.select_nth_unstable_by(middle, f32::total_cmp);
                    drape[(square * points + z) * points + x] = *median - floor;
                }
            }
        }
    }
    drape
}

/// The squares `[col, row]` of the largest run of squares with floors, joined orthogonally where
/// their floors differ by at most `LINKED_RISE_M` (the first found of equal runs); empty when no
/// square has a floor.
fn largest_run(heights: &[Option<f32>], cols: usize, rows: usize) -> Vec<[usize; 2]> {
    let mut seen = vec![false; heights.len()];
    let mut largest = Vec::new();
    for start in 0..heights.len() {
        if heights[start].is_none() || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut run = Vec::new();
        let mut queue = VecDeque::from([start]);
        while let Some(index) = queue.pop_front() {
            let (col, row) = (index % cols, index / cols);
            run.push([col, row]);
            let Some(here) = heights[index] else {
                continue;
            };
            let neighbours = [
                (col > 0).then(|| index - 1),
                (col + 1 < cols).then(|| index + 1),
                (row > 0).then(|| index - cols),
                (row + 1 < rows).then(|| index + cols),
            ];
            for next in neighbours.into_iter().flatten() {
                let joined =
                    heights[next].is_some_and(|there| (there - here).abs() <= LINKED_RISE_M);
                if joined && !seen[next] {
                    seen[next] = true;
                    queue.push_back(next);
                }
            }
        }
        if run.len() > largest.len() {
            largest = run;
        }
    }
    largest
}

/// The smallest and largest column and row of `squares`; `None` when empty.
fn bounds(squares: &[[usize; 2]]) -> Option<([usize; 2], [usize; 2])> {
    let first = squares.first()?;
    Some(
        squares
            .iter()
            .fold((*first, *first), |(low, high), square| {
                (
                    [low[0].min(square[0]), low[1].min(square[1])],
                    [high[0].max(square[0]), high[1].max(square[1])],
                )
            }),
    )
}
