//! The rules grid's golden lines: where they run (`grid_edges`: one straight line per square
//! side, never draped bump by bump) and when they show: the ripple that reveals them, the part
//! dim during a dice moment, the full dim while the opening or a finisher holds the screen, the
//! ripple that brings them back, and the slow fade when the battle ends. Pure functions of the
//! grid and the page's clock, so they are tested natively; `overlay` draws the lines from
//! `grid_edges` and the numbers `GridGlow::uniform` gives.

use std::collections::HashMap;

mod arrival;
pub use arrival::{ArrivalFrame, Arrivals, joined_heights, pulse_tiles};

use crate::wire::{DRAPE_POINTS, GridView};

/// The ripple that reveals a new grid spreads from its centre this long.
pub const REVEAL_MS: f64 = 2200.0;
/// The smaller ripple that brings the lines back after the screen was held.
pub const RETURN_REVEAL_MS: f64 = 1400.0;
/// The lines dim this long when the screen is held.
pub const DIM_MS: f64 = 550.0;
/// The lines come back this long after a short hold that did not dim them fully.
pub const RETURN_FADE_MS: f64 = 800.0;
/// The lines fade out this long when the battle ends.
pub const END_MS: f64 = 2600.0;
/// How wide the ripple's front is, in metres: each line brightens over this distance.
pub const BAND_M: f32 = 3.0;
/// How lit the lines stay during a plain dice moment: the grid is calm, not gone, because dice
/// moments follow each other nearly back to back.
pub const DICE_LEVEL: f32 = 0.38;
/// Nothing may have wanted the lines dimmed for this long before they come back, so a return is
/// never cancelled by a dim a few frames later.
pub const SETTLE_MS: f64 = 600.0;
/// Below this the lines count as gone, so their return is a new ripple.
const GONE: f32 = 0.05;
/// A move's path or an area's squares light up and settle back over this long.
pub const HIGHLIGHT_MS: f64 = 800.0;
/// The highlight's rise; the rest of it settles back.
pub const HIGHLIGHT_RISE_MS: f64 = 180.0;
/// The grid's light follows the acting figure with this time constant.
pub const FOCUS_GLIDE_MS: f64 = 450.0;
/// The light gathering round the acting figure comes and goes over this long.
pub const FOCUS_EASE_MS: f64 = 600.0;

/// What holds the screen, in the order of its pull on the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// The grid shows.
    Clear,
    /// A plain dice moment: the lines stay part lit.
    Dice,
    /// The opening, a finisher or the scan loading covers the table: the lines go out.
    Moment,
    /// The battle is over.
    Ended,
}

/// One transition, for the effect log: `recipe` is `grid:reveal`, `grid:dip`, `grid:dim`,
/// `grid:return`, `grid:fade_out`, `grid:arrival` or `grid:highlight`.
#[derive(Debug, Clone, PartialEq)]
pub struct GlowEvent {
    pub recipe: &'static str,
    pub at_ms: f64,
    pub duration_ms: f64,
}

/// A value easing from `from` to `to` over `duration_ms` from `start_ms` (smoothstep).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ramp {
    from: f32,
    to: f32,
    start_ms: f64,
    duration_ms: f64,
}

impl Ramp {
    pub(crate) fn still(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            start_ms: 0.0,
            duration_ms: 1.0,
        }
    }

    pub(crate) fn value(&self, now_ms: f64) -> f32 {
        let share = ((now_ms - self.start_ms) / self.duration_ms).clamp(0.0, 1.0) as f32;
        self.from + (self.to - self.from) * share * share * (3.0 - 2.0 * share)
    }

    pub(crate) fn start(now_ms: f64, from: f32, to: f32, duration_ms: f64) -> Self {
        Self {
            from,
            to,
            start_ms: now_ms,
            duration_ms,
        }
    }
}

/// The grid lines' reveal and fade, and where the ripple starts.
#[derive(Debug, Clone, PartialEq)]
pub struct GridGlow {
    /// How far the reveal ripple has spread, 0 (nothing shows) to 1 (every line shows).
    reveal: Ramp,
    /// The dim, 1 (lit) to 0 (gone).
    fade: Ramp,
    hold: Hold,
    /// When the screen was first wanted clear after a hold, while that waits to settle.
    clear_since: Option<f64>,
    /// The ripple's centre on the floor (x, z) and the distance to the farthest corner, in metres.
    origin: [f32; 2],
    radius_m: f32,
    /// Where the light gathers (the acting figure's floor point, x and z), how much it gathers
    /// (0 to 1), whether it is wanted, and when it last moved.
    focus: [f32; 2],
    focus_share: Ramp,
    is_focused: bool,
    focus_ms: f64,
    /// The latest move's or area's highlight.
    highlight: Option<Highlight>,
    pub arrivals: Arrivals,
}

/// A circle of squares lit for `HIGHLIGHT_MS` from `start_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Highlight {
    centre: [f32; 2],
    radius_m: f32,
    start_ms: f64,
}

impl Default for GridGlow {
    fn default() -> Self {
        Self {
            reveal: Ramp::still(0.0),
            fade: Ramp::still(1.0),
            hold: Hold::Clear,
            clear_since: None,
            origin: [0.0; 2],
            radius_m: 1.0,
            focus: [0.0; 2],
            focus_share: Ramp::still(0.0),
            is_focused: false,
            focus_ms: 0.0,
            highlight: None,
            arrivals: Arrivals::default(),
        }
    }
}

impl GridGlow {
    /// A new grid appeared at `now_ms`: its lines ripple out from its centre.
    pub fn reveal(&mut self, grid: &GridView, now_ms: f64) -> GlowEvent {
        let (width, depth) = (
            f32::from(grid.cols) * grid.square_m,
            f32::from(grid.rows) * grid.square_m,
        );
        self.arrivals.clear();
        self.origin = [
            grid.origin_m[0] + width * 0.5,
            grid.origin_m[2] + depth * 0.5,
        ];
        self.radius_m = width.hypot(depth) * 0.5;
        self.reveal = Ramp::start(now_ms, 0.0, 1.0, REVEAL_MS);
        GlowEvent {
            recipe: "grid:reveal",
            at_ms: now_ms,
            duration_ms: REVEAL_MS,
        }
    }

    /// What holds the screen at `now_ms`; a change starts the matching dim, return or fade-out.
    pub fn set_hold(&mut self, wanted: Hold, now_ms: f64) -> Option<GlowEvent> {
        if wanted == Hold::Clear && self.hold != Hold::Clear && self.hold != Hold::Ended {
            let since = *self.clear_since.get_or_insert(now_ms);
            if now_ms - since < SETTLE_MS {
                return None;
            }
        } else {
            self.clear_since = None;
        }
        let hold = wanted;
        if hold == self.hold {
            return None;
        }
        self.hold = hold;
        let lit = self.fade.value(now_ms);
        let (recipe, duration_ms) = match hold {
            Hold::Dice => {
                self.fade = Ramp::start(now_ms, lit, DICE_LEVEL, DIM_MS);
                ("grid:dip", DIM_MS)
            }
            Hold::Moment => {
                self.fade = Ramp::start(now_ms, lit, 0.0, DIM_MS);
                ("grid:dim", DIM_MS)
            }
            Hold::Ended => {
                self.fade = Ramp::start(now_ms, lit, 0.0, END_MS);
                ("grid:fade_out", END_MS)
            }
            Hold::Clear if lit < GONE => {
                // The lines were gone: they ripple back from the centre.
                self.fade = Ramp::still(1.0);
                self.reveal = Ramp::start(now_ms, 0.0, 1.0, RETURN_REVEAL_MS);
                ("grid:return", RETURN_REVEAL_MS)
            }
            Hold::Clear => {
                self.fade = Ramp::start(now_ms, lit, 1.0, RETURN_FADE_MS);
                ("grid:return", RETURN_FADE_MS)
            }
        };
        Some(GlowEvent {
            recipe,
            at_ms: now_ms,
            duration_ms,
        })
    }

    /// Gathers the lines' light round `target` (the acting figure's floor point, x and z) at
    /// `now_ms`, gliding after it as it walks; `None` lets the whole grid even out.
    pub fn set_focus(&mut self, target: Option<[f32; 2]>, now_ms: f64) {
        let elapsed_ms = (now_ms - self.focus_ms).max(0.0);
        self.focus_ms = now_ms;
        let Some(target) = target else {
            if self.is_focused {
                let from = self.focus_share.value(now_ms);
                self.focus_share = Ramp::start(now_ms, from, 0.0, FOCUS_EASE_MS);
                self.is_focused = false;
            }
            return;
        };
        if self.is_focused {
            let share = (1.0 - (-elapsed_ms / FOCUS_GLIDE_MS).exp()) as f32;
            self.focus =
                [0, 1].map(|axis| self.focus[axis] + (target[axis] - self.focus[axis]) * share);
            return;
        }
        // Newly wanted: the light rises where the figure is, from wherever it was.
        if self.focus_share.value(now_ms) < GONE {
            self.focus = target;
        }
        let from = self.focus_share.value(now_ms);
        self.focus_share = Ramp::start(now_ms, from, 1.0, FOCUS_EASE_MS);
        self.is_focused = true;
    }

    /// Lights the squares round `points` (a move's path or an area's square centres, x and z) on
    /// squares `square_m` wide for `HIGHLIGHT_MS` from `start_ms`; a later one replaces it.
    pub fn highlight(&mut self, points: &[[f32; 2]], square_m: f32, start_ms: f64) -> GlowEvent {
        let count = points.len().max(1) as f32;
        let centre = [0, 1].map(|axis| points.iter().map(|point| point[axis]).sum::<f32>() / count);
        let reach_m = points
            .iter()
            .map(|point| (point[0] - centre[0]).hypot(point[1] - centre[1]))
            .fold(0.0_f32, f32::max);
        self.highlight = Some(Highlight {
            centre,
            radius_m: reach_m + square_m,
            start_ms,
        });
        GlowEvent {
            recipe: "grid:highlight",
            at_ms: start_ms,
            duration_ms: HIGHLIGHT_MS,
        }
    }

    /// The shader's numbers at `now_ms`, four vec4s: the time in seconds, the ripple's progress,
    /// the fade, the ripple's reach in metres / its centre (x, z), its front's width in metres, a
    /// spare / the focus (x, z), how much light gathers there, a spare / the highlight's centre
    /// (x, z), its radius in metres and how lit it is (0 to 1). The spares are the overlay's.
    pub fn uniform(&self, now_ms: f64) -> [f32; 16] {
        let (highlight, lit) = self.highlight.map_or(([0.0; 3], 0.0), |highlight| {
            let [x, z] = highlight.centre;
            (
                [x, z, highlight.radius_m],
                highlight_level(now_ms - highlight.start_ms),
            )
        });
        [
            (now_ms / 1000.0) as f32,
            self.reveal.value(now_ms),
            self.fade.value(now_ms),
            self.radius_m,
            self.origin[0],
            self.origin[1],
            BAND_M,
            0.0,
            self.focus[0],
            self.focus[1],
            self.focus_share.value(now_ms),
            0.0,
            highlight[0],
            highlight[1],
            highlight[2],
            lit,
        ]
    }
}

/// How lit a highlight is `since_ms` after it starts: it rises over `HIGHLIGHT_RISE_MS`, then
/// settles back by `HIGHLIGHT_MS`.
fn highlight_level(since_ms: f64) -> f32 {
    let share = if since_ms < 0.0 || since_ms >= HIGHLIGHT_MS {
        0.0
    } else if since_ms < HIGHLIGHT_RISE_MS {
        since_ms / HIGHLIGHT_RISE_MS
    } else {
        1.0 - (since_ms - HIGHLIGHT_RISE_MS) / (HIGHLIGHT_MS - HIGHLIGHT_RISE_MS)
    } as f32;
    share * share * (3.0 - 2.0 * share)
}

/// Floors closer than this, in metres, are one step: a side between two such squares is one
/// line, drawn once. Display only: what a height change costs is the rules' (`data/movement.lua`).
pub const STEP_M: f32 = 0.3;
/// Lines sit this far above the highest floor under them, in metres, clear of the scan's grain.
pub const LINE_LIFT_M: f32 = 0.04;
/// Whether the height marks (wall ticks, climb and drop edges) show when the page opens: no. On
/// the TV the grid is a hint and the phones carry the board, and opaque dark ticks floating over
/// raised rubble read as navy slabs (evaluation round 5, 2026-12-08). G shows them.
pub const HEIGHT_MARKS_AT_START: bool = false;
/// A wall tick's colour (linear RGB and opacity): a translucent dark line, never a solid slab.
pub const WALL_COLOUR: [f32; 4] = [0.06, 0.05, 0.05, 0.5];
/// A climb edge's and a drop edge's colours.
pub const CLIMB_COLOUR: [f32; 4] = [1.0, 0.68, 0.1, 0.6];
pub const DROP_COLOUR: [f32; 4] = [1.0, 0.16, 0.12, 0.6];
/// The drape points along one side of a square, corner to corner.
const SIDE_POINTS: usize = DRAPE_POINTS as usize;

/// One straight grid line along a square's side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridEdge {
    /// Its two ends in world space, in metres; the line is straight between them.
    pub ends: [[f32; 3]; 2],
    /// How much lower the square beyond it lies, in metres, when that is more than a step: the
    /// side is a climb or drop edge, marked along this, the higher square's, side.
    pub drop_m: Option<f32>,
}

/// A side before the corners settle: its two ends' lattice corners and heights.
struct UnsettledEdge {
    corners: [(u32, u32); 2],
    heights_m: [f32; 2],
    drop_m: Option<f32>,
}

/// The grid's lines (owner request 2026-12-08: lines draped bump by bump looked wavy). Each side
/// of an open square is one straight line resting on the floor under it: fitted through the
/// side's drape points, raised until none stands above it, plus `LINE_LIFT_M`. Lines meeting at a
/// corner on one level share its height (the highest of their ends there), so the outline never
/// wobbles or steps; floors more than `STEP_M` apart keep their own lines, one above the other. A
/// side shared with a neighbour within a step is drawn once, by the square east or south of it,
/// resting on both squares' floors.
pub fn grid_edges(grid: &GridView) -> Vec<GridEdge> {
    let last = DRAPE_POINTS - 1;
    let mut sides = Vec::new();
    for row in 0..grid.rows {
        for col in 0..grid.cols {
            let Some(floor) = grid.height_m(col, row) else {
                continue;
            };
            for which in 0..4 {
                let beyond = neighbour(col, row, which);
                let there = beyond.and_then(|(col, row)| grid.height_m(col, row));
                let shared = there.is_some_and(|there| (there - floor).abs() <= STEP_M);
                if shared && (which == 1 || which == 2) {
                    continue;
                }
                let heights: [f32; SIDE_POINTS] = std::array::from_fn(|index| {
                    let step = u16::try_from(index).unwrap_or(last);
                    let (x, z) = side_point(which, step);
                    let mine = grid.surface_m(col, row, x, z).unwrap_or(floor);
                    // The neighbour's own drape point at the same place.
                    let (far_x, far_z) = if which % 2 == 0 {
                        (x, last - z)
                    } else {
                        (last - x, z)
                    };
                    beyond
                        .filter(|_| shared)
                        .and_then(|(col, row)| grid.surface_m(col, row, far_x, far_z))
                        .map_or(mine, |theirs| mine.max(theirs))
                });
                let corner = |step: u16| {
                    let (x, z) = side_point(which, step);
                    (
                        u32::from(col) + u32::from(x == last),
                        u32::from(row) + u32::from(z == last),
                    )
                };
                sides.push(UnsettledEdge {
                    corners: [corner(0), corner(last)],
                    heights_m: rest_on(&heights).map(|height| height + LINE_LIFT_M),
                    drop_m: there
                        .map(|there| floor - there)
                        .filter(|&drop| drop > STEP_M),
                });
            }
        }
    }
    let mut corners: HashMap<(u32, u32), Vec<f32>> = HashMap::new();
    for side in &sides {
        for (corner, height) in side.corners.into_iter().zip(side.heights_m) {
            corners.entry(corner).or_default().push(height);
        }
    }
    for heights in corners.values_mut() {
        heights.sort_by(f32::total_cmp);
    }
    let world = |(col, row): (u32, u32), height_m: f32| {
        // Lattice corners are at most `cols` and `rows`, both u16, so they are exact in f32.
        [
            grid.origin_m[0] + col as f32 * grid.square_m,
            height_m,
            grid.origin_m[2] + row as f32 * grid.square_m,
        ]
    };
    sides
        .iter()
        .map(|side| GridEdge {
            ends: [0, 1].map(|end| {
                let (corner, height) = (side.corners[end], side.heights_m[end]);
                let level = corners
                    .get(&corner)
                    .map_or(height, |heights| level_top(heights, height));
                world(corner, level)
            }),
            drop_m: side.drop_m,
        })
        .collect()
}

/// The square beyond side `which` (north, east, south, west) of square (`col`, `row`).
fn neighbour(col: u16, row: u16, which: usize) -> Option<(u16, u16)> {
    match which {
        0 => Some((col, row.checked_sub(1)?)),
        1 => Some((col.checked_add(1)?, row)),
        2 => Some((col, row.checked_add(1)?)),
        _ => Some((col.checked_sub(1)?, row)),
    }
}

/// Drape point `step` along side `which` of a square, corner to corner, as (x, z): north and
/// south run toward +X, east and west toward +Z.
fn side_point(which: usize, step: u16) -> (u16, u16) {
    let last = DRAPE_POINTS - 1;
    match which {
        0 => (step, 0),
        1 => (last, step),
        2 => (step, last),
        _ => (0, step),
    }
}

/// The straight line through `heights` (evenly spaced, end to end) raised until none of them
/// stands above it: its two ends' heights.
fn rest_on(heights: &[f32; SIDE_POINTS]) -> [f32; 2] {
    let last = f32::from(DRAPE_POINTS - 1);
    let along = |index: usize| u16::try_from(index).map_or(1.0, |step| f32::from(step) / last);
    let count = f32::from(DRAPE_POINTS);
    let mean_along = (0..SIDE_POINTS).map(along).sum::<f32>() / count;
    let mean_height = heights.iter().sum::<f32>() / count;
    let (mut covariance, mut variance) = (0.0, 0.0);
    for (index, height) in heights.iter().enumerate() {
        let offset = along(index) - mean_along;
        covariance += offset * (height - mean_height);
        variance += offset * offset;
    }
    // Four evenly spaced points: the variance is never zero.
    let slope = covariance / variance;
    let line = |at: f32| mean_height + slope * (at - mean_along);
    let raise = heights
        .iter()
        .enumerate()
        .map(|(index, height)| height - line(along(index)))
        .fold(0.0_f32, f32::max);
    [line(0.0) + raise, line(1.0) + raise]
}

/// The height a line end at `height` takes at a corner whose ends are `sorted`: the top of its
/// level, the run of ends each within a step of the next.
fn level_top(sorted: &[f32], height: f32) -> f32 {
    let mut top = height;
    for &other in sorted.iter().filter(|&&other| other > height) {
        if other - top > STEP_M {
            break;
        }
        top = other;
    }
    top
}
