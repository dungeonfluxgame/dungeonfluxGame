//! Melee blow smears, weapon impact marks, and ballistic strike sparks.

use crate::vfx::{Form, Impact};
use crate::vfx_shapes::{Mask, Paint, VfxVertex, beam, billboard, ribbon, ring, upright};

use super::types::{VfxFrame, cross, dot, horizontal, level_direction, smoothstep, unit};

/// A swing's arc: how far round the attacker's shoulder it sweeps (radians) and where along it
/// the blow meets its target (a share of it); the rest is its follow-through.
const SWING_ARC_RAD: f32 = 2.0;
const SWING_CONTACT_SHARE: f32 = 0.7;
/// A swing's smear, in milliseconds: its head starts round the arc this long before the contact
/// and reaches the end of its follow-through this long after it; its tail runs this far behind
/// its head (so the smear shrinks to nothing once the head stops), and it dissolves over this
/// long from the middle of its follow-through.
const SMEAR_LEAD_MS: f64 = 100.0;
const SMEAR_FOLLOW_MS: f64 = 80.0;
const SMEAR_TAIL_MS: f64 = 70.0;
const SMEAR_DISSOLVE_MS: f64 = 110.0;
/// How wide a smear is each side at its head (its mask tapers it to its tail), and how many
/// points it is drawn through.
const SMEAR_HALF_WIDTH_M: f32 = 0.15;
const SMEAR_POINTS: usize = 12;
/// A whiff (a miss) shows this much of a hit's smear, and strikes nothing.
const WHIFF_STRENGTH: f32 = 0.5;
/// A swing turns about the attacker's shoulder, this far over its chest; the smear runs this far
/// past its weapon hand (the blade's middle), round a reach of at least `SWING_LEAST_REACH_M`.
const SHOULDER_M: f32 = 0.2;
const BLADE_M: f32 = 0.35;
const SWING_LEAST_REACH_M: f32 = 0.5;
/// How far a slash's arc tilts off the level, so it cuts from high on one side to low on the
/// other (radians).
const SLASH_TILT_RAD: f32 = 0.55;
/// A stab: its point drives this far in over this long before the contact, stops just short of
/// the chest, and its streak runs out behind it over `STAB_TAIL_MS`; a whiff slides past this far
/// aside. Every piece stays within 0.6 m of the chest whatever the gap to the attacker.
const STAB_M: f32 = 0.38;
const STAB_LEAD_MS: f64 = 70.0;
const STAB_TAIL_MS: f64 = 60.0;
const STAB_SHORT_M: f32 = 0.1;
const STAB_ASIDE_M: f32 = 0.2;
const STAB_HALF_WIDTH_M: f32 = 0.02;
/// The glint where a stab's point arrives: its size each way and how long it lasts.
const GLINT_M: f32 = 0.07;
const GLINT_MS: f64 = 140.0;
/// A claw rakes three streaks this far apart, each this long, over its lead.
const CLAW_GAP_M: f32 = 0.1;
const CLAW_M: f32 = 0.55;
const CLAW_HALF_WIDTH_M: f32 = 0.04;
/// A struck hit's flash: its size each way at its height and how long it lasts.
const STRIKE_FLASH_M: f32 = 0.22;
const STRIKE_FLASH_MS: f64 = 110.0;
/// A struck hit's sparks: how long each flies, how long its streak is behind it (seconds), how
/// wide each side, and how fast they leave (metres a second, slowest to fastest).
const SPARK_S: f32 = 0.24;
const SPARK_STREAK_S: f32 = 0.033;
const SPARK_HALF_WIDTH_M: f32 = 0.008;
const SPARK_SPEED_MPS: [f32; 2] = [2.4, 4.2];
const GRAVITY_MPS2: f32 = 9.8;

/// The mark a weapon's hit strikes as (`draw_strike`); `None` for a flare.
fn impact_mask(impact: Impact) -> Option<Mask> {
    match impact {
        Impact::Flare => None,
        Impact::Cut => Some(Mask::Cut),
        Impact::Puncture => Some(Mask::Puncture),
        Impact::Shock => Some(Mask::Shock),
    }
}

/// How far a swing's head has run round its arc `since_ms` after its contact (negative before
/// it): from 0 `SMEAR_LEAD_MS` before the contact, speeding up into `SWING_CONTACT_SHARE` at it,
/// then easing out to 1 over `SMEAR_FOLLOW_MS` of follow-through.
fn swung_at(since_ms: f64) -> f32 {
    let contact = SWING_CONTACT_SHARE;
    if since_ms <= 0.0 {
        let share = (1.0 + since_ms / SMEAR_LEAD_MS).clamp(0.0, 1.0) as f32;
        contact * share * share
    } else {
        let share = (since_ms / SMEAR_FOLLOW_MS).clamp(0.0, 1.0) as f32;
        contact + (1.0 - contact) * (1.0 - (1.0 - share) * (1.0 - share))
    }
}

/// How far a smear has dissolved `since_ms` after its contact, 0 to 1.
fn dissolved_at(since_ms: f64) -> f32 {
    ((since_ms - SMEAR_FOLLOW_MS * 0.5) / SMEAR_DISSOLVE_MS).clamp(0.0, 1.0) as f32
}

/// A melee blow of `form` by an attacker whose chest is at `from`, its weapon hand at `at` as
/// it meets the chest `to`, `since_ms` after that contact (negative before it). A swing is a
/// short smear following its weapon round its arc over the contact, thin at its tail and bright
/// at its edge, gone a moment after; a stab a short streak arriving at the chest with a glint;
/// a claw three rakes across it. A miss (`hit` false) is a fainter whiff past its target; its
/// sparks are its impact's, which a miss has none of.
pub(crate) fn draw_blow(
    frame: &mut VfxFrame,
    [from, at, to]: [[f32; 3]; 3],
    form: Form,
    since_ms: f64,
    hit: Option<bool>,
    paint: &dyn Fn(Mask, f32) -> Paint,
) {
    let quads = &mut frame.quads;
    let missed = hit == Some(false);
    let shown = if missed { WHIFF_STRENGTH } else { 1.0 };
    let toward = level_direction(from, Some(to)).unwrap_or([0.0, 1.0]);
    let forward = [toward[0], 0.0, toward[1]];
    let level_side = [toward[1], 0.0, -toward[0]];
    let pivot = [from[0], from[1] + SHOULDER_M, from[2]];
    // The swing turns about the shoulder through the weapon hand at the contact (straight at
    // the target when the hand is not drawn), the blade's middle past it.
    let reach = horizontal(pivot, at);
    let contact_direction = if reach > 0.15 {
        unit([at[0] - pivot[0], at[1] - pivot[1], at[2] - pivot[2]]).unwrap_or(forward)
    } else {
        forward
    };
    let radius = reach.max(SWING_LEAST_REACH_M) + BLADE_M;
    let round = |direction: [f32; 3], sweep: [f32; 3], angle: f32| -> [f32; 3] {
        let (sin, cos) = angle.sin_cos();
        std::array::from_fn(|axis| {
            pivot[axis] + radius * (direction[axis] * cos + sweep[axis] * sin)
        })
    };
    match form {
        Form::Slash => {
            // From high on the weapon side, down and across through the contact.
            let (tilt_sin, tilt_cos) = SLASH_TILT_RAD.sin_cos();
            let tilted = [level_side[0] * tilt_cos, tilt_sin, level_side[2] * tilt_cos];
            let along = dot(tilted, contact_direction);
            let sweep = unit(std::array::from_fn(|axis| {
                tilted[axis] - contact_direction[axis] * along
            }))
            .unwrap_or([0.0, 1.0, 0.0]);
            let point = |share: f32| {
                round(
                    contact_direction,
                    sweep,
                    (SWING_CONTACT_SHARE - share) * SWING_ARC_RAD,
                )
            };
            streak(quads, &point, since_ms, SMEAR_HALF_WIDTH_M, shown, paint);
        }
        Form::Smash => {
            // Over the shoulder from behind, down onto the target in front.
            let point = |share: f32| round(forward, [0.0, 1.0, 0.0], 1.75 - share * 2.3);
            streak(quads, &point, since_ms, SMEAR_HALF_WIDTH_M, shown, paint);
        }
        Form::Thrust => {
            // A short streak driven in at the chest, its point stopping just short of it (or
            // sliding past it, aside, on a miss); never a beam across the gap to the attacker.
            let into = unit([to[0] - at[0], to[1] - at[1], to[2] - at[2]]).unwrap_or(forward);
            let aside = if missed { STAB_ASIDE_M } else { 0.0 };
            let point = std::array::from_fn(|axis| {
                to[axis] - into[axis] * STAB_SHORT_M + level_side[axis] * aside
            });
            let back = |metres: f32| -> [f32; 3] {
                std::array::from_fn(|axis| point[axis] - into[axis] * metres)
            };
            let driven = |since_ms: f64| -> f32 {
                let share = (1.0 + since_ms / STAB_LEAD_MS).clamp(0.0, 1.0) as f32;
                STAB_M * (1.0 - share) * (1.0 - share)
            };
            let head = driven(since_ms);
            let tail = if since_ms < -STAB_LEAD_MS {
                STAB_M
            } else {
                driven(since_ms - STAB_TAIL_MS).min(STAB_M)
            };
            if tail - head > 0.01 {
                let mut stroke = paint(Mask::Trail, 0.0);
                stroke.strength *= shown;
                beam(quads, back(tail), back(head), STAB_HALF_WIDTH_M, &stroke);
            }
            if !missed && (0.0..GLINT_MS).contains(&since_ms) {
                let fading = (since_ms / GLINT_MS) as f32;
                let mut glint = paint(Mask::Disc, fading);
                glint.strength *= 1.0 - fading;
                billboard(quads, point, GLINT_M * (1.0 + fading), &glint);
            }
        }
        Form::Claw => {
            // Three rakes torn down and across the target's chest.
            let down =
                unit([level_side[0] * 0.6, -0.8, level_side[2] * 0.6]).unwrap_or([0.0, -1.0, 0.0]);
            let across = unit(cross(down, forward)).unwrap_or(level_side);
            let aside = if missed { STAB_ASIDE_M } else { 0.0 };
            for rake in [-1.0, 0.0, 1.0] {
                let middle: [f32; 3] = std::array::from_fn(|axis| {
                    to[axis] - forward[axis] * STAB_SHORT_M
                        + across[axis] * (rake * CLAW_GAP_M + aside)
                });
                let point = |share: f32| -> [f32; 3] {
                    std::array::from_fn(|axis| {
                        middle[axis] + down[axis] * CLAW_M * (share - SWING_CONTACT_SHARE)
                    })
                };
                streak(quads, &point, since_ms, CLAW_HALF_WIDTH_M, shown, paint);
            }
        }
        Form::Bite => {
            let met = (1.0 + since_ms / SMEAR_LEAD_MS).clamp(0.0, 1.0) as f32;
            let mut jaws = paint(Mask::Jaws, met);
            jaws.strength *= shown * (1.0 - dissolved_at(since_ms));
            billboard(quads, to, 0.3, &jaws);
        }
        _ => {}
    }
}

/// A swept streak through `point` (0 to 1), from where it had swung to `SMEAR_TAIL_MS` before
/// `since_ms` to where it has swung to then, `half_width` at its head, dissolving after its
/// follow-through; nothing before its lead or once its tail has caught its head.
fn streak(
    quads: &mut Vec<VfxVertex>,
    point: &dyn Fn(f32) -> [f32; 3],
    since_ms: f64,
    half_width: f32,
    shown: f32,
    paint: &dyn Fn(Mask, f32) -> Paint,
) {
    let head = swung_at(since_ms);
    let tail = swung_at(since_ms - SMEAR_TAIL_MS);
    if since_ms <= -SMEAR_LEAD_MS || head - tail <= 0.01 {
        return;
    }
    let points: Vec<[f32; 3]> = (0..SMEAR_POINTS)
        .map(|index| {
            let share = index as f32 / (SMEAR_POINTS - 1) as f32;
            point(tail + (head - tail) * share)
        })
        .collect();
    let mut stroke = paint(Mask::Swing, dissolved_at(since_ms));
    stroke.strength *= shown;
    ribbon(quads, &points, half_width, &stroke);
}

/// A weapon's strike where it landed, `age_ms` into its impact (`impact`, not a flare): on a hit
/// a brief flash, its mark (a cut, a puncture, a shock) opening small and fast, warm sparks
/// flying out under gravity and, for a puncture or a shock, a puff of grit; on a miss only a
/// little dust where it struck the floor.
pub(crate) fn draw_strike(
    frame: &mut VfxFrame,
    (at, normal): ([f32; 3], Option<[f32; 3]>),
    missed: bool,
    impact: Impact,
    age_ms: f64,
    paint: &dyn Fn(Mask, f32) -> Paint,
    life: f32,
) {
    let quads = &mut frame.quads;
    if missed {
        upright(quads, at, 0.26, 0.34, &paint(Mask::Puff, life));
        let mut ripple = paint(Mask::Ring, life);
        ripple.strength *= 0.35;
        ring(
            quads,
            [at[0], at[1] + 0.02, at[2]],
            0.12 + 0.3 * life,
            &ripple,
        );
        return;
    }
    if age_ms < STRIKE_FLASH_MS {
        let fading = (age_ms / STRIKE_FLASH_MS) as f32;
        let mut flash = paint(Mask::Disc, fading);
        flash.strength *= 1.0 - fading;
        billboard(quads, at, STRIKE_FLASH_M * (0.6 + 0.4 * fading), &flash);
    }
    let (mark_m, sparks, puff_m) = match impact {
        Impact::Cut => (0.145, 16, 0.0),
        Impact::Puncture => (0.24, 5, 0.2),
        Impact::Shock | Impact::Flare => (0.36, 4, 0.32),
    };
    if let Some(mask) = impact_mask(impact) {
        let open = (life * 3.0).min(1.0);
        let mut mark = paint(mask, life);
        // Leave a short edge glint at first contact. Long screen-facing
        // crosses float off the body as the defender turns away.
        mark.strength *= if impact == Impact::Cut {
            0.66 * (1.0 - smoothstep(18., 78., age_ms as f32))
        } else {
            1.0 - smoothstep(0.3, 0.7, life)
        };
        billboard(quads, at, mark_m * (0.75 + 0.25 * open), &mark);
    }
    if puff_m > 0.0 {
        let bottom = [at[0], at[1] - puff_m * 0.6, at[2]];
        upright(
            quads,
            bottom,
            puff_m,
            puff_m * 1.4,
            &paint(Mask::Puff, life),
        );
    }
    if normal.is_some() && age_ms < 155. {
        let t = (age_ms / 155.) as f32;
        let mut light = paint(Mask::Contact, t);
        light.strength *= 1. - smoothstep(0.08, 1., t);
        billboard(quads, at, 0.245 + 0.075 * t, &light);
    }
    draw_sparks(quads, at, age_ms, sparks, normal, paint);
}

pub(crate) fn draw_sparks(
    quads: &mut Vec<VfxVertex>,
    at: [f32; 3],
    age_ms: f64,
    sparks: usize,
    normal: Option<[f32; 3]>,
    paint: &dyn Fn(Mask, f32) -> Paint,
) {
    let seconds = (age_ms / 1000.0) as f32;
    if seconds >= SPARK_S {
        return;
    }
    let seed = paint(Mask::Spark, 0.0).seed;
    let tangent = normal.map(|n| {
        let across = unit(cross(n, [0., 1., 0.])).unwrap_or([1., 0., 0.]);
        (n, across, cross(across, n))
    });
    for spark in 0..sparks {
        let turn = (seed * 7.13 + spark as f32 * 0.618).fract() * std::f32::consts::TAU;
        let rise = -0.25 + 1.1 * (seed * 3.7 + spark as f32 * 0.414).fract();
        let speed = SPARK_SPEED_MPS[0]
            + (SPARK_SPEED_MPS[1] - SPARK_SPEED_MPS[0])
                * (seed * 5.3 + spark as f32 * 0.29).fract();
        // A contact sprays along the tangent plane and back toward
        // the attacker. Never spend half the sparks inside the torso.
        let velocity = if let Some((n, across, up)) = tangent {
            let outward = 0.20 + 0.55 * (seed * 8.1 + spark as f32 * 0.497).fract();
            let spread = (1. - outward * outward).sqrt();
            let (s, c) = turn.sin_cos();
            std::array::from_fn(|i| speed * (n[i] * outward + (across[i] * c + up[i] * s) * spread))
        } else {
            [
                turn.sin() * rise.cos() * speed,
                rise.sin() * speed,
                turn.cos() * rise.cos() * speed,
            ]
        };
        let flown = |time: f32| -> [f32; 3] {
            [
                at[0] + velocity[0] * time,
                at[1] + velocity[1] * time - 0.5 * GRAVITY_MPS2 * time * time,
                at[2] + velocity[2] * time,
            ]
        };
        let mut glow = paint(Mask::Spark, seconds / SPARK_S);
        // Leave the contact point visible through the first few frames
        // of recoil. Stagger the tails so they break up as they cool.
        let heat = 1. - seconds / SPARK_S;
        let jitter = (seed * 2.9 + spark as f32 * 0.7548777).fract();
        glow.strength *= heat * (1.15 + 0.65 * jitter);
        // Even when the clock lands exactly on the strike the first
        // shutter interval must have a nonzero length.
        let time = if tangent.is_some() {
            seconds + 0.017 * heat
        } else {
            seconds
        };
        let tail = flown((time - SPARK_STREAK_S * (0.62 + jitter * 0.8)).max(0.0));
        let width = SPARK_HALF_WIDTH_M * (0.63 + heat * (0.65 + 0.62 * jitter));
        beam(quads, tail, flown(time), width, &glow);
    }
}
