//! The five-foot rules grid of a level: the largest open floor of its collision voxels
//! (`scene.voxel.json` and `scene.voxel.bin`, read by the vendored `countersplat-assets`, whose
//! types stay in this module), or a flat grid over the level's bounds when it has none.
//!
//! Voxel files of version 1.1 and later are in world space (Y up), the space the page draws the
//! grid in. A square is open when most of its area is the level's main floor with headroom above.
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use countersplat_assets::svo::{self, Octree};
use df_battlefield::wire::{GridSource, GridView};

use crate::limits::{
    CLEARANCE_M, FLOOR_BAND_M, FLOOR_BIN_M, MAXIMUM_SIDE_SQUARES, OPEN_SHARE_PERCENT, SQUARE_M,
};

/// A battlefield's rules grid on a level's floor, in world space.
#[derive(Clone, Debug, PartialEq)]
pub struct FloorGrid {
    cols: u16,
    rows: u16,
    origin_m: [f32; 3],
    open: Vec<bool>,
    source: GridSource,
}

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
    /// The largest open floor of a level's collision voxels.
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
        Self::from_floor_columns(&columns, cell_m)
    }

    /// The grid over floor columns `[x, top of floor, z]` (world metres), each `column_m` wide:
    /// the main floor is the height most columns stand at, and the grid is the largest connected
    /// run of open squares on it, at most `MAXIMUM_SIDE_SQUARES` along each side.
    pub fn from_floor_columns(columns: &[[f32; 3]], column_m: f32) -> Result<Self, FloorError> {
        let floor_y = main_floor_height(columns).ok_or(FloorError::NoFloor)?;
        let floor: Vec<[f32; 2]> = columns
            .iter()
            .filter(|column| (column[1] - floor_y).abs() <= FLOOR_BAND_M)
            .map(|column| [column[0], column[2]])
            .collect();
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for point in &floor {
            for axis in 0..2 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
        let origin = [min[0] - column_m * 0.5, min[1] - column_m * 0.5];
        // The extents are finite (the floor is not empty), so the counts fit.
        let squares =
            |axis: usize| (((max[axis] - min[axis] + column_m) / SQUARE_M).ceil() as usize).max(1);
        let (cols, rows) = (squares(0), squares(1));
        let mut counts = vec![0_u32; cols * rows];
        for point in &floor {
            let col = (((point[0] - origin[0]) / SQUARE_M) as usize).min(cols - 1);
            let row = (((point[1] - origin[1]) / SQUARE_M) as usize).min(rows - 1);
            counts[row * cols + col] += 1;
        }
        let columns_per_square = (SQUARE_M / column_m).powi(2);
        let open: Vec<bool> = counts
            .iter()
            .map(|&count| count as f32 * 100.0 >= OPEN_SHARE_PERCENT as f32 * columns_per_square)
            .collect();
        let field = battlefield(&open, cols, rows).ok_or(FloorError::NoFloor)?;
        Ok(Self {
            cols: field.cols as u16,
            rows: field.rows as u16,
            origin_m: [
                origin[0] + field.first_col as f32 * SQUARE_M,
                floor_y,
                origin[1] + field.first_row as f32 * SQUARE_M,
            ],
            open: field.open,
            source: GridSource::Voxels,
        })
    }

    /// A flat, fully open grid at the bottom of a level's world bounds, centred on them and at
    /// most `MAXIMUM_SIDE_SQUARES` along each side.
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
        let centre = |axis: usize| (bounds_min_m[axis] + bounds_max_m[axis]) * 0.5;
        Ok(Self {
            cols,
            rows,
            origin_m: [
                centre(0) - f32::from(cols) * SQUARE_M * 0.5,
                bounds_min_m[1],
                centre(2) - f32::from(rows) * SQUARE_M * 0.5,
            ],
            open: vec![true; usize::from(cols) * usize::from(rows)],
            source: GridSource::Flat,
        })
    }

    pub fn dimensions(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub fn source(&self) -> GridSource {
        self.source
    }

    /// Whether square (`col`, `row`) is open floor; outside the grid is not.
    pub fn is_open(&self, col: u16, row: u16) -> bool {
        col < self.cols
            && row < self.rows
            && self.open[usize::from(row) * usize::from(self.cols) + usize::from(col)]
    }

    /// Every open square as (column, row), row by row.
    pub fn open_squares(&self) -> Vec<(u16, u16)> {
        (0..self.rows)
            .flat_map(|row| (0..self.cols).map(move |col| (col, row)))
            .filter(|&(col, row)| self.is_open(col, row))
            .collect()
    }

    pub fn open_count(&self) -> usize {
        self.open.iter().filter(|open| **open).count()
    }

    pub fn blocked_count(&self) -> usize {
        self.open.len() - self.open_count()
    }

    /// The grid as the page draws it.
    pub fn view(&self) -> GridView {
        GridView {
            cols: self.cols,
            rows: self.rows,
            square_m: SQUARE_M,
            origin_m: self.origin_m,
            open: self.open.clone(),
            source: self.source,
        }
    }
}

/// The height most floor columns stand at: the fullest `FLOOR_BIN_M` bin (the lowest of equals),
/// refined to the median of the columns within `FLOOR_BAND_M` of its centre.
fn main_floor_height(columns: &[[f32; 3]]) -> Option<f32> {
    let mut bins: BTreeMap<i64, usize> = BTreeMap::new();
    for column in columns.iter().filter(|column| column[1].is_finite()) {
        *bins
            .entry((column[1] / FLOOR_BIN_M).floor() as i64)
            .or_default() += 1;
    }
    let mut fullest: Option<(i64, usize)> = None;
    for (&bin, &count) in &bins {
        if fullest.is_none_or(|(_, most)| count > most) {
            fullest = Some((bin, count));
        }
    }
    let centre = (fullest?.0 as f32 + 0.5) * FLOOR_BIN_M;
    let mut heights: Vec<f32> = columns
        .iter()
        .map(|column| column[1])
        .filter(|height| (height - centre).abs() <= FLOOR_BAND_M)
        .collect();
    heights.sort_by(f32::total_cmp);
    heights.get(heights.len() / 2).copied()
}

/// A rectangle of a larger grid of squares, with its open flags row by row.
struct Field {
    first_col: usize,
    first_row: usize,
    cols: usize,
    rows: usize,
    open: Vec<bool>,
}

/// The battlefield in a grid of open flags: the largest 4-connected run of open squares, cut to
/// at most `MAXIMUM_SIDE_SQUARES` a side around its middle, then the largest run left in that cut,
/// cropped to its own bounds. `None` when no square is open.
fn battlefield(open: &[bool], cols: usize, rows: usize) -> Option<Field> {
    let largest = largest_run(open, cols, rows);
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
    let mut cut = vec![false; window_cols * window_rows];
    for &[col, row] in &largest {
        if (col0..col0 + window_cols).contains(&col) && (row0..row0 + window_rows).contains(&row) {
            cut[(row - row0) * window_cols + (col - col0)] = true;
        }
    }
    let kept = largest_run(&cut, window_cols, window_rows);
    let (first, last) = bounds(&kept)?;
    let (field_cols, field_rows) = (last[0] - first[0] + 1, last[1] - first[1] + 1);
    let mut field = vec![false; field_cols * field_rows];
    for &[col, row] in &kept {
        field[(row - first[1]) * field_cols + (col - first[0])] = true;
    }
    Some(Field {
        first_col: col0 + first[0],
        first_row: row0 + first[1],
        cols: field_cols,
        rows: field_rows,
        open: field,
    })
}

/// The squares `[col, row]` of the largest 4-connected run of open squares (the first found of
/// equal runs); empty when none is open.
fn largest_run(open: &[bool], cols: usize, rows: usize) -> Vec<[usize; 2]> {
    let mut seen = vec![false; open.len()];
    let mut largest = Vec::new();
    for start in 0..open.len() {
        if !open[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut run = Vec::new();
        let mut queue = VecDeque::from([start]);
        while let Some(index) = queue.pop_front() {
            let (col, row) = (index % cols, index / cols);
            run.push([col, row]);
            let neighbours = [
                (col > 0).then(|| index - 1),
                (col + 1 < cols).then(|| index + 1),
                (row > 0).then(|| index - cols),
                (row + 1 < rows).then(|| index + cols),
            ];
            for next in neighbours.into_iter().flatten() {
                if open[next] && !seen[next] {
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
