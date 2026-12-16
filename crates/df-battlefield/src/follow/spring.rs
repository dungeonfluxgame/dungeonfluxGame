//! Critically damped camera spring, point-set framing, two-shot leaning, and angle/vector math.

use crate::feel::Shot;

/// How a glide time maps to the spring's smooth time: a critically damped spring from rest covers
/// 99% of the way in about three smooth times.
const GLIDE_PER_SMOOTH_TIME: f32 = 3.0;

/// The shallowest a two-shot looks down, in radians above the floor.
pub const TWO_SHOT_LOWEST_PITCH: f32 = 0.35;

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

/// `angle` (radians) brought into -π..π.
pub fn wrapped(angle: f32) -> f32 {
    let turn = std::f32::consts::TAU;
    angle - turn * ((angle + std::f32::consts::PI) / turn).floor()
}

pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt();
    if length > 1e-6 {
        v.map(|value| value / length)
    } else {
        [1.0, 0.0, 0.0]
    }
}
