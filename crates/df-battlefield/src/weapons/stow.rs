//! Back-sling placement, crown clearance, and final per-mode held/stowed frame resolution.

use df_rig::{
    Quat, SOCKET_COUNT, SocketFrame, Vec3, WeaponClass, WeaponMeta, WeaponSocket,
    solve_two_hand_chord,
};

use super::clearance::{
    TORSO_RADIUS_M, WielderBody, clear_of_body, settle_in_hand, weapon_body_gap, weapon_ends,
};
use super::grip::hands_share_grip;
use super::loadout::WeaponUseMode;

/// How far (metres) a stowed weapon may stand above its wielder's crown.
pub const STOW_ABOVE_CROWN_M: f32 = 0.15;
/// Extra distance out from the back of the second of two crossed back weapons.
pub const CROSSED_STOW_CLEARANCE_M: f32 = 0.05;
/// A back weapon leans at least this far off vertical, so it reads as slung, not a pole.
const STOW_LEAST_LEAN_DEG: f32 = 40.0;
/// ... and at most this far, so even a pike stays a diagonal, not a shelf.
const STOW_MOST_LEAN_DEG: f32 = 75.0;
/// A slung bow leans this far off the spine: along the back, not out past the shoulder.
pub const STOW_BOW_LEAN_DEG: f32 = 28.0;
/// How far (metres) a stowed weapon's lower end stays above the floor.
pub const STOW_ABOVE_FLOOR_M: f32 = 0.05;
/// The margin (mesh metres, times the drawn scale) a stowed weapon's ends keep inside its
/// window, for its mesh beyond them.
const STOW_MESH_MARGIN_M: f32 = 0.10;
/// Steps of a half turn in the plane of the back tried for a weapon slung on a stooped back
/// ([`back_stow_frame`]).
const STOW_LEAN_STEPS: usize = 48;
/// The most a turned sling may run fore and aft: its unit axis along the way the wielder faces.
const STOW_MOST_FORE_AFT: f32 = 0.5;
/// What a radian of turn costs against a sling's run fore and aft when no turn keeps within
/// `STOW_MOST_FORE_AFT` ([`back_stow_frame`] on a back stooped flat).
const STOW_TURN_COST: f32 = 0.05;
/// `WeaponSocket::BackDiagonal`'s canonical basis is `BackCenter`'s turned this far about the
/// back's outward axis (`df_rig::socket`); undoing it gives the upright back frame.
const BACK_DIAGONAL_TURN_DEG: f32 = 148.0;

/// The first slide out along the back tried for a slung weapon inside its wielder; doubled until
/// clear, scaling the search limit with the torso, then halving the interval.
const STOW_FIRST_SLIDE_M: f32 = 0.02;
const STOW_MOST_SLIDE_M: f32 = 0.64;
const STOW_SLIDE_HALVINGS: usize = 12;

/// The room a weapon slung on a figure's back has ([`back_stow_frame`]): up to over its crown
/// at `crown_y`, down to over the floor at `floor_y` (world metres), and the level unit
/// `forward` it faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlingRoom {
    pub crown_y: f32,
    pub floor_y: f32,
    pub forward: Vec3,
}

/// The height of a posed figure's crown: `crown_m` (its crown over its head joint standing
/// upright) along its neck as posed, from its upper `chest` up to its `head` joint; a stooped
/// or bowed head stands lower than its rest height.
#[must_use]
pub fn posed_crown_y(head: Vec3, chest: Vec3, crown_m: f32) -> f32 {
    let up = (head - chest).normalized().map_or(1.0, |up| up.y.max(0.0));
    head.y + crown_m * up
}

/// The middle and half length (mesh metres) of `meta`'s mesh along its long axis.
fn stow_span(meta: &WeaponMeta) -> (f32, f32) {
    let half = meta.length_m * 0.5;
    let middle = match (meta.class, meta.bowstring_top_m, meta.bowstring_bottom_m) {
        (WeaponClass::Bow, Some(top), Some(bottom)) => (top[1] + bottom[1]) * 0.5,
        (WeaponClass::Crossbow, _, _) => meta.tip_offset_m[2] - half,
        _ => meta.tip_offset_m[1] - half,
    };
    (middle, half)
}

/// Where a weapon slung on the back at `back` (the `socket` frame, `BackDiagonal` or
/// `BackCenter`) is drawn: centred on the socket, leaned across the back far enough that its
/// upper end stays within [`STOW_ABOVE_CROWN_M`] of `room.crown_y` (a bow leans only
/// [`STOW_BOW_LEAN_DEG`] and slides down instead) and its lower end
/// [`STOW_ABOVE_FLOOR_M`] above `room.floor_y` (a stooped back that stands it taller than that
/// turns it across the back, never fore and aft along `room.forward`, and slides it along until
/// it fits), blades hilt-up, heads and bows up, a crossbow's stock laid along the lean; the
/// `crossed` second weapon leans the other way,
/// [`CROSSED_STOW_CLEARANCE_M`] further out. A shield or book hangs flat and upright.
/// `meta.length_m` is the drawn length in mesh metres times `scale`.
#[must_use]
pub fn back_stow_frame(
    back: SocketFrame,
    socket: WeaponSocket,
    crossed: bool,
    meta: &WeaponMeta,
    scale: f32,
    room: &SlingRoom,
) -> SocketFrame {
    let SlingRoom {
        crown_y,
        floor_y,
        forward,
    } = *room;
    let out_axis = Vec3::new(0.0, 0.0, 1.0);
    let upright = if socket == WeaponSocket::BackDiagonal {
        (back.rotation * Quat::from_axis_angle(out_axis, -BACK_DIAGONAL_TURN_DEG.to_radians()))
            .normalized()
    } else {
        back.rotation
    };
    if meta.class == WeaponClass::Shield {
        return SocketFrame {
            origin: back.origin,
            rotation: upright,
        };
    }
    let (middle, half) = stow_span(meta);
    let half_m = half * scale;
    let room = crown_y + STOW_ABOVE_CROWN_M - back.origin.y;
    let least = STOW_LEAST_LEAN_DEG.to_radians();
    // A bow hangs close along the spine (slid down the back to clear the crown), never out to
    // the side like a rod.
    let lean = if meta.class == WeaponClass::Bow {
        STOW_BOW_LEAN_DEG.to_radians()
    } else if half_m > 1e-3 {
        (room / half_m)
            .clamp(-1.0, 1.0)
            .acos()
            .clamp(least, STOW_MOST_LEAN_DEG.to_radians())
    } else {
        least
    };
    let side = if crossed { -1.0 } else { 1.0 };
    // A deep forward bend flattens the back. Turn the sling across
    // the shoulder blades in that plane, preserving its attachment and
    // avoiding a long horizontal projection behind a crouching figure.
    let lean = if meta.class == WeaponClass::Bow {
        let bend = upright.rotate(out_axis).y.abs();
        let u = ((bend - 0.48) / 0.44).clamp(0., 1.);
        lean + 0.54 * u * u * (3. - 2. * u)
    } else {
        lean
    };
    let mut rotation = upright * Quat::from_axis_angle(out_axis, side * lean);
    if matches!(
        meta.class,
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger
    ) {
        rotation = rotation * Quat::from_axis_angle(out_axis, std::f32::consts::PI);
    }
    let long_axis = if meta.class == WeaponClass::Crossbow {
        rotation = rotation
            * Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), -std::f32::consts::FRAC_PI_2);
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::UP
    };
    let rotation = rotation.normalized();
    let clearance = if crossed {
        CROSSED_STOW_CLEARANCE_M
    } else {
        0.0
    };
    let out = upright.rotate(out_axis) * clearance;
    let placed = |rotation: Quat| {
        let origin = back.origin - rotation.rotate(long_axis) * (middle * scale) + out;
        let (bottom, top) = weapon_ends(meta)
            .into_iter()
            .map(|end| (origin + rotation.rotate(end) * scale).y)
            .fold((f32::MAX, f32::MIN), |(low, high), y| {
                (low.min(y), high.max(y))
            });
        (origin, bottom, top)
    };
    // Its ends stay a margin inside the window, for the mesh beyond them (a bow's limbs, an
    // axe's head).
    let margin = STOW_MESH_MARGIN_M * scale;
    let ceiling = crown_y + STOW_ABOVE_CROWN_M - margin;
    // A long back sling follows the shoulder during a lunge. Keep its
    // lower end clear of the shins even when the actor ducks.
    let clearance = if matches!(meta.class, WeaponClass::Polearm | WeaponClass::Thrown) {
        ((crown_y - floor_y) * 0.245).clamp(STOW_ABOVE_FLOOR_M, 0.52)
    } else {
        STOW_ABOVE_FLOOR_M
    };
    let floor = floor_y + clearance + margin;
    let fits = |rotation: Quat| {
        let (_, bottom, top) = placed(rotation);
        top - bottom <= ceiling - floor
    };
    // A stooped or turned back can stand a weapon taller than the figure: it then turns
    // further in the plane of the back (toward the line of the shoulders), the least that fits.
    let back_out = upright.rotate(out_axis);
    let leaned = |extra: f32| (Quat::from_axis_angle(back_out, extra) * rotation).normalized();
    // The least turn that fits and still lies across the back (never running fore and aft
    // along the way the wielder faces, through the body), else the one most across it.
    let rotation = if fits(rotation) {
        rotation
    } else {
        let step = std::f32::consts::PI / STOW_LEAN_STEPS as f32;
        let turns = (1..STOW_LEAN_STEPS)
            .flat_map(|turn| [side * turn as f32 * step, -side * turn as f32 * step])
            .map(|turn| (turn, leaned(turn)))
            .filter(|&(_, rotation)| fits(rotation));
        let fore_aft = |rotation: Quat| rotation.rotate(long_axis).dot(forward).abs();
        turns
            .clone()
            .find(|&(_, rotation)| fore_aft(rotation) <= STOW_MOST_FORE_AFT)
            .or_else(|| {
                // A back stooped flat leaves no such turn: the one most across it.
                turns.min_by(|(a_turn, a), (b_turn, b)| {
                    (fore_aft(*a) + STOW_TURN_COST * a_turn.abs())
                        .total_cmp(&(fore_aft(*b) + STOW_TURN_COST * b_turn.abs()))
                })
            })
            .map_or(rotation, |(_, rotation)| rotation)
    };
    // ... and slides down the back under the ceiling, or up it off the floor.
    let (origin, bottom, top) = placed(rotation);
    // Slide a spare bow down toward shoulder level where space permits.
    // Keep the original lean during running and preserve the toe clearance.
    let shift = if matches!(meta.class, WeaponClass::Bow | WeaponClass::Crossbow) {
        let drop = if meta.class == WeaponClass::Crossbow {
            0.35
        } else {
            0.16
        };
        (crown_y - drop - top).min(0.).max(floor - bottom)
    } else if top > ceiling {
        ceiling - top
    } else {
        (floor - bottom).max(0.0)
    };
    // Sliding straight down through a pitched torso cuts through the back.
    // Follow its tangent and ease off the cosmetic offset in a deep bend.
    let slide = if matches!(meta.class, WeaponClass::Crossbow | WeaponClass::Bow) && shift < 0. {
        let normal = upright.rotate(out_axis);
        let weight = if meta.class == WeaponClass::Bow {
            // Keep a short slide along the spine even in a lunge. The
            // vertical component vanishes naturally as the back flattens.
            ((0.98 - normal.y.abs()) / 0.18).clamp(0., 1.)
        } else {
            ((0.52 - normal.y.abs()) / 0.24).clamp(0., 1.)
        };
        let clearance = (ceiling - top).min(0.);
        let travel = ((shift - clearance) * weight).max(-0.30 * scale);
        Vec3::UP * clearance + (Vec3::UP - normal * normal.y) * travel
    } else {
        Vec3::UP * shift
    };
    SocketFrame {
        origin: origin + slide,
        rotation,
    }
}

/// Outward direction of the posed back after the in-plane sling turn.
/// The stock of a crossbow received a further quarter turn about X.
pub(crate) fn sling_normal(frame: SocketFrame, class: WeaponClass) -> Vec3 {
    let local = if class == WeaponClass::Crossbow {
        -Vec3::UP
    } else {
        Vec3::new(0., 0., 1.)
    };
    frame.rotation.rotate(local)
}

/// `frame` kept clear of its wielder's `body`: a weapon in one or both hands settled as drawn
/// with `scale` and `girth` ([`settle_in_hand`]); a bow swung about its grip
/// ([`clear_of_body`]); one slung on the back moved straight out behind the wielder the least it
/// takes (to within a millimetre, with a size-dependent search limit). A shield or a
/// weapon at the hip left on its socket.
#[must_use]
pub fn body_clear_frame(
    frame: SocketFrame,
    mode: WeaponUseMode,
    socket: WeaponSocket,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> SocketFrame {
    let capsules = &body.capsules;
    match mode {
        WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded => {
            settle_in_hand(frame, meta, scale, girth, body)
        }
        WeaponUseMode::Bow => clear_of_body(frame, meta, scale, capsules),
        WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack
            if matches!(
                socket,
                WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
            ) =>
        {
            // Push away from the posed back. Moving opposite the actor's
            // heading drags the sling toward the hips during a deep bow.
            let back = sling_normal(frame, meta.class);
            let gap_at = |out: f32| {
                let moved = SocketFrame {
                    origin: frame.origin + back * out,
                    rotation: frame.rotation,
                };
                capsules
                    .iter()
                    .map(|capsule| weapon_body_gap(moved, meta, scale, capsule))
                    .fold(f32::MAX, f32::min)
            };
            if gap_at(0.0) >= 0.0 {
                return frame;
            }
            // The least slide that clears: bracketed by doubling, then halved down.
            // The back and the prop scale with the rig. The old fixed
            // bracket could end inside a large torso during a deep turn.
            let limit = STOW_MOST_SLIDE_M * (capsules[1].radius / TORSO_RADIUS_M).max(1.);
            let (mut inside, mut clear) = (0.0, STOW_FIRST_SLIDE_M);
            while clear < limit && gap_at(clear) < 0.0 {
                (inside, clear) = (clear, (clear * 2.0).min(limit));
            }
            for _ in 0..STOW_SLIDE_HALVINGS {
                let middle = (inside + clear) * 0.5;
                if gap_at(middle) < 0.0 {
                    inside = middle;
                } else {
                    clear = middle;
                }
            }
            SocketFrame {
                origin: frame.origin + back * clear,
                rotation: frame.rotation,
            }
        }
        WeaponUseMode::Shield | WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack => frame,
    }
}

/// Where a weapon placed in `mode` on `socket` is drawn, from this frame's `sockets`, for every
/// mode but [`WeaponUseMode::Bow`] (aimed by `df_rig::solve_bow_aim`): two-handed on the chord
/// between the palms when they share its grip ([`hands_share_grip`]), else canted in the right
/// hand; one-handed canted in its hand; slung on the back by [`back_stow_frame`] between
/// the floor and crown of `room`; a shield or hip weapon on its socket. `None` without the socket.
#[must_use]
pub fn held_weapon_frame(
    mode: WeaponUseMode,
    socket: WeaponSocket,
    sockets: &[Option<SocketFrame>; SOCKET_COUNT],
    meta: &WeaponMeta,
    scale: f32,
    room: &SlingRoom,
) -> Option<SocketFrame> {
    let base = sockets[socket.index()]?;
    Some(match mode {
        WeaponUseMode::TwoHanded => {
            let right = sockets[WeaponSocket::RightHand.index()].unwrap_or(base);
            match (
                sockets[WeaponSocket::LeftHand.index()],
                meta.secondary_grip_m,
            ) {
                (Some(left), Some(secondary))
                    if hands_share_grip(right.origin, left.origin, secondary, scale) =>
                {
                    solve_two_hand_chord(right, left, secondary)
                }
                _ => right.with_grip_cant(meta.grip_cant_deg),
            }
        }
        WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack
            if matches!(
                socket,
                WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
            ) =>
        {
            back_stow_frame(
                base,
                socket,
                mode == WeaponUseMode::StowedCrossedBack,
                meta,
                scale,
                room,
            )
        }
        WeaponUseMode::OneHanded | WeaponUseMode::Bow => base.with_grip_cant(meta.grip_cant_deg),
        WeaponUseMode::Shield | WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack => base,
    })
}
