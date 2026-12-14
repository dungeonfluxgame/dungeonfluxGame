//! The view cutaway: a peephole through the level's splats before each figure the camera films, so
//! a wall, a pillar or a roof between the lens and a figure never hides it, while everything else
//! (the floor, the walls beside and behind the figures, the roofs off their sight lines) stays
//! whole. The renderer cuts (`splat`, with CounterSplat's `sort::ViewCut`, in its depth-key
//! pass, so
//! a cut splat leaves the colour and the depth alike); this module says where, eases each figure's
//! hole in, out and along as figures move and shots change ([`ViewCutFollow`]), and mirrors the
//! renderer's per-splat share ([`ViewCut::share`]) so the volume is tested natively.
//!
//! Each hole ([`CutHole`]) is a cone from the eye to a figure's middle, [`NEAR_CONE_RADIUS_M`] wide
//! at the eye and the figure's own radius and a halo ([`HALO_M`]) wide at the figure, its side
//! fading over [`EDGE_M`]. It cuts only before the figure: it stops [`DEPTH_MARGIN_M`] before the
//! figure's middle along the sight line, fading over [`DEPTH_FADE_M`]. Nothing at or under the
//! figure's floor ([`FLOOR_KEPT_M`] over its feet) is cut, and nothing whose own sight line
//! lands on
//! that floor before the figure when it lies flat (ground, a step, a stair) or stands no more than
//! [`LOW_RISE_KEPT_M`] over it: it hides only floor before the figure. A guard over the lens cuts
//! whatever comes nearer than [`LENS_GUARD_M`] (the ground only nearer than [`FLOOR_GUARD_M`]), so
//! nothing smears the glass. A splat on a hole's edge keeps the rest of its opacity
//! ([`ViewCut::kept`]), and a big one there is cut whole.
use crate::follow::{Figure, Subject};

/// How many figures get a hole at once; the renderer's `sort::MAX_HOLES`.
pub const MAX_HOLES: usize = 8;
/// A figure's hole is this share of its height wide round its middle...
pub const BODY_RADIUS_SHARE: f32 = 0.35;
/// ...and this much more (metres): a little of what stands round it shows too.
pub const HALO_M: f32 = 0.65;
/// A hole's cone is this wide at the eye (metres), widening to its radius at the figure.
pub const NEAR_CONE_RADIUS_M: f32 = 0.25;
/// A hole stops cutting this far before its figure's middle along the sight line (metres)...
pub const DEPTH_MARGIN_M: f32 = 0.35;
/// ...and fades over this much before that.
pub const DEPTH_FADE_M: f32 = 0.35;
/// How wide a hole's side fades (metres).
pub const EDGE_M: f32 = 0.45;
/// Splats at or under this over a figure's feet are its floor, and kept.
pub const FLOOR_KEPT_M: f32 = 0.18;
/// A splat at most this over a figure's floor (metres) whose sight line lands on that floor before
/// the figure is kept, upright or not: a low step or a kerb hides only floor.
pub const LOW_RISE_KEPT_M: f32 = 0.35;
/// How far a splat reaches past its centre at most (metres; three of its deviations when smaller).
pub const SPLAT_REACH_M: f32 = 0.45;
/// A splat whose largest deviation is over this (metres) is cut wherever a hole reaches it, never
/// half faded: a big blurry splat on an edge reads as a smudge over the figure.
pub const BIG_SPLAT_M: f32 = 0.06;
/// A splat whose near surface comes nearer the lens than this (view depth, metres) is cut...
pub const LENS_GUARD_M: f32 = 0.55;
/// ...or than this when it lies flat, as the ground does.
pub const FLOOR_GUARD_M: f32 = 0.3;
/// How deep the lens guard fades (metres).
pub const GUARD_BAND_M: f32 = 0.1;
/// A splat lies flat as ground does when its thinnest deviation is at most this share of its
/// largest...
pub const GROUND_FLAT_SHARE: f32 = 0.35;
/// ...and its thinnest axis points at least this far up (1 straight up).
pub const GROUND_UP_SHARE: f32 = 0.8;
/// How long a hole takes to open or close, or to settle on a figure that moved.
pub const EASE_S: f32 = 0.4;
/// A sight line's least length along a hole (metres) in the floor test.
const SIGHT_LEAST_M: f32 = 0.1;
/// The longest step one frame eases by, so a stalled tab does not jump.
const LONGEST_STEP_S: f32 = 0.1;
/// Eased values this close to their goal take it, so a still shot's cut stops changing (and the
/// renderer's sort cache holds).
const SNAP: f32 = 1e-3;

/// A splat's size: its largest and its thinnest deviation (metres), and how far its thinnest axis
/// points up in the world (`thin_up`: 0 level, 1 straight up). A flat floor or wall disc is large
/// but thin, a floor's facing up and a wall's level. A size of 0 is unknown (the renderer could
/// not read it) and counts as lying flat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplatSize {
    pub largest_m: f32,
    pub thinnest_m: f32,
    pub thin_up: f32,
}

impl SplatSize {
    /// A splat too small to reach past its centre, or of unknown size.
    pub const POINT: Self = Self::flat(0.0);

    /// An upright flat disc (a wall's, a pillar's) whose largest deviation is `largest_m`.
    pub const fn flat(largest_m: f32) -> Self {
        Self {
            largest_m,
            thinnest_m: 0.0,
            thin_up: 0.0,
        }
    }

    /// A flat disc lying level (the ground's, a step's top) whose largest deviation is
    /// `largest_m`.
    pub const fn ground(largest_m: f32) -> Self {
        Self {
            thin_up: 1.0,
            ..Self::flat(largest_m)
        }
    }

    /// Whether it lies flat, as the ground does (or its size is unknown).
    fn lies_flat(self) -> bool {
        self.largest_m <= 0.0
            || (self.thinnest_m <= GROUND_FLAT_SHARE * self.largest_m
                && self.thin_up >= GROUND_UP_SHARE)
    }
}

/// One figure's peephole: its middle (`centre`, world space), the hole's radius there
/// (`radius_m`), its floor's height (`floor_y_m`: nothing at or under it is cut) and how strongly
/// it cuts (`strength`, 0 none to 1 whole).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CutHole {
    pub centre: [f32; 3],
    pub radius_m: f32,
    pub floor_y_m: f32,
    pub strength: f32,
}

impl CutHole {
    /// A low branch close to a long lens can span most of the frame outside
    /// both character cones. Clear only the air in front of the action.
    pub fn foreground(
        eye: [f32; 3],
        aim: [f32; 3],
        floor: f32,
        fov: f32,
        aspect: f32,
    ) -> Option<Self> {
        let v = sub(aim, eye);
        let depth = length(v);
        if depth < 2.3 || eye[1] < floor + 1.0 {
            return None;
        }
        let reach = (depth - 0.65).min(24.);
        let radius = reach * (fov * 0.5).tan() * aspect.hypot(1.);
        Some(Self {
            centre: std::array::from_fn(|k| eye[k] + v[k] * reach / depth),
            radius_m: radius + 0.25,
            floor_y_m: floor + 0.46,
            strength: 1.,
        })
    }

    /// A high tracking shot looks past overhead splats well outside the
    /// actor silhouettes. Keep the cut above the playable surface, including
    /// rocks, roots and low cover. Do not open this cone for a low lens.
    pub fn overhead(
        eye: [f32; 3],
        aim: [f32; 3],
        floor: f32,
        fov: f32,
        aspect: f32,
    ) -> Option<Self> {
        let rise = eye[1] - floor;
        if rise < 3.5 {
            return None;
        }
        let mut hole = Self::foreground(eye, aim, floor, fov, aspect)?;
        hole.floor_y_m = floor + 1.38;
        hole.strength = ease_up(3.5, 2.0, rise);
        Some(hole)
    }

    /// Reserve the sight lines between the two actors for the spell crossing.
    /// These stay fixed in the set during the dolly. The shot endpoints have
    /// their own cones, and the floor stays intact along the entire span.
    pub fn crossing(from: Figure, to: Figure) -> Vec<Self> {
        let length = (from.feet[0] - to.feet[0]).hypot(from.feet[2] - to.feet[2]);
        if length < 2.2 {
            return Vec::new();
        }
        let n = (length / 2.15).ceil().clamp(2., 5.) as usize;
        (1..n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let mut centre = std::array::from_fn(|axis| {
                    from.feet[axis] + t * (to.feet[axis] - from.feet[axis])
                });
                let floor_y_m = centre[1] + FLOOR_KEPT_M;
                centre[1] += 0.68 * (from.height_m + t * (to.height_m - from.height_m)) + 0.27;
                Self {
                    centre,
                    floor_y_m,
                    radius_m: (length / n as f32 * 0.67).clamp(1.26, 2.2),
                    strength: 1.,
                }
            })
            .collect()
    }

    /// The whole hole before `figure`.
    pub fn before(figure: &Figure) -> Self {
        Self {
            centre: figure.middle(),
            radius_m: figure.height_m * BODY_RADIUS_SHARE + HALO_M,
            floor_y_m: figure.feet[1] + FLOOR_KEPT_M,
            strength: 1.0,
        }
    }

    /// How much of the splat at `point` (world space) of size `sigma_m` this hole cuts, seen
    /// from `eye` (0 to 1).
    fn cutting(&self, eye: [f32; 3], point: [f32; 3], sigma_m: SplatSize) -> f32 {
        let ray = sub(self.centre, eye);
        let reach_m = length(ray);
        if self.strength <= 0.0 || reach_m <= 0.001 || point[1] <= self.floor_y_m {
            return 0.0;
        }
        let toward = ray.map(|axis| axis / reach_m);
        let offset = sub(point, eye);
        let along = dot(offset, toward);
        if along <= 0.0 {
            return 0.0;
        }
        // Where its sight line reaches the figure's distance: on its floor, it hides only floor
        // before the figure.
        let sight_y = eye[1] + (point[1] - eye[1]) * (reach_m / along.max(SIGHT_LEAST_M));
        if sight_y <= self.floor_y_m
            && (sigma_m.lies_flat() || point[1] <= self.floor_y_m + LOW_RISE_KEPT_M)
        {
            return 0.0;
        }
        let before = 1.0 - ease_up(reach_m - DEPTH_MARGIN_M - DEPTH_FADE_M, DEPTH_FADE_M, along);
        let radius = mix(
            NEAR_CONE_RADIUS_M,
            self.radius_m,
            (along / reach_m).clamp(0.0, 1.0),
        );
        let off = length(sub(offset, toward.map(|axis| axis * along))) - reach(sigma_m);
        let inside = 1.0 - ease_up(radius, EDGE_M, off);
        inside * before * self.strength
    }
}

/// The cut: a hole before each of its figures, the first `count` of `holes`, most wanted first.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ViewCut {
    pub holes: [CutHole; MAX_HOLES],
    pub count: usize,
    /// Subject distance for a directed battle camera. Manual and creator views
    /// keep the short lens guard so inspecting nearby surfaces remains possible.
    pub focus_m: Option<f32>,
}

impl ViewCut {
    /// The cut with `holes`, the first [`MAX_HOLES`] of them.
    pub fn of(holes: impl IntoIterator<Item = CutHole>) -> Self {
        let mut cut = Self::default();
        for hole in holes.into_iter().take(MAX_HOLES) {
            cut.holes[cut.count] = hole;
            cut.count += 1;
        }
        cut
    }

    /// The cut before each figure `subject` films (the actor, a two-shot's target).
    pub fn filming(subject: &Subject) -> Self {
        Self::of(subject.figures().iter().map(CutHole::before))
    }

    /// Extra clearance for nearby upright splats magnified by the action lenses.
    pub fn lens_guard(&self) -> f32 {
        self.focus_m.map_or(LENS_GUARD_M, |distance| {
            (distance * 0.59).clamp(LENS_GUARD_M, 5.2)
        })
    }

    /// A horizontal splat hanging at eye level can obscure a whole shot. Its
    /// clearance is limited to 60% of the height over the highest subject floor,
    /// leaving room for actual ground even on the steeper lenses.
    pub fn floor_guard(&self, eye_y: f32) -> f32 {
        if self.focus_m.is_none() {
            return FLOOR_GUARD_M;
        }
        let floor = self
            .holes()
            .iter()
            .map(|hole| hole.floor_y_m)
            .reduce(f32::max)
            .unwrap_or(eye_y);
        ((eye_y - floor) * 0.6).clamp(FLOOR_GUARD_M, self.lens_guard())
    }

    /// At low angles, a nearly horizontal disc can sit several metres in
    /// front of the first visible floor. Use the steepest ray in this gate
    /// to bound near clearance, retaining a margin for raised surfaces.
    pub fn floor_guard_in_view(&self, eye_y: f32, sin_pitch: f32, tan_half: f32) -> f32 {
        let baseline = self.floor_guard(eye_y);
        if self.focus_m.is_none() {
            return baseline;
        }
        let floor = self
            .holes()
            .iter()
            .map(|h| h.floor_y_m)
            .reduce(f32::max)
            .unwrap_or(eye_y);
        let down = sin_pitch + tan_half * (1. - sin_pitch * sin_pitch).max(0.).sqrt();
        let depth = (eye_y - floor) / down.max(0.1);
        (depth * 0.84).clamp(baseline, self.lens_guard())
    }

    pub fn guard_band(&self) -> f32 {
        (self.lens_guard() * 0.17).max(GUARD_BAND_M)
    }

    /// Its holes.
    pub fn holes(&self) -> &[CutHole] {
        &self.holes[..self.count]
    }

    /// The share of its opacity the cut leaves a splat at `point` whose size is `sigma_m` (see
    /// [`share`](Self::share)): 1 less its share, or none for a big splat ([`BIG_SPLAT_M`]) the
    /// cut reaches at all. The renderer's `view_cut_kept` computes the same.
    pub fn kept(
        &self,
        eye: [f32; 3],
        forward: [f32; 3],
        point: [f32; 3],
        sigma_m: SplatSize,
    ) -> f32 {
        let share = self.share_sized(eye, forward, point, sigma_m);
        if sigma_m.largest_m > BIG_SPLAT_M && share > 0.0 {
            0.0
        } else {
            1.0 - share
        }
    }

    /// The share of cutting at `point` (world space) for an eye at `eye` looking along `forward`
    /// (a unit vector), for a small splat: 0 keeps it, 1 cuts it, between is an edge. The
    /// renderer's `view_cut_share` (CounterSplat's `depth_keys.wgsl`) computes the same.
    pub fn share(&self, eye: [f32; 3], forward: [f32; 3], point: [f32; 3]) -> f32 {
        self.share_sized(eye, forward, point, SplatSize::POINT)
    }

    /// [`share`](Self::share) for a splat of size `sigma_m`: the most any hole cuts, or the lens
    /// guard.
    fn share_sized(
        &self,
        eye: [f32; 3],
        forward: [f32; 3],
        point: [f32; 3],
        sigma_m: SplatSize,
    ) -> f32 {
        let depth = dot(sub(point, eye), forward);
        if self.count == 0 || depth <= 0.0 {
            return 0.0;
        }
        let guard_at = if sigma_m.lies_flat() {
            self.floor_guard(eye[1])
        } else {
            self.lens_guard()
        };
        let guard = 1.0
            - ease_up(
                guard_at - self.guard_band(),
                self.guard_band(),
                depth - reach(sigma_m),
            );
        self.holes()
            .iter()
            .map(|hole| hole.cutting(eye, point, sigma_m))
            .fold(guard, f32::max)
            .clamp(0.0, 1.0)
    }
}

/// The holes as they ease, whether the cut is on (the dev panels' toggle), and the subject last
/// logged as `feel:view_cut` (`none` without a cut, `off` turned off).
#[derive(Debug)]
pub struct ViewCutFollow {
    enabled: bool,
    /// Each figure's hole by its id, most wanted first; closing ones last.
    holes: Vec<(String, CutHole)>,
    shown: Option<ViewCut>,
    logged: Option<String>,
}

impl Default for ViewCutFollow {
    fn default() -> Self {
        Self {
            enabled: true,
            holes: Vec::new(),
            shown: None,
            logged: None,
        }
    }
}

impl ViewCutFollow {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Turns the cut on or off; off, its holes close.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// The cut to draw now; `None` when no hole is open.
    pub fn shown(&self) -> Option<&ViewCut> {
        self.shown.as_ref()
    }

    /// There are no intermediate camera positions across a cut. Open the
    /// incoming cones immediately to avoid revealing a foreground wall.
    pub fn snap(&mut self, holes: &[(String, CutHole)]) {
        if self.enabled {
            self.holes.clear();
            self.holes.extend_from_slice(holes);
        }
    }

    /// Eases `elapsed_s` toward `goal`: the shot's log key and each figure's whole hole by its id,
    /// most wanted first (`None` for no cut). A figure's hole opens and closes over [`EASE_S`] and
    /// glides after it as it moves; a figure that leaves the goal has its hole close. Returns the
    /// `feel:view_cut` part to log when its shot changes.
    pub fn step(
        &mut self,
        goal: Option<(String, Vec<(String, CutHole)>)>,
        elapsed_s: f32,
    ) -> Option<String> {
        let goal = goal.filter(|_| self.enabled);
        let elapsed_s = elapsed_s.clamp(0.0, LONGEST_STEP_S);
        let fade = elapsed_s / EASE_S;
        let glide = 1.0 - (-3.0 * elapsed_s / EASE_S).exp();
        let wanted = goal.as_ref().map_or(&[][..], |(_, holes)| holes.as_slice());
        let mut next: Vec<(String, CutHole)> = Vec::with_capacity(wanted.len());
        for (id, aim) in wanted {
            let hole = match self.holes.iter().find(|(shown, _)| shown == id) {
                Some((_, shown)) => CutHole {
                    centre: std::array::from_fn(|axis| {
                        ease(shown.centre[axis], aim.centre[axis], glide)
                    }),
                    radius_m: ease(shown.radius_m, aim.radius_m, glide),
                    floor_y_m: ease(shown.floor_y_m, aim.floor_y_m, glide),
                    strength: ease_by(shown.strength, aim.strength, fade),
                },
                None => CutHole {
                    strength: fade.min(aim.strength),
                    ..*aim
                },
            };
            next.push((id.clone(), hole));
        }
        for (id, shown) in &self.holes {
            if wanted.iter().all(|(aim, _)| aim != id) {
                let strength = shown.strength - fade;
                if strength > 0.0 {
                    next.push((id.clone(), CutHole { strength, ..*shown }));
                }
            }
        }
        self.holes = next;
        self.shown =
            (!self.holes.is_empty()).then(|| ViewCut::of(self.holes.iter().map(|(_, hole)| *hole)));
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
            Some((key, holes)) => format!(
                "subject:{key}/holes:{}/halo_m:{HALO_M}/ease_s:{EASE_S}",
                holes.len().min(MAX_HOLES)
            ),
            None if self.enabled => "subject:none".to_owned(),
            None => "off".to_owned(),
        })
    }
}

/// How far a splat of size `sigma_m` reaches past its centre: three deviations, at most
/// [`SPLAT_REACH_M`].
fn reach(sigma_m: SplatSize) -> f32 {
    (sigma_m.largest_m * 3.0).min(SPLAT_REACH_M)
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

fn length(v: [f32; 3]) -> f32 {
    dot(v, v).sqrt()
}

#[cfg(test)]
mod crossing_tests {
    use super::*;
    #[test]
    fn long_lens_keeps_the_floor_and_the_backdrop() {
        let eye = [0., 7., -13.];
        let hole = CutHole::foreground(eye, [0., 1., 0.], 0., 0.55, 1.6).unwrap();
        assert!(hole.cutting(eye, [3., 5., -6.], SplatSize::POINT) > 0.95);
        assert_eq!(hole.cutting(eye, [3., 0.25, -6.], SplatSize::POINT), 0.);
        assert_eq!(hole.cutting(eye, [3., 4., 3.], SplatSize::POINT), 0.);
    }
    #[test]
    fn an_overhead_move_reveals_the_route_without_removing_roots_or_the_far_wall() {
        let eye = [0., 13., 13.];
        let aim = [0., 0., 0.];
        let hole = CutHole::overhead(eye, aim, 0., 1.2, 0.47).unwrap();
        assert_eq!(hole.cutting(eye, [2., 7., 6.], SplatSize::ground(0.15)), 1.);
        assert_eq!(hole.cutting(eye, [2., 1.1, 3.], SplatSize::flat(0.04)), 0.);
        assert_eq!(hole.cutting(eye, [0., 3., -6.], SplatSize::flat(0.2)), 0.);
        assert!(CutHole::overhead([0., 2., 7.], aim, 0., 0.55, 1.6).is_none());
    }
    #[test]
    fn clear_only_the_foreground_along_a_long_cast() {
        let f = |x| Figure {
            feet: [x, 0., 0.],
            height_m: 1.75,
        };
        let holes = CutHole::crossing(f(-6.), f(6.));
        assert!(holes.len() <= MAX_HOLES - 2);
        let view = ViewCut::of(holes);
        let eye = [0., 2., -9.];
        let sight = [0., 0., 1.];
        assert!(view.share(eye, sight, [0., 1.7, -4.]) > 0.96);
        assert_eq!(view.share(eye, sight, [0., 0.08, -4.]), 0.);
        assert_eq!(view.share(eye, sight, [0., 1.6, 2.]), 0.);
    }
}
