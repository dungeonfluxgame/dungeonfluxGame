//! The view cutaway: a soft hole through the level's splats on the camera's side of what it films,
//! so grass, rubble and walls near the lens never hide the figures or the grid. The renderer cuts
//! (`splat`, with CounterSplat's `sort::ViewCut`, in its depth-key pass, so a cut splat leaves the
//! colour and the depth alike); this module says where, eases the cut in, out and along as the
//! shot changes ([`ViewCutFollow`]), and mirrors the renderer's per-splat share
//! ([`ViewCut::share`]) so the volume is tested natively.
//!
//! The volume is a capsule round the filmed figures (the actor, a two-shot's target, a spell's
//! area, or every figure at the battle's end; across the whole battle area on Home's view): a splat
//! inside its outline on the screen and nearer than it, less [`DEPTH_MARGIN_M`], is cut, and so is
//! anything nearer the lens than the near clearing ([`ViewCut::near_clear_m`]). The floor
//! ([`FLOOR_KEPT_M`] above the subjects' feet and below) and everything behind the subjects stay.
//! Its edges fade over [`EDGE_M`]: a splat there keeps the rest of its opacity
//! ([`ViewCut::kept`]), and a big one is cut outright.
use crate::follow::{Figure, Subject, framing};

/// Nothing nearer the lens than this (view depth, metres) is kept, above the floor...
pub const NEAR_CLEAR_M: f32 = 2.0;
/// ...nor nearer than this share of the way to the nearest subject's middle, so the clearing never
/// reaches the subjects of a close shot.
pub const NEAR_CLEAR_SHARE: f32 = 0.6;
/// Splats lower than this above the subjects' highest feet are the floor, and kept.
pub const FLOOR_KEPT_M: f32 = 0.25;
/// Room round each filmed figure's outline, in metres at its distance.
pub const OUTLINE_MARGIN_M: f32 = 0.6;
/// How far in front of the subjects a splat must be to be cut at all; the cut is whole one edge
/// ([`EDGE_M`]) nearer.
pub const DEPTH_MARGIN_M: f32 = 0.6;
/// How wide the cut's edges (its outline, its depth limit and the near clearing) fade, in metres:
/// narrow, so a splat is soon either whole or gone and few sit half faded before the subjects.
pub const EDGE_M: f32 = 0.3;
/// How far a splat reaches past its centre at least, in metres (as the roof cutaway's); a larger
/// splat reaches three of its deviations.
pub const SPLAT_REACH_M: f32 = 0.3;
/// A splat whose largest deviation is over this (metres) is cut wherever the cut reaches it, never
/// half faded: a big blurry splat on an edge reads as a smudge on the lens.
pub const BIG_SPLAT_M: f32 = 0.1;
/// How long the cut takes to fade in or out, or to settle on a new subject.
pub const EASE_S: f32 = 0.4;
/// How high over a floor area its capsule runs (about a figure's middle), in metres.
const AREA_LIFT_M: f32 = 1.0;
/// The longest step one frame eases by, so a stalled tab does not jump.
const LONGEST_STEP_S: f32 = 0.1;
/// Eased values this close to their goal take it, so a still shot's cut stops changing (and the
/// renderer's sort cache holds).
const SNAP: f32 = 1e-3;

/// The cut's volume in world space: the subjects' capsule from `from` to `to` with radii
/// `from_radius_m` and `to_radius_m`, the floor height kept below and how strongly it cuts (0
/// none, 1 whole).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewCut {
    pub from: [f32; 3],
    pub from_radius_m: f32,
    pub to: [f32; 3],
    pub to_radius_m: f32,
    pub floor_y_m: f32,
    pub strength: f32,
}

impl ViewCut {
    /// The cut for the follow's `subject`: its actor (and a walker's way ahead, a two-shot's
    /// target or a spell's area).
    pub fn filming(subject: &Subject) -> Self {
        let (actor, other, floor_y) = match *subject {
            Subject::Idle(actor) => (actor, outline(&actor), actor.feet[1]),
            Subject::Move { walker, ahead } => (
                walker,
                (lifted(ahead, walker.height_m), radius_m(&walker)),
                walker.feet[1].max(ahead[1]),
            ),
            Subject::TwoShot { actor, target } => {
                (actor, outline(&target), actor.feet[1].max(target.feet[1]))
            }
            Subject::Area {
                actor,
                centre,
                radius_m,
            } => (
                actor,
                (lifted(centre, actor.height_m), radius_m + OUTLINE_MARGIN_M),
                actor.feet[1].max(centre[1]),
            ),
        };
        let (from, from_radius_m) = outline(&actor);
        Self {
            from,
            from_radius_m,
            to: other.0,
            to_radius_m: other.1,
            floor_y_m: floor_y + FLOOR_KEPT_M,
            strength: 1.0,
        }
    }

    /// The cut over every one of `figures` (the battle's end); `None` without figures.
    pub fn over(figures: &[Figure]) -> Option<Self> {
        let middles: Vec<[f32; 3]> = figures
            .iter()
            .map(|figure| lifted(figure.feet, figure.height_m))
            .collect();
        let tallest = figures
            .iter()
            .fold(0.0_f32, |tallest, figure| tallest.max(figure.height_m));
        let spread = framing(&middles, tallest * 0.5 + OUTLINE_MARGIN_M)?;
        let floor_y = figures
            .iter()
            .fold(f32::NEG_INFINITY, |high, figure| high.max(figure.feet[1]));
        Some(Self {
            from: spread.centre,
            from_radius_m: spread.radius_m,
            to: spread.centre,
            to_radius_m: spread.radius_m,
            floor_y_m: floor_y + FLOOR_KEPT_M,
            strength: 1.0,
        })
    }

    /// The cut over the floor area between corners `low` and `high` (world space) whose highest
    /// floor is `floor_y_m`, seen from `eye`: Home's whole-battle view and a free camera. Its
    /// capsule runs across the area away from the eye, so what hangs over the area or stands
    /// before it is cut and what stands past it stays.
    pub fn across(low: [f32; 3], high: [f32; 3], floor_y_m: f32, eye: [f32; 3]) -> Self {
        let centre = [
            (low[0] + high[0]) * 0.5,
            floor_y_m + AREA_LIFT_M,
            (low[2] + high[2]) * 0.5,
        ];
        let half = [
            (high[0] - low[0]).abs() * 0.5,
            (high[2] - low[2]).abs() * 0.5,
        ];
        let away = [centre[0] - eye[0], 0.0, centre[2] - eye[2]];
        // Straight overhead any way across will do.
        let away = if length(away) > 1e-3 {
            unit(away)
        } else {
            [0.0, 0.0, -1.0]
        };
        let reach = away[0].abs() * half[0] + away[2].abs() * half[1];
        let across = away[2].abs() * half[0] + away[0].abs() * half[1];
        let end = |sign: f32| std::array::from_fn(|axis| centre[axis] + away[axis] * reach * sign);
        Self {
            from: end(-1.0),
            from_radius_m: across + OUTLINE_MARGIN_M,
            to: end(1.0),
            to_radius_m: across + OUTLINE_MARGIN_M,
            floor_y_m: floor_y_m + FLOOR_KEPT_M,
            strength: 1.0,
        }
    }

    /// How near the lens everything is cleared from `eye`: [`NEAR_CLEAR_M`], or less for a
    /// subject nearer than that allows ([`NEAR_CLEAR_SHARE`]).
    pub fn near_clear_m(&self, eye: [f32; 3]) -> f32 {
        let nearest = length(sub(self.from, eye)).min(length(sub(self.to, eye)));
        (nearest * NEAR_CLEAR_SHARE).min(NEAR_CLEAR_M)
    }

    /// The share of its opacity the cut leaves a splat at `point` whose largest deviation is
    /// `sigma_m` (see [`share`](Self::share)): 1 less its share, or none for a big splat
    /// ([`BIG_SPLAT_M`]) the cut reaches at all. The renderer's `view_cut_kept` computes the same,
    /// and cuts a splat it leaves almost nothing of.
    pub fn kept(&self, eye: [f32; 3], forward: [f32; 3], point: [f32; 3], sigma_m: f32) -> f32 {
        let share = self.share_sized(eye, forward, point, sigma_m);
        if sigma_m > BIG_SPLAT_M && share > 0.0 {
            0.0
        } else {
            1.0 - share
        }
    }

    /// The share of cutting at `point` (world space) for an eye at `eye` looking along `forward`
    /// (a unit vector, not straight up or down), for a small splat: 0 keeps it, 1 cuts it, between
    /// is the edge ([`EDGE_M`] wide). The renderer's `view_cut_share` (CounterSplat's
    /// `depth_keys.wgsl`) computes the same.
    pub fn share(&self, eye: [f32; 3], forward: [f32; 3], point: [f32; 3]) -> f32 {
        self.share_sized(eye, forward, point, 0.0)
    }

    /// [`share`](Self::share) for a splat whose largest deviation is `sigma_m`: a larger splat
    /// reaches further into the cut.
    fn share_sized(&self, eye: [f32; 3], forward: [f32; 3], point: [f32; 3], sigma_m: f32) -> f32 {
        let to_view = view_space(eye, forward);
        let p = to_view(point);
        let depth = -p[2];
        if self.strength <= 0.0 || depth <= 0.0 || point[1] < self.floor_y_m {
            return 0.0;
        }
        let near_clear = self.near_clear_m(eye);
        let near = 1.0 - ease_up(near_clear - EDGE_M, EDGE_M, depth);
        let (from, to) = (to_view(self.from), to_view(self.to));
        let from_depth = (-from[2]).max(0.01);
        let to_depth = (-to[2]).max(0.01);
        let a = [from[0] / from_depth, from[1] / from_depth];
        let b = [to[0] / to_depth, to[1] / to_depth];
        let s = [p[0] / depth, p[1] / depth];
        let ab = [b[0] - a[0], b[1] - a[1]];
        let along = ((s[0] - a[0]) * ab[0] + (s[1] - a[1]) * ab[1])
            / (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-8);
        let u = along.clamp(0.0, 1.0);
        let subject_depth = mix(from_depth, to_depth, u);
        let reach = SPLAT_REACH_M.max(sigma_m * 3.0);
        let radius = mix(self.from_radius_m, self.to_radius_m, u) / subject_depth + reach / depth;
        let off = (s[0] - (a[0] + ab[0] * u)).hypot(s[1] - (a[1] + ab[1] * u));
        let outline = 1.0 - ease_up(radius, EDGE_M / subject_depth, off);
        let front = 1.0 - ease_up(subject_depth - DEPTH_MARGIN_M - EDGE_M, EDGE_M, depth);
        (near.max(outline * front) * self.strength.min(1.0)).clamp(0.0, 1.0)
    }
}

/// The follow's view cut as it eases between shots, whether it is on (the dev panels' toggle),
/// and the subject last logged as `feel:view_cut` (`none` without a cut, `off` turned off).
#[derive(Debug)]
pub struct ViewCutFollow {
    enabled: bool,
    shown: Option<ViewCut>,
    logged: Option<String>,
}

impl Default for ViewCutFollow {
    fn default() -> Self {
        Self {
            enabled: true,
            shown: None,
            logged: None,
        }
    }
}

impl ViewCutFollow {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Turns the cut on or off; off, it eases away.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// The cut to draw now; `None` when there is none.
    pub fn shown(&self) -> Option<&ViewCut> {
        self.shown.as_ref()
    }

    /// Eases `elapsed_s` toward `goal` (the subject's log key and its cut; `None` for no cut, as
    /// on Home's whole-battle view): it fades in and out over [`EASE_S`] and glides to a new
    /// subject's volume in about as long. Returns the `feel:view_cut` part to log when its
    /// subject changes.
    pub fn step(&mut self, goal: Option<(String, ViewCut)>, elapsed_s: f32) -> Option<String> {
        let goal = goal.filter(|_| self.enabled);
        let elapsed_s = elapsed_s.clamp(0.0, LONGEST_STEP_S);
        let fade = elapsed_s / EASE_S;
        let glide = 1.0 - (-3.0 * elapsed_s / EASE_S).exp();
        self.shown = match (self.shown, &goal) {
            (None, None) => None,
            (Some(shown), None) => {
                let strength = shown.strength - fade;
                (strength > 0.0).then_some(ViewCut { strength, ..shown })
            }
            (None, Some((_, goal))) => Some(ViewCut {
                strength: fade.min(goal.strength),
                ..*goal
            }),
            (Some(shown), Some((_, goal))) => Some(ViewCut {
                from: std::array::from_fn(|axis| ease(shown.from[axis], goal.from[axis], glide)),
                from_radius_m: ease(shown.from_radius_m, goal.from_radius_m, glide),
                to: std::array::from_fn(|axis| ease(shown.to[axis], goal.to[axis], glide)),
                to_radius_m: ease(shown.to_radius_m, goal.to_radius_m, glide),
                floor_y_m: ease(shown.floor_y_m, goal.floor_y_m, glide),
                strength: ease_by(shown.strength, goal.strength, fade),
            }),
        };
        let subject = match &goal {
            Some((key, _)) => key.as_str(),
            None if self.enabled => "none",
            None => "off",
        };
        if self.logged.as_deref() == Some(subject) {
            return None;
        }
        self.logged = Some(subject.to_owned());
        Some(match &goal {
            Some((key, cut)) => format!(
                "subject:{key}/from_r_m:{:.2}/to_r_m:{:.2}/floor_y_m:{:.2}/ease_s:{EASE_S}",
                cut.from_radius_m, cut.to_radius_m, cut.floor_y_m
            ),
            None if self.enabled => "subject:none".to_owned(),
            None => "off".to_owned(),
        })
    }
}

/// A figure's middle and the radius of its outline.
fn outline(figure: &Figure) -> ([f32; 3], f32) {
    (lifted(figure.feet, figure.height_m), radius_m(figure))
}

fn radius_m(figure: &Figure) -> f32 {
    figure.height_m * 0.5 + OUTLINE_MARGIN_M
}

/// Half of `height_m` above `feet`.
fn lifted(feet: [f32; 3], height_m: f32) -> [f32; 3] {
    [feet[0], feet[1] + height_m * 0.5, feet[2]]
}

/// `value` moved `share` of the way to `goal`, taking it when within [`SNAP`].
fn ease(value: f32, goal: f32, share: f32) -> f32 {
    let next = value + (goal - value) * share;
    if (goal - next).abs() < SNAP {
        goal
    } else {
        next
    }
}

/// `value` moved toward `goal` by at most `step`, taking it when within [`SNAP`].
fn ease_by(value: f32, goal: f32, step: f32) -> f32 {
    let next = value + (goal - value).clamp(-step, step);
    if (goal - next).abs() < SNAP {
        goal
    } else {
        next
    }
}

/// World space to the view space of an eye at `eye` looking along `forward` (right-handed, the
/// eye looking down -z, y up), as the renderer's view matrix is.
fn view_space(eye: [f32; 3], forward: [f32; 3]) -> impl Fn([f32; 3]) -> [f32; 3] {
    let right = unit(cross(forward, [0.0, 1.0, 0.0]));
    let up = cross(right, forward);
    move |point| {
        let offset = sub(point, eye);
        [dot(offset, right), dot(offset, up), -dot(offset, forward)]
    }
}

/// 0 at or under `low`, 1 at or over `low + band`, smooth between (as the shader's `ease_up`).
fn ease_up(low: f32, band: f32, x: f32) -> f32 {
    let t = ((x - low) / band.max(0.001)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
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

fn length(v: [f32; 3]) -> f32 {
    dot(v, v).sqrt()
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = length(v).max(1e-6);
    v.map(|value| value / length)
}
