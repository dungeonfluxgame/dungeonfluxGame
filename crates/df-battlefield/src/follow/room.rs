//! Screen-safe [`Frame`], HUD [`Panel`] cutouts, grid [`Scenery`] occlusion, and [`Room`].

use std::collections::BTreeSet;

use crate::wire::GridView;

use super::pose::Pose;
use super::spring::dot;
use super::visibility::ScreenBox;

/// A figure's box may run this share of the screen past the follow's frame and still be in it.
const FRAME_SLACK: f32 = 0.02;
/// The TV-safe margin round the screen, and the room kept off a panel's edge, as shares of it.
const TV_SAFE: f32 = 0.05;
const PANEL_GAP: f32 = 0.01;
/// The least width or height (a share of the screen) of a part of the frame a shot is composed in.
const PLACEMENT_LEAST: f32 = 0.2;
/// A solid square (no open floor) stands this high over the grid's floor, and a wall this high
/// over its square's floor, in metres.
const SOLID_HEIGHT_M: f32 = 2.5;
const WALL_HEIGHT_M: f32 = 2.5;
/// A sight line is tested every this many metres, up to this far short of the filmed point.
const SIGHT_STEP_M: f32 = 0.3;
const SIGHT_END_M: f32 = 0.9;
/// Scenery the view cut cuts by at least this share no longer hides a sight line.
pub(crate) const CLEARED_SHARE: f32 = 0.9;

/// The part of the screen the follow keeps its figures in, in shares of the screen from the top
/// left: clear of the turn order and the tool panels, and out of the corners in `avoid` (the
/// dice tray and its words, the panels in a corner) where a turn of the camera can keep them out.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// Corners kept clear of the filmed figures where it can be: left, top, right, bottom.
    pub avoid: Vec<[f32; 4]>,
}

impl Frame {
    /// The whole screen, nothing to avoid.
    pub fn whole() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
            avoid: Vec::new(),
        }
    }

    /// The frame inside the TV-safe margin round `panels`: left of the turn order and of a panel
    /// down the right side, right of a panel down the left side, with every other panel and the
    /// dice tray's corner `tray` (left, top, right, bottom) corners to avoid.
    pub fn around(panels: &[Panel], tray: [f32; 4]) -> Self {
        let mut frame = Self {
            left: TV_SAFE,
            top: TV_SAFE,
            right: 1.0 - TV_SAFE,
            bottom: 1.0 - TV_SAFE,
            avoid: vec![tray],
        };
        for panel in panels {
            let [left, top, right, bottom] = panel.edges;
            let width = (right - left).max(0.0);
            let height = (bottom - top).max(0.0);
            let tall = top < 0.35 && bottom > 0.65;
            let vertical_right_rail = panel.rail && left > 0.5 && height >= width;
            let top_horizontal_strip = panel.rail && bottom < 0.35 && width > height;
            let bottom_horizontal_strip = panel.rail && top > 0.65 && width > height;
            if vertical_right_rail || (tall && left > 0.5) {
                frame.right = frame.right.min(left - PANEL_GAP);
            } else if top_horizontal_strip {
                frame.top = frame.top.max(bottom + PANEL_GAP);
            } else if bottom_horizontal_strip {
                frame.bottom = frame.bottom.min(top - PANEL_GAP);
            } else if tall && right < 0.5 {
                frame.left = frame.left.max(right + PANEL_GAP);
            } else {
                frame.avoid.push(panel.edges);
            }
        }
        // Never allow an inverted or collapsed safe rectangle to shove subjects off-screen.
        if frame.right - frame.left < 0.35 {
            frame.left = TV_SAFE;
            frame.right = 1.0 - TV_SAFE;
        }
        if frame.bottom - frame.top < 0.35 {
            frame.top = TV_SAFE;
            frame.bottom = 1.0 - TV_SAFE;
        }
        frame
    }

    /// The frames to compose a shot in: this one, then for each corner to avoid in its lower left
    /// (the dice tray, its badge and its caption) the part right of it and the part over it, so a
    /// figure too tall to clear it in the whole frame still can.
    pub(crate) fn placements(&self) -> Vec<Frame> {
        let mut placements = vec![self.clone()];
        for &[left, top, right, bottom] in &self.avoid {
            if left > self.left + PANEL_GAP || bottom < self.bottom {
                continue;
            }
            let beside = self.left.max(right + PANEL_GAP);
            if self.right - beside > PLACEMENT_LEAST {
                placements.push(Frame {
                    left: beside,
                    ..self.clone()
                });
            }
            let over = self.bottom.min(top - PANEL_GAP);
            if over - self.top > PLACEMENT_LEAST {
                placements.push(Frame {
                    bottom: over,
                    ..self.clone()
                });
            }
        }
        placements
    }

    /// Its middle, from -1 to 1 across and up.
    pub(crate) fn middle(&self) -> [f32; 2] {
        [self.left + self.right - 1.0, 1.0 - (self.top + self.bottom)]
    }

    /// Its half width and half height, in the same measure.
    pub(crate) fn half(&self) -> [f32; 2] {
        [
            (self.right - self.left).max(0.05),
            (self.bottom - self.top).max(0.05),
        ]
    }

    /// Whether a figure's screen box (-1 to 1 across and up) runs out of it by more than a little.
    pub(crate) fn holds(&self, found: &ScreenBox) -> bool {
        let slack = FRAME_SLACK * 2.0;
        found.min[0] >= self.left * 2.0 - 1.0 - slack
            && found.max[0] <= self.right * 2.0 - 1.0 + slack
            && found.max[1] <= 1.0 - self.top * 2.0 + slack
            && found.min[1] >= 1.0 - self.bottom * 2.0 - slack
    }

    /// Whether a figure's screen box shows on the screen but runs out of the frame: cut by an
    /// edge, or under the turn order or a side panel.
    pub(crate) fn crops(&self, found: &ScreenBox) -> bool {
        let shows =
            found.max[0] > -1.0 && found.min[0] < 1.0 && found.max[1] > -1.0 && found.min[1] < 1.0;
        shows && !self.holds(found)
    }

    /// Whether any of a figure's screen box lies in one of the corners to avoid.
    pub(crate) fn crowds(&self, found: &ScreenBox) -> bool {
        self.avoid.iter().any(|&[left, top, right, bottom]| {
            let across = found.max[0].min(right * 2.0 - 1.0) - found.min[0].max(left * 2.0 - 1.0);
            let up = found.max[1].min(1.0 - top * 2.0) - found.min[1].max(1.0 - bottom * 2.0);
            across > 0.0 && up > 0.0
        })
    }
}

/// A panel over the battle: where it shows (left, top, right, bottom, in shares of the screen
/// from the top left), and whether it is the turn order, which the follow's frame keeps left of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Panel {
    pub edges: [f32; 4],
    pub rail: bool,
}

/// What stands on the battle grid, for the follow to see past: each square's floor (none where
/// it is solid: a wall, a pillar, a heap of rubble) and the walls between squares.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scenery {
    origin_m: [f32; 3],
    pub(crate) square_m: f32,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) floors: Vec<Option<f32>>,
    /// Each wall as its two squares, the lower (row, col) first.
    walls: BTreeSet<[u16; 4]>,
}

impl Scenery {
    /// The scenery of `grid`.
    pub fn of(grid: &GridView) -> Self {
        Self {
            origin_m: grid.origin_m,
            square_m: grid.square_m.max(0.1),
            cols: grid.cols,
            rows: grid.rows,
            floors: grid.heights.clone(),
            walls: grid
                .walls
                .iter()
                .map(|&[col, row, to_col, to_row]| ordered([col, row], [to_col, to_row]))
                .collect(),
        }
    }

    /// The square under level point (`x`, `z`), when it is on the grid.
    fn square(&self, x: f32, z: f32) -> Option<[u16; 2]> {
        let col = ((x - self.origin_m[0]) / self.square_m).floor();
        let row = ((z - self.origin_m[2]) / self.square_m).floor();
        let on =
            col >= 0.0 && row >= 0.0 && col < f32::from(self.cols) && row < f32::from(self.rows);
        on.then_some([col as u16, row as u16])
    }

    /// The height under which square `square` is solid: a raised floor's, or a solid square's
    /// `SOLID_HEIGHT_M` over the grid's floor.
    fn top(&self, [col, row]: [u16; 2]) -> f32 {
        let index = usize::from(row) * usize::from(self.cols) + usize::from(col);
        match self.floors.get(index).copied().flatten() {
            Some(floor) => floor,
            None => self.origin_m[1] + SOLID_HEIGHT_M,
        }
    }

    /// Whether `point` is inside something solid on the grid: a solid square or a raised floor
    /// over it.
    pub fn covers(&self, point: [f32; 3]) -> bool {
        !self.floors.is_empty()
            && self
                .square(point[0], point[2])
                .is_some_and(|square| point[1] < self.top(square))
    }

    /// Probe near edges of the frame for pillars outside the central sightline.
    pub(crate) fn edges(&self, pose: Pose, view: (f32, f32)) -> usize {
        if self.floors.is_empty() {
            return 0;
        }
        let (right, up, forward) = pose.basis();
        let eye = pose.eye();
        let half = (view.0 * 0.5).tan();
        [
            (-0.83, -0.5),
            (-0.74, 0.42),
            (0., -0.81),
            (0.48, -0.55),
            (0.54, 0.5),
            (0.83, -0.74),
            (-0.83, -0.74),
        ]
        .into_iter()
        .filter(|&(x, y)| {
            let end = std::array::from_fn(|i| {
                eye[i]
                    + pose.distance_m
                        * 0.84
                        * (forward[i] + half * (x * view.1 * right[i] + y * up[i]))
            });
            self.blocks(eye, end, &|_| false)
        })
        .count()
    }

    /// Score how far the top of an establishing shot looks beyond the
    /// surveyed floor. The grid bounds are a conservative proxy for scan
    /// detail, so this is a preference, never a reason to crop an actor.
    pub(crate) fn off_grid(&self, pose: Pose, view: (f32, f32)) -> usize {
        if self.floors.is_empty() {
            return 0;
        }
        let (right, up, forward) = pose.basis();
        let eye = pose.eye();
        let half = (view.0 * 0.5).tan();
        let width = self.cols as f32 * self.square_m;
        let depth = self.rows as f32 * self.square_m;
        let extent = width.min(depth).max(self.square_m);
        [-0.85, -0.48, -0.1, 0.26, 0.54]
            .into_iter()
            .map(|across| {
                let ray: [f32; 3] = std::array::from_fn(|axis| {
                    forward[axis] + half * (up[axis] * 0.86 + right[axis] * across * view.1)
                });
                if ray[1] >= -0.01 {
                    return 48;
                }
                let t = (self.origin_m[1] - eye[1]) / ray[1];
                let x = eye[0] + t * ray[0] - self.origin_m[0];
                let z = eye[2] + t * ray[2] - self.origin_m[2];
                let beyond = (x - x.clamp(0., width)).hypot(z - z.clamp(0., depth));
                (48. * (beyond / extent).min(1.)) as usize
            })
            .sum()
    }

    /// Count nearby walls in the strip behind the cast. A little distance
    /// lets the lens soften surface marks instead of resolving them beside faces.
    pub(crate) fn backdrop(&self, pose: Pose) -> usize {
        if self.floors.is_empty() {
            return 0;
        }
        let (right, _, forward) = pose.basis();
        [-0.86, 0., 0.86]
            .into_iter()
            .filter(|&offset| {
                let mut start: [f32; 3] =
                    std::array::from_fn(|i| pose.target[i] + right[i] * offset);
                start[1] += 0.3;
                let mut end = std::array::from_fn(|i| start[i] + forward[i] * 2.35);
                end[1] = start[1];
                self.blocks(start, end, &|_| false)
            })
            .count()
    }

    /// Whether the sight line from `eye` to `point` runs through something solid on the grid,
    /// short of the last `SIGHT_END_M` before `point` (where the filmed figure stands), that
    /// `cleared` does not clear (the view cut's volume, `view_cut::ViewCut::share`).
    pub fn blocks(
        &self,
        eye: [f32; 3],
        point: [f32; 3],
        cleared: &dyn Fn([f32; 3]) -> bool,
    ) -> bool {
        if self.floors.is_empty() {
            return false;
        }
        let offset: [f32; 3] = std::array::from_fn(|axis| point[axis] - eye[axis]);
        let length = dot(offset, offset).sqrt();
        let steps = ((length - SIGHT_END_M) / SIGHT_STEP_M).floor();
        if steps < 1.0 {
            return false;
        }
        let mut last: Option<[u16; 2]> = None;
        for step in 0..=steps as u32 {
            let share = step as f32 * SIGHT_STEP_M / length;
            let at: [f32; 3] = std::array::from_fn(|axis| eye[axis] + offset[axis] * share);
            let square = self.square(at[0], at[2]);
            if let Some(square) = square {
                if at[1] < self.top(square) && !cleared(at) {
                    return true;
                }
                let walled = last.is_some_and(|before| {
                    before != square && self.walls.contains(&ordered(before, square))
                });
                let under = at[1] < self.top(square).max(self.origin_m[1]) + WALL_HEIGHT_M;
                if walled && under && !cleared(at) {
                    return true;
                }
            }
            last = square;
        }
        false
    }
}

/// Squares `a` and `b` as a wall's key: the lower (row, col) first.
fn ordered(a: [u16; 2], b: [u16; 2]) -> [u16; 4] {
    if (a[1], a[0]) <= (b[1], b[0]) {
        [a[0], a[1], b[0], b[1]]
    } else {
        [b[0], b[1], a[0], a[1]]
    }
}

/// Where the follow films: the screen it may use, the scenery it sees past, whether the view cut
/// (`view_cut`) clears the splats between the eye and what it films, and the lowest its eye may
/// be (the floor's clearance).
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub frame: Frame,
    pub scenery: Scenery,
    pub view_cut: bool,
    pub lowest_eye_m: f32,
}

impl Room {
    /// The whole screen over open ground, the eye kept over `lowest_eye_m`.
    pub fn open(lowest_eye_m: f32) -> Self {
        Self {
            frame: Frame::whole(),
            scenery: Scenery::default(),
            view_cut: false,
            lowest_eye_m,
        }
    }
}
