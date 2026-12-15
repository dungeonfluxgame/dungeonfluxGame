//! The camera follow's arithmetic, kept free of the page so it is tested natively: a critically
//! damped spring that glides the camera to its goal without overshoot, and the framing of a few
//! points (the active combatant with its target or destination) at the camera's field of view,
//! and how a two-shot (`feel::Shot`) leans the camera.
use std::collections::BTreeSet;
mod fall;
pub use fall::fall_insert;
#[cfg(any(target_arch = "wasm32", test))]
pub use fall::paired_fall;
mod exchange;
pub use exchange::Exchange;
mod arrival;
pub use arrival::{ARRIVAL_FOV, Arrival, arrival_lift, arrive};
mod reinforcements;
pub use reinforcements::reinforcements;
mod take;
pub use take::{Coverage, Receiver, Take};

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
/// A fallen body lies this far (metres, level) round where it fell, and this high, for framing.
const FALLEN_REACH_M: f32 = 1.2;
const FALLEN_HEIGHT_M: f32 = 0.5;
/// A turn this far either side of the winners' facing (radians) films them from the front.
const FACING_STEP: f32 = 0.45;
/// Framed points stay inside this share of the view's half width and half height.
const FILL: f32 = 0.85;
/// A walker is framed this far ahead of itself along its path, in metres.
const LEAD_M: f32 = 1.2;
/// A two-shot sees the line from its actor to its target from behind the actor's shoulder, this
/// far round from side-on (radians), the first that keeps the actor in the band; nearly side-on
/// last, for a target so far that only a look across the line keeps both large enough.
const TWO_SHOT_TURNS: [f32; 6] = [0.45, 0.7, 0.95, 1.2, 1.4, 0.2];
/// The look-at point of a two-shot sits this share of the way from the actor to the target: half
/// way for a near pair, nearer the actor for a far one (the first that keeps it in the band).
const TWO_SHOT_LEANS: [f32; 4] = [0.45, 0.3, 0.18, 0.08];
/// A two-shot looks down from the follow's tilt, or a little lower (about 36°) for a target so
/// far it would stand above the frame.
const TWO_SHOT_PITCHES: [f32; 2] = [FOLLOW_PITCH, 0.63];
/// The turns from the current one (radians) a shot that is no two-shot may be filmed from, to
/// see past a figure or a wall in the way, nearest first: the whole way round, so the eye can
/// swing to the open side of any wall rather than film through it.
const YAW_STEPS: [f32; 16] = [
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
const CLEARED_SHARE: f32 = 0.9;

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

    /// A bind is higher than a body hit. Keep the crossed edges over
    /// the gap between faces and centre the pair in the clear TV area.
    /// Translate the camera and subject together to preserve the orbit.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn balance_parry(&mut self, actor: Figure, target: Figure, view: (f32, f32)) {
        if view.1 < 1.2 {
            return;
        }
        let (right, up, forward) = self.basis();
        let eye = self.eye();
        let tan = (view.0 * 0.5).tan();
        let mut x = 0.;
        let mut top = f32::NEG_INFINITY;
        let mut bottom = f32::INFINITY;
        // The result card grows upward as the d20 comes to rest.
        // Leave space below the rear boot on either side of the axis.
        let foot_limit = 0.425;
        for fig in [actor, target] {
            let centre = std::array::from_fn(|i| fig.middle()[i] - eye[i]);
            x += (dot(centre, right) + 0.155 * view.1 * tan * dot(centre, forward)) * 0.5;
            let base = std::array::from_fn(|i| fig.feet[i] - eye[i]);
            let mut raised = base;
            raised[1] += fig.height_m * 1.27;
            top = top.max(dot(raised, up) - 0.78 * tan * dot(raised, forward));
            bottom = bottom.min(dot(base, up) + foot_limit * tan * dot(base, forward));
        }
        let retreat = ((top - bottom) / ((0.78 + foot_limit) * tan)).max(0.);
        self.distance_m += retreat;
        let y = 0_f32.clamp(
            top - 0.78 * tan * retreat,
            (bottom + foot_limit * tan * retreat).max(top - 0.78 * tan * retreat),
        );
        self.target = std::array::from_fn(|i| self.target[i] + right[i] * x + up[i] * y);
    }

    /// Keep an unequal pair together in the TV space left of initiative.
    /// The projected actor moves in on the same two-foot advance as the rig.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn balance_melee(
        &mut self,
        mut actor: Figure,
        target: Figure,
        view: (f32, f32),
        delta: f32,
        class: Option<df_rig::WeaponClass>,
        close_reply: bool,
    ) {
        if view.1 < 1.2 {
            return;
        }
        let d = [
            target.feet[0] - actor.feet[0],
            0.,
            target.feet[2] - actor.feet[2],
        ];
        let gap = d[0].hypot(d[2]);
        let short = class == Some(df_rig::WeaponClass::Dagger)
            || (class == Some(df_rig::WeaponClass::OneHandedHafted)
                && gap < 2.4
                && target.height_m < 1.33 * actor.height_m);
        // Cardinal neighbours are 1.524 m apart and still take a full
        // contact step with a short grip.
        if (gap < 1.55 && !short) || gap < 0.01 || class.is_none() {
            return;
        }
        use crate::animator::sole_contact::Advance;
        let distance = Advance::distance(df_rig::Vec3::from_array(d), actor.height_m, class);
        let root = Advance::attack(delta, distance, actor.height_m, class).root;
        // A short lunge returns nearly a body length in less than half
        // a second. Lead the retreat just enough for the camera spring.
        let lead = Advance::attack(delta + 0.18, distance, actor.height_m, class).root;
        let unequal =
            class == Some(df_rig::WeaponClass::Polearm) && target.height_m > 1.4 * actor.height_m;
        let step = if unequal && lead.length() < root.length() {
            root.lerp(lead, 0.48)
        } else if short && lead.length() < root.length() {
            root.lerp(lead, 0.76)
        } else {
            root
        };
        actor.feet[0] += step.x;
        actor.feet[2] += step.z;
        let (right, up, forward) = self.basis();
        let eye = self.eye();
        let tan = (view.0 * 0.5).tan();
        let half = tan * view.1;
        // The lead boot travels past the nominal base on a returning
        // lunge. Keep its projected toe above the lower-left roll card.
        // The establishing angle already showed the step. On the reply
        // frame both faces and the hands, with the waist above the result.
        let tight = short && close_reply;
        let floor_gate = if tight {
            0.61
        } else if unequal {
            0.405
        } else if short {
            0.48
        } else {
            0.61
        };
        let mut down = f32::NEG_INFINITY;
        let mut high = f32::INFINITY;
        let mut left = f32::INFINITY;
        let mut rightmost = f32::NEG_INFINITY;
        let mut lower = f32::NEG_INFINITY;
        let mut upper = f32::INFINITY;
        for figure in [actor, target] {
            let mut lower_edge = figure.feet;
            if tight {
                lower_edge[1] += 0.38 * figure.height_m;
            }
            for point in [figure.head(), figure.middle(), lower_edge] {
                let offset = std::array::from_fn(|i| point[i] - eye[i]);
                let depth = dot(offset, forward);
                if depth <= 0.1 {
                    return;
                }
                let x = dot(offset, right);
                let y = dot(offset, up);
                // Leave the banner, damage text and foreground dice clear.
                down = down.max(y - 0.71 * tan * depth);
                high = high.min(y + floor_gate * tan * depth);
                let radius = figure.height_m
                    * if short && !tight && figure == actor {
                        0.28
                    } else {
                        0.19
                    };
                left = left.min(x - radius);
                rightmost = rightmost.max(x + radius);
                lower = lower.max(x + radius - 0.51 * half * depth);
                upper = upper.min(x - radius + 0.88 * half * depth);
            }
        }
        // The rig closes the gap faster than the lens. Use the newly
        // available space for a dolly, holding through the first recoil.
        // A metre of travel shrinks each allowed translation interval
        // by the sum of the two limiting slopes in that plane.
        let ease = |s: f32| {
            let x = s.clamp(0., 1.);
            x * x * (3. - 2. * x)
        };
        let beat = if tight {
            ease((delta + 1.11) / 1.02) * (1. - ease((delta - 0.27) / 1.02))
        } else {
            ease((delta + 0.78) / 0.71) * (1. - ease((delta - 0.34) / 0.82))
        };
        // Negative room means the actors spread outside the available
        // frame. Pull back by the deficit instead of dropping the whole
        // tracking adjustment for a frame in the middle of recovery.
        let room =
            ((upper - lower) / (1.39 * half)).min((high - down) / ((0.71 + floor_gate) * tan));
        let push = if tight {
            0.37
        } else if short {
            0.115
        } else {
            0.26
        };
        let travel = if room < 0. {
            room - 0.0001
        } else {
            room.min(self.distance_m * push) * beat * 0.98
        };
        self.distance_m -= travel;
        let bottom = down + 0.71 * tan * travel;
        let top = high - floor_gate * tan * travel;
        let lift = ((bottom + top) * 0.5 * beat).clamp(bottom, top.max(bottom));
        let mut centre = (left + rightmost) * 0.5 + 0.18 * half * self.distance_m;
        if tight {
            // Let the attacker come into frame. Tracking half of the
            // lunge all the way back would sweep the grounded die behind
            // initiative. Keep the receiver on the same third through recoil.
            let chest = target.middle();
            let v = std::array::from_fn(|i| chest[i] - eye[i]);
            let mark = -0.212 + 0.30 * dot(d, right).signum();
            let anchor = dot(v, right) - mark * half * (dot(v, forward) - travel);
            let hold = ease((delta + 0.55) / 0.48) * (1. - ease((delta - 0.21) / 0.51));
            centre += (anchor - centre) * hold;
        }
        let min = lower + 0.51 * half * travel;
        let max = upper - 0.88 * half * travel;
        let amount = centre.clamp(min, max.max(min));
        self.target = std::array::from_fn(|i| self.target[i] + right[i] * amount + up[i] * lift);
    }

    /// As the TV rail fades, track horizontally from the fitted frame to
    /// the centre of the two moving silhouettes. The prediction for the
    /// floor dice uses the same placement as the real impact camera.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn centre_hit(
        &mut self,
        mut actor: Figure,
        target: Figure,
        view: (f32, f32),
        delta: f32,
        class: Option<df_rig::WeaponClass>,
        share: f32,
    ) {
        if share <= 0. || view.1 < 4. / 3. {
            return;
        }
        use crate::animator::sole_contact::Advance;
        let gap = df_rig::Vec3::new(
            target.feet[0] - actor.feet[0],
            0.,
            target.feet[2] - actor.feet[2],
        );
        if gap.length() > 0.01 && class.is_some() {
            let step = Advance::distance(gap, actor.height_m, class);
            let root = Advance::attack(delta, step, actor.height_m, class).root;
            actor.feet[0] += root.x;
            actor.feet[2] += root.z;
        }
        let (right, _, forward) = self.basis();
        let half = (view.0 * 0.5).tan() * view.1;
        let eye = self.eye();
        let mut left = f32::INFINITY;
        let mut far = f32::NEG_INFINITY;
        let mut room = f32::INFINITY;
        for fig in [actor, target] {
            let radius = 0.19 * fig.height_m;
            let middle = std::array::from_fn(|i| fig.middle()[i] - eye[i]);
            let x = dot(middle, right);
            left = left.min(x - radius);
            far = far.max(x + radius);
            let head = std::array::from_fn(|i| fig.head()[i] - eye[i]);
            room = room.min(0.88 * half * dot(head, forward) - x - radius);
        }
        let travel = (-(left + far) * 0.5)
            .max(0.)
            .min(0.19 * half * self.distance_m)
            .min(room.max(0.));
        self.target = std::array::from_fn(|i| self.target[i] - share * travel * right[i]);
    }

    /// Preserve the attacker's screen side across a cut to a different
    /// opponent. At a head-on angle there is no established left or right.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn next_exchange_yaw(&self, actor: Figure, fallen: Figure, next: Figure) -> f32 {
        let side = |f: Figure| {
            let x = f.feet[0] - actor.feet[0];
            let z = f.feet[2] - actor.feet[2];
            (x * self.yaw.cos() - z * self.yaw.sin()) / x.hypot(z).max(0.01)
        };
        let previous = side(fallen);
        if previous.abs() < 0.18 || previous * side(next) >= 0. {
            return self.yaw;
        }
        // Seed the normal visibility search from the other side of the
        // new line. Occlusion and the TV safe area still take priority.
        wrapped(self.yaw + std::f32::consts::PI)
    }

    /// The planned landing uses a standing envelope. On a deep follow-through
    /// neither actor fills it. Tilt into the actual action and take up spare
    /// lens room without moving the checked eye through the scanned scenery.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn frame_landing(
        &mut self,
        heads: [[f32; 3]; 2],
        feet: [[f32; 3]; 2],
        reach: Option<[f32; 3]>,
        fov: f32,
        aspect: f32,
    ) -> f32 {
        let eye = self.eye();
        let tan = (0.5 * fov).tan();
        let mut low = 1_f32;
        let mut high = -1_f32;
        let mut points = [[0.; 3]; 8];
        for i in 0..2 {
            let head = heads[i];
            let foot = feet[i];
            let lift = (head[1] - foot[1]).max(0.);
            let spread = (head[0] - foot[0]).hypot(head[2] - foot[2]);
            let margin = lift.hypot(spread).clamp(0.6, 3.5) * 0.16;
            points[i * 4] = [head[0], head[1] + margin, head[2]];
            points[i * 4 + 1] = [foot[0], foot[1] - 0.35 * margin, foot[2]];
            points[i * 4 + 2] = [head[0], foot[1] - 0.25 * margin, head[2]];
            points[i * 4 + 3] = [2. * foot[0] - head[0], foot[1], 2. * foot[2] - head[2]];
        }
        for point in points {
            let Some([_, y]) = self.project(point, fov, aspect) else {
                return fov;
            };
            high = high.max(y);
            low = low.min(y);
        }
        let tilt = -0.5 * ((high * tan).atan() + (low * tan).atan());
        let mut composed = *self;
        composed.pitch += tilt.clamp(0., 0.074);
        let back = composed.back();
        composed.target = std::array::from_fn(|i| eye[i] - self.distance_m * back[i]);
        // The head travels away from the rules square as the torso falls.
        // Pan the optical axis into the unused side of the shot before
        // changing focal length. Keep the checked eye and the action line.
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        for point in points {
            let Some([x, _]) = composed.project(point, fov, aspect) else {
                return fov;
            };
            let bearing = (x * tan * aspect).atan();
            left = left.min(bearing);
            right = right.max(bearing);
        }
        let pan = (0.5 * (left + right) / composed.pitch.cos().max(0.5)).clamp(-0.052, 0.052);
        composed.yaw -= pan * 0.82;
        let back = composed.back();
        composed.target = std::array::from_fn(|i| eye[i] - self.distance_m * back[i]);
        let mut room = 0.86_f32;
        for point in points {
            let Some([x, y]) = composed.project(point, fov, aspect) else {
                return fov;
            };
            room = room.max(x.abs() / 0.78).max(y.abs() / 0.74);
        }
        // Reserve horizontal room for the prop on the return stroke.
        // Do not steer the pan with the swinging hand.
        if let Some([x, _]) = reach.and_then(|p| composed.project(p, fov, aspect)) {
            room = room.max(x.abs() / 0.77);
        }
        // Keep following through the wide end of the lens. A hard
        // return to the planned axis here would undo the safety margin.
        *self = composed;
        2. * (tan * room).atan()
    }

    /// Keep the fall in the live picture when the initiative rail fades.
    /// Pan laterally before tilting down from the same eye height as the
    /// chest settles. Keep the initial recoil and the start of the cut intact.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn centre_fall(&mut self, chest: [f32; 3], share: f32) {
        let (right, _, _) = self.basis();
        let offset = dot(std::array::from_fn(|i| chest[i] - self.target[i]), right);
        let limit = self.distance_m * 0.19;
        let pan = 0.88 * share * offset.clamp(-limit, limit);
        self.target = std::array::from_fn(|i| self.target[i] + pan * right[i]);
        let low = ((self.target[1] - chest[1]) / self.distance_m).clamp(0., 0.065);
        if low > 0. {
            let eye = self.eye();
            self.pitch += low * 0.78 * share * share;
            let back = self.back();
            self.target = std::array::from_fn(|i| eye[i] - self.distance_m * back[i]);
        }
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
    fn placements(&self) -> Vec<Frame> {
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

    /// Whether a figure's screen box shows on the screen but runs out of the frame: cut by an
    /// edge, or under the turn order or a side panel.
    fn crops(&self, found: &ScreenBox) -> bool {
        let shows =
            found.max[0] > -1.0 && found.min[0] < 1.0 && found.max[1] > -1.0 && found.min[1] < 1.0;
        shows && !self.holds(found)
    }

    /// Whether any of a figure's screen box lies in one of the corners to avoid.
    fn crowds(&self, found: &ScreenBox) -> bool {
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

    /// Whether `point` is inside something solid on the grid: a solid square or a raised floor
    /// over it.
    pub fn covers(&self, point: [f32; 3]) -> bool {
        !self.floors.is_empty()
            && self
                .square(point[0], point[2])
                .is_some_and(|square| point[1] < self.top(square))
    }

    /// Probe near edges of the frame for pillars outside the central sightline.
    fn edges(&self, pose: Pose, view: (f32, f32)) -> usize {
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
    fn off_grid(&self, pose: Pose, view: (f32, f32)) -> usize {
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
    fn backdrop(&self, pose: Pose) -> usize {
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
/// Of the turns it may film from (the whole way round from `yaw_now`; for a two-shot, from behind
/// its actor's either shoulder), it takes the one that keeps its figures in the frame, then the
/// one with the fewest `others` nearer its eye than `NEAREST_FIGURE_M`, then the fewest of its
/// figures more than `MOST_HIDDEN_SHARE` hidden by `others` before them (`hidden_share`, the actor
/// and a target each alone), then one whose eye is in the open (not inside a solid square), then
/// the fewest of its figures in the frame's corners to avoid (the dice tray, its badge and its
/// caption), then the fewest sight lines to its figures through the room's scenery that even the
/// view cut leaves, then its figures least under `LEAST_FIGURE_SHARE`, then the fewest sight
/// lines through any scenery at all (an open sight line beats one the cut must clear), then one
/// within `YAW_KEPT` of `yaw_now` (it never swings far round for less), then the fewest `others`
/// that show on the screen but out of the frame (cut by its edge, or under the turn order:
/// `Frame::crops`), then the fewest `others` in the way (`in_the_way`), then for a two-shot one
/// that keeps its actor in the band, then the nearest to its preference.
pub fn compose(
    subject: &Subject,
    others: &[Figure],
    yaw_now: f32,
    (field_of_view, aspect): (f32, f32),
    room: &Room,
) -> Pose {
    compose_take(
        subject,
        others,
        yaw_now,
        (field_of_view, aspect),
        room,
        None,
    )
}

pub fn compose_take(
    subject: &Subject,
    others: &[Figure],
    yaw_now: f32,
    (field_of_view, aspect): (f32, f32),
    room: &Room,
    take: Option<Take>,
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
    // Scenery the view cut clears (in its volume, whole) hides nothing for `hard_hidden`; any
    // scenery at all counts for `raw_hidden`.
    let cut = room.view_cut.then(|| ViewCut::filming(subject));
    let hard_hidden = |pose: &Pose| {
        let eye = pose.eye();
        let forward = pose.basis().2;
        let cleared = |at: [f32; 3]| {
            cut.as_ref()
                .is_some_and(|cut| cut.share(eye, forward, at) >= CLEARED_SHARE)
        };
        hidden_points(&filmed, &room.scenery, eye, &cleared)
    };
    let raw_hidden =
        |pose: &Pose| hidden_points(&filmed, &room.scenery, pose.eye(), &|_: [f32; 3]| false);
    let too_near = |pose: &Pose| {
        let eye = pose.eye();
        others
            .iter()
            .filter(|other| nearest_m(other, eye) < NEAREST_FIGURE_M)
            .count()
    };
    let blocked = |pose: &Pose| {
        others
            .iter()
            .filter(|other| in_the_way(other, &filmed, pose, view))
            .count()
    };
    // The actor and the target each judged alone: a bystander over most of either is worse than
    // any number grazing them.
    let badly_hidden = |pose: &Pose| {
        filmed
            .iter()
            .filter(|figure| hidden_share(figure, others, pose, view) > MOST_HIDDEN_SHARE)
            .count()
    };
    let cropped = |pose: &Pose| {
        others
            .iter()
            .filter_map(|other| screen_box(other, pose, view))
            .filter(|found| frame.crops(found))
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
    // How far under `LEAST_FIGURE_SHARE` its figures show, in steps of a fiftieth of the screen's
    // height: a far target a little larger reads where a smaller one does not.
    let small = |pose: &Pose| {
        filmed
            .iter()
            .map(|figure| {
                let short = LEAST_FIGURE_SHARE - figure_share(figure, pose, field_of_view, aspect);
                if short > 0.0 {
                    1 + (short * 50.0) as usize
                } else {
                    0
                }
            })
            .sum::<usize>()
    };
    // Swinging far round the table is a last resort, not a finer composition.
    let far_turn = |pose: &Pose| wrapped(pose.yaw - yaw_now).abs() > YAW_KEPT + 1e-3;
    type Key = (
        (usize, usize, usize),
        (bool, bool, usize, usize, usize),
        (usize, bool, usize),
        usize,
        bool,
        u32,
        usize,
    );
    let mut best: Option<(Key, Pose)> = None;
    // Composed in the whole frame first, then beside and over the dice tray's corner; every
    // shot is judged against the whole frame and its corners.
    let candidates = frame
        .placements()
        .into_iter()
        .flat_map(|placement| shots(subject, yaw_now, view, room, &placement, take));
    for (rank, (shot, in_band)) in candidates.enumerate() {
        let found = boxes(&shot);
        let obscured = if take.is_some() && filmed.len() == 2 {
            usize::from(
                hidden_share(&filmed[0], &filmed[1..], &shot, view) > MOST_HIDDEN_SHARE
                    || hidden_share(&filmed[1], &filmed[..1], &shot, view) > MOST_HIDDEN_SHARE,
            )
        } else {
            0
        };
        // Once primary visibility and clearance are satisfied, keep the intended
        // screen direction and height ahead of incidental bystander cropping.
        let style = match (take, subject) {
            (Some(take), Subject::TwoShot { actor, target }) => {
                let dx = target.feet[0] - actor.feet[0];
                let dz = target.feet[2] - actor.feet[2];
                let (sin, cos) = shot.yaw.sin_cos();
                let turn = (-(sin * dx + cos * dz) / dx.hypot(dz).max(0.01))
                    .clamp(-1., 1.)
                    .asin();
                let (before_sin, before_cos) = yaw_now.sin_cos();
                let flip = (dx * cos - dz * sin) * (dx * before_cos - dz * before_sin) < 0.;
                let obstructed = others
                    .iter()
                    .any(|o| crosses_action(o, &filmed, &shot, view));
                // Keep a third face out of the centre/foreground of melee two-shots.
                let intrudes = others.iter().any(|other| {
                    screen_box(other, &shot, view).is_some_and(|b| {
                        b.depth < shot.distance_m * 0.92
                            && b.max[1] > -0.84
                            && b.min[0] < 0.45
                            && b.max[0] > -0.65
                    })
                });
                let target_size = figure_share(target, &shot, view.0, view.1);
                let separation = match (&found[0], &found[1]) {
                    (Some(a), Some(b)) => {
                        ((a.min[0] + a.max[0]) - (b.min[0] + b.max[0])).abs() * 0.5
                    }
                    _ => 0.,
                };
                let min_gap = if take.impact_strength() > 0. {
                    0.58
                } else {
                    0.45
                };
                let shoulder_gap = ((min_gap - separation).max(0.) * 480.) as usize;
                // A steep view makes the floor marks look farther apart
                // but stacks the raised hands over the attacker's face.
                // Favour the lower clear line before the impact dolly.
                let height_penalty = if take.name == "second_cut" {
                    520.
                } else if take.impact_strength() > 0. {
                    420.
                } else {
                    52.
                };
                let is_crit = matches!(
                    take.name,
                    "low" | "cross_crit" | "ots_crit" | "profile_crit"
                );
                let stale_crit = is_crit && wrapped(shot.yaw - yaw_now).abs() < 0.48;
                let turn_weight = if is_crit {
                    280.
                } else if take.contact_angle() {
                    150.
                } else {
                    24.
                };
                shoulder_gap
                    + 22 * room.scenery.edges(shot, view)
                    + if take.name == "low" {
                        26 * room.scenery.backdrop(shot)
                    } else {
                        0
                    }
                    + 42 * usize::from(obstructed)
                    + 180 * usize::from(intrudes)
                    + 500 * usize::from(flip)
                    + 280 * usize::from(stale_crit)
                    + ((turn - take.turn).abs() * turn_weight
                        + (shot.pitch - take.pitch).abs() * height_penalty
                        + (0.29 - target_size).max(0.) * 130.) as usize
            }
            (Some(_), Subject::Move { walker, ahead }) => {
                let angle = (ahead[0] - walker.feet[0]).atan2(ahead[2] - walker.feet[2]);
                let across = (angle - shot.yaw).sin().abs();
                let flip_cost = if wrapped(shot.yaw - yaw_now).abs() > 1.92 {
                    250
                } else {
                    0
                };
                // A three-quarter profile keeps heel strikes visible against
                // the floor. Keep alternate angles for obstructed paths.
                flip_cost
                    + 16 * room.scenery.edges(shot, view)
                    + ((0.94 - across).abs() * 58.) as usize
            }
            (Some(_), _) => {
                let flip_cost = if wrapped(shot.yaw - yaw_now).abs() > 1.92 {
                    250
                } else {
                    0
                };
                flip_cost + 16 * room.scenery.edges(shot, view)
            }
            _ => 0,
        };
        // A short target can be hidden by a neighbour's gear even if their
        // projected bodies just miss one another. Favour an open flight line
        // over keeping incidental bystanders inside the framing guides.
        let blocked_flight = take.is_some()
            && filmed.len() == 2
            && filmed[1].height_m < 0.8 * filmed[0].height_m
            && others
                .iter()
                .any(|o| crosses_action(o, &filmed, &shot, view));
        let key = (
            (
                outside(&found) + take.map_or(0, |t| t.impact_crops(shot, &filmed, aspect, frame)),
                too_near(&shot),
                badly_hidden(&shot) + obscured,
            ),
            (
                room.scenery.covers(shot.eye()),
                blocked_flight,
                crowded(&found),
                hard_hidden(&shot),
                small(&shot),
            ),
            (
                raw_hidden(&shot)
                    * if take.is_some() && room.view_cut {
                        5
                    } else {
                        100
                    }
                    + style,
                far_turn(&shot),
                cropped(&shot),
            ),
            blocked(&shot),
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
                (room.lowest_eye_m, HIGHEST_PITCH),
            )
        },
        |(_, pose)| pose,
    )
}

/// What Home's whole-battle overview or the battle's closing shot films: the figures standing
/// (framed head to foot, and kept from hiding one another), where each fallen body lies (framed
/// `FALLEN_REACH_M` round), the battle area's corners (or none), the level way the standing face
/// (to film them from the front; `None` for any turn), and how far it looks down at first and at
/// most.
#[derive(Debug, Clone, Copy)]
pub struct Overview<'a> {
    pub standing: &'a [Figure],
    pub fallen: &'a [[f32; 3]],
    pub footprint: &'a [[f32; 3]],
    pub facing: Option<[f32; 2]>,
    pub pitch: f32,
    pub highest_pitch: f32,
}

/// The pose for `shot` (`Overview`), as near as keeps every standing figure's feet and head, every
/// fallen body's reach and every corner of its footprint inside `FILL` of the room's frame (clear
/// of the turn order, the panels and the TV-safe margin), its eye kept over the room's lowest eye
/// without looking down past `shot.highest_pitch`.
///
/// Of the turns the whole way round (from the standing figures' facing when it has one, else
/// from `yaw_now`), it takes one whose eye is in the open, then the fewest figures nearer its eye
/// than `NEAREST_FIGURE_M`, then the fewest standing heads hidden by scenery, then the fewest
/// overlap of standing figures on the screen (`overlap_tenths`), then the nearest to their
/// facing (in `FACING_STEP`s), then the nearest to its start. `None` with nothing to frame.
pub fn overview(shot: &Overview, yaw_now: f32, view: (f32, f32), room: &Room) -> Option<Pose> {
    let mut points: Vec<[f32; 3]> = shot.footprint.to_vec();
    points.extend(
        shot.standing
            .iter()
            .flat_map(|figure| [figure.feet, figure.head()]),
    );
    for &[x, y, z] in shot.fallen {
        let reach = FALLEN_REACH_M;
        points.extend([
            [x - reach, y, z],
            [x + reach, y, z],
            [x, y, z - reach],
            [x, y, z + reach],
            [x, y + FALLEN_HEIGHT_M, z],
        ]);
    }
    let framed = framing(&points, 0.0)?;
    let frame = &room.frame;
    let at = |yaw: f32, pitch: f32| {
        let pose = Pose {
            target: framed.centre,
            distance_m: 1.0,
            yaw,
            pitch,
        };
        let fit = fit_points(&points, &pose, view, frame);
        placed(
            Pose {
                distance_m: fit,
                ..pose
            },
            view,
            frame,
        )
    };
    let bodies: Vec<Figure> = shot
        .standing
        .iter()
        .copied()
        .chain(shot.fallen.iter().map(|&feet| Figure {
            feet,
            height_m: FALLEN_HEIGHT_M,
        }))
        .collect();
    let facing_yaw = shot.facing.map(|[x, z]| x.atan2(z));
    let start = facing_yaw.unwrap_or(yaw_now);
    let never = |_: [f32; 3]| false;
    YAW_STEPS
        .iter()
        .enumerate()
        .map(|(rank, step)| {
            let yaw = wrapped(start + step);
            let first = at(yaw, shot.pitch);
            let pose = raised(
                |pitch| at(yaw, pitch),
                first,
                (room.lowest_eye_m, shot.highest_pitch),
            );
            let eye = pose.eye();
            let near = bodies
                .iter()
                .filter(|body| nearest_m(body, eye) < NEAREST_FIGURE_M)
                .count();
            let hidden = shot
                .standing
                .iter()
                .filter(|figure| room.scenery.blocks(eye, figure.head(), &never))
                .count();
            let mut overlapping = overlap_tenths(shot.standing, &pose, view);
            // A long diagonal across a crowd can clear two shoulders
            // while revealing the end of the scan. Prefer compact angles
            // within the same visibility class on a surveyed board.
            if !room.scenery.floors.is_empty() {
                let extent =
                    room.scenery.square_m * room.scenery.cols.min(room.scenery.rows) as f32;
                let span = pose.distance_m * (0.5 * view.0).tan() * view.1;
                let void_weight = if shot.standing.len() >= 8 { 2 } else { 3 };
                overlapping += (room.scenery.off_grid(pose, view) / void_weight) as u32
                    + if shot.standing.len() >= 8 {
                        (36. * span / extent.max(0.1)) as u32
                    } else {
                        0
                    };
            }
            // Judge the corners from the actual end-of-battle dolly as well
            // as the tactical pose. Keep the winners readable above the bodies.
            let mut margin = pose;
            margin.distance_m *= 1.10;
            let edge_intrusion = room.scenery.edges(pose, view)
                + room.scenery.edges(margin, view)
                + usize::from(room.scenery.covers(margin.eye())) * 5;
            let result_cost = if !shot.fallen.is_empty() && shot.facing.is_none() {
                let mut lo = 1_f32;
                let mut hi = -1_f32;
                let mut banner = 0;
                for f in shot.standing {
                    if let Some([x, y]) = margin.project(f.head(), view.0, view.1) {
                        lo = lo.min(x);
                        hi = hi.max(x);
                        banner += usize::from(y > 0.64 && x.abs() < 0.39);
                    }
                }
                let narrow = if shot.standing.len() > 1 {
                    (0.43 - (hi - lo)).max(0.)
                } else {
                    0.
                };
                banner * 9 + (narrow * 16.) as usize
            } else {
                0
            };
            let off_facing = facing_yaw.map_or(0, |facing| {
                (wrapped(yaw - facing).abs() / FACING_STEP) as u32
            });
            (
                (
                    room.scenery.covers(eye),
                    near,
                    hidden,
                    overlapping,
                    off_facing,
                    edge_intrusion * 5 + result_cost + rank / 3,
                    rank,
                ),
                pose,
            )
        })
        .min_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, pose)| pose)
}

/// How much `figures` overlap one another on the screen from `pose`, whichever is nearer: over
/// every pair whose boxes (each widened by [`SPACED_WIDTH_SHARE`] for its shoulders and its
/// weapon) meet, the width they share as a share of the narrower box, summed, in tenths rounded
/// up. 0 when the closing shot shows the winners side by side; the more one hides another, the
/// more.
fn overlap_tenths(figures: &[Figure], pose: &Pose, view: (f32, f32)) -> u32 {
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
fn hidden_points(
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
struct ScreenBox {
    min: [f32; 2],
    max: [f32; 2],
    depth: f32,
}

impl ScreenBox {
    fn covered_by(&self, over: &Self) -> f32 {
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

/// The poses the follow may film `subject` from, composed in `frame`, most preferred first, each
/// with whether it keeps the acting figure in the band; each raised over `lowest_eye_m` and
/// refitted.
fn shots(
    subject: &Subject,
    yaw_now: f32,
    view: (f32, f32),
    room: &Room,
    frame: &Frame,
    take: Option<Take>,
) -> Vec<(Pose, bool)> {
    let in_band = |pose: &Pose| {
        let share = figure_share(&subject.actor(), pose, view.0, view.1);
        share >= FIGURE_SHARE_BAND.0 - 0.005 && share <= FIGURE_SHARE_BAND.1 + 0.005
    };
    let Subject::TwoShot { actor, target } = *subject else {
        return YAW_STEPS
            .iter()
            .map(|step| {
                let yaw = wrapped(yaw_now + step);
                let pitch = if let Some(take) = take {
                    take.pitch
                } else if matches!(subject, Subject::Area { .. }) {
                    AREA_PITCH
                } else {
                    FOLLOW_PITCH
                };
                let pose = composed(subject, yaw, pitch, view, frame);
                let max_pitch = if take.is_some_and(|t| t.name == "landing") {
                    0.56
                } else if take.is_some_and(|t| t.name == "return") {
                    0.52
                } else {
                    HIGHEST_PITCH
                };
                let pose = raised(
                    |pitch| composed(subject, yaw, pitch, view, frame),
                    pose,
                    (room.lowest_eye_m, max_pitch),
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
        return shots(&Subject::Idle(actor), yaw_now, view, room, frame, take);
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
    let middle_turn = take.map_or(TWO_SHOT_TURNS[1], |take| take.turn);
    let near_side = if wrapped(yaw_of(1.0, middle_turn) - yaw_now).abs()
        <= wrapped(yaw_of(-1.0, middle_turn) - yaw_now).abs()
    {
        1.0
    } else {
        -1.0
    };
    let mut poses = Vec::new();
    // Even with a crowded backdrop a critical profile stays at shoulder
    // level. The per-position floor clearance still overrides these pitches.
    let directed = take.map(|t| {
        if matches!(t.name, "low" | "ots_crit") {
            [t.pitch, 0.215, 0.27]
        } else if matches!(
            t.name,
            "cross_crit"
                | "cross"
                | "profile_crit"
                | "second_cut"
                | "duel"
                | "counter"
                | "shoulder"
                | "profile"
                | "engage"
                | "answer"
                | "parry"
        ) {
            [t.pitch, (t.pitch + 0.08).min(0.32), 0.36]
        } else if t.name == "receive" {
            [t.pitch, (t.pitch + 0.08).min(0.36), 0.40]
        } else if t.name == "pass" {
            [t.pitch, (t.pitch + 0.10).min(0.42), 0.48]
        } else {
            [t.pitch, (t.pitch + 0.19).min(FOLLOW_PITCH), FOLLOW_PITCH]
        }
    });
    let pitches = directed.as_ref().map_or(&TWO_SHOT_PITCHES[..], |p| &p[..]);
    let turns = take.map_or(TWO_SHOT_TURNS, |take| {
        if take.name == "low" {
            [take.turn, -0.19, 0., 0.34, -0.34, 0.47]
        } else if take.contact_angle() {
            [
                take.turn,
                take.turn - 0.13,
                take.turn + 0.13,
                0.,
                -0.32,
                0.51,
            ]
        } else {
            [take.turn, 0.28, -0.32, -0.90, 0.85, 1.16]
        }
    });
    for &pitch in pitches {
        for side in [near_side, -near_side] {
            for lean in TWO_SHOT_LEANS {
                for turn in turns {
                    let yaw = yaw_of(side, turn);
                    let at = |pitch| two_shot(&actor, &target, (lean, yaw, pitch), view, frame);
                    let pose = raised(at, at(pitch), (room.lowest_eye_m, HIGHEST_PITCH));
                    poses.push((pose, in_band(&pose)));
                }
            }
        }
    }
    poses
}

/// `pose` looked down at more steeply, refitted by `at` at each tilt, until its eye clears
/// `lowest_eye_m`, up to `highest_pitch`.
fn raised(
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

/// Hold the whole body above the result card during a fall. The ragdoll can
/// settle in any direction, so fit its ground footprint instead of its standing height.
pub fn fallen(actor: Figure, standing: Pose, view: (f32, f32), frame: &Frame) -> Pose {
    let mut safe = frame.clone();
    safe.top = safe.top.max(0.12);
    safe.bottom = safe.bottom.min(0.73);
    let [x, y, z] = actor.feet;
    let mut pose = Pose {
        target: [x, y + 0.2, z],
        pitch: standing.pitch.max(0.77),
        ..standing
    };
    let radius = (actor.height_m * 0.72).max(1.15);
    let points: [[f32; 3]; 32] = std::array::from_fn(|i| {
        let (sin, cos) = (std::f32::consts::TAU * (i / 2) as f32 / 16.).sin_cos();
        [
            x + radius * sin,
            y + if i.is_multiple_of(2) { 0. } else { 0.52 },
            z + radius * cos,
        ]
    });
    pose.distance_m = (standing.distance_m * 1.25).max(fit_points(&points, &pose, view, &safe));
    placed(pose, view, &safe)
}

/// Compose a character card or a full-length closing group. Keep enough open
/// space over each head for the announcement and raised hands.
pub fn portrait(
    actors: &[Figure],
    facing: f32,
    take: Take,
    view: (f32, f32),
    room: &Room,
) -> Option<Pose> {
    let review = take.name == "cast_portrait";
    let is_card = take.name == "entrance" || review;
    let mut safe = room.frame.clone();
    let title_space = match take.name {
        "cast_portrait" => 0.045,
        "entrance" => 0.14,
        _ => 0.19,
    };
    safe.top = safe.top.max(title_space);
    safe.bottom = 0.96;
    let points: Vec<_> = actors
        .iter()
        .flat_map(|f| {
            let [x, y, z] = f.feet;
            [[x, y, z], f.head()]
        })
        .collect();
    let centre = framing(&points, 0.)?.centre;
    let mut best = None;
    // Only lift the lens when the upper frame would run past the scan.
    // Keep the low, authored angle available for interiors and deep sets.
    let survey = is_card && actors.len() == 1 && !room.scenery.floors.is_empty();
    let lift_step = if review { 0.075 } else { 0.18 };
    let pitches = [
        take.pitch,
        take.pitch.max(view.0 * 0.5 + lift_step),
        take.pitch.max(view.0 * 0.5 + lift_step + 0.10),
    ];
    let pitches = &pitches[..if survey { 3 } else { 1 }];
    for (rank, offset, lift, pitch) in [0., -0.25, 0.25, -0.50, 0.50, -0.79, 0.79, -1.1, 1.1]
        .into_iter()
        .enumerate()
        .flat_map(|(rank, offset)| {
            pitches
                .iter()
                .enumerate()
                .map(move |(i, &p)| (rank, offset, i, p))
        })
    {
        let yaw = facing + take.turn + offset;
        let mut pose = Pose {
            target: centre,
            pitch,
            yaw,
            distance_m: 1.,
        };
        let (right, _, _) = pose.basis();
        let mut fit = points.clone();
        for f in actors {
            for side in [-1., 1.] {
                fit.push(std::array::from_fn(|i| {
                    f.middle()[i] + right[i] * f.height_m * side * 0.26
                }));
            }
        }
        pose.distance_m = fit_points(&fit, &pose, view, &safe).max(2.2);
        let shot = placed(pose, view, &safe);
        let eye = shot.eye();
        let hidden = actors
            .iter()
            .filter(|f| room.scenery.blocks(eye, f.head(), &|_| false))
            .count();
        // Prefer a single focal plane for the survivors. Turn around the
        // group until the farthest face holds its own against the nearest.
        let depth_spread = actors
            .iter()
            .map(|f| {
                let dx = f.feet[0] - centre[0];
                let dz = f.feet[2] - centre[2];
                ((dx * yaw.sin() + dz * yaw.cos()).abs() * 25.) as usize
            })
            .sum::<usize>();
        // A turn past three quarters hides the far arm and foreshortens
        // shields. Let obstructions override that preference, not empty sky.
        let off_scan = if survey {
            room.scenery.off_grid(shot, view)
        } else {
            0
        };
        let background = if survey {
            let profile = ((take.turn + offset).abs() - 0.53).max(0.);
            let terrain = off_scan / if review { 4 } else { 2 };
            terrain + 3 * lift + (profile * 55.) as usize
        } else {
            0
        };
        let key = (
            room.scenery.covers(eye) || eye[1] < room.lowest_eye_m,
            hidden,
            off_scan >= 24,
            overlap_tenths(actors, &shot, view),
            room.scenery.edges(shot, view) * 7
                + room.scenery.backdrop(shot) * 4
                + background
                + rank
                + depth_spread,
        );
        if best.is_none_or(|(old, _)| key < old) {
            best = Some((key, shot));
        }
    }
    best.map(|(_, pose)| pose)
}

/// Fit the fallen silhouette along the incoming shot's line. Try nearby
/// angles before falling back to an overhead safety shot.
pub fn reaction(
    actor: Figure,
    previous: Pose,
    blast: Option<[f32; 3]>,
    others: &[Figure],
    view: (f32, f32),
    room: &Room,
) -> Pose {
    let mut safe = room.frame.clone();
    safe.top = safe.top.max(0.17);
    safe.bottom = safe.bottom.min(0.735);
    let [x, y, z] = actor.feet;
    let eye = previous.eye();
    let incoming = (eye[0] - x).atan2(eye[2] - z);
    // Read a radial fall in profile. Aim just outside the tangent to the
    // pressure wave, on the side nearest the outgoing camera. This keeps
    // the hot centre behind the subject instead of between body and lens.
    let radial = blast.and_then(|origin| {
        let (dx, dz) = (x - origin[0], z - origin[2]);
        (dx.hypot(dz) >= actor.height_m).then(|| dx.atan2(dz))
    });
    let axis = radial.map_or(incoming, |outward| {
        outward
            + 1.36
                * if wrapped(incoming - outward) < 0. {
                    -1.
                } else {
                    1.
                }
    });
    let radius = (actor.height_m * 0.64).clamp(0.81, 1.9);
    let points: [[f32; 3]; 32] = std::array::from_fn(|i| {
        let (s, c) = (std::f32::consts::TAU * (i / 2) as f32 / 16.).sin_cos();
        [
            x + s * radius,
            y + if i.is_multiple_of(2) { 0. } else { 0.43 },
            z + c * radius,
        ]
    });
    let centre = [x, y + 0.23, z];
    let mut best = None;
    for (rank, offset) in [0., 0.24, -0.24, 0.46, -0.46, 0.72, -0.72]
        .into_iter()
        .enumerate()
    {
        let pitches = if radial.is_some() {
            [0.45, 0.55, 0.67]
        } else {
            [0.275, 0.40, 0.55]
        };
        for pitch in pitches {
            let mut pose = Pose {
                target: centre,
                yaw: axis + offset,
                pitch,
                distance_m: 1.,
            };
            pose.distance_m = fit_points(&points, &pose, view, &safe).max(2.1);
            let shot = placed(pose, view, &safe);
            let eye = shot.eye();
            if eye[1] < room.lowest_eye_m
                || room.scenery.covers(eye)
                || room.scenery.blocks(eye, centre, &|_| false)
            {
                continue;
            }
            let covered = others
                .iter()
                .filter(|f| {
                    screen_box(f, &shot, view).is_some_and(|b| {
                        b.depth < shot.distance_m
                            && b.min[0] < 0.17
                            && b.max[0] > -0.48
                            && b.max[1] > -0.5
                            && b.min[1] < 0.52
                    })
                })
                .count();
            // Even when the body itself is visible, a cropped foreground
            // bystander can fill the edge of the insert with a severed limb.
            let cropped = others
                .iter()
                .filter(|other| {
                    screen_box(other, &shot, view)
                        .is_some_and(|b| b.depth < shot.distance_m && safe.crops(&b))
                })
                .count();
            let key = (
                covered,
                room.scenery.edges(shot, view),
                cropped,
                radial.map_or(0, |outward| {
                    (100. * (wrapped(shot.yaw - outward).abs() - 1.45).max(0.)) as usize
                }),
                rank,
                (pitch * 100.) as u32,
            );
            if best.is_none_or(|(prior, _)| key < prior) {
                best = Some((key, shot));
            }
        }
    }
    best.map_or_else(
        || {
            fallen(
                actor,
                Pose {
                    distance_m: 2.0,
                    yaw: axis,
                    pitch: 0.54,
                    target: centre,
                },
                view,
                &safe,
            )
        },
        |(_, p)| p,
    )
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
