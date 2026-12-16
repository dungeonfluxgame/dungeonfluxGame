//! Uniform buffer and vertex byte packing for `dice.wgsl`.

use std::collections::BTreeMap;

use countersplat_render::camera::{mul, quat_to_mat4, translate};
use df_battle_dice::playback::pose_at;

use crate::dice_mesh::DiceVertex;
use crate::dice_moment::Playing;
use crate::dice_roll::{NaturalRoll, RollKind};
use crate::wire::{GridView, Side};

use super::camera::TrayCamera;
use super::{BattleThrow, RollFrame};

/// The shader's globals: a matrix and four vectors.
pub(super) const GLOBALS_BYTES: u64 = 128;
/// One die's uniform: two matrices and three vectors; the shader holds this many.
pub(super) const DIE_FLOATS: usize = 44;
pub(super) const MOST_DICE: usize = 12;

/// The veil's darkness over the battle while the tray is up (kept subtle so the 3D scene stays
/// legible at >= 75% luminance outside the tray).
const VEIL_DARKNESS: f32 = 0.22;
/// A thrown die fades in over this long; a set-aside die fades out over this long after the
/// reveal, to this presence; a kept die's glow rises over this long.
const APPEAR_MS: f32 = 90.0;
const SET_ASIDE_MS: f32 = 420.0;
const SET_ASIDE_PRESENCE: f32 = 0.28;
const GLOW_MS: f32 = 120.0;

/// A hero's die: ivory with navy numbers; a foe's: obsidian with brass numbers.
const HERO_BODY: [f32; 3] = [0.84, 0.79, 0.68];
const HERO_INK: [f32; 3] = [0.06, 0.1, 0.28];
const FOE_BODY: [f32; 3] = [0.06, 0.06, 0.08];
const FOE_INK: [f32; 3] = [0.86, 0.64, 0.32];

pub(super) fn globals_bytes(
    camera: &TrayCamera,
    playing: &Playing,
    now_ms: f64,
    shot: Option<&BattleThrow<'_>>,
) -> [u8; GLOBALS_BYTES as usize] {
    let elapsed_ms = playing.elapsed_ms(now_ms);
    let times = &playing.times;
    let arrived = (elapsed_ms / times.throw_ms.max(1.0)).clamp(0.0, 1.0);
    let gone =
        ((elapsed_ms - times.leave_ms) / (times.end_ms - times.leave_ms).max(1.0)).clamp(0.0, 1.0);
    let darkness = VEIL_DARKNESS * arrived * (1.0 - gone);
    let flash = 1.0 - ((elapsed_ms - times.reveal_ms) / 300.0).clamp(0.0, 1.0);
    let flash = if elapsed_ms >= times.reveal_ms {
        flash
    } else {
        0.0
    };
    let seconds = ((now_ms / 1000.0) % 3600.0) as f32;
    let sun = shot.map_or([-0.45, 0.85, 0.35], |s| s.sun);
    let tail = [
        camera.eye[0],
        camera.eye[1],
        camera.eye[2],
        seconds,
        darkness,
        times.breath_share(elapsed_ms) * (1.0 - gone),
        flash,
        0.0,
        sun[0],
        sun[1],
        sun[2],
        if shot.is_some() { 1. } else { 0. },
        shot.map_or(0., |s| s.camera.width as f32),
        shot.map_or(0., |s| s.camera.height as f32),
        0.,
        0.,
    ];
    let mut bytes = [0_u8; GLOBALS_BYTES as usize];
    for (index, value) in camera.view_projection.iter().chain(&tail).enumerate() {
        let at = index * 4;
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Each thrown die's place, turn and look at `now_ms`, by track.
pub(super) fn dice_bytes(
    playing: &Playing,
    sides: &BTreeMap<String, Side>,
    now_ms: f64,
    camera: &TrayCamera,
    mut field: Option<&mut RollFrame>,
    grid: Option<&GridView>,
) -> [u8; DIE_FLOATS * 4 * MOST_DICE] {
    let roll = &playing.roll;
    let times = &playing.times;
    let elapsed_ms = playing.elapsed_ms(now_ms);
    let track_ms = times.track_ms(elapsed_ms);
    let since = |from_ms: f32, over_ms: f32| ((elapsed_ms - from_ms) / over_ms).clamp(0.0, 1.0);
    let mut bytes = [0_u8; DIE_FLOATS * 4 * MOST_DICE];
    let Some(throw) = &roll.throw else {
        return bytes;
    };
    for die in &roll.dice {
        let roller = die.roller.as_ref().or(roll.roller.as_ref());
        let foe = roller.and_then(|id| sides.get(id)) == Some(&Side::Enemies);
        let (body, ink) = if foe {
            (FOE_BODY, FOE_INK)
        } else {
            (HERO_BODY, HERO_INK)
        };
        let leaving = if field.is_some() {
            let leaving = since(times.leave_ms, times.end_ms - times.leave_ms);
            if roll.health.as_ref().is_some_and(|bar| bar.after == 0) {
                leaving.max(since(times.reveal_ms + 455., 170.))
            } else {
                leaving
            }
        } else {
            0.
        };
        // An immediate damage roll can finish in five TV frames.
        // Show its first physics sample at full opacity on the handoff.
        let arrival =
            if field.is_some() && roll.kind == RollKind::Damage && elapsed_ms >= times.throw_ms {
                1.
            } else {
                since(times.throw_ms, APPEAR_MS)
            };
        let shown = arrival * (1. - leaving);
        let revealed = since(times.reveal_ms, SET_ASIDE_MS);
        let presence = if die.kept {
            shown
        } else {
            shown * (1.0 - revealed * (1.0 - SET_ASIDE_PRESENCE))
        };
        // The in-world result and the damage tag share one reveal frame.
        // A tetrahedron is read at a corner and has no upward numeral.
        let lit = if !die.kept {
            0.
        } else if field.is_some() && elapsed_ms >= times.reveal_ms {
            if die.sides == 4 { 0.16 } else { 1. }
        } else {
            since(times.reveal_ms, GLOW_MS)
        };
        let natural = roll.natural.filter(|_| die.kept && die.sides == 20);
        let gold = if natural == Some(NaturalRoll::Twenty) {
            lit
        } else {
            0.0
        };
        let cracks = if natural == Some(NaturalRoll::One) {
            lit
        } else {
            0.0
        };
        let glow = lit
            * if natural == Some(NaturalRoll::One) {
                0.0
            } else {
                0.45
            };
        for track_index in die
            .tracks
            .iter()
            .copied()
            .filter(|index| *index < MOST_DICE)
        {
            let Some(pose) = throw
                .dice
                .get(track_index)
                .and_then(|track| pose_at(track, track_ms))
            else {
                continue;
            };
            let rotation = quat_to_mat4(pose.rotation);
            let (model, previous, floor, scale) = if let Some(state) = field.as_deref_mut() {
                let landing = state.landing;
                let centre = landing.world(pose.position_m, grid);
                let model = mul(&translate(centre), &mul(&landing.rotation(), &rotation));
                let clip = mul(&camera.view_projection, &model);
                let last = std::mem::replace(&mut state.previous[track_index], clip);
                let previous = if (0.0..=120.).contains(&(now_ms - state.at_ms)) {
                    last
                } else {
                    clip
                };
                (
                    model,
                    previous,
                    centre[1] - pose.position_m[1] * landing.scale,
                    landing.scale,
                )
            } else {
                let model = mul(&translate(pose.position_m), &rotation);
                (model, mul(&camera.view_projection, &model), 0., 1.)
            };
            let base = track_index * DIE_FLOATS * 4;
            let extras = [
                body[0], body[1], body[2], presence, ink[0], ink[1], ink[2], glow, gold, cracks,
                floor, scale,
            ];
            for (index, value) in model.iter().chain(&extras).chain(&previous).enumerate() {
                let at = base + index * 4;
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    if let Some(state) = field {
        state.at_ms = now_ms;
    }
    bytes
}

fn float_bytes(floats: &[f32]) -> Vec<u8> {
    floats
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

pub(super) fn vertex_bytes(vertices: &[DiceVertex]) -> Vec<u8> {
    float_bytes(&vertices.concat())
}
