//! The five-foot rules grid of a level: the largest open floor of its collision voxels
//! (`scene.voxel.json` and `scene.voxel.bin`, read by the vendored `countersplat-assets`, whose
//! types stay in this module), or a flat grid over the level's bounds when it has none.
//!
//! Voxel files of version 1.1 and later are in world space (Y up), the space the page draws the
//! grid in. A square is open when most of its area is one floor with headroom above; each square
//! keeps its own floor height (steps, platforms, split levels), and a wall stands between two
//! adjacent squares where solid voxels lie between their centres at body height.
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::Arc;

use countersplat_assets::svo::{self, Octree};
use df_battlefield::wire::{GridSource, GridView};

use crate::limits::{
    BODY_HIGH_M, BODY_LOW_M, CLEARANCE_M, FLOOR_BAND_M, FLOOR_BIN_M, LINKED_RISE_M,
    MAXIMUM_SIDE_SQUARES, MINIMUM_WALL_STEP_M, OPEN_SHARE_PERCENT, SQUARE_M, STEP_M,
};

/// Whether a world point (metres) is inside solid voxels.
pub type Solids = Arc<dyn Fn([f32; 3]) -> bool + Send + Sync>;

/// A battlefield's rules grid on a level's floor, in world space.
#[derive(Clone)]
pub struct FloorGrid {
    cols: u16,
    rows: u16,
    origin_m: [f32; 3],
    /// Each square's floor height in metres, row by row; `None` where it has no open floor.
    heights: Vec<Option<f32>>,
    /// Each square's walls toward its `FORWARD` neighbours, one bit per direction.
    walls: Vec<u8>,
    source: GridSource,
    /// The level's solid voxels and their cell size, for walls, sight and cover; none on a flat
    /// grid, which sees across its squares only.
    solids: Option<(Solids, f32)>,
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    /// The battlefield on a level's collision voxels, with the walls between its squares.
    pub fn from_voxels(json: &[u8], bin: &[u8]) -> Result<Self, FloorError> {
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
        let columns: Vec<[f32; 3]> = octree
            .floor_cells(clearance_cells)
            .into_iter()
            .map(|[x, y, z]| {
                [
                    meta.grid_min[0] + (x as f32 + 0.5) * cell_m,
                    meta.grid_min[1] + (y as f32 + 1.0) * cell_m,
                    meta.grid_min[2] + (z as f32 + 0.5) * cell_m,
                ]
            })
            .collect();
        let grid = Self::from_floor_columns(&columns, cell_m)?;
        let (grid_min, octree) = (meta.grid_min, Arc::new(octree));
        // Points far outside the voxels saturate to cells outside them, which are empty.
        let solid = move |point: [f32; 3]| {
            octree.is_solid(std::array::from_fn(|axis| {
                ((point[axis] - grid_min[axis]) / cell_m).floor() as i32
            }))
        };
        Ok(grid.with_solids(Arc::new(solid), cell_m))
    }

    /// The grid over floor columns `[x, top of floor, z]` (world metres), each `column_m` wide,
    /// without walls. A square has a floor at the height most of its columns stand at when at
    /// least `OPEN_SHARE_PERCENT` of its area is there; the battlefield is the largest run of such
    /// squares joined by rises of at most `LINKED_RISE_M`, at most `MAXIMUM_SIDE_SQUARES` along
    /// each side. The grid's own height is the floor most of the battlefield stands on.
    pub fn from_floor_columns(columns: &[[f32; 3]], column_m: f32) -> Result<Self, FloorError> {
        let columns: Vec<&[f32; 3]> = columns
            .iter()
            .filter(|column| column.iter().all(|value| value.is_finite()))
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
        let origin = [min[0] - column_m * 0.5, min[1] - column_m * 0.5];
        // The extents are finite (the columns are), so the counts fit.
        let squares =
            |axis: usize| (((max[axis] - min[axis] + column_m) / SQUARE_M).ceil() as usize).max(1);
        let (cols, rows) = (squares(0), squares(1));
        let mut tops: Vec<Vec<f32>> = vec![Vec::new(); cols * rows];
        for column in &columns {
            let col = (((column[0] - origin[0]) / SQUARE_M) as usize).min(cols - 1);
            let row = (((column[2] - origin[1]) / SQUARE_M) as usize).min(rows - 1);
            tops[row * cols + col].push(column[1]);
        }
        let columns_per_square = (SQUARE_M / column_m).powi(2);
        let heights: Vec<Option<f32>> = tops
            .iter()
            .map(|tops| {
                let floor = main_floor_height(tops)?;
                let on_floor = tops
                    .iter()
                    .filter(|top| (*top - floor).abs() <= FLOOR_BAND_M)
                    .count();
                (on_floor as f32 * 100.0 >= OPEN_SHARE_PERCENT as f32 * columns_per_square)
                    .then_some(floor)
            })
            .collect();
        let field = battlefield(&heights, cols, rows).ok_or(FloorError::NoFloor)?;
        let floors: Vec<f32> = field.heights.iter().flatten().copied().collect();
        let floor_y = main_floor_height(&floors).ok_or(FloorError::NoFloor)?;
        Ok(Self {
            cols: field.cols as u16,
            rows: field.rows as u16,
            origin_m: [
                origin[0] + field.first_col as f32 * SQUARE_M,
                floor_y,
                origin[1] + field.first_row as f32 * SQUARE_M,
            ],
            walls: vec![0; field.heights.len()],
            heights: field.heights,
            source: GridSource::Voxels,
            solids: None,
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
            walls: vec![0; count],
            source: GridSource::Flat,
            solids: None,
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

    /// The grid as the page draws it.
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
        }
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

/// The battlefield in a grid of floor heights: the largest run of joined squares (see
/// `largest_run`), cut to at most `MAXIMUM_SIDE_SQUARES` a side around its middle, then the
/// largest run left in that cut, cropped to its own bounds. `None` when no square has a floor.
fn battlefield(heights: &[Option<f32>], cols: usize, rows: usize) -> Option<Field> {
    let largest = largest_run(heights, cols, rows);
    let (first, last) = bounds(&largest)?;
    let side = usize::from(MAXIMUM_SIDE_SQUARES);
    let mean =
        |axis: usize| largest.iter().map(|square| square[axis]).sum::<usize>() / largest.len();
    let window = |axis: usize| {
        let span = last[axis] - first[axis] + 1;
        if span <= side {
            (first[axis], span)
        } else {
            let start = mean(axis)
                .saturating_sub(side / 2)
                .clamp(first[axis], last[axis] + 1 - side);
            (start, side)
        }
    };
    let ((col0, window_cols), (row0, window_rows)) = (window(0), window(1));
    let mut cut = vec![None; window_cols * window_rows];
    for &[col, row] in &largest {
        if (col0..col0 + window_cols).contains(&col) && (row0..row0 + window_rows).contains(&row) {
            cut[(row - row0) * window_cols + (col - col0)] = heights[row * cols + col];
        }
    }
    let kept = largest_run(&cut, window_cols, window_rows);
    let (first, last) = bounds(&kept)?;
    let (field_cols, field_rows) = (last[0] - first[0] + 1, last[1] - first[1] + 1);
    let mut field = vec![None; field_cols * field_rows];
    for &[col, row] in &kept {
        field[(row - first[1]) * field_cols + (col - first[0])] = cut[row * window_cols + col];
    }
    Some(Field {
        first_col: col0 + first[0],
        first_row: row0 + first[1],
        cols: field_cols,
        rows: field_rows,
        heights: field,
    })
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
