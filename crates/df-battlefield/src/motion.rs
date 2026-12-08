//! How a figure moves between the host's reads, kept free of the page so it is tested natively:
//! a walk along its move's squares at `STEP_MS` a square (following each square's floor height),
//! the short lunge of an attack, and the heading it faces.
use crate::wire::{CreatureSize, FeedLine, GridView};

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
/// point stands still.
#[derive(Clone, Debug, PartialEq)]
pub struct Walk {
    points: Vec<[f32; 3]>,
    started_ms: f64,
}

impl Walk {
    pub fn still(at: [f32; 3]) -> Self {
        Self {
            points: vec![at],
            started_ms: 0.0,
        }
    }

    /// A walk from `from` through `points` starting at `started_ms`.
    pub fn along(from: [f32; 3], points: &[[f32; 3]], started_ms: f64) -> Self {
        let mut all = vec![from];
        all.extend(points.iter().copied().filter(|point| *point != from));
        Self {
            points: all,
            started_ms,
        }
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
        let progress = ((now_ms - self.started_ms) / STEP_MS).clamp(0.0, legs as f64);
        let leg = (progress.floor() as usize).min(legs - 1);
        Some((leg, (progress - leg as f64) as f32))
    }

    /// Where the figure is at `now_ms`.
    pub fn at(&self, now_ms: f64) -> [f32; 3] {
        match self.leg_at(now_ms) {
            None => self.destination(),
            Some((leg, along)) => {
                let (from, to) = (self.points[leg], self.points[leg + 1]);
                let hop = (std::f32::consts::PI * along).sin() * HOP_M;
                std::array::from_fn(|axis| {
                    let lift = if axis == 1 { hop } else { 0.0 };
                    from[axis] + (to[axis] - from[axis]) * along + lift
                })
            }
        }
    }

    /// When the walk reaches its last point.
    pub fn finished_ms(&self) -> f64 {
        self.started_ms + self.legs() as f64 * STEP_MS
    }

    pub fn moving(&self, now_ms: f64) -> bool {
        self.legs() > 0 && now_ms < self.finished_ms()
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

/// The heading from `from` to `to` (radians about the vertical, 0 toward +Z); `None` when they
/// stand on the same spot.
pub fn heading_between(from: [f32; 3], to: [f32; 3]) -> Option<f32> {
    let (x, z) = (to[0] - from[0], to[2] - from[2]);
    (x.hypot(z) > 1e-4).then(|| x.atan2(z))
}

/// An attack lunge toward `heading`, from `started_ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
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
