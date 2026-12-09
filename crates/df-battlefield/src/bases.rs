//! The ground under each figure (owner request 2026-12-08, replacing the opaque side-coloured
//! discs): a faint pool of curling smoke with slow mist rings and a low wisp rising at the feet, in
//! a low-saturation tint of its side (cool teal for heroes, dim ember for foes) that the floor
//! shows through. The acting figure's is a little brighter and pulses gently; a downed or dead
//! figure's drains to grey smoke. This decides each figure's numbers; `bases.wgsl` draws them,
//! one instance a figure, with procedural noise (no textures). Kept free of the GPU, so it is
//! tested natively.

use std::collections::HashMap;

use crate::figures::Pose;
use crate::grid_glow::Ramp;
use crate::wire::{CreatureSize, Side};

/// The smoke fades out by this share of a square from the figure's middle, for each square of its
/// space (a Medium figure's by 0.4 of a square).
pub const FOOTPRINT_SHARE: f32 = 0.4;
/// The heroes' tint: a cool, greyed teal.
pub const HERO_TINT: [f32; 3] = [0.46, 0.7, 0.74];
/// The foes' tint: a dim, greyed ember.
pub const FOE_TINT: [f32; 3] = [0.72, 0.34, 0.24];
/// A downed or dead figure's grey smoke.
pub const ASH_TINT: [f32; 3] = [0.5, 0.5, 0.52];
/// The densest a standing figure's smoke gets: the floor always shows through.
pub const OPACITY: f32 = 0.3;
/// The same for a downed or dead figure's grey smoke.
pub const FALLEN_OPACITY: f32 = 0.2;
/// How long a fallen figure's base takes to drain to grey, or to take its side's tint back.
pub const DRAIN_MS: f64 = 1600.0;
/// How long the acting figure's highlight takes to come and go.
pub const ACTING_EASE_MS: f64 = 600.0;
/// Figures' clocks are spread over this many seconds, so no two move in step.
const PHASE_SPREAD_S: f64 = 97.0;

/// One figure's base for the shader, eleven floats: its middle on the floor (x, y, z) and the
/// radius its smoke fades out by, in metres; its tint (r, g, b) and densest opacity; its own clock
/// in seconds, how much it is acting (0 to 1) and how far it has drained to grey (0 to 1).
pub type BaseInstance = [f32; 11];

/// One figure whose base is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FigureBase<'a> {
    /// The combatant's id: its base's clock and transitions follow it.
    pub id: &'a str,
    /// The middle of its space on the floor, in metres.
    pub centre: [f32; 3],
    pub size: CreatureSize,
    pub side: Side,
    pub acting: bool,
    pub pose: Pose,
    /// How much of the figure shows, 0 to 1 (less while it stands in the camera's way).
    pub shown: f32,
}

/// One figure's eased looks.
#[derive(Debug, Clone, Copy)]
struct Eases {
    acting: Ramp,
    is_acting: bool,
    fallen: Ramp,
    is_fallen: bool,
}

impl Eases {
    fn settled(is_acting: bool, is_fallen: bool) -> Self {
        Self {
            acting: Ramp::still(share(is_acting)),
            is_acting,
            fallen: Ramp::still(share(is_fallen)),
            is_fallen,
        }
    }
}

fn share(on: bool) -> f32 {
    if on { 1.0 } else { 0.0 }
}

/// The bases' transitions, one entry per figure drawn last time; a figure no longer drawn is
/// forgotten, so it holds at most as many entries as the battle has combatants.
#[derive(Debug, Default)]
pub struct BaseLooks {
    eases: HashMap<String, Eases>,
}

impl BaseLooks {
    /// Writes each of `bases`' instances at `now_ms` into `out` (cleared first, in `bases`'
    /// order), on squares `square_m` wide. A figure seen for the first time starts settled, so
    /// one already fallen when the battle loads is grey at once.
    pub fn instances(
        &mut self,
        bases: &[FigureBase<'_>],
        square_m: f32,
        now_ms: f64,
        out: &mut Vec<BaseInstance>,
    ) {
        self.eases
            .retain(|id, _| bases.iter().any(|base| base.id == id));
        out.clear();
        for base in bases {
            let is_fallen = matches!(base.pose, Pose::Down | Pose::Dead);
            if !self.eases.contains_key(base.id) {
                let settled = Eases::settled(base.acting, is_fallen);
                self.eases.insert(base.id.to_owned(), settled);
            }
            // Just inserted when it was missing.
            let Some(eases) = self.eases.get_mut(base.id) else {
                continue;
            };
            if eases.is_acting != base.acting {
                let from = eases.acting.value(now_ms);
                eases.acting = Ramp::start(now_ms, from, share(base.acting), ACTING_EASE_MS);
                eases.is_acting = base.acting;
            }
            if eases.is_fallen != is_fallen {
                let from = eases.fallen.value(now_ms);
                eases.fallen = Ramp::start(now_ms, from, share(is_fallen), DRAIN_MS);
                eases.is_fallen = is_fallen;
            }
            let (acting, fallen) = (eases.acting.value(now_ms), eases.fallen.value(now_ms));
            let side_tint = match base.side {
                Side::Heroes => HERO_TINT,
                Side::Enemies => FOE_TINT,
            };
            let [r, g, b] =
                std::array::from_fn(|channel| mix(side_tint[channel], ASH_TINT[channel], fallen));
            let opacity = mix(OPACITY, FALLEN_OPACITY, fallen) * base.shown.clamp(0.0, 1.0);
            let [x, y, z] = base.centre;
            out.push([
                x,
                y,
                z,
                radius_m(base.size, square_m),
                r,
                g,
                b,
                opacity,
                clock_s(base.id, now_ms),
                acting,
                fallen,
            ]);
        }
    }
}

/// How far from its middle a figure of `size`'s smoke reaches, in metres, on squares `square_m`
/// wide.
pub fn radius_m(size: CreatureSize, square_m: f32) -> f32 {
    f32::from(size.squares()) * square_m * FOOTPRINT_SHARE
}

/// The figure `id`'s own clock at `now_ms`, in seconds: the page's, offset by a fixed share of
/// `PHASE_SPREAD_S` drawn from its id (FNV-1a, then mixed so ids differing only in their last
/// character land far apart), so each figure's smoke and rings keep their own phase.
pub fn clock_s(id: &str, now_ms: f64) -> f32 {
    let fnv = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let mixed = (fnv ^ (fnv >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    let hash = (mixed ^ (mixed >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    let phase_s = f64::from(u32::try_from(hash >> 40).unwrap_or(0)) / f64::from(1_u32 << 24);
    // A page runs for hours at most, so the clock stays well inside f32's whole seconds.
    (now_ms / 1000.0 + phase_s * PHASE_SPREAD_S) as f32
}

fn mix(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}
