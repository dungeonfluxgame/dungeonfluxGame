//! The marks the page draws for a moment after a battle event, kept free of the page so they are
//! tested natively: an attack's or spell's line of fire from the actor's eye to the target's,
//! coloured by the cover the host gives, with a cover panel before the target; an area of effect's
//! squares tinted in its damage type's colour at their floor heights, with the shape's outline; and
//! the square the inspect mode points at. The rules decide cover and areas; these only draw them.
use crate::figures::{Vertex, height_m};
use crate::wire::{AreaView, CoverView, CreatureSize, GridView};

/// How long a line of fire stays, in milliseconds.
pub const SHOT_MS: f64 = 1000.0;
/// How long an area of effect stays, in milliseconds.
pub const AREA_MS: f64 = 1500.0;
/// The share of a mark's life at its end over which it fades out.
const FADE_SHARE: f64 = 0.3;
/// A creature's eye height as a share of its figure's height, as the host counts cover from it.
pub const EYE_SHARE: f32 = 0.75;
const SHOT_WIDTH_M: f32 = 0.06;
/// How far before the target, toward the shooter, the cover panel stands.
const COVER_PANEL_GAP_M: f32 = 0.45;
/// The cover panel's width as a share of a square.
const COVER_PANEL_SHARE: f32 = 0.7;
const COVER_PANEL_ALPHA: f32 = 0.6;
const AREA_LIFT_M: f32 = 0.05;
/// How far each tinted square is drawn in from its edges, so the squares read apart.
const AREA_INSET_M: f32 = 0.04;
const AREA_ALPHA: f32 = 0.4;
const OUTLINE_WIDTH_M: f32 = 0.08;
const OUTLINE_ALPHA: f32 = 0.95;
const CIRCLE_SEGMENTS: u16 = 48;
const INSPECT_COLOUR: [f32; 4] = [1.0, 1.0, 1.0, 0.95];
const INSPECT_WIDTH_M: f32 = 0.06;
/// Feet in a square, as the rules count distance.
const FEET_PER_SQUARE: f32 = 5.0;

/// The colour of a line of fire with `cover`: green clear, amber half, orange three-quarters, red
/// total.
pub fn cover_colour(cover: CoverView) -> [f32; 3] {
    match cover {
        CoverView::None => [0.3, 0.95, 0.4],
        CoverView::Half => [1.0, 0.78, 0.2],
        CoverView::ThreeQuarters => [1.0, 0.5, 0.1],
        CoverView::Total => [1.0, 0.2, 0.15],
    }
}

/// The colour an area dealing `damage_type` is tinted in (the rules' damage type ids); white-blue
/// for none or one without its own colour.
pub fn damage_colour(damage_type: Option<&str>) -> [f32; 3] {
    match damage_type {
        Some("fire") => [1.0, 0.42, 0.1],
        Some("cold") => [0.55, 0.85, 1.0],
        Some("lightning") => [0.95, 0.95, 0.4],
        Some("thunder") => [0.6, 0.55, 1.0],
        Some("acid") => [0.55, 0.95, 0.2],
        Some("poison") => [0.3, 0.72, 0.25],
        Some("necrotic") => [0.55, 0.2, 0.65],
        Some("radiant") => [1.0, 0.9, 0.55],
        Some("force") => [0.85, 0.4, 1.0],
        Some("psychic") => [1.0, 0.45, 0.8],
        Some("bludgeoning" | "piercing" | "slashing") => [0.8, 0.8, 0.8],
        _ => [0.85, 0.9, 1.0],
    }
}

/// The eye of a creature of `size` standing on `base` (its space's centre on the floor).
pub fn eye_point(base: [f32; 3], size: CreatureSize) -> [f32; 3] {
    [base[0], base[1] + height_m(size) * EYE_SHARE, base[2]]
}

/// One line of fire.
#[derive(Debug, Clone, PartialEq)]
struct Shot {
    from: [f32; 3],
    to: [f32; 3],
    /// The target's figure height, for its cover panel.
    target_height_m: f32,
    cover: CoverView,
    started_ms: f64,
}

/// One area of effect.
#[derive(Debug, Clone, PartialEq)]
struct Area {
    view: AreaView,
    started_ms: f64,
}

/// The marks shown now and the square inspected.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Effects {
    shots: Vec<Shot>,
    areas: Vec<Area>,
    inspected: Option<[u16; 2]>,
}

impl Effects {
    /// Shows a line of fire from eye `from` to eye `to` for `SHOT_MS` from `started_ms`; a target
    /// `target_height_m` tall with cover gets a panel that high in front of it.
    pub fn add_shot(
        &mut self,
        from: [f32; 3],
        to: [f32; 3],
        target_height_m: f32,
        cover: CoverView,
        started_ms: f64,
    ) {
        self.shots.push(Shot {
            from,
            to,
            target_height_m,
            cover,
            started_ms,
        });
    }

    /// Shows `area` for `AREA_MS` from `started_ms`.
    pub fn add_area(&mut self, area: AreaView, started_ms: f64) {
        self.areas.push(Area {
            view: area,
            started_ms,
        });
    }

    /// Outlines `square` (none without one); whether that changed it.
    pub fn set_inspected(&mut self, square: Option<[u16; 2]>) -> bool {
        let changed = self.inspected != square;
        self.inspected = square;
        changed
    }

    pub fn inspected(&self) -> Option<[u16; 2]> {
        self.inspected
    }

    /// Forgets every line and area (a restarted battle).
    pub fn clear_marks(&mut self) {
        self.shots.clear();
        self.areas.clear();
    }

    /// Whether anything is drawn or still to come at `now_ms`.
    pub fn any(&self) -> bool {
        !self.shots.is_empty() || !self.areas.is_empty() || self.inspected.is_some()
    }

    /// The triangles of everything shown at `now_ms` on `grid`; marks that have ended are dropped,
    /// and ones still to start draw nothing yet.
    pub fn build(&mut self, grid: &GridView, now_ms: f64) -> Vec<Vertex> {
        self.shots.retain(|shot| now_ms < shot.started_ms + SHOT_MS);
        self.areas.retain(|area| now_ms < area.started_ms + AREA_MS);
        let mut out = Vec::new();
        for area in &self.areas {
            if let Some(strength) = strength(area.started_ms, AREA_MS, now_ms) {
                add_area(&mut out, grid, &area.view, strength);
            }
        }
        for shot in &self.shots {
            if let Some(strength) = strength(shot.started_ms, SHOT_MS, now_ms) {
                add_shot(&mut out, grid, shot, strength);
            }
        }
        if let Some([col, row]) = self.inspected
            && let Some(floor) = grid.height_m(col, row)
        {
            let corners = square_corners(grid, col, row, floor + AREA_LIFT_M, 0.0);
            for side in 0..4 {
                strip(
                    &mut out,
                    corners[side],
                    corners[(side + 1) % 4],
                    INSPECT_WIDTH_M,
                    INSPECT_COLOUR,
                );
            }
        }
        out
    }
}

/// How strongly a mark started at `started_ms` and lasting `life_ms` shows at `now_ms`: full, then
/// fading over its last `FADE_SHARE`; `None` before it starts or after it ends.
fn strength(started_ms: f64, life_ms: f64, now_ms: f64) -> Option<f32> {
    let age = now_ms - started_ms;
    if !(0.0..life_ms).contains(&age) {
        return None;
    }
    let fade_from = life_ms * (1.0 - FADE_SHARE);
    Some(if age <= fade_from {
        1.0
    } else {
        (1.0 - (age - fade_from) / (life_ms * FADE_SHARE)) as f32
    })
}

fn with_alpha(colour: [f32; 3], alpha: f32) -> [f32; 4] {
    [colour[0], colour[1], colour[2], alpha]
}

fn add_shot(out: &mut Vec<Vertex>, grid: &GridView, shot: &Shot, strength: f32) {
    let colour = with_alpha(cover_colour(shot.cover), strength);
    ribbon(out, shot.from, shot.to, SHOT_WIDTH_M, colour);
    let share = match shot.cover {
        CoverView::None => return,
        CoverView::Half => 0.5,
        CoverView::ThreeQuarters => 0.75,
        CoverView::Total => 1.0,
    };
    // An upright panel before the target, facing the shooter, as tall as the cover is.
    let (toward_x, toward_z) = (shot.from[0] - shot.to[0], shot.from[2] - shot.to[2]);
    let length = toward_x.hypot(toward_z);
    if length <= f32::EPSILON {
        return;
    }
    let (toward_x, toward_z) = (toward_x / length, toward_z / length);
    let floor = shot.to[1] - shot.target_height_m * EYE_SHARE;
    let middle = [
        shot.to[0] + toward_x * COVER_PANEL_GAP_M,
        floor,
        shot.to[2] + toward_z * COVER_PANEL_GAP_M,
    ];
    let half = COVER_PANEL_SHARE * grid.square_m * 0.5;
    let (side_x, side_z) = (-toward_z * half, toward_x * half);
    let top = floor + shot.target_height_m * share;
    let corner = |sign: f32, height: f32| {
        vertex(
            [middle[0] + side_x * sign, height, middle[2] + side_z * sign],
            with_alpha(cover_colour(shot.cover), COVER_PANEL_ALPHA * strength),
        )
    };
    let (a, b, c, d) = (
        corner(-1.0, floor),
        corner(1.0, floor),
        corner(1.0, top),
        corner(-1.0, top),
    );
    out.extend([a, b, c, a, c, d]);
}

fn add_area(out: &mut Vec<Vertex>, grid: &GridView, area: &AreaView, strength: f32) {
    let colour = damage_colour(area.damage_type.as_deref());
    let fill = with_alpha(colour, AREA_ALPHA * strength);
    let line = with_alpha(colour, OUTLINE_ALPHA * strength);
    for &[col, row] in &area.squares {
        let Some(floor) = grid.height_m(col, row) else {
            continue;
        };
        let [a, b, c, d] = square_corners(grid, col, row, floor + AREA_LIFT_M, AREA_INSET_M)
            .map(|corner| vertex(corner, fill));
        out.extend([a, b, c, a, c, d]);
    }
    let [origin_col, origin_row] = area.origin;
    let mut origin = grid.square_centre_m(origin_col, origin_row);
    origin[1] += AREA_LIFT_M;
    let size_m = area.size_ft as f32 / FEET_PER_SQUARE * grid.square_m;
    let toward = direction(grid, origin, &area.squares);
    match (area.shape.as_str(), toward) {
        ("sphere" | "cylinder", _) => circle(out, origin, size_m, line),
        // An emanation reaches its size from the edge of its creature's space.
        ("emanation", _) => circle(out, origin, size_m + grid.square_m * 0.5, line),
        ("cone", Some([x, z])) => {
            let far = [origin[0] + x * size_m, origin[1], origin[2] + z * size_m];
            let (side_x, side_z) = (-z * size_m * 0.5, x * size_m * 0.5);
            let left = [far[0] - side_x, far[1], far[2] - side_z];
            let right = [far[0] + side_x, far[1], far[2] + side_z];
            for (from, to) in [(origin, left), (left, right), (right, origin)] {
                strip(out, from, to, OUTLINE_WIDTH_M, line);
            }
        }
        ("line", Some([x, z])) => {
            let half = grid.square_m * 0.5;
            let (side_x, side_z) = (-z * half, x * half);
            let far = [origin[0] + x * size_m, origin[1], origin[2] + z * size_m];
            let corners = [
                [origin[0] - side_x, origin[1], origin[2] - side_z],
                [far[0] - side_x, far[1], far[2] - side_z],
                [far[0] + side_x, far[1], far[2] + side_z],
                [origin[0] + side_x, origin[1], origin[2] + side_z],
            ];
            for side in 0..4 {
                strip(
                    out,
                    corners[side],
                    corners[(side + 1) % 4],
                    OUTLINE_WIDTH_M,
                    line,
                );
            }
        }
        _ => outline_squares(out, grid, &area.squares, line),
    }
}

/// The level unit direction from `origin` to the middle of `squares`; `None` when they are
/// centred on it.
fn direction(grid: &GridView, origin: [f32; 3], squares: &[[u16; 2]]) -> Option<[f32; 2]> {
    if squares.is_empty() {
        return None;
    }
    let count = squares.len() as f32;
    let (sum_x, sum_z) = squares.iter().fold((0.0, 0.0), |(x, z), &[col, row]| {
        let centre = grid.square_centre_m(col, row);
        (x + centre[0], z + centre[2])
    });
    let (x, z) = (sum_x / count - origin[0], sum_z / count - origin[2]);
    let length = x.hypot(z);
    (length > grid.square_m * 0.25).then(|| [x / length, z / length])
}

/// The outline of the union of `squares`: each square's edge that no other square of them shares,
/// at its floor height.
fn outline_squares(out: &mut Vec<Vertex>, grid: &GridView, squares: &[[u16; 2]], colour: [f32; 4]) {
    let inside = |col: i32, row: i32| {
        squares
            .iter()
            .any(|&[c, r]| i32::from(c) == col && i32::from(r) == row)
    };
    for &[col, row] in squares {
        let Some(floor) = grid.height_m(col, row) else {
            continue;
        };
        let corners = square_corners(grid, col, row, floor + AREA_LIFT_M, 0.0);
        let (c, r) = (i32::from(col), i32::from(row));
        // Sides in corner order: north, east, south, west.
        for (side, (dc, dr)) in [(0, -1), (1, 0), (0, 1), (-1, 0)].into_iter().enumerate() {
            if !inside(c + dc, r + dr) {
                strip(
                    out,
                    corners[side],
                    corners[(side + 1) % 4],
                    OUTLINE_WIDTH_M,
                    colour,
                );
            }
        }
    }
}

/// Square (`col`, `row`)'s corners at height `y`, `inset_m` in from its edges, clockwise from its
/// north-west corner seen from above (north is the lower row).
fn square_corners(grid: &GridView, col: u16, row: u16, y: f32, inset_m: f32) -> [[f32; 3]; 4] {
    let west = grid.origin_m[0] + f32::from(col) * grid.square_m + inset_m;
    let east = grid.origin_m[0] + f32::from(col + 1) * grid.square_m - inset_m;
    let north = grid.origin_m[2] + f32::from(row) * grid.square_m + inset_m;
    let south = grid.origin_m[2] + f32::from(row + 1) * grid.square_m - inset_m;
    [
        [west, y, north],
        [east, y, north],
        [east, y, south],
        [west, y, south],
    ]
}

/// A level ring of `radius_m` around `centre`.
fn circle(out: &mut Vec<Vertex>, centre: [f32; 3], radius_m: f32, colour: [f32; 4]) {
    let point = |step: u16| {
        let angle = f32::from(step) / f32::from(CIRCLE_SEGMENTS) * std::f32::consts::TAU;
        [
            centre[0] + angle.cos() * radius_m,
            centre[1],
            centre[2] + angle.sin() * radius_m,
        ]
    };
    for step in 0..CIRCLE_SEGMENTS {
        strip(out, point(step), point(step + 1), OUTLINE_WIDTH_M, colour);
    }
}

pub(crate) fn vertex(position: [f32; 3], colour: [f32; 4]) -> Vertex {
    [
        position[0],
        position[1],
        position[2],
        colour[0],
        colour[1],
        colour[2],
        colour[3],
    ]
}

/// Triangles of a flat band `width` metres wide from `from` to `to` (level points).
pub(crate) fn strip(
    out: &mut Vec<Vertex>,
    from: [f32; 3],
    to: [f32; 3],
    width: f32,
    colour: [f32; 4],
) {
    let (along_x, along_z) = (to[0] - from[0], to[2] - from[2]);
    let length = along_x.hypot(along_z).max(f32::EPSILON);
    let (side_x, side_z) = (
        -along_z / length * width * 0.5,
        along_x / length * width * 0.5,
    );
    let point = |base: [f32; 3], sign: f32| {
        vertex(
            [base[0] + side_x * sign, base[1], base[2] + side_z * sign],
            colour,
        )
    };
    let (a, b, c, d) = (
        point(from, -1.0),
        point(from, 1.0),
        point(to, 1.0),
        point(to, -1.0),
    );
    out.extend([a, b, c, a, c, d]);
}

/// Two crossed bands `width` metres wide from `from` to `to` (any slope), so the line reads from
/// every side: one with its width level, one with its width upright.
fn ribbon(out: &mut Vec<Vertex>, from: [f32; 3], to: [f32; 3], width: f32, colour: [f32; 4]) {
    let along = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let length = along.iter().map(|axis| axis * axis).sum::<f32>().sqrt();
    if length <= f32::EPSILON {
        return;
    }
    let along = along.map(|axis| axis / length);
    // Level and across the line; straight up or down lines use the x axis.
    let level = {
        let (x, z) = (-along[2], along[0]);
        let size = x.hypot(z);
        if size <= f32::EPSILON {
            [1.0, 0.0, 0.0]
        } else {
            [x / size, 0.0, z / size]
        }
    };
    let upright = [
        along[1] * level[2] - along[2] * level[1],
        along[2] * level[0] - along[0] * level[2],
        along[0] * level[1] - along[1] * level[0],
    ];
    for side in [level, upright] {
        let offset = side.map(|axis| axis * width * 0.5);
        let point = |base: [f32; 3], sign: f32| {
            vertex(
                std::array::from_fn(|axis| base[axis] + offset[axis] * sign),
                colour,
            )
        };
        let (a, b, c, d) = (
            point(from, -1.0),
            point(from, 1.0),
            point(to, 1.0),
            point(to, -1.0),
        );
        out.extend([a, b, c, a, c, d]);
    }
}
