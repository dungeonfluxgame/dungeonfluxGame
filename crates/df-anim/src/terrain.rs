//! Ground the feet and ragdolls meet: the [`TerrainSurface`] port (height, normal and
//! walkability under any point) and the built-in flat, ramp, stair, uneven and height-field
//! surfaces. A battlefield grid wires in by filling a [`HeightFieldSurface`] or implementing
//! the trait over its own cells.
use df_rig::Vec3;

/// The ground under one point: its height, its unit normal (pointing up), and whether a figure
/// may stand on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    pub height_y_m: f32,
    pub normal: Vec3,
    pub walkable: bool,
}

/// Ground a figure stands on: sampled straight down at world `x`, `z` (metres).
pub trait TerrainSurface {
    fn sample(&self, x: f32, z: f32) -> SurfaceHit;
}

/// Steepest ground (radians) a figure still stands on.
const WALKABLE_SLOPE_RAD: f32 = std::f32::consts::FRAC_PI_4;

fn hit_from_gradient(height_y_m: f32, slope_x: f32, slope_z: f32) -> SurfaceHit {
    let normal = Vec3::new(-slope_x, 1.0, -slope_z)
        .normalized()
        .unwrap_or(Vec3::UP);
    SurfaceHit {
        height_y_m,
        normal,
        walkable: normal.y >= WALKABLE_SLOPE_RAD.cos(),
    }
}

/// Level ground at `height_y_m`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlatSurface {
    pub height_y_m: f32,
}

impl TerrainSurface for FlatSurface {
    fn sample(&self, _x: f32, _z: f32) -> SurfaceHit {
        hit_from_gradient(self.height_y_m, 0.0, 0.0)
    }
}

/// A plane through the origin rising at `slope_rad` toward heading `yaw_rad` (0 is +Z, a
/// quarter turn is +X).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RampSurface {
    pub slope_rad: f32,
    pub yaw_rad: f32,
}

impl TerrainSurface for RampSurface {
    fn sample(&self, x: f32, z: f32) -> SurfaceHit {
        let (uphill_x, uphill_z) = self.yaw_rad.sin_cos();
        let rise = self.slope_rad.tan();
        hit_from_gradient(
            rise * (x * uphill_x + z * uphill_z),
            rise * uphill_x,
            rise * uphill_z,
        )
    }
}

/// A flight of `step_count` steps rising toward heading `yaw_rad` (0 is +Z), its first riser
/// on the line through the origin square to that heading; level ground before it and a level
/// landing after the last step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StairSurface {
    pub step_height_m: f32,
    pub tread_depth_m: f32,
    pub yaw_rad: f32,
    pub step_count: u32,
}

impl StairSurface {
    /// How far along the stairs' heading `x`, `z` lies from the first riser.
    pub fn along_m(&self, x: f32, z: f32) -> f32 {
        let (uphill_x, uphill_z) = self.yaw_rad.sin_cos();
        x * uphill_x + z * uphill_z
    }
}

impl TerrainSurface for StairSurface {
    fn sample(&self, x: f32, z: f32) -> SurfaceHit {
        let along = self.along_m(x, z);
        let steps = if along < 0.0 || self.tread_depth_m <= 0.0 {
            0.0
        } else {
            ((along / self.tread_depth_m).floor() + 1.0).min(self.step_count as f32)
        };
        hit_from_gradient(steps * self.step_height_m, 0.0, 0.0)
    }
}

/// Smooth rolling ground: crossed sine bumps of `amplitude_m` and `wavelength_m`, laid out by
/// `seed`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnevenSurface {
    pub amplitude_m: f32,
    pub wavelength_m: f32,
    pub seed: u64,
}

impl TerrainSurface for UnevenSurface {
    fn sample(&self, x: f32, z: f32) -> SurfaceHit {
        let k = std::f32::consts::TAU / self.wavelength_m.max(0.05);
        let phase =
            |shift: u32| ((self.seed >> shift) & 0xFFFF) as f32 / 65_536.0 * std::f32::consts::TAU;
        let (a, b, c) = (phase(0), phase(16), phase(32));
        let amp = self.amplitude_m;
        let height = amp * ((k * x + a).sin() * (k * z + b).cos())
            + 0.5 * amp * (0.5 * k * (x + z) + c).sin();
        let slope_x = amp * k * (k * x + a).cos() * (k * z + b).cos()
            + 0.25 * amp * k * (0.5 * k * (x + z) + c).cos();
        let slope_z = -amp * k * (k * x + a).sin() * (k * z + b).sin()
            + 0.25 * amp * k * (0.5 * k * (x + z) + c).cos();
        hit_from_gradient(height, slope_x, slope_z)
    }
}

/// Heights on a regular grid, read bilinearly: `columns` along x by `rows` along z, `cell_m`
/// apart, its first sample at (`origin_x`, `origin_z`); outside it the edge heights continue.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightFieldSurface {
    origin_x: f32,
    origin_z: f32,
    cell_m: f32,
    columns: usize,
    rows: usize,
    heights: Vec<f32>,
}

impl HeightFieldSurface {
    /// The field of `heights` (row by row, `columns` each); `None` unless there are at least
    /// two rows and columns, `heights` has exactly `columns x rows` finite values and `cell_m`
    /// is positive.
    pub fn new(
        origin_x: f32,
        origin_z: f32,
        cell_m: f32,
        columns: usize,
        heights: Vec<f32>,
    ) -> Option<Self> {
        let rows = heights.len().checked_div(columns)?;
        let valid = columns >= 2
            && rows >= 2
            && columns * rows == heights.len()
            && cell_m.is_finite()
            && cell_m > 0.0
            && heights.iter().all(|height| height.is_finite());
        valid.then_some(Self {
            origin_x,
            origin_z,
            cell_m,
            columns,
            rows,
            heights,
        })
    }

    /// `surface` sampled on a square of half-width `half_extent_m` around `center_x`,
    /// `center_z`, every `cell_m`.
    pub fn sampled(
        surface: &dyn TerrainSurface,
        center_x: f32,
        center_z: f32,
        half_extent_m: f32,
        cell_m: f32,
    ) -> Option<Self> {
        let cell_m = if cell_m.is_finite() {
            cell_m.max(0.01)
        } else {
            0.05
        };
        let half_extent_m = if half_extent_m.is_finite() {
            half_extent_m.clamp(cell_m, 64.0)
        } else {
            4.0
        };
        let count = (2.0 * half_extent_m / cell_m).ceil() as usize + 1;
        let (origin_x, origin_z) = (center_x - half_extent_m, center_z - half_extent_m);
        let heights = (0..count * count)
            .map(|index| {
                let (column, row) = (index % count, index / count);
                surface
                    .sample(
                        origin_x + column as f32 * cell_m,
                        origin_z + row as f32 * cell_m,
                    )
                    .height_y_m
            })
            .collect();
        Self::new(origin_x, origin_z, cell_m, count, heights)
    }

    pub fn origin(&self) -> (f32, f32) {
        (self.origin_x, self.origin_z)
    }

    pub fn cell_m(&self) -> f32 {
        self.cell_m
    }

    /// Samples along x, along z.
    pub fn size(&self) -> (usize, usize) {
        (self.columns, self.rows)
    }

    /// The height at grid sample `column`, `row` (clamped into the grid).
    pub fn height_at(&self, column: usize, row: usize) -> f32 {
        let column = column.min(self.columns - 1);
        let row = row.min(self.rows - 1);
        self.heights[row * self.columns + column]
    }

    fn bilinear(&self, x: f32, z: f32) -> f32 {
        let fx = ((x - self.origin_x) / self.cell_m).clamp(0.0, (self.columns - 1) as f32);
        let fz = ((z - self.origin_z) / self.cell_m).clamp(0.0, (self.rows - 1) as f32);
        let (column, row) = (fx.floor() as usize, fz.floor() as usize);
        let (sx, sz) = (fx - column as f32, fz - row as f32);
        let low = self.height_at(column, row) * (1.0 - sx) + self.height_at(column + 1, row) * sx;
        let high =
            self.height_at(column, row + 1) * (1.0 - sx) + self.height_at(column + 1, row + 1) * sx;
        low * (1.0 - sz) + high * sz
    }
}

impl TerrainSurface for HeightFieldSurface {
    fn sample(&self, x: f32, z: f32) -> SurfaceHit {
        let step = self.cell_m * 0.5;
        let slope_x = (self.bilinear(x + step, z) - self.bilinear(x - step, z)) / (2.0 * step);
        let slope_z = (self.bilinear(x, z + step) - self.bilinear(x, z - step)) / (2.0 * step);
        hit_from_gradient(self.bilinear(x, z), slope_x, slope_z)
    }
}
