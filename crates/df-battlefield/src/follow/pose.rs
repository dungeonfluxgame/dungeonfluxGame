//! Standing [`Figure`], filmed [`Subject`], and orbit camera [`Pose`] projection primitives.

use super::spring::{cross, dot, unit};

/// A standing figure: where its feet are and how tall it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Figure {
    pub feet: [f32; 3],
    pub height_m: f32,
}

impl Figure {
    /// Half its height over its feet.
    pub fn middle(&self) -> [f32; 3] {
        [
            self.feet[0],
            self.feet[1] + self.height_m * 0.5,
            self.feet[2],
        ]
    }

    pub(crate) fn head(&self) -> [f32; 3] {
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
    pub(crate) fn back(&self) -> [f32; 3] {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw]
    }

    pub fn eye(&self) -> [f32; 3] {
        let back = self.back();
        std::array::from_fn(|axis| self.target[axis] + back[axis] * self.distance_m)
    }

    /// The camera's right, up and forward.
    pub(crate) fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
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
