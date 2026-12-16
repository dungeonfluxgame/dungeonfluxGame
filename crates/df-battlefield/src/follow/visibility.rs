//! Framing constants, figure screen-box projection, occlusion checks, and frustum fitting helpers.

use super::pose::{Figure, Pose};
use super::room::{Frame, Scenery};
use super::spring::dot;

/// The share of the view's height the acting figure fills in the follow's framing: between a
/// third and a half, so its model, stance, facing, swing, cast and fall read across a room.
pub const FIGURE_SHARE: f32 = 0.42;
pub const FIGURE_SHARE_BAND: (f32, f32) = (1.0 / 3.0, 0.5);
/// The least share of the view's height any filmed figure fills (about 125 px of 1080): a far
/// two-shot's actor and target both read even where the band cannot hold.
pub const LEAST_FIGURE_SHARE: f32 = 0.115;
/// How far the follow looks down on a figure, in radians above the floor (about 38°: a heroic
/// three-quarter look that still reads the grid round it); an area spell is seen from higher
/// (about 43°), so its ground shows.
pub const FOLLOW_PITCH: f32 = 0.66;
pub const AREA_PITCH: f32 = 0.75;
/// How far Home's whole-battle overview looks down (about 40°).
pub const OVERVIEW_PITCH: f32 = 0.70;
/// How far the battle's closing shot of the winners looks down (about 32°), low enough that their
/// faces and weapons read, and the steepest it may look down to keep its eye clear (about 38°).
pub const VICTORY_PITCH: f32 = 0.56;
pub const VICTORY_HIGHEST_PITCH: f32 = 0.66;
/// The steepest the follow and Home look down to keep the eye clear (about 47.5°); past it the
/// eye backs away along its line instead of plunging to a top-down view.
pub const HIGHEST_PITCH: f32 = 0.83;

/// Framed points stay inside this share of the view's half width and half height.
const FILL: f32 = 0.85;
/// The turns from the current one (radians) a shot that is no two-shot may be filmed from, to
/// see past a figure or a wall in the way, nearest first: the whole way round, so the eye can
/// swing to the open side of any wall rather than film through it.
pub(crate) const YAW_STEPS: [f32; 16] = [
    0.0,
    0.4,
    -0.4,
    0.8,
    -0.8,
    1.2,
    -1.2,
    1.6,
    -1.6,
    2.0,
    -2.0,
    2.4,
    -2.4,
    2.8,
    -2.8,
    std::f32::consts::PI,
];
/// A figure whose nearest point is nearer the eye than this (metres) is in the way, and fades.
pub const NEAR_FIELD_M: f32 = 2.5;
/// No figure, standing or lying, may be nearer the eye than this (metres): nearer, its legs or
/// its body would fill the lens.
pub const NEAREST_FIGURE_M: f32 = 2.3;
/// A figure is before another on the screen only when nearer by at least this (metres).
const OCCLUDER_GAP_M: f32 = 0.3;
/// A filmed figure more than this share of whose box on the screen other figures before it cover
/// ([`hidden_share`]) is badly hidden: the follow films it from elsewhere when it can, before it
/// weighs anything but keeping the filmed in the frame and the lens clear of figures.
pub const MOST_HIDDEN_SHARE: f32 = 0.2;
/// The follow keeps to this turn (radians) either way of the way it films from now whenever a
/// shot there keeps its figures framed, seen and off the corners, with its eye in the open: it
/// swings further round only when it must, never for a finer point of composition.
pub const YAW_KEPT: f32 = std::f32::consts::FRAC_PI_4;
/// A figure's half width on the screen, as a share of its height.
const FIGURE_HALF_WIDTH_SHARE: f32 = 0.22;
/// How much wider than its box a winner needs on the screen in the closing shot, clear of the
/// others: room for its shoulders and its weapon.
const SPACED_WIDTH_SHARE: f32 = 1.2;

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

/// How much `figures` overlap one another on the screen from `pose`, whichever is nearer: over
/// every pair whose boxes (each widened by `SPACED_WIDTH_SHARE` for its shoulders and its
/// weapon) meet, the width they share as a share of the narrower box, summed, in tenths rounded
/// up. 0 when the closing shot shows the winners side by side; the more one hides another, the
/// more.
pub(crate) fn overlap_tenths(figures: &[Figure], pose: &Pose, view: (f32, f32)) -> u32 {
    let boxes: Vec<ScreenBox> = figures
        .iter()
        .filter_map(|figure| screen_box(figure, pose, view))
        .map(|found| {
            let widen = (found.max[0] - found.min[0]) * (SPACED_WIDTH_SHARE - 1.0) * 0.5;
            ScreenBox {
                min: [found.min[0] - widen, found.min[1]],
                max: [found.max[0] + widen, found.max[1]],
                depth: found.depth,
            }
        })
        .collect();
    let shared: f32 = boxes
        .iter()
        .enumerate()
        .flat_map(|(index, one)| boxes[index + 1..].iter().map(move |other| (one, other)))
        .filter(|(one, other)| one.min[1] < other.max[1] && other.min[1] < one.max[1])
        .map(|(one, other)| {
            let width = one.max[0].min(other.max[0]) - one.min[0].max(other.min[0]);
            let narrower = (one.max[0] - one.min[0]).min(other.max[0] - other.min[0]);
            (width / narrower.max(1e-6)).max(0.0)
        })
        .sum();
    (shared * 10.0).ceil() as u32
}

/// The figures' middles and heads that the room's scenery hides from `eye`, less what `cleared`
/// clears.
pub(crate) fn hidden_points(
    figures: &[Figure],
    scenery: &Scenery,
    eye: [f32; 3],
    cleared: &dyn Fn([f32; 3]) -> bool,
) -> usize {
    figures
        .iter()
        .flat_map(|figure| [figure.middle(), figure.head()])
        .filter(|point| scenery.blocks(eye, *point, cleared))
        .count()
}

/// How far `figure`'s nearest point (on the upright line from its feet to its head) is from
/// `eye`, in metres.
pub fn nearest_m(figure: &Figure, eye: [f32; 3]) -> f32 {
    let nearest = [
        figure.feet[0],
        eye[1].clamp(figure.feet[1], figure.feet[1] + figure.height_m),
        figure.feet[2],
    ];
    let to_eye: [f32; 3] = std::array::from_fn(|axis| nearest[axis] - eye[axis]);
    dot(to_eye, to_eye).sqrt()
}

/// A bystander can hide the arrow even when both faces are visible.
/// Score the projected flight between the two chests, including the bow hand.
pub fn crosses_action(other: &Figure, filmed: &[Figure], pose: &Pose, view: (f32, f32)) -> bool {
    let [actor, target] = filmed else {
        return false;
    };
    let chest = |f: &Figure, height: f32| {
        let mut p = f.feet;
        p[1] += f.height_m * height;
        pose.project(p, view.0, view.1)
    };
    let (Some(a), Some(b), Some(bounds)) = (
        chest(actor, 0.78),
        chest(target, 0.62),
        screen_box(other, pose, view),
    ) else {
        return false;
    };
    let mut start = 0.12_f32;
    let mut end = 0.88_f32;
    for i in 0..2 {
        let travel = b[i] - a[i];
        if travel.abs() < 1e-5 {
            if a[i] < bounds.min[i] || a[i] > bounds.max[i] {
                return false;
            }
            continue;
        }
        let t0 = (bounds.min[i] - a[i]) / travel;
        let t1 = (bounds.max[i] - a[i]) / travel;
        start = start.max(t0.min(t1));
        end = end.min(t0.max(t1));
    }
    start < end
}

/// The planner avoids even grazing a bystander. During playback keep that
/// bystander visible until it masks a meaningful part of a subject, or
/// moves into the lens. Crossing a projected line alone is not occlusion.
pub fn blocks_subject(other: &Figure, filmed: &[Figure], pose: &Pose, view: (f32, f32)) -> bool {
    nearest_m(other, pose.eye()) < NEAR_FIELD_M
        || filmed
            .iter()
            .any(|f| hidden_share(f, std::slice::from_ref(other), pose, view) > MOST_HIDDEN_SHARE)
}

/// Whether `other` stands in the way of filming `filmed` from `pose`: within `NEAR_FIELD_M` of
/// its eye, or nearer the eye than one of them and over it on the screen.
pub fn in_the_way(other: &Figure, filmed: &[Figure], pose: &Pose, view: (f32, f32)) -> bool {
    let eye = pose.eye();
    if nearest_m(other, eye) < NEAR_FIELD_M {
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

/// The share of `figure`'s box on the screen from `pose` that the boxes of `others` standing
/// before it cover (each one's overlap added, at most 1); 0 off the screen.
pub fn hidden_share(figure: &Figure, others: &[Figure], pose: &Pose, view: (f32, f32)) -> f32 {
    let Some(under) = screen_box(figure, pose, view) else {
        return 0.0;
    };
    let covered: f32 = others
        .iter()
        .filter_map(|other| screen_box(other, pose, view))
        .map(|over| under.covered_by(&over))
        .sum();
    covered.min(1.0)
}

/// A figure's box on the screen (-1 to 1 across and up) and the depth of its middle.
pub(crate) struct ScreenBox {
    pub(crate) min: [f32; 2],
    pub(crate) max: [f32; 2],
    pub(crate) depth: f32,
}

impl ScreenBox {
    pub(crate) fn covered_by(&self, over: &Self) -> f32 {
        if over.depth + OCCLUDER_GAP_M >= self.depth {
            return 0.;
        }
        let area = ((self.max[0] - self.min[0]) * (self.max[1] - self.min[1])).max(1e-6);
        let overlap = |axis: usize| {
            (over.max[axis].min(self.max[axis]) - over.min[axis].max(self.min[axis])).max(0.)
        };
        overlap(0) * overlap(1) / area
    }
}

pub(crate) fn screen_box(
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

/// `pose` looked down at more steeply, refitted by `at` at each tilt, until its eye clears
/// `lowest_eye_m`, up to `highest_pitch`.
pub(crate) fn raised(
    at: impl Fn(f32) -> Pose,
    mut pose: Pose,
    (lowest_eye_m, highest_pitch): (f32, f32),
) -> Pose {
    for _ in 0..6 {
        let rise = lowest_eye_m - pose.target[1];
        if pose.distance_m * pose.pitch.sin() >= rise - 1e-3 || pose.pitch >= highest_pitch {
            break;
        }
        let pitch = (rise / pose.distance_m)
            .clamp(-1.0, 1.0)
            .asin()
            .max(pose.pitch + 0.02)
            .min(highest_pitch);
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

/// `pose` slid across its view so what it looks at shows at the middle of `frame`, at the same
/// distance (`fit_points` measures for that).
pub(crate) fn placed(pose: Pose, (field_of_view, aspect): (f32, f32), frame: &Frame) -> Pose {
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
pub(crate) fn sized(
    figure: &Figure,
    pose: Pose,
    (field_of_view, aspect): (f32, f32),
    share: f32,
) -> Pose {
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
pub(crate) fn fit_points(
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
