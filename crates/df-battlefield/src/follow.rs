//! The camera follow's arithmetic, kept free of the page so it is tested natively: a critically
//! damped spring that glides the camera to its goal without overshoot, and the framing of a few
//! points (the active combatant with its target or destination) at the camera's field of view.

/// How a glide time maps to the spring's smooth time: a critically damped spring from rest covers
/// 99% of the way in about three smooth times.
const GLIDE_PER_SMOOTH_TIME: f32 = 3.0;

/// A critically damped spring on one value: from rest it eases out, then eases into its goal
/// without overshoot, and a goal that moves every frame is tracked without jitter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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
#[derive(Clone, Copy, Debug, PartialEq)]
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
