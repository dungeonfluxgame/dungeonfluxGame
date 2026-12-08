//! When the rules grid's golden lines show: the ripple that reveals them, the part dim during a
//! dice moment, the full dim while the opening or a finisher holds the screen, the ripple that
//! brings them back, and the slow fade when the battle ends. Pure functions of the page's clock,
//! so they are tested natively; `overlay` draws the lines from the numbers `GridGlow::uniform`
//! gives.

use crate::wire::GridView;

/// The ripple that reveals a new grid spreads from its centre this long.
pub const REVEAL_MS: f64 = 2200.0;
/// The smaller ripple that brings the lines back after the screen was held.
pub const RETURN_REVEAL_MS: f64 = 1400.0;
/// The lines dim this long when the screen is held.
pub const DIM_MS: f64 = 550.0;
/// The lines come back this long after a short hold that did not dim them fully.
pub const RETURN_FADE_MS: f64 = 800.0;
/// The lines fade out this long when the battle ends.
pub const END_MS: f64 = 2600.0;
/// How wide the ripple's front is, in metres: each line brightens over this distance.
pub const BAND_M: f32 = 3.0;
/// How lit the lines stay during a plain dice moment: the grid is calm, not gone, because dice
/// moments follow each other nearly back to back.
pub const DICE_LEVEL: f32 = 0.38;
/// Nothing may have wanted the lines dimmed for this long before they come back, so a return is
/// never cancelled by a dim a few frames later.
pub const SETTLE_MS: f64 = 600.0;
/// Below this the lines count as gone, so their return is a new ripple.
const GONE: f32 = 0.05;

/// What holds the screen, in the order of its pull on the grid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hold {
    /// The grid shows.
    Clear,
    /// A plain dice moment: the lines stay part lit.
    Dice,
    /// The opening, a finisher or the scan loading covers the table: the lines go out.
    Moment,
    /// The battle is over.
    Ended,
}

/// One transition, for the effect log: `recipe` is `grid:reveal`, `grid:dip`, `grid:dim`,
/// `grid:return` or
/// `grid:fade_out`.
#[derive(Clone, Debug, PartialEq)]
pub struct GlowEvent {
    pub recipe: &'static str,
    pub at_ms: f64,
    pub duration_ms: f64,
}

/// A value easing from `from` to `to` over `duration_ms` from `start_ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ramp {
    from: f32,
    to: f32,
    start_ms: f64,
    duration_ms: f64,
}

impl Ramp {
    fn still(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            start_ms: 0.0,
            duration_ms: 1.0,
        }
    }

    fn value(&self, now_ms: f64) -> f32 {
        let share = ((now_ms - self.start_ms) / self.duration_ms).clamp(0.0, 1.0) as f32;
        self.from + (self.to - self.from) * share * share * (3.0 - 2.0 * share)
    }

    fn start(now_ms: f64, from: f32, to: f32, duration_ms: f64) -> Self {
        Self {
            from,
            to,
            start_ms: now_ms,
            duration_ms,
        }
    }
}

/// The grid lines' reveal and fade, and where the ripple starts.
#[derive(Clone, Debug, PartialEq)]
pub struct GridGlow {
    /// How far the reveal ripple has spread, 0 (nothing shows) to 1 (every line shows).
    reveal: Ramp,
    /// The dim, 1 (lit) to 0 (gone).
    fade: Ramp,
    hold: Hold,
    /// When the screen was first wanted clear after a hold, while that waits to settle.
    clear_since: Option<f64>,
    /// The ripple's centre on the floor (x, z) and the distance to the farthest corner, in metres.
    origin: [f32; 2],
    radius_m: f32,
}

impl Default for GridGlow {
    fn default() -> Self {
        Self {
            reveal: Ramp::still(0.0),
            fade: Ramp::still(1.0),
            hold: Hold::Clear,
            clear_since: None,
            origin: [0.0; 2],
            radius_m: 1.0,
        }
    }
}

impl GridGlow {
    /// A new grid appeared at `now_ms`: its lines ripple out from its centre.
    pub fn reveal(&mut self, grid: &GridView, now_ms: f64) -> GlowEvent {
        let (width, depth) = (
            f32::from(grid.cols) * grid.square_m,
            f32::from(grid.rows) * grid.square_m,
        );
        self.origin = [
            grid.origin_m[0] + width * 0.5,
            grid.origin_m[2] + depth * 0.5,
        ];
        self.radius_m = width.hypot(depth) * 0.5;
        self.reveal = Ramp::start(now_ms, 0.0, 1.0, REVEAL_MS);
        GlowEvent {
            recipe: "grid:reveal",
            at_ms: now_ms,
            duration_ms: REVEAL_MS,
        }
    }

    /// What holds the screen at `now_ms`; a change starts the matching dim, return or fade-out.
    pub fn set_hold(&mut self, wanted: Hold, now_ms: f64) -> Option<GlowEvent> {
        if wanted == Hold::Clear && self.hold != Hold::Clear && self.hold != Hold::Ended {
            let since = *self.clear_since.get_or_insert(now_ms);
            if now_ms - since < SETTLE_MS {
                return None;
            }
        } else {
            self.clear_since = None;
        }
        let hold = wanted;
        if hold == self.hold {
            return None;
        }
        self.hold = hold;
        let lit = self.fade.value(now_ms);
        let (recipe, duration_ms) = match hold {
            Hold::Dice => {
                self.fade = Ramp::start(now_ms, lit, DICE_LEVEL, DIM_MS);
                ("grid:dip", DIM_MS)
            }
            Hold::Moment => {
                self.fade = Ramp::start(now_ms, lit, 0.0, DIM_MS);
                ("grid:dim", DIM_MS)
            }
            Hold::Ended => {
                self.fade = Ramp::start(now_ms, lit, 0.0, END_MS);
                ("grid:fade_out", END_MS)
            }
            Hold::Clear if lit < GONE => {
                // The lines were gone: they ripple back from the centre.
                self.fade = Ramp::still(1.0);
                self.reveal = Ramp::start(now_ms, 0.0, 1.0, RETURN_REVEAL_MS);
                ("grid:return", RETURN_REVEAL_MS)
            }
            Hold::Clear => {
                self.fade = Ramp::start(now_ms, lit, 1.0, RETURN_FADE_MS);
                ("grid:return", RETURN_FADE_MS)
            }
        };
        Some(GlowEvent {
            recipe,
            at_ms: now_ms,
            duration_ms,
        })
    }

    /// The shader's numbers at `now_ms`: the time in seconds, the ripple's progress, the fade, the
    /// ripple's reach in metres, its centre (x, z), its front's width in metres and a spare.
    pub fn uniform(&self, now_ms: f64) -> [f32; 8] {
        [
            (now_ms / 1000.0) as f32,
            self.reveal.value(now_ms),
            self.fade.value(now_ms),
            self.radius_m,
            self.origin[0],
            self.origin[1],
            BAND_M,
            0.0,
        ]
    }
}
