//! How a figure moves between the host's reads, kept free of the page so it is tested natively:
//! a walk along its move's squares at `STEP_MS` a square (following each square's floor height),
//! the short lunge of an attack, and the heading it faces.
use crate::wire::{CombatantView, CreatureSize, FeedLine, GridView};

/// How long a figure takes to walk one square, in milliseconds.
pub const STEP_MS: f64 = 150.0;
/// How long an attack lunge lasts, out and back, in milliseconds.
pub const LUNGE_MS: f64 = 450.0;
/// How far a lunge reaches toward the target, in metres.
pub const LUNGE_M: f32 = 0.35;
/// How high a walking figure hops at each step, in metres (a miniature stepping across the
/// table).
pub const HOP_M: f32 = 0.07;

/// The world point at the middle of a creature's space on the floor: its corner square
/// (`col`, `row`) and the squares `size` covers from there, at the highest of their floors.
pub fn space_centre(grid: &GridView, col: u16, row: u16, size: CreatureSize) -> [f32; 3] {
    let squares = size.squares();
    let floor = (0..squares)
        .flat_map(|dc| (0..squares).map(move |dr| (dc, dr)))
        .filter_map(|(dc, dr)| grid.height_m(col.saturating_add(dc), row.saturating_add(dr)))
        .fold(None, |highest: Option<f32>, floor| {
            Some(highest.map_or(floor, |highest| highest.max(floor)))
        })
        .unwrap_or(grid.origin_m[1]);
    let half = f32::from(squares) * 0.5;
    [
        grid.origin_m[0] + (f32::from(col) + half) * grid.square_m,
        floor,
        grid.origin_m[2] + (f32::from(row) + half) * grid.square_m,
    ]
}

/// A figure walking through `points` (metres), one leg every `STEP_MS` from `started_ms`; a single
/// point stands still. A rigged figure walks at its own pace and does not hop (`paced`).
#[derive(Debug, Clone, PartialEq)]
pub struct Walk {
    points: Vec<[f32; 3]>,
    started_ms: f64,
    step_ms: f64,
    hop_m: f32,
    /// Cumulative horizontal metres along the rendered route, including detours.
    path_m: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Travel {
    pub speed_m_s: f32,
    pub distance_m: f32,
    pub started_ms: f64,
    pub ended: bool,
}

/// A single acceleration and braking interval spans the route. The host
/// uses the same integral so movement cannot lose its last step to a cue.
#[derive(Clone, Copy)]
struct SpeedProfile {
    cruise_ms: f64,
    start_ms: f64,
    stop_ms: f64,
}

impl SpeedProfile {
    fn new(step_ms: f64, legs: usize) -> Self {
        let (speed, start, stop): (f64, f64, f64) = match legs {
            0..=2 => (1., 245., 205.),
            3 => (0.80, 675., 405.),
            4 => (0.91, 820., 470.),
            _ => (0.97, 925., 525.),
        };
        let cruise_ms = step_ms * legs as f64 / speed;
        Self {
            cruise_ms,
            start_ms: start.min(cruise_ms * 0.64),
            stop_ms: stop.min(cruise_ms * 0.48),
        }
    }

    fn duration(self) -> f64 {
        self.cruise_ms + 0.5 * (self.start_ms + self.stop_ms)
    }

    fn fraction(self, elapsed_ms: f64) -> f64 {
        if elapsed_ms <= 0. {
            return 0.;
        }
        let left = self.duration() - elapsed_ms;
        if left <= 0. {
            return 1.;
        }
        // Integrated smoothstep velocity. The first and last strides
        // have zero acceleration at rest and at their join with cruise.
        let ramp = |t: f64, span: f64| {
            let u = t / span;
            t * u * u * (1. - 0.5 * u)
        };
        let covered = if elapsed_ms < self.start_ms {
            ramp(elapsed_ms, self.start_ms)
        } else if left < self.stop_ms {
            self.cruise_ms - ramp(left, self.stop_ms)
        } else {
            elapsed_ms - 0.5 * self.start_ms
        };
        covered / self.cruise_ms
    }
}

/// Includes the time to pick up speed and come to rest at the destination.
pub fn travel_duration_ms(step_ms: f64, legs: usize) -> f64 {
    SpeedProfile::new(step_ms, legs).duration()
}

impl Walk {
    pub fn still(at: [f32; 3]) -> Self {
        Self {
            points: vec![at],
            started_ms: 0.0,
            step_ms: STEP_MS,
            path_m: Vec::new(),
            hop_m: HOP_M,
        }
    }

    /// A walk from `from` through `points` starting at `started_ms`.
    pub fn along(from: [f32; 3], points: &[[f32; 3]], started_ms: f64) -> Self {
        let mut all = vec![from];
        all.extend(points.iter().copied().filter(|point| *point != from));
        Self {
            points: all,
            path_m: Vec::new(),
            started_ms,
            step_ms: STEP_MS,
            hop_m: HOP_M,
        }
    }

    /// The same walk taking `step_ms` over each leg, without hopping: a rigged figure's, whose
    /// legs walk it.
    pub fn paced(self, step_ms: f64) -> Self {
        Self {
            step_ms,
            hop_m: 0.0,
            ..self
        }
    }

    /// Keep the host's exact move window. Traverse diagonals and short
    /// detours by length, with one start and one stop for the entire move.
    pub fn travel(mut self, step_ms: f64) -> Self {
        self = self.paced(step_ms);
        self.path_m.clear();
        self.path_m.push(0.);
        for p in self.points.windows(2) {
            let d = (p[1][0] - p[0][0]).hypot(p[1][2] - p[0][2]);
            self.path_m
                .push(self.path_m.last().copied().unwrap_or_default() + d.max(1e-5));
        }
        self
    }

    /// Pay for the extra ground covered diagonally. The tactical
    /// cost is unchanged. Bound extreme corrections from displaced spawns.
    pub fn travel_on_grid(self, step_ms: f64, square_m: f32) -> Self {
        let mut walk = self.travel(step_ms);
        let length = walk.path_m.last().copied().unwrap_or_default();
        let straight = square_m * walk.legs() as f32;
        if straight > 0. {
            walk.step_ms *= f64::from((length / straight).clamp(1., std::f32::consts::SQRT_2));
        }
        walk
    }

    fn distance_m(&self, now_ms: f64) -> f32 {
        let speed = SpeedProfile::new(self.step_ms, self.legs());
        speed.fraction(now_ms - self.started_ms) as f32
            * self.path_m.last().copied().unwrap_or_default()
    }

    pub fn travel_frame(&self, previous_ms: f64, now_ms: f64) -> Option<Travel> {
        if self.path_m.len() < 2 || now_ms < self.started_ms || previous_ms >= self.finished_ms() {
            return None;
        }
        let distance_m = self.distance_m(now_ms);
        let dt = (now_ms - previous_ms) * 0.001;
        let speed_m_s = if dt > 0. && dt < 0.2 {
            (distance_m - self.distance_m(previous_ms)) / dt as f32
        } else {
            0.
        };
        Some(Travel {
            distance_m,
            speed_m_s,
            started_ms: self.started_ms,
            ended: now_ms >= self.finished_ms(),
        })
    }

    /// The rendered route in travel order, including the departure point.
    pub fn route(&self) -> &[[f32; 3]] {
        &self.points
    }

    /// The walk's last point.
    pub fn destination(&self) -> [f32; 3] {
        self.points.last().copied().unwrap_or_default()
    }

    fn legs(&self) -> usize {
        self.points.len().saturating_sub(1)
    }

    /// The leg the walk is on at `now_ms` and how far along it, from 0 to 1.
    fn leg_at(&self, now_ms: f64) -> Option<(usize, f32)> {
        let legs = self.legs();
        if legs == 0 {
            return None;
        }
        if !self.path_m.is_empty() {
            let metres = self.distance_m(now_ms);
            let leg = self
                .path_m
                .partition_point(|&d| d <= metres)
                .saturating_sub(1)
                .min(legs - 1);
            let along =
                (metres - self.path_m[leg]) / (self.path_m[leg + 1] - self.path_m[leg]).max(1e-6);
            return Some((leg, along.clamp(0., 1.)));
        }
        let progress = ((now_ms - self.started_ms) / self.step_ms).clamp(0.0, legs as f64);
        let leg = (progress.floor() as usize).min(legs - 1);
        Some((leg, (progress - leg as f64) as f32))
    }

    /// Where the figure is at `now_ms`.
    pub fn at(&self, now_ms: f64) -> [f32; 3] {
        match self.leg_at(now_ms) {
            None => self.destination(),
            Some((leg, along)) => {
                let (from, to) = (self.points[leg], self.points[leg + 1]);
                let hop = (std::f32::consts::PI * along).sin() * self.hop_m;
                std::array::from_fn(|axis| {
                    let lift = if axis == 1 { hop } else { 0.0 };
                    from[axis] + (to[axis] - from[axis]) * along + lift
                })
            }
        }
    }

    /// When the walk reaches its last point.
    pub fn finished_ms(&self) -> f64 {
        self.started_ms
            + if self.path_m.is_empty() {
                self.legs() as f64 * self.step_ms
            } else {
                travel_duration_ms(self.step_ms, self.legs())
            }
    }

    pub fn moving(&self, now_ms: f64) -> bool {
        self.legs() > 0 && now_ms >= self.started_ms && now_ms < self.finished_ms()
    }

    /// The heading (radians about the vertical, 0 toward +Z) of the leg walked at `now_ms`, or of
    /// the last leg once the walk is over; `None` for a figure that stood still.
    pub fn heading(&self, now_ms: f64) -> Option<f32> {
        let (leg, _) = self.leg_at(now_ms)?;
        heading_between(self.points[leg], self.points[leg + 1])
    }
}

/// Whether combatant `id` moves in `lines` after line `index` (a later line by it with a path).
pub fn moves_after(lines: &[&FeedLine], index: usize, id: &str) -> bool {
    lines
        .iter()
        .skip(index + 1)
        .any(|line| line.actor.as_deref() == Some(id) && !line.path.is_empty())
}

/// Whether combatant `id` made an `attack_kind` line in `lines` before its newest move there, so
/// its attack is acted out before it walks.
pub fn attacks_before_moving(lines: &[&FeedLine], id: &str, attack_kind: &str) -> bool {
    let Some(moved) = lines
        .iter()
        .rposition(|line| line.actor.as_deref() == Some(id) && !line.path.is_empty())
    else {
        return false;
    };
    lines[..moved]
        .iter()
        .any(|line| line.kind == attack_kind && line.actor.as_deref() == Some(id))
}

/// Live reinforcements in the server's arrival order. A late join or seek
/// sees the current formation without replaying its entrance.
pub fn reinforcement_wave<'a>(fresh: &[&'a FeedLine], catching_up: bool) -> Vec<&'a FeedLine> {
    if catching_up {
        return Vec::new();
    }
    fresh
        .iter()
        .copied()
        .filter(|line| line.kind == "reinforcement" && line.actor.is_some())
        .collect()
}

/// Each approach includes its starting square. Reject a stale route when
/// the actor has already moved beyond its arrival square.
pub fn reinforcement_entry(
    wave: &[&FeedLine],
    combatant: &CombatantView,
    grid: &GridView,
) -> Option<([f32; 3], f64)> {
    let (index, line) = wave
        .iter()
        .enumerate()
        .find(|(_, line)| line.actor.as_ref() == Some(&combatant.id))?;
    let &[[col, row], end] = line.path.as_slice() else {
        return None;
    };
    if end != [combatant.col, combatant.row]
        || col.abs_diff(end[0]).saturating_add(row.abs_diff(end[1])) != 1
    {
        return None;
    }
    grid.height_m(col, row)?;
    Some((
        space_centre(grid, col, row, combatant.size),
        index as f64 * 70.0,
    ))
}

/// The heading from `from` to `to` (radians about the vertical, 0 toward +Z); `None` when they
/// stand on the same spot.
pub fn heading_between(from: [f32; 3], to: [f32; 3]) -> Option<f32> {
    let (x, z) = (to[0] - from[0], to[2] - from[2]);
    (x.hypot(z) > 1e-4).then(|| x.atan2(z))
}

/// Persistent attention is separate from the current performance. A miss or a
/// cast at another creature can temporarily redirect the actor without erasing
/// their last confirmed hit.
#[derive(Default, Debug)]
pub struct Aim {
    last_hit: Option<String>,
    live: Option<(String, f64)>,
    /// Incoming melee takes attention from an idle guard through recoil.
    threat: Option<(String, f64)>,
}

fn conscious(combatant: &CombatantView) -> bool {
    combatant.hit_points > 0
        && !combatant
            .conditions
            .iter()
            .any(|c| matches!(c.as_str(), "dead" | "unconscious"))
}

impl Aim {
    /// Keep explicit rules targets authoritative. Lua can also direct a move
    /// without a shot. Ignore replies from the defender riding the same line.
    pub fn action_target(line: &FeedLine) -> Option<&str> {
        line.target.as_deref().or_else(|| {
            let scripted = line
                .motions
                .iter()
                .rev()
                .filter(|cue| !cue.stop && Some(&cue.actor) == line.actor.as_ref())
                .find_map(|cue| cue.target.as_deref());
            scripted
                .filter(|id| line.shots.is_empty() || line.shots.iter().any(|s| s.target == *id))
                .or_else(|| line.shots.first().map(|shot| shot.target.as_str()))
        })
    }

    /// Several attacks can arrive together, with the last already in
    /// `live`. Give the current pair priority through the recovery step
    /// without overwriting a later attack or the last confirmed hit.
    pub fn duel<'a>(
        actor: &CombatantView,
        combatants: &'a [CombatantView],
        pair: Option<(&str, &str)>,
        awaiting_roll: impl Fn(&str) -> bool,
    ) -> Option<&'a CombatantView> {
        let (attacker, defender) = pair?;
        let striking = actor.id == attacker;
        let other = if striking {
            defender
        } else if actor.id == defender {
            attacker
        } else {
            return None;
        };
        // The current melee take owns the attacker's eyeline. A lethal
        // reveal can invalidate the target in select() at the exact instant
        // of contact. Follow that body until the take releases its pair.
        combatants.iter().find(|c| {
            c.id == other
                && c.side != actor.side
                && (striking || conscious(c) || awaiting_roll(other))
        })
    }

    pub fn attack(&mut self, target: &str, hit: bool, until_ms: f64) {
        if hit {
            self.last_hit = Some(target.to_owned());
        }
        self.live = Some((target.to_owned(), until_ms));
    }

    pub fn defend(&mut self, attacker: &str, contact_ms: f64) {
        self.threat = Some((attacker.to_owned(), contact_ms + 720.));
    }

    /// Do not glance away between consecutive blows or while the dice
    /// settle. The original recoil window still protects a late strike.
    pub fn hold_guard(&mut self, active: Option<&str>, now_ms: f64) {
        if let Some((foe, until)) = &mut self.threat
            && active == Some(foe.as_str())
        {
            *until = until.max(now_ms + 120.);
        }
    }

    pub fn select<'a>(
        &mut self,
        actor: &CombatantView,
        combatants: &'a [CombatantView],
        now_ms: f64,
        ended: bool,
        awaiting_roll: impl Fn(&str) -> bool,
    ) -> Option<&'a CombatantView> {
        if ended || !(conscious(actor) || awaiting_roll(&actor.id)) {
            *self = Self::default();
            return None;
        }
        let valid = |id: &str| {
            combatants.iter().find(|other| {
                other.id == id
                    && other.side != actor.side
                    && (conscious(other) || awaiting_roll(id))
            })
        };
        let remembered = self.last_hit.as_deref().and_then(valid);
        if remembered.is_none() {
            self.last_hit = None;
        }
        if let Some((target, until)) = &self.live
            && now_ms < *until
            && let Some(foe) = valid(target)
        {
            return Some(foe);
        }
        self.live = None;
        if let Some((attacker, until)) = &self.threat
            && now_ms < *until
            && let Some(foe) = valid(attacker)
        {
            return Some(foe);
        }
        self.threat = None;
        remembered.or_else(|| nearest_foe(actor, combatants))
    }

    pub fn locked(&self) -> bool {
        self.live.is_some() || self.threat.is_some()
    }
}

/// Current rendered path of a threat, sampled once per frame, before any
/// defender chooses a look. The rules already record the final square.
pub struct Approach<'a> {
    actor: &'a CombatantView,
    at: [f32; 3],
    before: [f32; 3],
    ahead: [f32; 3],
    end: [f32; 3],
}

impl<'a> Approach<'a> {
    pub fn sample(actor: &'a CombatantView, walk: &Walk, now_ms: f64) -> Option<Self> {
        if !conscious(actor)
            || walk.legs() == 0
            || now_ms < walk.started_ms
            || now_ms > walk.finished_ms() + 1150.
        {
            return None;
        }
        let t = now_ms.min(walk.finished_ms());
        Some(Self {
            actor,
            at: walk.at(t),
            before: walk.at(t - 330.),
            ahead: walk.at(t + 350.),
            end: walk.destination(),
        })
    }

    /// Follow a foe actually closing to contact. Targets passing by, moving
    /// away or on a different floor should not draw the entire formation.
    pub fn closest(
        candidates: &[Self],
        watcher: &CombatantView,
        feet: [f32; 3],
        square: f32,
        prior: Option<&str>,
    ) -> Option<&'a CombatantView> {
        if !conscious(watcher) {
            return None;
        }
        let distance = |p: [f32; 3]| (feet[0] - p[0]).hypot(feet[2] - p[2]);
        candidates
            .iter()
            .filter_map(|c| {
                if c.actor.side == watcher.side {
                    return None;
                }
                let extra =
                    0.5 * f32::from(c.actor.size.squares() + watcher.size.squares() - 2) * square;
                let near = distance(c.at) - extra;
                if near > square * 2.9
                    || distance(c.end) - extra > square * 1.65
                    || (c.at[1] - feet[1]).abs() > square
                    || distance(c.before) - distance(c.ahead) < 0.01 * square
                {
                    return None;
                }
                // A small bias stops the gaze ping-ponging between two close walkers.
                let score = if prior == Some(&c.actor.id) {
                    near - square * 0.28
                } else {
                    near
                };
                Some((score, c.actor))
            })
            .min_by(|(a, x), (b, y)| a.total_cmp(b).then_with(|| x.id.cmp(&y.id)))
            .map(|(_, actor)| actor)
    }
}

/// A planted bystander ducks only while between the ends of a ranged action.
/// The pose anticipates release, then settles after the projectile has passed.
pub fn duck_share(from: [f32; 3], to: [f32; 3], feet: [f32; 3], until_hit_ms: f64) -> f32 {
    let dx = to[0] - from[0];
    let dz = to[2] - from[2];
    let x = feet[0] - from[0];
    let z = feet[2] - from[2];
    let span = dx.hypot(dz);
    if span < 1.6 {
        return 0.;
    }
    let along = (x * dx + z * dz) / span;
    let across = (x * dz - z * dx).abs() / span;
    if along < 0.6 || along > span - 0.6 || across >= 0.68 {
        return 0.;
    }
    let ground = from[1] + (to[1] - from[1]) * along / span;
    if ground - feet[1] > 0.72 || feet[1] - ground > 1.6 {
        return 0.;
    }
    let smooth = |s: f32| {
        let t = s.clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let ms = until_hit_ms as f32;
    smooth((1000. - ms) / 490.) * smooth((ms + 720.) / 590.) * smooth((0.68 - across) / 0.26)
}

/// The foe `combatant` faces between its actions: the living enemy nearest it on the grid
/// (squares apart, a diagonal counting as one, as the rules count them), ties going to the one
/// nearer in a straight line, then to the lower id. Foes at 0 hit points, unconscious or dead
/// do not count; `None` when no foe stands.
pub fn nearest_foe<'a>(
    combatant: &CombatantView,
    combatants: &'a [CombatantView],
) -> Option<&'a CombatantView> {
    let apart = |other: &CombatantView| {
        let (dc, dr) = (
            i32::from(other.col) - i32::from(combatant.col),
            i32::from(other.row) - i32::from(combatant.row),
        );
        (dc.abs().max(dr.abs()), dc * dc + dr * dr)
    };
    combatants
        .iter()
        .filter(|other| other.side != combatant.side && conscious(other))
        .min_by(|a, b| apart(a).cmp(&apart(b)).then_with(|| a.id.cmp(&b.id)))
}

/// A walk's points from `start` stepped around the squares others stand on: each point but the
/// last whose square is `occupied` moves `aside_m` to the right of the walk's direction there, so
/// the walker passes beside the one standing instead of through it (the rules let a creature move
/// through an ally's space).
pub fn around_occupied(start: [f32; 3], points: &mut [[f32; 3]], occupied: &[bool], aside_m: f32) {
    let last = points.len().saturating_sub(1);
    let centres = points.to_vec();
    for index in 0..last {
        if !occupied.get(index).copied().unwrap_or(false) {
            continue;
        }
        let before = if index == 0 {
            start
        } else {
            centres[index - 1]
        };
        let after = centres[index + 1];
        let (x, z) = (after[0] - before[0], after[2] - before[2]);
        let length = x.hypot(z);
        if length < 1e-4 {
            continue;
        }
        // The right of the direction (x, z) about the vertical.
        let (right_x, right_z) = (-z / length, x / length);
        points[index][0] += right_x * aside_m;
        points[index][2] += right_z * aside_m;
    }
}

/// Place a standing arrival beside a fallen occupant, within the same
/// grid square. The side nearest the approach keeps the last step short.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn beside_fallen(
    centre: [f32; 3],
    from: [f32; 3],
    chest: Option<[f32; 3]>,
    square: f32,
) -> [f32; 3] {
    let (x, z) = (from[0] - centre[0], from[2] - centre[2]);
    let (a, b) = chest.map_or((0., 0.), |p| (p[0] - centre[0], p[2] - centre[2]));
    let (mut dx, mut dz) = if a.hypot(b) > 0.12 {
        (-b, a)
    } else if x.hypot(z) > 0.01 {
        (x, z)
    } else {
        (1., 0.)
    };
    if dx * x + dz * z < 0. {
        dx = -dx;
        dz = -dz;
    }
    let share = (square * 0.40 / dx.abs().max(dz.abs())).min(0.76 / dx.hypot(dz));
    [centre[0] + share * dx, centre[1], centre[2] + share * dz]
}

/// An attack lunge toward `heading`, from `started_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lunge {
    pub heading: f32,
    pub started_ms: f64,
}

impl Lunge {
    /// The lunge's offset (metres) at `now_ms`: out and back along its heading.
    pub fn offset(&self, now_ms: f64) -> [f32; 3] {
        let t = (now_ms - self.started_ms) / LUNGE_MS;
        if !(0.0..1.0).contains(&t) {
            return [0.0; 3];
        }
        let reach = (std::f64::consts::PI * t).sin() as f32 * LUNGE_M;
        [self.heading.sin() * reach, 0.0, self.heading.cos() * reach]
    }

    pub fn active(&self, now_ms: f64) -> bool {
        (0.0..LUNGE_MS).contains(&(now_ms - self.started_ms))
    }
}
