//! The camera follow's arithmetic, kept free of the page so it is tested natively: a critically
//! damped spring that glides the camera to its goal without overshoot, and the framing of a few
//! points (the active combatant with its target or destination) at the camera's field of view,
//! and how a two-shot (`feel::Shot`) leans the camera.
use std::collections::BTreeSet;

use crate::feel::Shot;
use crate::view_cut::ViewCut;
use crate::wire::GridView;

/// How a glide time maps to the spring's smooth time: a critically damped spring from rest covers
/// 99% of the way in about three smooth times.
const GLIDE_PER_SMOOTH_TIME: f32 = 3.0;

/// A critically damped spring on one value: from rest it eases out, then eases into its goal
/// without overshoot, and a goal that moves every frame is tracked without jitter.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Spring {
    pub value: f32,
    velocity: f32,
}

impl Spring {
    /// A spring at rest at `value`.
    pub fn at(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    /// Moves `elapsed_s` toward `goal` for a glide of about `glide_s`, and returns the new value.
    pub fn step(&mut self, goal: f32, glide_s: f32, elapsed_s: f32) -> f32 {
        let smooth_s = (glide_s / GLIDE_PER_SMOOTH_TIME).max(1e-3);
        let omega = 2.0 / smooth_s;
        let x = omega * elapsed_s.max(0.0);
        // The exponential's Padé-style approximation keeps large steps stable.
        let decay = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
        let change = self.value - goal;
        let pull = (self.velocity + omega * change) * elapsed_s.max(0.0);
        self.velocity = (self.velocity - omega * pull) * decay;
        self.value = goal + (change + pull) * decay;
        self.value
    }
}

/// What the camera frames: the middle of the points and how far round it must be seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Framing {
    pub centre: [f32; 3],
    pub radius_m: f32,
}

/// The framing of `points` with `margin_m` of room round them; `None` without points.
pub fn framing(points: &[[f32; 3]], margin_m: f32) -> Option<Framing> {
    let first = points.first()?;
    let (low, high) = points.iter().fold((*first, *first), |(low, high), point| {
        (
            std::array::from_fn(|axis| low[axis].min(point[axis])),
            std::array::from_fn(|axis| high[axis].max(point[axis])),
        )
    });
    let centre: [f32; 3] = std::array::from_fn(|axis| (low[axis] + high[axis]) * 0.5);
    let reach = points
        .iter()
        .map(|point| {
            let offset: [f32; 3] = std::array::from_fn(|axis| point[axis] - centre[axis]);
            offset.iter().map(|value| value * value).sum::<f32>().sqrt()
        })
        .fold(0.0, f32::max);
    Some(Framing {
        centre,
        radius_m: reach + margin_m.max(0.0),
    })
}

/// The camera distance at which a sphere of `radius_m` fits a view with vertical field of view
/// `field_of_view` (radians) and width over height `aspect`.
pub fn fit_distance(radius_m: f32, field_of_view: f32, aspect: f32) -> f32 {
    let vertical = field_of_view * 0.5;
    let horizontal = ((field_of_view * 0.5).tan() * aspect.max(1e-3)).atan();
    radius_m / vertical.min(horizontal).sin().max(1e-3)
}

/// The shallowest a two-shot looks down, in radians above the floor.
pub const TWO_SHOT_LOWEST_PITCH: f32 = 0.35;

/// The camera at `(eye, target)` leaned into `shot` by its weight: its new target and the eye's
/// offset from it. It turns to the shot's centre, comes no further out than frames the shot at
/// `field_of_view` and `aspect`, and lowers its look down by the shot's `lower_rad`, never below
/// `TWO_SHOT_LOWEST_PITCH` (or its own pitch, if lower) nor its eye under `lowest_eye_m`.
pub fn lean_into(
    shot: &Shot,
    (eye, target): ([f32; 3], [f32; 3]),
    field_of_view: f32,
    aspect: f32,
    lowest_eye_m: f32,
) -> ([f32; 3], [f32; 3]) {
    let weight = shot.weight.clamp(0.0, 1.0);
    let framed: [f32; 3] =
        std::array::from_fn(|axis| target[axis] + (shot.centre[axis] - target[axis]) * weight);
    let back: [f32; 3] = std::array::from_fn(|axis| eye[axis] - target[axis]);
    let distance = back
        .iter()
        .map(|value| value * value)
        .sum::<f32>()
        .sqrt()
        .max(1e-3);
    let level = back[0].hypot(back[2]);
    let (across_x, across_z) = if level > 1e-4 {
        (back[0] / level, back[2] / level)
    } else {
        (0.0, 1.0)
    };
    let pitch = back[1].atan2(level);
    let fit = fit_distance(shot.radius_m, field_of_view, aspect);
    let near = distance + (distance.min(fit) - distance) * weight;
    let floor = ((lowest_eye_m - framed[1]) / near).clamp(-1.0, 1.0).asin();
    let lowest = TWO_SHOT_LOWEST_PITCH.max(floor).min(pitch);
    let lowered = (pitch - shot.lower_rad * weight).max(lowest);
    let (sin, cos) = lowered.sin_cos();
    (
        framed,
        [across_x * cos * near, sin * near, across_z * cos * near],
    )
}

/// The share of the view's height the acting figure fills in the follow's framing: between a
/// third and a half, so its model, stance, facing, swing, cast and fall read across a room.
pub const FIGURE_SHARE: f32 = 0.42;
pub const FIGURE_SHARE_BAND: (f32, f32) = (1.0 / 3.0, 0.5);
/// How far the follow looks down on a figure, in radians above the floor (about 29°); an area
/// spell is seen from higher (about 43°), so its ground shows.
pub const FOLLOW_PITCH: f32 = 0.5;
pub const AREA_PITCH: f32 = 0.75;
/// The steepest the follow looks down to keep its eye clear (about 69°).
const HIGHEST_PITCH: f32 = 1.2;
/// Framed points stay inside this share of the view's half width and half height.
const FILL: f32 = 0.85;
/// A walker is framed this far ahead of itself along its path, in metres.
const LEAD_M: f32 = 1.2;
/// A two-shot sees the line from its actor to its target from behind the actor's shoulder, this
/// far round from side-on (radians), the first that keeps the actor in the band.
const TWO_SHOT_TURNS: [f32; 5] = [0.45, 0.7, 0.95, 1.2, 1.4];
/// The look-at point of a two-shot sits this share of the way from the actor to the target: half
/// way for a near pair, nearer the actor for a far one (the first that keeps it in the band).
const TWO_SHOT_LEANS: [f32; 4] = [0.45, 0.3, 0.18, 0.08];
/// A two-shot looks down from the follow's tilt, or a little lower (about 23°) for a target so
/// far it would stand above the frame.
const TWO_SHOT_PITCHES: [f32; 2] = [FOLLOW_PITCH, 0.4];
/// The turns from the current one (radians) a shot that is no two-shot may be filmed from, to
/// see past a figure in the way, nearest first.
const YAW_STEPS: [f32; 7] = [0.0, 0.4, -0.4, 0.8, -0.8, 1.2, -1.2];
/// A figure whose nearest point is nearer the eye than this (metres) is in the way, and fades.
pub const NEAR_FIELD_M: f32 = 2.5;
/// A figure is before another on the screen only when nearer by at least this (metres).
const OCCLUDER_GAP_M: f32 = 0.3;
/// A figure's half width on the screen, as a share of its height.
const FIGURE_HALF_WIDTH_SHARE: f32 = 0.22;
/// A figure's box may run this share of the screen past the follow's frame and still be in it.
const FRAME_SLACK: f32 = 0.02;
/// A figure is in a corner to avoid when more than this share of its box lies in it.
const AVOID_SHARE: f32 = 0.25;
/// The TV-safe margin round the screen, and the room kept off a panel's edge, as shares of it.
const TV_SAFE: f32 = 0.05;
const PANEL_GAP: f32 = 0.01;
/// A solid square (no open floor) stands this high over the grid's floor, and a wall this high
/// over its square's floor, in metres.
const SOLID_HEIGHT_M: f32 = 2.5;
const WALL_HEIGHT_M: f32 = 2.5;
/// A sight line is tested every this many metres, up to this far short of the filmed point.
const SIGHT_STEP_M: f32 = 0.3;
const SIGHT_END_M: f32 = 0.9;
/// Scenery the view cut cuts by at least this share no longer hides a sight line.
const CLEARED_SHARE: f32 = 0.9;

/// A standing figure: where its feet are and how tall it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Figure {
    pub feet: [f32; 3],
    pub height_m: f32,
}

impl Figure {
    fn middle(&self) -> [f32; 3] {
        [
            self.feet[0],
            self.feet[1] + self.height_m * 0.5,
            self.feet[2],
        ]
    }

    fn head(&self) -> [f32; 3] {
        [self.feet[0], self.feet[1] + self.height_m, self.feet[2]]
    }
}

/// What the follow films.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Subject {
    /// The acting figure standing (or one combatant in focus).
    Idle(Figure),
    /// A walker, and a point a little further along its path.
    Move { walker: Figure, ahead: [f32; 3] },
    /// An attacker or a caster and its target.
    TwoShot { actor: Figure, target: Figure },
    /// A caster and the area of its spell.
    Area {
        actor: Figure,
        centre: [f32; 3],
        radius_m: f32,
    },
}

impl Subject {
    /// `idle`, `move`, `two_shot` or `area`, for the log.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Idle(_) => "idle",
            Self::Move { .. } => "move",
            Self::TwoShot { .. } => "two_shot",
            Self::Area { .. } => "area",
        }
    }

    /// The figures it films: its actor, and a two-shot's target.
    pub fn figures(&self) -> Vec<Figure> {
        match *self {
            Self::TwoShot { actor, target } => vec![actor, target],
            _ => vec![self.actor()],
        }
    }

    /// The acting figure.
    pub fn actor(&self) -> Figure {
        match *self {
            Self::Idle(actor)
            | Self::Move { walker: actor, .. }
            | Self::TwoShot { actor, .. }
            | Self::Area { actor, .. } => actor,
        }
    }
}

/// An orbit camera's placing: what it looks at, from how far, round (`yaw`, 0 looking from +Z)
/// and down (`pitch`, above the floor).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub target: [f32; 3],
    pub distance_m: f32,
    pub yaw: f32,
    pub pitch: f32,
}

impl Pose {
    /// The unit vector from the look-at point to the eye.
    fn back(&self) -> [f32; 3] {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw]
    }

    pub fn eye(&self) -> [f32; 3] {
        let back = self.back();
        std::array::from_fn(|axis| self.target[axis] + back[axis] * self.distance_m)
    }

    /// The camera's right, up and forward.
    fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let forward = self.back().map(|value| -value);
        let right = unit(cross(forward, [0.0, 1.0, 0.0]));
        (right, cross(right, forward), forward)
    }

    /// Where `point` shows in the view, from -1 to 1 across and up (`None` behind the eye).
    pub fn project(&self, point: [f32; 3], field_of_view: f32, aspect: f32) -> Option<[f32; 2]> {
        let (right, up, forward) = self.basis();
        let eye = self.eye();
        let offset: [f32; 3] = std::array::from_fn(|axis| point[axis] - eye[axis]);
        let depth = dot(offset, forward);
        if depth <= 1e-3 {
            return None;
        }
        let tan_v = (field_of_view * 0.5).tan();
        Some([
            dot(offset, right) / (depth * tan_v * aspect),
            dot(offset, up) / (depth * tan_v),
        ])
    }
}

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
            let tall = top < 0.35 && bottom > 0.65;
            if panel.rail || (tall && left > 0.5) {
                frame.right = frame.right.min(left - PANEL_GAP);
            } else if tall && right < 0.5 {
                frame.left = frame.left.max(right + PANEL_GAP);
            } else {
                frame.avoid.push(panel.edges);
            }
        }
        frame
    }

    /// Its middle, from -1 to 1 across and up.
    fn middle(&self) -> [f32; 2] {
        [self.left + self.right - 1.0, 1.0 - (self.top + self.bottom)]
    }

    /// Its half width and half height, in the same measure.
    fn half(&self) -> [f32; 2] {
        [
            (self.right - self.left).max(0.05),
            (self.bottom - self.top).max(0.05),
        ]
    }

    /// Whether a figure's screen box (-1 to 1 across and up) runs out of it by more than a little.
    fn holds(&self, found: &ScreenBox) -> bool {
        let slack = FRAME_SLACK * 2.0;
        found.min[0] >= self.left * 2.0 - 1.0 - slack
            && found.max[0] <= self.right * 2.0 - 1.0 + slack
            && found.max[1] <= 1.0 - self.top * 2.0 + slack
            && found.min[1] >= 1.0 - self.bottom * 2.0 - slack
    }

    /// Whether a figure's screen box lies in one of the corners to avoid, by more than a little.
    fn crowds(&self, found: &ScreenBox) -> bool {
        let area = (found.max[0] - found.min[0]) * (found.max[1] - found.min[1]);
        self.avoid.iter().any(|&[left, top, right, bottom]| {
            let across = found.max[0].min(right * 2.0 - 1.0) - found.min[0].max(left * 2.0 - 1.0);
            let up = found.max[1].min(1.0 - top * 2.0) - found.min[1].max(1.0 - bottom * 2.0);
            across > 0.0 && up > 0.0 && across * up > area.max(1e-6) * AVOID_SHARE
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
    square_m: f32,
    cols: u16,
    rows: u16,
    floors: Vec<Option<f32>>,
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

/// The share of the view's height `figure` fills from `pose`.
pub fn figure_share(figure: &Figure, pose: &Pose, field_of_view: f32, aspect: f32) -> f32 {
    match (
        pose.project(figure.feet, field_of_view, aspect),
        pose.project(figure.head(), field_of_view, aspect),
    ) {
        (Some(feet), Some(head)) => (head[1] - feet[1]).abs() * 0.5,
        _ => 0.0,
    }
}

/// The follow's framing of `subject` with a view `aspect` wide in `room`: its figures kept in the
/// room's frame (clear of the turn order and the panels), looking down a little more where its eye
/// would be under the room's lowest eye (the floor's or the roof cutaway's clearance), so it never
/// films from inside a wall, and refitting at that tilt so everything framed stays in view.
///
/// Of the turns it may film from (near `yaw_now`; for a two-shot, from behind its actor's either
/// shoulder), it takes the one that keeps its figures in the frame, then the one with the fewest
/// sight lines to them through the room's scenery (less what the view cut clears), then the
/// fewest `others` in the way (`in_the_way`), then the one that keeps them out of the frame's
/// corners to avoid (the dice tray), then for a two-shot one that keeps its actor in the band,
/// then the nearest to its preference.
pub fn compose(
    subject: &Subject,
    others: &[Figure],
    yaw_now: f32,
    (field_of_view, aspect): (f32, f32),
    room: &Room,
) -> Pose {
    let view = (field_of_view, aspect);
    let filmed = subject.figures();
    let frame = &room.frame;
    let boxes = |pose: &Pose| -> Vec<Option<ScreenBox>> {
        filmed
            .iter()
            .map(|figure| screen_box(figure, pose, view))
            .collect()
    };
    let outside = |found: &[Option<ScreenBox>]| {
        found
            .iter()
            .filter(|found| found.as_ref().is_none_or(|found| !frame.holds(found)))
            .count()
    };
    let crowded = |found: &[Option<ScreenBox>]| {
        found
            .iter()
            .flatten()
            .filter(|found| frame.crowds(found))
            .count()
    };
    // Scenery the view cut clears (in its volume, whole) hides nothing.
    let cut = room.view_cut.then(|| ViewCut::filming(subject));
    let hidden = |pose: &Pose| {
        let eye = pose.eye();
        let forward = pose.basis().2;
        let cleared = |at: [f32; 3]| {
            cut.as_ref()
                .is_some_and(|cut| cut.share(eye, forward, at) >= CLEARED_SHARE)
        };
        filmed
            .iter()
            .flat_map(|figure| [figure.middle(), figure.head()])
            .filter(|point| room.scenery.blocks(eye, *point, &cleared))
            .count()
    };
    let blocked = |pose: &Pose| {
        others
            .iter()
            .filter(|other| in_the_way(other, &filmed, pose, view))
            .count()
    };
    // Out of the band (a far target under a high roof), the nearest to it is best.
    let short_of_band = |pose: &Pose| {
        let share = figure_share(&subject.actor(), pose, field_of_view, aspect);
        let short = (FIGURE_SHARE_BAND.0 - share)
            .max(share - FIGURE_SHARE_BAND.1)
            .max(0.0);
        (short * 1000.0) as u32
    };
    type Key = (usize, usize, usize, usize, bool, u32, usize);
    let mut best: Option<(Key, Pose)> = None;
    for (rank, (shot, in_band)) in shots(subject, yaw_now, view, room).into_iter().enumerate() {
        let found = boxes(&shot);
        let key = (
            outside(&found),
            hidden(&shot),
            blocked(&shot),
            crowded(&found),
            !in_band,
            short_of_band(&shot),
            rank,
        );
        if best.as_ref().is_none_or(|(best_key, _)| key < *best_key) {
            best = Some((key, shot));
        }
    }
    best.map_or_else(
        || {
            let pose = composed(subject, yaw_now, FOLLOW_PITCH, view, frame);
            raised(
                |pitch| composed(subject, yaw_now, pitch, view, frame),
                pose,
                room.lowest_eye_m,
            )
        },
        |(_, pose)| pose,
    )
}

/// Whether `other` stands in the way of filming `filmed` from `pose`: within `NEAR_FIELD_M` of
/// its eye, or nearer the eye than one of them and over it on the screen.
pub fn in_the_way(other: &Figure, filmed: &[Figure], pose: &Pose, view: (f32, f32)) -> bool {
    let eye = pose.eye();
    let nearest = [
        other.feet[0],
        eye[1].clamp(other.feet[1], other.feet[1] + other.height_m),
        other.feet[2],
    ];
    let to_eye: [f32; 3] = std::array::from_fn(|axis| nearest[axis] - eye[axis]);
    if dot(to_eye, to_eye).sqrt() < NEAR_FIELD_M {
        return true;
    }
    let Some(over) = screen_box(other, pose, view) else {
        return false;
    };
    filmed.iter().any(|figure| {
        screen_box(figure, pose, view).is_some_and(|under| {
            over.depth + OCCLUDER_GAP_M < under.depth
                && over.min[0] < under.max[0]
                && under.min[0] < over.max[0]
                && over.min[1] < under.max[1]
                && under.min[1] < over.max[1]
        })
    })
}

/// A figure's box on the screen (-1 to 1 across and up) and the depth of its middle.
struct ScreenBox {
    min: [f32; 2],
    max: [f32; 2],
    depth: f32,
}

fn screen_box(
    figure: &Figure,
    pose: &Pose,
    (field_of_view, aspect): (f32, f32),
) -> Option<ScreenBox> {
    let (right, _, forward) = pose.basis();
    let half_width = figure.height_m * FIGURE_HALF_WIDTH_SHARE;
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for end in [figure.feet, figure.head()] {
        for side in [-1.0, 1.0] {
            let corner = std::array::from_fn(|axis| end[axis] + right[axis] * half_width * side);
            let point = pose.project(corner, field_of_view, aspect)?;
            for axis in 0..2 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
    }
    let middle: [f32; 3] = std::array::from_fn(|axis| figure.middle()[axis] - pose.eye()[axis]);
    Some(ScreenBox {
        min,
        max,
        depth: dot(middle, forward),
    })
}

/// The poses the follow may film `subject` from, most preferred first, each with whether it
/// keeps the acting figure in the band; each raised over `lowest_eye_m` and refitted.
fn shots(subject: &Subject, yaw_now: f32, view: (f32, f32), room: &Room) -> Vec<(Pose, bool)> {
    let frame = &room.frame;
    let in_band = |pose: &Pose| {
        let share = figure_share(&subject.actor(), pose, view.0, view.1);
        share >= FIGURE_SHARE_BAND.0 - 0.005 && share <= FIGURE_SHARE_BAND.1 + 0.005
    };
    let Subject::TwoShot { actor, target } = *subject else {
        return YAW_STEPS
            .iter()
            .map(|step| {
                let yaw = wrapped(yaw_now + step);
                let pitch = if matches!(subject, Subject::Area { .. }) {
                    AREA_PITCH
                } else {
                    FOLLOW_PITCH
                };
                let pose = composed(subject, yaw, pitch, view, frame);
                let pose = raised(
                    |pitch| composed(subject, yaw, pitch, view, frame),
                    pose,
                    room.lowest_eye_m,
                );
                (pose, in_band(&pose))
            })
            .collect();
    };
    let (dx, dz) = (
        target.feet[0] - actor.feet[0],
        target.feet[2] - actor.feet[2],
    );
    let apart = dx.hypot(dz);
    if apart < 1e-2 {
        return shots(&Subject::Idle(actor), yaw_now, view, room);
    }
    let along = [dx / apart, dz / apart];
    let yaw_of = |side: f32, turn: f32| {
        let (sin, cos) = turn.sin_cos();
        // Side-on is across the line; turning takes the eye round behind the actor.
        let across = [-along[1] * side, along[0] * side];
        let back = [
            across[0] * cos - along[0] * sin,
            across[1] * cos - along[1] * sin,
        ];
        back[0].atan2(back[1])
    };
    let middle_turn = TWO_SHOT_TURNS[1];
    let near_side = if wrapped(yaw_of(1.0, middle_turn) - yaw_now).abs()
        <= wrapped(yaw_of(-1.0, middle_turn) - yaw_now).abs()
    {
        1.0
    } else {
        -1.0
    };
    let mut poses = Vec::new();
    for pitch in TWO_SHOT_PITCHES {
        for side in [near_side, -near_side] {
            for lean in TWO_SHOT_LEANS {
                for turn in TWO_SHOT_TURNS {
                    let yaw = yaw_of(side, turn);
                    let at = |pitch| two_shot(&actor, &target, (lean, yaw, pitch), view, frame);
                    let pose = raised(at, at(pitch), room.lowest_eye_m);
                    poses.push((pose, in_band(&pose)));
                }
            }
        }
    }
    poses
}

/// `pose` looked down at more steeply, refitted by `at` at each tilt, until its eye clears
/// `lowest_eye_m`, up to `HIGHEST_PITCH`.
fn raised(at: impl Fn(f32) -> Pose, mut pose: Pose, lowest_eye_m: f32) -> Pose {
    for _ in 0..6 {
        let rise = lowest_eye_m - pose.target[1];
        if pose.distance_m * pose.pitch.sin() >= rise - 1e-3 || pose.pitch >= HIGHEST_PITCH {
            break;
        }
        let pitch = (rise / pose.distance_m)
            .clamp(-1.0, 1.0)
            .asin()
            .max(pose.pitch + 0.02)
            .min(HIGHEST_PITCH);
        pose = at(pitch);
    }
    let rise = lowest_eye_m - pose.target[1];
    if pose.distance_m * pose.pitch.sin() >= rise {
        return pose;
    }
    // Still under at the steepest: further back along the same line.
    Pose {
        distance_m: rise / pose.pitch.sin().max(1e-3),
        ..pose
    }
}

/// `subject` filmed from `yaw` and `pitch`, held in `frame`.
fn composed(subject: &Subject, yaw: f32, pitch: f32, view: (f32, f32), frame: &Frame) -> Pose {
    let pose = match *subject {
        Subject::Idle(figure) => {
            let pose = Pose {
                target: figure.middle(),
                distance_m: 1.0,
                yaw,
                pitch,
            };
            let sized = sized(&figure, pose, view, FIGURE_SHARE);
            let fit = fit_points(&[figure.feet, figure.head()], &pose, view, frame);
            Pose {
                distance_m: sized.distance_m.max(fit),
                ..sized
            }
        }
        Subject::Move { walker, ahead } => {
            let middle = walker.middle();
            let (dx, dz) = (ahead[0] - middle[0], ahead[2] - middle[2]);
            let lead = dx.hypot(dz).min(LEAD_M) / dx.hypot(dz).max(1e-3);
            let target = [middle[0] + dx * lead, middle[1], middle[2] + dz * lead];
            let pose = Pose {
                target,
                distance_m: 1.0,
                yaw,
                pitch,
            };
            let fit = fit_points(&[walker.feet, walker.head()], &pose, view, frame);
            let sized = sized(&walker, pose, view, FIGURE_SHARE);
            Pose {
                distance_m: sized.distance_m.max(fit),
                ..sized
            }
        }
        Subject::TwoShot { actor, target } => {
            return two_shot(
                &actor,
                &target,
                (TWO_SHOT_LEANS[0], yaw, pitch),
                view,
                frame,
            );
        }
        Subject::Area {
            actor,
            centre,
            radius_m,
        } => {
            let mut points = vec![actor.feet, actor.head()];
            for (x, z) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                points.push([
                    centre[0] + x * radius_m,
                    centre[1],
                    centre[2] + z * radius_m,
                ]);
            }
            let Some(framed) = framing(&points, 0.0) else {
                return composed(&Subject::Idle(actor), yaw, pitch, view, frame);
            };
            let pose = Pose {
                target: framed.centre,
                distance_m: 1.0,
                yaw,
                pitch,
            };
            let fit = fit_points(&points, &pose, view, frame);
            Pose {
                distance_m: fit,
                ..pose
            }
        }
    };
    placed(pose, view, frame)
}

/// A two-shot from `yaw` and `pitch`, looking at the point `lean` of the way from the actor to
/// its target: as near as shows both in `frame`, never so near the actor fills more than the
/// band's top.
fn two_shot(
    actor: &Figure,
    target: &Figure,
    (lean, yaw, pitch): (f32, f32, f32),
    view: (f32, f32),
    frame: &Frame,
) -> Pose {
    let (from, to) = (actor.middle(), target.middle());
    let pose = Pose {
        target: std::array::from_fn(|axis| from[axis] + (to[axis] - from[axis]) * lean),
        distance_m: 1.0,
        yaw,
        pitch,
    };
    let points = [actor.feet, actor.head(), target.feet, target.head()];
    let fit = fit_points(&points, &pose, view, frame);
    let fitted = Pose {
        distance_m: fit,
        ..pose
    };
    if figure_share(actor, &fitted, view.0, view.1) > FIGURE_SHARE_BAND.1 {
        let sized = sized(actor, pose, view, FIGURE_SHARE_BAND.1);
        let pose = Pose {
            distance_m: sized.distance_m.max(fit),
            ..pose
        };
        return placed(pose, view, frame);
    }
    placed(fitted, view, frame)
}

/// `pose` slid across its view so what it looks at shows at the middle of `frame`, at the same
/// distance (`fit_points` measures for that).
fn placed(pose: Pose, (field_of_view, aspect): (f32, f32), frame: &Frame) -> Pose {
    let (right, up, _) = pose.basis();
    let middle = frame.middle();
    let tan_v = (field_of_view * 0.5).tan();
    let slide = [
        middle[0] * tan_v * aspect * pose.distance_m,
        middle[1] * tan_v * pose.distance_m,
    ];
    Pose {
        target: std::array::from_fn(|axis| {
            pose.target[axis] - right[axis] * slide[0] - up[axis] * slide[1]
        }),
        ..pose
    }
}

/// `pose` moved along its line of sight until `figure` fills `share` of the view's height.
fn sized(figure: &Figure, pose: Pose, (field_of_view, aspect): (f32, f32), share: f32) -> Pose {
    let tan_v = (field_of_view * 0.5).tan();
    let mut pose = Pose {
        distance_m: figure.height_m / (share * 2.0 * tan_v),
        ..pose
    };
    // The share falls about as the distance grows; three steps settle the foreshortening.
    for _ in 0..3 {
        let seen = figure_share(figure, &pose, field_of_view, aspect).max(1e-3);
        let eye_to_figure = pose.distance_m;
        pose.distance_m = (eye_to_figure * seen / share).max(0.5);
    }
    pose
}

/// The least distance from `pose`'s look-at point, along its line of sight, at which every one
/// of `points` shows inside `FILL` of `frame` once the look-at point shows at the frame's middle
/// (`placed`).
fn fit_points(
    points: &[[f32; 3]],
    pose: &Pose,
    (field_of_view, aspect): (f32, f32),
    frame: &Frame,
) -> f32 {
    let (right, up, forward) = pose.basis();
    let (middle, half) = (frame.middle(), frame.half());
    let tan_v = (field_of_view * 0.5).tan();
    let tan_h = tan_v * aspect;
    points
        .iter()
        .map(|point| {
            let offset: [f32; 3] = std::array::from_fn(|axis| point[axis] - pose.target[axis]);
            let ahead = dot(offset, forward);
            // Off the middle of the frame, a point nearer or farther than the look-at point
            // shows a little off where it would at the look-at point's depth.
            let across = (dot(offset, right) - middle[0] * tan_h * ahead).abs();
            let over = (dot(offset, up) - middle[1] * tan_v * ahead).abs();
            (across / (tan_h * half[0] * FILL) - ahead)
                .max(over / (tan_v * half[1] * FILL) - ahead)
                .max(0.5 - ahead)
        })
        .fold(0.5, f32::max)
}

/// `angle` (radians) brought into -π..π.
pub fn wrapped(angle: f32) -> f32 {
    let turn = std::f32::consts::TAU;
    angle - turn * ((angle + std::f32::consts::PI) / turn).floor()
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt();
    if length > 1e-6 {
        v.map(|value| value / length)
    } else {
        [1.0, 0.0, 0.0]
    }
}
