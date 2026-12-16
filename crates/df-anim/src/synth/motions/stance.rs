//! Shared posture builders, limb helpers, weapon guard stances, keyframe helpers, and PRNG
//! jitter used across all synthesized motions.
use std::f32::consts::TAU;

use df_rig::WeaponClass;

use crate::retime::WeightClass;
use crate::synth::Posture;
use crate::synth::params::{
    Arm, FOOT_FLATTEN, HEAD_PITCH, HEAD_YAW, HIPS_FORWARD, HIPS_PITCH, HIPS_SIDE, HIPS_YAW, Leg,
    Params, SIDES, SPINE_PITCH, SPINE_YAW, Side,
};

pub(super) const L: Side = Side::Left;
pub(super) const R: Side = Side::Right;

/// How far apart the wrists hold a weapon with no grip spacing of its own gripped in both
/// hands, in hip heights.
const DEFAULT_GRIP_SPACING: f32 = 0.19;
/// The hip height a weapon's grip spacing in metres is turned into hip heights by.
const GRIP_HIP_HEIGHT_M: f32 = 0.95;
/// How far a guard tips its weapon hand toward the little finger, in degrees: the blade or
/// haft points forward and up at the foe rather than straight up.
const GUARD_DEVIATE_DEG: f32 = 30.0;
/// How fast a prone crawl covers ground, in hip heights a second.
pub(super) const PRONE_CRAWL_HIP_HEIGHTS_PER_S: f32 = 0.3;
/// How high the hips' joint lies over the ground in a body lying flat, in hip heights.
pub(super) const LYING_HIPS_HEIGHT: f32 = 0.13;
/// How far around a moment a two-handed grip's off arm is steadied, in seconds.
pub(super) const GRIP_STEADY_S: f32 = 0.09;
/// A leg's length, in hip heights.
const LEG_HIP_HEIGHTS: f32 = 0.85;

/// Keyed one-shot action description: `(keyframes, impact_share, duration_s_at_medium_weight)`.
pub(super) type Keys = (Vec<(f32, Params)>, f32, f32);

/// A small deterministic generator (SplitMix64) for per-seed variation.
pub(super) struct Jitter(u64);

impl Jitter {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A factor within `1 +- spread`.
    pub(super) fn around_one(&mut self, spread: f32) -> f32 {
        1.0 + spread * (2.0 * self.next_unit() - 1.0)
    }

    /// A phase offset in radians.
    pub(super) fn phase(&mut self) -> f32 {
        TAU * self.next_unit()
    }
}

/// Arms hanging relaxed at the sides, feet level: the neutral pose postures and looks are
/// measured from.
pub(super) fn relaxed() -> Params {
    let mut params = Params::default();
    for side in SIDES {
        params.set_arm(side, Arm::Down, 76.0);
        params.set_arm(side, Arm::Forward, 4.0);
        params.set_arm(side, Arm::Elbow, 12.0);
        params.set_leg(side, Leg::Abduct, 4.0);
    }
    set_both_legs(&mut params, 2.0, 4.0);
    params
}

pub(super) fn two_handed(weapon: WeaponClass) -> bool {
    matches!(
        weapon,
        WeaponClass::TwoHandedBlade
            | WeaponClass::TwoHandedHafted
            | WeaponClass::Polearm
            | WeaponClass::Staff
            | WeaponClass::Crossbow
    )
}

/// Sets `side`'s arm: lowered, forward, across, elbow. An off (left) arm set so lets go of a
/// two-handed grip.
pub(super) fn arm(
    params: &mut Params,
    side: Side,
    down: f32,
    forward: f32,
    across: f32,
    elbow: f32,
) {
    if side == L {
        params.release_grip();
    }
    params.set_arm(side, Arm::Down, down);
    params.set_arm(side, Arm::Forward, forward);
    params.set_arm(side, Arm::Across, across);
    params.set_arm(side, Arm::Elbow, elbow);
}

/// Sets both arms symmetrically (releasing any two-handed grip).
pub(super) fn both_arms(params: &mut Params, down: f32, forward: f32, across: f32, elbow: f32) {
    for side in SIDES {
        arm(params, side, down, forward, across, elbow);
    }
}

/// Sets thigh and knee angles on both legs.
pub(super) fn set_both_legs(params: &mut Params, thigh: f32, knee: f32) {
    for side in SIDES {
        params.set_leg(side, Leg::Thigh, thigh);
        params.set_leg(side, Leg::Knee, knee);
    }
}

/// Adds thigh and knee deltas to both legs.
pub(super) fn add_both_legs(params: &mut Params, thigh: f32, knee: f32) {
    for side in SIDES {
        params.add_leg(side, Leg::Thigh, thigh);
        params.add_leg(side, Leg::Knee, knee);
    }
}

/// Brings the off (left) hand onto a two-handed grip below the main hand.
pub(super) fn couple_off_hand(params: &mut Params) {
    if params.grip_spacing() <= 0.0 {
        params.set_grip_spacing(DEFAULT_GRIP_SPACING);
    }
    params.hold_grip();
    for field in [
        Arm::Down,
        Arm::Forward,
        Arm::Twist,
        Arm::Wrist,
        Arm::Deviate,
    ] {
        params.set_arm(L, field, params.arm_value(R, field));
    }
    params.set_arm(L, Arm::Across, 24.0 - params.arm_value(R, Arm::Across));
    params.set_arm(L, Arm::Elbow, params.arm_value(R, Arm::Elbow) + 8.0);
}

/// The weapon-aware ready stance every action starts and ends in: broad shoulders, chest up,
/// knees soft, lead foot forward.
pub(super) fn guard(weapon: WeaponClass, weight: WeightClass) -> Params {
    let mut params = Params::default();
    let width = if weight == WeightClass::Heavy {
        9.0
    } else {
        7.0
    };
    params.set_leg(L, Leg::Thigh, 12.0);
    params.set_leg(L, Leg::Knee, 18.0);
    params.set_leg(R, Leg::Thigh, 0.0);
    params.set_leg(R, Leg::Knee, 12.0);
    for side in SIDES {
        params.set_leg(side, Leg::Abduct, width);
    }
    params.set(SPINE_PITCH, 3.0);
    params.set(HEAD_PITCH, -3.0);
    params.set(HIPS_YAW, 10.0);
    params.set(SPINE_YAW, -6.0);
    params.set(HEAD_YAW, -4.0);
    both_arms(&mut params, 75.0, 8.0, 0.0, 18.0);
    params.set_grip_cant(weapon.grip_cant_deg());
    match weapon {
        WeaponClass::OneHandedBlade
        | WeaponClass::OneHandedHafted
        | WeaponClass::Dagger
        | WeaponClass::Thrown => {
            arm(&mut params, R, 70.0, 30.0, 10.0, 62.0);
            arm(&mut params, L, 72.0, 20.0, 10.0, 45.0);
            params.set_arm(R, Arm::Wrist, 10.0);
            params.set_arm(R, Arm::Deviate, GUARD_DEVIATE_DEG);
        }
        WeaponClass::Shield => {
            arm(&mut params, L, 65.0, 45.0, 25.0, 95.0);
            arm(&mut params, R, 70.0, 25.0, 5.0, 60.0);
        }
        WeaponClass::Bow => {
            arm(&mut params, L, 70.0, 20.0, 5.0, 15.0);
            arm(&mut params, R, 74.0, 12.0, 0.0, 35.0);
        }
        WeaponClass::Wand => {
            arm(&mut params, R, 68.0, 30.0, 10.0, 60.0);
            arm(&mut params, L, 76.0, 10.0, 0.0, 25.0);
        }
        WeaponClass::TwoHandedBlade
        | WeaponClass::TwoHandedHafted
        | WeaponClass::Polearm
        | WeaponClass::Staff => {
            arm(&mut params, R, 62.0, 34.0, 16.0, 66.0);
            params.set_arm(R, Arm::Deviate, GUARD_DEVIATE_DEG);
            if let Some(spacing_m) = weapon.default_secondary_grip_m() {
                params.set_grip_spacing(spacing_m.abs() / GRIP_HIP_HEIGHT_M);
            }
            couple_off_hand(&mut params);
        }
        WeaponClass::Crossbow => {
            arm(&mut params, R, 66.0, 42.0, 20.0, 92.0);
            couple_off_hand(&mut params);
        }
    }
    params
}

/// The change a posture makes to a standing body.
pub(super) fn posture_delta(posture: Posture) -> Params {
    let mut delta = Params::zero();
    match posture {
        Posture::Standing => {}
        Posture::Crouched => {
            set_both_legs(&mut delta, 50.0, 90.0);
            delta.set(SPINE_PITCH, 14.0);
            delta.set(HEAD_PITCH, -10.0);
        }
        Posture::Sneaking => {
            set_both_legs(&mut delta, 32.0, 55.0);
            for side in SIDES {
                delta.set_arm(side, Arm::Forward, 10.0);
            }
            delta.set(SPINE_PITCH, 22.0);
            delta.set(HEAD_PITCH, -18.0);
        }
        Posture::Prone => {
            delta.set(HIPS_PITCH, 88.0);
            delta.set(FOOT_FLATTEN, -1.0);
            delta.set(HEAD_PITCH, -50.0);
            delta.set(HIPS_FORWARD, 0.2);
            for side in SIDES {
                delta.set_arm(side, Arm::Forward, 140.0);
                delta.set_arm(side, Arm::Elbow, 20.0);
                delta.set_leg(side, Leg::Foot, 30.0);
            }
        }
    }
    delta
}

/// A body lying flat on its back: head toward the figure's rear, legs toward its front, arms
/// a little out from its sides.
pub(super) fn supine() -> Params {
    let mut params = relaxed();
    params.set(HIPS_PITCH, -88.0);
    params.set(HIPS_FORWARD, -0.5);
    params.set(FOOT_FLATTEN, 0.0);
    set_both_legs(&mut params, 4.0, 12.0);
    both_arms(&mut params, 55.0, 0.0, 0.0, 15.0);
    for side in SIDES {
        params.set_leg(side, Leg::Abduct, 8.0);
        params.set_leg(side, Leg::Foot, 20.0);
    }
    params.set_hips_height(LYING_HIPS_HEIGHT);
    params
}

/// The kneel, the forward fall and the prone rest of a collapse.
pub(super) fn collapse_keys(guard: &Params) -> (Params, Params, Params) {
    let mut kneel = *guard;
    kneel.set(SPINE_PITCH, 22.0);
    kneel.set(HEAD_PITCH, 20.0);
    kneel.set(HIPS_YAW, 0.0);
    kneel.set(SPINE_YAW, 0.0);
    kneel.set(FOOT_FLATTEN, 0.6);
    set_both_legs(&mut kneel, 10.0, 110.0);
    both_arms(&mut kneel, 80.0, 10.0, 0.0, 20.0);
    let mut fall = kneel;
    fall.set(HIPS_PITCH, 50.0);
    fall.set(HIPS_FORWARD, 0.2);
    fall.set(SPINE_PITCH, 10.0);
    fall.set(FOOT_FLATTEN, 0.3);
    set_both_legs(&mut fall, 30.0, 70.0);
    both_arms(&mut fall, 85.0, 100.0, 10.0, 30.0);
    let mut prone = relaxed().plus(&posture_delta(Posture::Prone));
    prone.set(HIPS_FORWARD, 0.45);
    for side in SIDES {
        prone.set_leg(side, Leg::Knee, 10.0);
    }
    (kneel, fall, prone)
}

/// Lifts `side`'s foot clear of the ground, as it is mid-step: a moved foot must leave the
/// ground on its way, or it reads as planted and drags.
pub(super) fn lift_foot(params: &mut Params, side: Side) {
    params.add_leg(side, Leg::Thigh, 30.0);
    params.add_leg(side, Leg::Knee, 62.0);
}

/// Shifts the hips by `side_hh` to the figure's left and `forward_hh` to its front (hip
/// heights) over `planted`'s foot, which stays where it is: that leg leans the other way.
pub(super) fn shift_over(params: &mut Params, planted: Side, side_hh: f32, forward_hh: f32) {
    params.add(HIPS_SIDE, side_hh);
    params.add(HIPS_FORWARD, forward_hh);
    let outward = if planted == L { -side_hh } else { side_hh };
    params.add_leg(
        planted,
        Leg::Abduct,
        (outward / LEG_HIP_HEIGHTS).asin().to_degrees(),
    );
    params.add_leg(
        planted,
        Leg::Thigh,
        -(forward_hh / LEG_HIP_HEIGHTS).asin().to_degrees(),
    );
}

/// A step onto the lead (left) foot: `depth` from 0 (none) to 1 (a full lunge).
pub(super) fn lead_step(params: &mut Params, depth: f32) {
    params.add_leg(L, Leg::Thigh, 28.0 * depth);
    params.add_leg(L, Leg::Knee, 40.0 * depth);
    params.add_leg(R, Leg::Thigh, -14.0 * depth);
    params.add_leg(R, Leg::Knee, -6.0 * depth);
    params.add(HIPS_FORWARD, 0.12 * depth);
}

/// Turns the weapon hand of each of `keys` palm up: a blade it holds lies flat, out to the
/// hand's side, and sweeps level as the arm crosses the body.
pub(super) fn lay_flat<const N: usize>(keys: [&mut Params; N]) {
    for params in keys {
        params.set_arm(R, Arm::Turn, 90.0);
    }
}

/// Keys for guard, wind-up, impact, follow-through and back to guard, the impact at 0.56.
pub(super) fn strike_keys(
    guard: &Params,
    wind: Params,
    impact: Params,
    follow: Params,
) -> Vec<(f32, Params)> {
    vec![
        (0.0, *guard),
        (0.38, wind),
        (0.56, impact),
        (0.72, follow),
        (1.0, *guard),
    ]
}

/// Normalises a horizontal push direction, falling back to backward `(0, -1)`.
pub(super) fn unit_dir_xz(dir_xz: [f32; 2]) -> (f32, f32) {
    let [x, z] = dir_xz;
    let length = x.hypot(z);
    if length > 1e-6 {
        (x / length, z / length)
    } else {
        (0.0, -1.0)
    }
}
