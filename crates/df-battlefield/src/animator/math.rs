//! Shared animation math, easing curves, bone-group tables, and quaternion helpers.

use std::f32::consts::{PI, TAU};

use df_rig::{Quat, StandardBone, StandardPose, Vec3};

/// Cardinal rig-space axes (`+X` left, `+Y` up, `+Z` forward).
pub(crate) const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
pub(crate) const Y: Vec3 = Vec3::UP;
pub(crate) const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// The span the idle phase of [`idle_phase_ms`] is spread over: longer than every idle loop.
pub(crate) const IDLE_PHASE_SPAN_MS: u64 = 4000;

/// Left and right `(thigh, shin, foot)` chains.
pub(crate) const LEGS: [(StandardBone, StandardBone, StandardBone); 2] = [
    (
        StandardBone::LeftUpperLeg,
        StandardBone::LeftLowerLeg,
        StandardBone::LeftFoot,
    ),
    (
        StandardBone::RightUpperLeg,
        StandardBone::RightLowerLeg,
        StandardBone::RightFoot,
    ),
];

/// All shoulder-to-hand bones across both arms.
pub(crate) const ARM_BONES: [StandardBone; 8] = [
    StandardBone::LeftShoulder,
    StandardBone::LeftUpperArm,
    StandardBone::LeftLowerArm,
    StandardBone::LeftHand,
    StandardBone::RightShoulder,
    StandardBone::RightUpperArm,
    StandardBone::RightLowerArm,
    StandardBone::RightHand,
];

/// Upper-body bones above `Spine` blended during locomotion layering.
pub(crate) const UPPER_BODY_BONES: [StandardBone; 12] = [
    StandardBone::Chest,
    StandardBone::UpperChest,
    StandardBone::Neck,
    StandardBone::Head,
    StandardBone::LeftShoulder,
    StandardBone::LeftUpperArm,
    StandardBone::LeftLowerArm,
    StandardBone::LeftHand,
    StandardBone::RightShoulder,
    StandardBone::RightUpperArm,
    StandardBone::RightLowerArm,
    StandardBone::RightHand,
];

pub(crate) fn about(axis: Vec3, radians: f32) -> Quat {
    Quat::from_axis_angle(axis, radians)
}

/// Cubic Hermite smoothstep clamped to `[0, 1]`.
pub(crate) fn ease(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// Smoothstep pulse rising over `[rise_start, rise_start + rise_len]` and falling over
/// `[fall_start, fall_start + fall_len]`.
pub(crate) fn ease_window(
    t: f32,
    rise_start: f32,
    rise_len: f32,
    fall_start: f32,
    fall_len: f32,
) -> f32 {
    ease((t - rise_start) / rise_len) * (1.0 - ease((t - fall_start) / fall_len))
}

/// Exponentially damps `current` toward `target` at decay rate `rate` (1/s) over `dt` seconds.
pub(crate) fn exp_approach(current: f32, target: f32, rate: f32, dt: f32) -> f32 {
    current + (target - current) * (1.0 - (-rate * dt).exp())
}

/// Advances a `[0, 1]` blend weight linearly toward `1` when `active`, or `0` otherwise.
pub(crate) fn step_unit(current: f32, active: bool, step: f32) -> f32 {
    if active {
        (current + step).min(1.0)
    } else {
        (current - step).max(0.0)
    }
}

/// `from` turned toward `to` by at most `most` radians, the short way round.
pub fn turn_toward(from: f32, to: f32, most: f32) -> f32 {
    let difference = (to - from + PI).rem_euclid(TAU) - PI;
    from + difference.clamp(-most, most)
}

/// How `bone` is turned in the body: its parents' turns and its own, from the hips down.
pub(crate) fn body_turn(pose: &StandardPose, bone: StandardBone) -> Quat {
    let own = pose.rotation(bone);
    bone.parent()
        .map_or(own, |parent| body_turn(pose, parent) * own)
}

/// Applies `delta` (expressed in `frame`'s parent space) to `joint` in place.
pub(crate) fn rotate_in_frame(
    pose: &mut StandardPose,
    joint: StandardBone,
    frame: Quat,
    delta: Quat,
) {
    pose.set_rotation(
        joint,
        (frame.inverse() * delta * frame * pose.rotation(joint)).normalized(),
    );
}

/// Slerps each bone in `bones` on `pose` toward `target` by `weight`.
pub(crate) fn slerp_bones(
    pose: &mut StandardPose,
    target: &StandardPose,
    bones: &[StandardBone],
    weight: f32,
) {
    for &bone in bones {
        pose.set_rotation(
            bone,
            pose.rotation(bone).slerp(target.rotation(bone), weight),
        );
    }
}

/// A deterministic idle phase for the figure `id`, in milliseconds (0 to 4 s): added to an idle
/// figure's breath clock so two figures on the same idle clip do not breathe in lockstep.
#[must_use]
pub fn idle_phase_ms(id: &str) -> f64 {
    // FNV-1a: stable across runs, platforms and builds (no random seed).
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    (hash % IDLE_PHASE_SPAN_MS) as f64
}
