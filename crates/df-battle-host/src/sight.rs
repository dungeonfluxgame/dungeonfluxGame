//! The floor grid as the battle scripts see it (`df_battle_script::BattleGrid`, the `host.grid`
//! calls): open squares are the level's open floor. On a grid without voxels, a square that is not
//! open floor (a wall, a crate, a drop) blocks sight and gives cover.
//!
//! Line of sight runs from the centre of one square to the centre of the other. Cover follows the
//! grid reading of SRD 5.2.1 "Cover": from the attacker's best corner, lines are traced to the four
//! corners of the target's square; none blocked is no cover, one or two half cover, three
//! three-quarters cover, and four total cover. A line along an edge or through a corner is
//! blocked only where every square it touches there is blocked.
//!
//! On a grid with the level's voxels, sight and cover are traced in 3D through them: from eyes a
//! given height above the attacker's floor to points a given height above the target's floor
//! (`cover3d`, `sight3d`; the 2D calls use `STANDING_EYE_M` for both), so a low wall can be seen
//! over, a ledge hides what is below it and a pillar gives cover. The corners are drawn
//! `CORNER_INSET_SHARE` in toward their squares' middles, and the parts of a line inside the two
//! ends' own squares do not count. A grid without voxels traces its squares only.
use df_battle_script::{BattleGrid, Cover, GridSquare};

use crate::floor::FloorGrid;
use crate::limits::{CORNER_INSET_SHARE, SIGHT_SAMPLES_PER_SQUARE, SIGHT_STEP_M, STANDING_EYE_M};

/// A sample this close to a square's edge is on the edge, in squares.
const EDGE: f64 = 1e-6;

/// Hard upper bound on samples evaluated along any single 3D visibility ray (`ray_blocked`).
pub(crate) const MAX_RAY_SAMPLES: u32 = 4_096;

impl BattleGrid for FloorGrid {
    fn size(&self) -> (u16, u16) {
        self.dimensions()
    }

    fn open(&self, col: u16, row: u16) -> bool {
        self.is_open(col, row)
    }

    fn cover(&self, from: GridSquare, to: GridSquare) -> Cover {
        if self.solids().is_some() {
            return self.cover3d(from, STANDING_EYE_M, to, STANDING_EYE_M);
        }
        if from == to {
            return Cover::None;
        }
        let corners = |(col, row): GridSquare| {
            let (x, y) = (f64::from(col), f64::from(row));
            [[x, y], [x + 1.0, y], [x, y + 1.0], [x + 1.0, y + 1.0]]
        };
        let fewest_blocked = corners(from)
            .into_iter()
            .map(|origin| {
                corners(to)
                    .into_iter()
                    .filter(|&corner| self.blocked_between(origin, corner, from, to))
                    .count()
            })
            .min()
            .unwrap_or(0);
        cover_of(fewest_blocked)
    }

    fn line_of_sight(&self, from: GridSquare, to: GridSquare) -> bool {
        if self.solids().is_some() {
            return self.sight3d(from, STANDING_EYE_M, to, STANDING_EYE_M);
        }
        let centre = |(col, row): GridSquare| [f64::from(col) + 0.5, f64::from(row) + 0.5];
        !self.blocked_between(centre(from), centre(to), from, to)
    }

    fn height(&self, col: u16, row: u16) -> Option<f32> {
        self.floor_height(col, row)
    }

    fn wall(&self, from: GridSquare, to: GridSquare) -> bool {
        self.wall_between(from, to)
    }

    fn cover3d(&self, from: GridSquare, from_h: f32, to: GridSquare, to_h: f32) -> Cover {
        if self.solids().is_none() {
            return self.cover(from, to);
        }
        if from == to {
            return Cover::None;
        }
        let corners = |(col, row): GridSquare, height_m: f32| {
            let (x, z) = (f32::from(col), f32::from(row));
            let (near, far) = (CORNER_INSET_SHARE, 1.0 - CORNER_INSET_SHARE);
            [[near, near], [far, near], [near, far], [far, far]]
                .map(|[dx, dz]| self.point(col, row, x + dx, z + dz, height_m))
        };
        // The fewest lines blocked from any eye. An eye stops counting once it cannot beat the
        // best so far, and none can beat an eye with every line clear: an unblocked line samples
        // its whole length, a third of a tick on a large voxel floor (measured 2026-12-08).
        let targets = corners(to, to_h);
        let mut fewest_blocked = targets.len();
        for eye in corners(from, from_h) {
            let mut blocked = 0;
            for &corner in &targets {
                if blocked >= fewest_blocked {
                    break;
                }
                if self.ray_blocked(eye, corner, from, to) {
                    blocked += 1;
                }
            }
            fewest_blocked = fewest_blocked.min(blocked);
            if fewest_blocked == 0 {
                break;
            }
        }
        cover_of(fewest_blocked)
    }

    fn sight3d(&self, from: GridSquare, from_h: f32, to: GridSquare, to_h: f32) -> bool {
        if self.solids().is_none() {
            return self.line_of_sight(from, to);
        }
        let centre = |(col, row): GridSquare, height_m: f32| {
            self.point(
                col,
                row,
                f32::from(col) + 0.5,
                f32::from(row) + 0.5,
                height_m,
            )
        };
        !self.ray_blocked(centre(from, from_h), centre(to, to_h), from, to)
    }
}

/// The cover the SRD corner method gives when `blocked` of the four lines are blocked.
fn cover_of(blocked: usize) -> Cover {
    match blocked {
        0 => Cover::None,
        1 | 2 => Cover::Half,
        3 => Cover::ThreeQuarters,
        _ => Cover::Total,
    }
}

/// Clips segment `[start, end]` to the axis-aligned box `[min, max]` using `f64` slab
/// intersection, returning the clamped parametric interval `(t_min, t_max) ⊆ [0.0, 1.0]` or
/// `None` if disjoint.
fn clip_segment_aabb(
    start: [f32; 3],
    end: [f32; 3],
    min: [f32; 3],
    max: [f32; 3],
) -> Option<(f64, f64)> {
    let mut t_min = 0.0_f64;
    let mut t_max = 1.0_f64;
    for axis in 0..3 {
        let s = f64::from(start[axis]);
        let e = f64::from(end[axis]);
        let lo = f64::from(min[axis]);
        let hi = f64::from(max[axis]);
        let d = e - s;
        if d == 0.0 {
            if s < lo || s > hi {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            if !inv.is_finite() {
                if s < lo || s > hi {
                    return None;
                }
                continue;
            }
            let mut t0 = (lo - s) * inv;
            let mut t1 = (hi - s) * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            t_min = t_min.max(t0);
            t_max = t_max.min(t1);
            if t_min > t_max {
                return None;
            }
        }
    }
    Some((t_min, t_max))
}

impl FloorGrid {
    /// Whether solid voxels lie on the segment from world point `start` to `end`, outside the
    /// two ends' squares `from` and `to`. False on a grid without voxels or on non-finite input.
    pub(crate) fn ray_blocked(
        &self,
        start: [f32; 3],
        end: [f32; 3],
        from: GridSquare,
        to: GridSquare,
    ) -> bool {
        let Some((solid, cell_m)) = self.solids() else {
            return false;
        };
        if !start.iter().chain(&end).all(|v| v.is_finite()) || !cell_m.is_finite() || *cell_m <= 0.0
        {
            return false;
        }
        let (aabb_min, aabb_max) = self.solids_aabb();
        let Some((t_min, t_max)) = clip_segment_aabb(start, end, aabb_min, aabb_max) else {
            return false;
        };
        let clipped_start: [f32; 3] = std::array::from_fn(|axis| {
            let s = f64::from(start[axis]);
            let e = f64::from(end[axis]);
            (s + (e - s) * t_min) as f32
        });
        let clipped_end: [f32; 3] = std::array::from_fn(|axis| {
            let s = f64::from(start[axis]);
            let e = f64::from(end[axis]);
            (s + (e - s) * t_max) as f32
        });
        let step_m = f64::from(cell_m.max(SIGHT_STEP_M));
        let length = (0..3)
            .map(|axis| (f64::from(clipped_end[axis]) - f64::from(clipped_start[axis])).powi(2))
            .sum::<f64>()
            .sqrt();
        if !length.is_finite() || length <= 0.0 {
            return false;
        }
        // Clipping to the voxel AABB keeps normal rays to a few hundred samples; cap strictly at
        // MAX_RAY_SAMPLES so extreme coordinates can never stall the battle loop.
        let raw_samples = (length / step_m).ceil();
        let samples = if !raw_samples.is_finite() {
            MAX_RAY_SAMPLES
        } else {
            (raw_samples.max(1.0) as u32).min(MAX_RAY_SAMPLES)
        };
        (1..samples).any(|step| {
            let t = step as f32 / samples as f32;
            let point = std::array::from_fn(|axis| {
                clipped_start[axis] + (clipped_end[axis] - clipped_start[axis]) * t
            });
            let square = self.square_at(point);
            square != Some(from) && square != Some(to) && solid(point)
        })
    }

    /// Whether the segment from `start` to `end` (in squares) passes through a blocked square
    /// other than the two ends' squares `from` and `to`.
    fn blocked_between(
        &self,
        start: [f64; 2],
        end: [f64; 2],
        from: GridSquare,
        to: GridSquare,
    ) -> bool {
        let length = (end[0] - start[0]).hypot(end[1] - start[1]);
        // At most a few hundred samples on a grid of at most 40 squares a side.
        let samples = (length * SIGHT_SAMPLES_PER_SQUARE).ceil().max(1.0) as u32;
        (1..samples).any(|step| {
            let t = f64::from(step) / f64::from(samples);
            let point = [
                start[0] + (end[0] - start[0]) * t,
                start[1] + (end[1] - start[1]) * t,
            ];
            // The squares the point touches: one inside a square, two on an edge, four at a
            // corner. Inside the grid the coordinates are below 2^16.
            let touching = |value: f64| {
                if (value - value.round()).abs() < EDGE {
                    let edge = value.round() as i32;
                    [edge - 1, edge]
                } else {
                    let inside = value.floor() as i32;
                    [inside, inside]
                }
            };
            let (cols, rows) = (touching(point[0]), touching(point[1]));
            cols.iter()
                .all(|&col| rows.iter().all(|&row| self.blocks(col, row, from, to)))
        })
    }
}

/// Default tactical sight radius in grid squares (16 squares = 80 ft) before distance fog cuts off
/// vision. Solid voxels also block sight inside the radius.
pub const DEFAULT_VISION_SQUARES: u16 = 16;

/// One living friendly character contributing line-of-sight to the party's shared fog-of-war.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SightObserver {
    pub col: u16,
    pub row: u16,
    pub eye_m: f32,
    pub radius_squares: u16,
}

impl FloorGrid {
    /// Computes the party's shared 3D line-of-sight grid (`0` unexplored, `128` explored out of
    /// LoS, `255` currently visible), updating `explored` persistently across turns.
    ///
    /// Adjacent blocked/wall border squares touching any currently visible open square are also
    /// illuminated so the near face of pillars and doorways remains crisply readable instead of
    /// turning black right in front of a character.
    pub fn party_visibility(
        &self,
        observers: &[SightObserver],
        explored: &mut Vec<u8>,
    ) -> df_battlefield::wire::VisibilityView {
        use df_battlefield::wire::{VIS_EXPLORED, VIS_UNEXPLORED, VIS_VISIBLE, VisibilityView};

        let (cols, rows) = self.dimensions();
        let len = usize::from(cols) * usize::from(rows);
        if explored.len() != len {
            explored.clear();
            explored.resize(len, VIS_UNEXPLORED);
        }
        let mut live = vec![false; len];

        for &obs in observers {
            let r = i32::from(obs.radius_squares);
            let r2 = r * r;
            let min_c = i32::from(obs.col).saturating_sub(r).max(0) as u16;
            let max_c = (i32::from(obs.col) + r).min(i32::from(cols) - 1) as u16;
            let min_r = i32::from(obs.row).saturating_sub(r).max(0) as u16;
            let max_r = (i32::from(obs.row) + r).min(i32::from(rows) - 1) as u16;
            for row in min_r..=max_r {
                for col in min_c..=max_c {
                    let idx = usize::from(row) * usize::from(cols) + usize::from(col);
                    if live[idx] || !self.is_open(col, row) {
                        continue;
                    }
                    let dc = i32::from(col) - i32::from(obs.col);
                    let dr = i32::from(row) - i32::from(obs.row);
                    if dc * dc + dr * dr > r2 {
                        continue;
                    }
                    let seen = (col == obs.col && row == obs.row)
                        || if self.solids().is_some() {
                            self.sight3d((obs.col, obs.row), obs.eye_m, (col, row), STANDING_EYE_M)
                        } else {
                            self.line_of_sight((obs.col, obs.row), (col, row))
                        };
                    if seen {
                        live[idx] = true;
                    }
                }
            }
        }

        // Reveal the immediate faces bordering open squares.
        let mut cells = vec![VIS_UNEXPLORED; len];
        for row in 0..rows {
            for col in 0..cols {
                let idx = usize::from(row) * usize::from(cols) + usize::from(col);
                let visible = if live[idx] {
                    true
                } else if !self.is_open(col, row) {
                    let mut borders_visible = false;
                    for dr in -1_i32..=1 {
                        for dc in -1_i32..=1 {
                            if dr == 0 && dc == 0 {
                                continue;
                            }
                            let nc = i32::from(col) + dc;
                            let nr = i32::from(row) + dr;
                            if nc >= 0 && nc < i32::from(cols) && nr >= 0 && nr < i32::from(rows) {
                                let nidx = (nr as usize) * usize::from(cols) + (nc as usize);
                                if live[nidx] {
                                    borders_visible = true;
                                }
                            }
                        }
                    }
                    borders_visible
                } else {
                    false
                };
                if visible {
                    explored[idx] = VIS_EXPLORED;
                    cells[idx] = VIS_VISIBLE;
                } else {
                    cells[idx] = explored[idx];
                }
            }
        }

        VisibilityView { cols, rows, cells }
    }

    /// Whether any living friendly observer can see the target at eye height.
    /// Its square footprint starts at `(target_col, target_row)`.
    #[must_use]
    pub fn combatant_visible_to_party(
        &self,
        observers: &[SightObserver],
        target_col: u16,
        target_row: u16,
        target_squares: u16,
        target_eye_m: f32,
    ) -> bool {
        let span = target_squares.max(1);
        for &obs in observers {
            let r = i32::from(obs.radius_squares);
            let r2 = r * r;
            for dr_t in 0..span {
                for dc_t in 0..span {
                    let col = target_col.saturating_add(dc_t);
                    let row = target_row.saturating_add(dr_t);
                    let dc = i32::from(col) - i32::from(obs.col);
                    let dr = i32::from(row) - i32::from(obs.row);
                    if dc * dc + dr * dr > r2 {
                        continue;
                    }
                    let seen = (col == obs.col && row == obs.row)
                        || if self.solids().is_some() {
                            self.sight3d((obs.col, obs.row), obs.eye_m, (col, row), target_eye_m)
                        } else {
                            self.line_of_sight((obs.col, obs.row), (col, row))
                        };
                    if seen {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Whether square (`col`, `row`) blocks a trace between `from` and `to`: it is not open floor
    /// (outside the grid neither) and is neither end's square.
    fn blocks(&self, col: i32, row: i32, from: GridSquare, to: GridSquare) -> bool {
        match (u16::try_from(col), u16::try_from(row)) {
            (Ok(col), Ok(row)) => (col, row) != from && (col, row) != to && !self.is_open(col, row),
            _ => true,
        }
    }
}
