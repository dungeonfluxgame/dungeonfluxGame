//! Two-handed weapon coupling, zero-iteration analytic 2-bone arm and leg IK, the humanoid joint
//! guard, and bow aiming solver (`planning/battle-weapon-rigging-architecture.md`, Section 4).
//! Pure Rust, deterministic, and allocation-free on standard humanoid skeletons.

use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::pose::StandardPose;
use crate::profile::RigProfile;
use crate::rig::Rig;
use crate::skeleton::StandardBone;
use crate::socket::{SocketFrame, WeaponSocket};

/// Stack capacity for dirty-flag propagation across arm descendants without heap allocation.
const STACK_NODES: usize = 128;
/// Minimum palm separation (metres) below which two-handed chord falls back to `RightHand`.
const CHORD_FALLBACK_START_M: f32 = 0.04;
/// Width of the smooth blend ramp above [`CHORD_FALLBACK_START_M`] (metres).
const CHORD_FALLBACK_SPAN_M: f32 = 0.04;
/// Minimum bowstring draw distance behind the riser at 1.0 weapon scale (metres).
const BOW_MIN_DRAW_M: f32 = 0.18;
/// Maximum bowstring draw distance behind the riser at 1.0 weapon scale (metres).
const BOW_MAX_DRAW_M: f32 = 0.78;
/// Maximum lateral nock tracking offset along bow local `X_w` at 1.0 scale (metres).
const BOW_MAX_LATERAL_X_M: f32 = 0.05;
/// Maximum vertical nock tracking offset along bow local `Y_w` at 1.0 scale (metres).
const BOW_MAX_LATERAL_Y_M: f32 = 0.05;
/// Maximum lateral nock skew as a fraction of current `draw_length_m` so short draws stay aimed.
const BOW_MAX_LATERAL_DRAW_SHARE: f32 = 0.12;

/// Most a knee folds, in degrees: a sprinting stride's swing shin (the shipped `run` clip peaks at
/// 150).
pub const KNEE_MAX_FLEXION_DEG: f32 = 150.0;
/// Most an elbow folds, in degrees.
pub const ELBOW_MAX_FLEXION_DEG: f32 = 150.0;
/// Most a collarbone turns from its own bind (degrees): up or down (a shrug), forward or back
/// (protraction), and about itself. A clip's or blend's shoulder beyond these crushes the
/// shoulders forward or up into the ears (a hunch).
pub const CLAVICLE_MAX_ELEVATION_DEG: f32 = 12.0;
pub const CLAVICLE_MAX_PROTRACTION_DEG: f32 = 14.0;
pub const CLAVICLE_MAX_ROLL_DEG: f32 = 8.0;

/// The standard skeleton's hinge joints: the bone, its hinge axis in its parent's standard frame
/// turned so a positive turn about it is the joint's natural fold, and the most it folds. A knee
/// (leg down `-Y`) folds its shin back about `+X`, so the knee points forward (`+Z`); the left
/// forearm (arm out `+X`) folds forward about `-Y`, the right one (out `-X`) about `+Y`.
pub(crate) const HUMAN_HINGES: [(StandardBone, Vec3, f32); 4] = [
    (
        StandardBone::LeftLowerLeg,
        Vec3::new(1.0, 0.0, 0.0),
        KNEE_MAX_FLEXION_DEG,
    ),
    (
        StandardBone::RightLowerLeg,
        Vec3::new(1.0, 0.0, 0.0),
        KNEE_MAX_FLEXION_DEG,
    ),
    (
        StandardBone::LeftLowerArm,
        Vec3::new(0.0, -1.0, 0.0),
        ELBOW_MAX_FLEXION_DEG,
    ),
    (
        StandardBone::RightLowerArm,
        Vec3::new(0.0, 1.0, 0.0),
        ELBOW_MAX_FLEXION_DEG,
    ),
];

/// Keeps `pose`'s knees, elbows and collarbones human, whatever clip, blend or procedural motion
/// made it: each knee and elbow becomes a pure turn about its anatomical hinge (no sideways bend
/// or twist), folded between straight and its most ([`KNEE_MAX_FLEXION_DEG`],
/// [`ELBOW_MAX_FLEXION_DEG`]), so none ever bends backwards; each collarbone stays within a
/// shoulder's reach of its bind ([`clamp_collarbones`]). Run it on every pose before the
/// retarget.
pub fn enforce_humanoid_limits(pose: &mut StandardPose) {
    clamp_collarbones(pose);
    for (bone, axis, most_deg) in HUMAN_HINGES {
        let turn = pose.rotation(bone);
        let along = Vec3::new(turn.x, turn.y, turn.z).dot(axis);
        let (along, w) = if turn.w < 0.0 {
            (-along, -turn.w)
        } else {
            (along, turn.w)
        };
        let fold = 2.0 * along.atan2(w);
        let fold = if fold.is_finite() {
            fold.clamp(0.0, most_deg.to_radians())
        } else {
            0.0
        };
        pose.set_rotation(bone, Quat::from_axis_angle(axis, fold));
    }
}

/// Each collarbone of `pose` held within [`CLAVICLE_MAX_ELEVATION_DEG`] up or down and
/// [`CLAVICLE_MAX_PROTRACTION_DEG`] forward or back of its bind direction (straight out to its
/// side, the standard rest), turned at most [`CLAVICLE_MAX_ROLL_DEG`] about itself. Shared by
/// both IK backends' joint guards.
pub(crate) fn clamp_collarbones(pose: &mut StandardPose) {
    for (bone, side) in [
        (StandardBone::LeftShoulder, 1.0_f32),
        (StandardBone::RightShoulder, -1.0_f32),
    ] {
        let turn = pose.rotation(bone);
        if ![turn.x, turn.y, turn.z, turn.w]
            .iter()
            .all(|part| part.is_finite())
        {
            pose.set_rotation(bone, Quat::IDENTITY);
            continue;
        }
        let rest = Vec3::new(side, 0.0, 0.0);
        let pointing = turn.rotate(rest);
        let clamp = |radians: f32, most_deg: f32| {
            let most = most_deg.to_radians();
            radians.clamp(-most, most)
        };
        let elevation = clamp(
            pointing.y.clamp(-1.0, 1.0).asin(),
            CLAVICLE_MAX_ELEVATION_DEG,
        );
        let protraction = clamp(
            pointing.z.atan2(side * pointing.x),
            CLAVICLE_MAX_PROTRACTION_DEG,
        );
        let kept = Vec3::new(
            side * elevation.cos() * protraction.cos(),
            elevation.sin(),
            elevation.cos() * protraction.sin(),
        );
        // What the turn does besides swinging the bone is its roll about the bone itself.
        let twist = Quat::from_to(rest, pointing).inverse() * turn;
        let along = Vec3::new(twist.x, twist.y, twist.z).dot(rest);
        let (along, w) = if twist.w < 0.0 {
            (-along, -twist.w)
        } else {
            (along, twist.w)
        };
        let roll = clamp(2.0 * along.atan2(w), CLAVICLE_MAX_ROLL_DEG);
        pose.set_rotation(
            bone,
            (Quat::from_to(rest, kept) * Quat::from_axis_angle(rest, roll)).normalized(),
        );
    }
}

/// Method A: anchors primary grip at `right.origin`, aligns weapon `+Y_w` collinearly with the
/// chord connecting both palms, and derives a stable blade/head roll from both hands' cutting-edge
/// vectors.
#[must_use]
pub fn solve_two_hand_chord(
    right: SocketFrame,
    left: SocketFrame,
    secondary_grip_m: f32,
) -> SocketFrame {
    let raw_chord = if secondary_grip_m < 0.0 {
        right.origin - left.origin
    } else {
        left.origin - right.origin
    };
    let chord_len = raw_chord.length();
    let fallback_y = right.rotation.rotate(Vec3::UP);
    let blend = ((chord_len - CHORD_FALLBACK_START_M) / CHORD_FALLBACK_SPAN_M).clamp(0.0, 1.0);
    let y_axis = raw_chord.normalized().map_or(fallback_y, |chord| {
        fallback_y
            .lerp(chord, blend)
            .normalized()
            .unwrap_or(fallback_y)
    });

    let edge_r = right.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    let edge_l = left.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    let avg_edge = edge_r + edge_l;
    let z_proj = avg_edge - y_axis * avg_edge.dot(y_axis);
    let z_axis = z_proj
        .normalized()
        .or_else(|| (edge_r - y_axis * edge_r.dot(y_axis)).normalized())
        .unwrap_or_else(|| {
            let reference = if y_axis.y.abs() < 0.9 {
                Vec3::UP
            } else {
                Vec3::new(1.0, 0.0, 0.0)
            };
            y_axis
                .cross(reference)
                .normalized()
                .unwrap_or(Vec3::new(0.0, 0.0, 1.0))
        });
    let x_axis = y_axis
        .cross(z_axis)
        .normalized()
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    let z_axis = x_axis.cross(y_axis);

    SocketFrame {
        origin: right.origin,
        rotation: Quat::from_basis(x_axis, y_axis, z_axis),
    }
}

/// Which arm [`solve_two_bone_arm_ik`] moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArmSide {
    /// `LeftUpperArm -> LeftLowerArm -> LeftHand`, palm at the left hand socket (the off hand).
    #[default]
    Left,
    /// `RightUpperArm -> RightLowerArm -> RightHand`, palm at the right hand socket.
    Right,
}

/// Tuning bounds for analytic 2-bone arm IK (by default the off hand, `LeftUpperArm ->
/// LeftLowerArm -> LeftHand`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TwoBoneIkConfig {
    /// Drift below this threshold (metres) leaves the animation pose untouched.
    pub deadzone_m: f32,
    /// Drift at or above this threshold (metres) applies full `1.0` IK correction.
    pub full_blend_m: f32,
    /// Maximum reach fraction of `(L1 + L2)` to avoid full-extension elbow singularity.
    pub max_reach_share: f32,
    /// The arm moved.
    pub side: ArmSide,
}

impl Default for TwoBoneIkConfig {
    fn default() -> Self {
        Self {
            deadzone_m: 0.05,
            full_blend_m: 0.10,
            max_reach_share: 0.992,
            side: ArmSide::Left,
        }
    }
}

/// Result metrics from [`solve_two_bone_arm_ik`] and [`solve_two_bone_leg_ik`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TwoBoneIkOutcome {
    /// Whether IK modified the chain (`blend > 0.0`).
    pub applied: bool,
    /// Applied blend weight in `[0.0, 1.0]`.
    pub blend: f32,
    /// Distance between the chain's end (palm or ankle) and target before IK, in world metres.
    pub initial_drift_m: f32,
    /// Residual distance between the chain's end and target after IK, in world metres.
    pub final_error_m: f32,
}

/// Which leg [`solve_two_bone_leg_ik`] moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LegSide {
    /// `LeftUpperLeg -> LeftLowerLeg -> LeftFoot`.
    #[default]
    Left,
    /// `RightUpperLeg -> RightLowerLeg -> RightFoot`.
    Right,
}

/// Tuning bounds for analytic 2-bone leg IK. By default it corrects any drift fully.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LegIkConfig {
    /// Drift below this threshold (metres) leaves the animation pose untouched.
    pub deadzone_m: f32,
    /// Drift at or above this threshold (metres) applies full `1.0` IK correction.
    pub full_blend_m: f32,
    /// Maximum reach fraction of `(L1 + L2)`, so the knee always keeps some forward bend.
    pub max_reach_share: f32,
    /// The leg moved.
    pub side: LegSide,
}

impl Default for LegIkConfig {
    fn default() -> Self {
        Self {
            deadzone_m: 0.0,
            full_blend_m: 0.0,
            max_reach_share: 0.995,
            side: LegSide::Left,
        }
    }
}

/// Zero-iteration analytic law-of-cosines 2-bone IK on `UpperLeg -> LowerLeg -> Foot` (by
/// `config.side`) so the ankle meets `target_ankle_world`. The knee bends in the plane of the hip,
/// the ankle and `pole_forward_world` (the body's front, such as the hips' or thigh's
/// [`RigProfile::bone_front`] turned into world space), on its forward side, so it can never bend
/// backwards; the foot keeps its world orientation. Updates `locals` and the leg subtree in
/// `worlds` in place.
#[allow(clippy::too_many_arguments, reason = "adds knee pole to arm IK API")]
pub fn solve_two_bone_leg_ik(
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    figure_placed: &Mat4,
    target_ankle_world: Vec3,
    pole_forward_world: Vec3,
    config: LegIkConfig,
) -> TwoBoneIkOutcome {
    let (upper_bone, lower_bone, foot_bone) = leg_bones(config.side);
    let (Some(upper), Some(lower), Some(foot)) = (
        profile.node(upper_bone),
        profile.node(lower_bone),
        profile.node(foot_bone),
    ) else {
        return unapplied_outcome(0.0);
    };
    if [upper, lower, foot]
        .iter()
        .any(|&node| node >= locals.len() || node >= worlds.len())
    {
        return unapplied_outcome(0.0);
    }
    let initial_drift_m =
        (target_ankle_world - figure_placed.transform_point(worlds[foot].translation())).length();
    if !initial_drift_m.is_finite() || initial_drift_m <= config.deadzone_m {
        return unapplied_outcome(initial_drift_m);
    }
    let Some(placed_inv) = figure_placed.inverse_affine() else {
        return unapplied_outcome(initial_drift_m);
    };
    let blend = drift_blend(initial_drift_m, config.deadzone_m, config.full_blend_m);
    let foot_world_rot = worlds[foot].rotation_quat();
    let solved = apply_analytic_two_bone_pass(
        rig,
        profile,
        locals,
        worlds,
        TwoBoneChain {
            upper_bone,
            upper,
            lower,
            end: foot,
            local_tip: Vec3::ZERO,
        },
        TwoBonePass {
            tip_target: placed_inv.transform_point(target_ankle_world),
            blend,
            max_reach_share: config.max_reach_share,
            bend_toward: placed_inv.transform_vector(pole_forward_world).normalized(),
        },
    );
    if !solved {
        return unapplied_outcome(initial_drift_m);
    }
    let foot_parent_rot = rig
        .parent(foot)
        .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
    locals[foot].rotation = (foot_parent_rot.inverse() * foot_world_rot).normalized();
    recompute_subtree_worlds(rig, locals, worlds, foot);
    let final_error_m =
        (target_ankle_world - figure_placed.transform_point(worlds[foot].translation())).length();
    TwoBoneIkOutcome {
        applied: true,
        blend,
        initial_drift_m,
        final_error_m,
    }
}

impl crate::IkPose<'_> {
    /// Move an attached point using the elbow and shoulder. The local
    /// wrist rotation and the prop's original grip are left intact.
    pub fn reach_attached_point(
        &mut self,
        side: ArmSide,
        point: Vec3,
        target: Vec3,
        weight: f32,
    ) -> Option<SocketFrame> {
        let (upper_bone, forearm, hand, _) = arm_bones(side);
        let (upper, lower, end) = (
            self.profile.node(upper_bone)?,
            self.profile.node(forearm)?,
            self.profile.node(hand)?,
        );
        if [upper, lower, end]
            .into_iter()
            .any(|j| j >= self.worlds.len() || j >= self.locals.len())
            || weight <= 0.
        {
            return None;
        }
        let before = self.placed * self.worlds[end];
        let local_tip = before.inverse_affine()?.transform_point(point);
        let tip_target = self.placed.inverse_affine()?.transform_point(target);
        let pass = TwoBonePass {
            tip_target,
            blend: weight.min(1.),
            max_reach_share: 0.985,
            bend_toward: None,
        };
        let chain = TwoBoneChain {
            upper_bone,
            upper,
            lower,
            end,
            local_tip,
        };
        if !apply_analytic_two_bone_pass(
            self.rig,
            self.profile,
            self.locals,
            self.worlds,
            chain,
            pass,
        ) {
            return None;
        }
        let after = self.placed * self.worlds[end];
        let rotation = (after.rotation_quat() * before.rotation_quat().inverse()).normalized();
        Some(SocketFrame {
            origin: after.translation() - rotation.rotate(before.translation()),
            rotation,
        })
    }
}

/// Method B: zero-iteration analytic law-of-cosines 2-bone IK on `LeftUpperArm -> LeftLowerArm ->
/// LeftHand` (or the right arm, by `config.side`) so its palm meets `target_palm_world` on a
/// two-handed weapon. Updates `locals` and the affected arm subtree in `worlds` in place.
pub fn solve_two_bone_arm_ik(
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    figure_placed: &Mat4,
    target_palm_world: Vec3,
    config: TwoBoneIkConfig,
) -> TwoBoneIkOutcome {
    let (upper_bone, lower_bone, hand_bone, palm_socket) = arm_bones(config.side);
    let (Some(upper), Some(lower), Some(hand), Some(local_palm)) = (
        profile.node(upper_bone),
        profile.node(lower_bone),
        profile.node(hand_bone),
        profile.socket_local_offset(palm_socket),
    ) else {
        return unapplied_outcome(0.0);
    };
    if upper >= locals.len()
        || lower >= locals.len()
        || hand >= locals.len()
        || upper >= worlds.len()
        || lower >= worlds.len()
        || hand >= worlds.len()
    {
        return unapplied_outcome(0.0);
    }

    let current_palm_world =
        figure_placed.transform_point(worlds[hand].transform_point(local_palm));
    let initial_drift_m = (target_palm_world - current_palm_world).length();
    if !initial_drift_m.is_finite() || initial_drift_m <= config.deadzone_m {
        return unapplied_outcome(initial_drift_m);
    }
    let Some(placed_inv) = figure_placed.inverse_affine() else {
        return unapplied_outcome(initial_drift_m);
    };

    let blend = drift_blend(initial_drift_m, config.deadzone_m, config.full_blend_m);
    let target_palm_rig = placed_inv.transform_point(target_palm_world);
    let max_reach_share = config.max_reach_share;
    let chain = TwoBoneChain {
        upper_bone,
        upper,
        lower,
        end: hand,
        local_tip: local_palm,
    };

    // Because `locals[hand]` stays fixed, `Elbow -> Palm` is a rigid segment whose length is
    // invariant under upper/lower arm rotations. Solving the 2-bone triangle directly on
    // `Shoulder -> Elbow -> Palm` lands the palm itself on target in a single analytic pass.
    let solved = apply_analytic_two_bone_pass(
        rig,
        profile,
        locals,
        worlds,
        chain,
        TwoBonePass {
            tip_target: target_palm_rig,
            blend,
            max_reach_share,
            bend_toward: None,
        },
    );
    if !solved {
        return unapplied_outcome(initial_drift_m);
    }

    let final_palm_world = figure_placed.transform_point(worlds[hand].transform_point(local_palm));
    let final_error_m = (target_palm_world - final_palm_world).length();
    TwoBoneIkOutcome {
        applied: true,
        blend,
        initial_drift_m,
        final_error_m,
    }
}

/// `side`'s upper arm, forearm, hand and palm socket.
pub(crate) fn arm_bones(side: ArmSide) -> (StandardBone, StandardBone, StandardBone, WeaponSocket) {
    match side {
        ArmSide::Left => (
            StandardBone::LeftUpperArm,
            StandardBone::LeftLowerArm,
            StandardBone::LeftHand,
            WeaponSocket::LeftHand,
        ),
        ArmSide::Right => (
            StandardBone::RightUpperArm,
            StandardBone::RightLowerArm,
            StandardBone::RightHand,
            WeaponSocket::RightHand,
        ),
    }
}

/// `side`'s thigh, shin and foot.
pub(crate) fn leg_bones(side: LegSide) -> (StandardBone, StandardBone, StandardBone) {
    match side {
        LegSide::Left => (
            StandardBone::LeftUpperLeg,
            StandardBone::LeftLowerLeg,
            StandardBone::LeftFoot,
        ),
        LegSide::Right => (
            StandardBone::RightUpperLeg,
            StandardBone::RightLowerLeg,
            StandardBone::RightFoot,
        ),
    }
}

/// How much of an IK correction applies for `drift_m`: none inside `deadzone_m`, all from
/// `full_blend_m`, a ramp between.
pub(crate) fn drift_blend(drift_m: f32, deadzone_m: f32, full_blend_m: f32) -> f32 {
    if full_blend_m <= deadzone_m {
        1.0
    } else {
        ((drift_m - deadzone_m) / (full_blend_m - deadzone_m)).clamp(0.0, 1.0)
    }
}

/// The nearest and farthest a 2-bone chain of bone lengths `l1` and `l2` may reach: never folded
/// flat, never past `max_reach_share` of full extension (clamped to `[0.5, 0.999]`).
pub(crate) fn reach_bounds(l1: f32, l2: f32, max_reach_share: f32) -> (f32, f32) {
    (
        (l1 - l2).abs() + 1e-3 * (l1 + l2),
        (l1 + l2) * max_reach_share.clamp(0.5, 0.999),
    )
}

pub(crate) fn unapplied_outcome(drift_m: f32) -> TwoBoneIkOutcome {
    TwoBoneIkOutcome {
        applied: false,
        blend: 0.0,
        initial_drift_m: drift_m,
        final_error_m: drift_m,
    }
}

/// A two-bone chain: root joint, middle joint and end node, with the chain's tip (palm or ankle)
/// fixed in the end node's frame.
#[derive(Clone, Copy)]
pub(crate) struct TwoBoneChain {
    pub(crate) upper_bone: StandardBone,
    pub(crate) upper: usize,
    pub(crate) lower: usize,
    pub(crate) end: usize,
    pub(crate) local_tip: Vec3,
}

/// One solve of a [`TwoBoneChain`]: its tip to `tip_target` (rig space), `blend` of the way.
#[derive(Clone, Copy)]
pub(crate) struct TwoBonePass {
    pub(crate) tip_target: Vec3,
    pub(crate) blend: f32,
    pub(crate) max_reach_share: f32,
    /// The side the middle joint bends toward, in rig space; `None` keeps the pose's own bend
    /// plane (see [`stable_elbow_pole`]).
    pub(crate) bend_toward: Option<Vec3>,
}

/// Bends `chain` so its tip meets the pass's target as near as its bones reach, writing the two
/// joints' `locals` and their subtrees' `worlds`; `false`, and nothing written, for a chain of
/// no length or a target on its root joint.
pub(crate) fn apply_analytic_two_bone_pass(
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    chain: TwoBoneChain,
    params: TwoBonePass,
) -> bool {
    let TwoBoneChain {
        upper_bone,
        upper,
        lower,
        end: hand,
        local_tip: local_palm,
    } = chain;
    let TwoBonePass {
        tip_target: palm_target,
        blend,
        max_reach_share,
        bend_toward,
    } = params;
    let shoulder_pos = worlds[upper].translation();
    let elbow_pos = worlds[lower].translation();
    let palm_pos = worlds[hand].transform_point(local_palm);

    let upper_vec = elbow_pos - shoulder_pos;
    let lower_vec = palm_pos - elbow_pos;
    let l1 = upper_vec.length();
    let l2 = lower_vec.length();
    if l1 <= 1e-5 || l2 <= 1e-5 {
        return false;
    }

    let to_target = palm_target - shoulder_pos;
    let Some(dir) = to_target.normalized() else {
        return false;
    };
    let (min_reach, max_reach) = reach_bounds(l1, l2, max_reach_share);
    let reach = to_target.length().clamp(min_reach, max_reach);

    let cos_a = ((l1 * l1 + reach * reach - l2 * l2) / (2.0 * l1 * reach)).clamp(-1.0, 1.0);
    let sin_a = (1.0 - cos_a * cos_a).max(0.0).sqrt();

    let forward_pole = bend_toward.and_then(|toward| (toward - dir * toward.dot(dir)).normalized());
    let pole = forward_pole.unwrap_or_else(|| {
        stable_elbow_pole(upper_vec, dir, l1, profile, worlds, upper_bone, upper)
    });
    let elbow_new = shoulder_pos + dir * (l1 * cos_a) + pole * (l1 * sin_a);
    let palm_clamped = shoulder_pos + dir * reach;

    let delta_upper =
        Quat::IDENTITY.slerp(Quat::from_to(upper_vec, elbow_new - shoulder_pos), blend);
    let upper_parent_rot = rig
        .parent(upper)
        .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
    let local_delta_upper = upper_parent_rot.inverse() * delta_upper * upper_parent_rot;
    locals[upper].rotation = (local_delta_upper * locals[upper].rotation).normalized();
    recompute_subtree_worlds(rig, locals, worlds, upper);

    let elbow_after = worlds[lower].translation();
    let palm_after = worlds[hand].transform_point(local_palm);
    let delta_lower = Quat::IDENTITY.slerp(
        Quat::from_to(palm_after - elbow_after, palm_clamped - elbow_after),
        blend,
    );
    let lower_parent_rot = rig
        .parent(lower)
        .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
    let local_delta_lower = lower_parent_rot.inverse() * delta_lower * lower_parent_rot;
    locals[lower].rotation = (local_delta_lower * locals[lower].rotation).normalized();
    recompute_subtree_worlds(rig, locals, worlds, lower);
    true
}

/// Derives a flip-free elbow bend plane pole vector: preserves the clip's natural elbow bend plane
/// when non-degenerate, and falls back deterministically to the standard anatomical back-down bend
/// direction when the arm starts nearly straight.
pub(crate) fn stable_elbow_pole(
    upper_vec: Vec3,
    dir: Vec3,
    l1: f32,
    profile: &RigProfile,
    worlds: &[Mat4],
    upper_bone: StandardBone,
    upper_node: usize,
) -> Vec3 {
    let projected = upper_vec - dir * upper_vec.dot(dir);
    if projected.length() > 1e-3 * l1
        && let Some(unit) = projected.normalized()
    {
        return unit;
    }
    let std_rot =
        worlds[upper_node].rotation_quat() * profile.aligned_rotation(upper_bone).inverse();
    let anatomical = std_rot.rotate(Vec3::new(0.0, -0.5, -0.866_025_4));
    let fallback = anatomical - dir * anatomical.dot(dir);
    fallback
        .normalized()
        .or_else(|| {
            let ref_axis = if dir.y.abs() < 0.9 {
                Vec3::UP
            } else {
                Vec3::new(0.0, 0.0, -1.0)
            };
            dir.cross(ref_axis).normalized()
        })
        .unwrap_or(Vec3::new(0.0, 0.0, -1.0))
}

/// Refreshes `worlds` for `root_node` and its descendants from `locals`.
pub(crate) fn recompute_subtree_worlds(
    rig: &Rig,
    locals: &[Transform],
    worlds: &mut [Mat4],
    root_node: usize,
) {
    let mut stack_dirty = [false; STACK_NODES];
    let mut heap_dirty;
    let dirty: &mut [bool] = if rig.len() <= STACK_NODES {
        &mut stack_dirty[..rig.len()]
    } else {
        heap_dirty = vec![false; rig.len()];
        &mut heap_dirty
    };
    dirty[root_node] = true;
    for &node in rig.order() {
        let parent = rig.parent(node);
        let needs_update = dirty[node] || parent.is_some_and(|p| dirty[p]);
        if !needs_update {
            continue;
        }
        dirty[node] = true;
        let local_mat = locals
            .get(node)
            .copied()
            .unwrap_or_else(|| rig.rest(node))
            .matrix();
        worlds[node] = match parent {
            Some(p) => worlds[p] * local_mat,
            None => local_mat,
        };
    }
}

/// Inputs for solving bow riser aiming, bowstring draw, and nocked arrow alignment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BowAimInput {
    /// Bow-gripping left hand world-space socket frame.
    pub left_hand: SocketFrame,
    /// String-drawing right hand world-space socket frame.
    pub right_hand: SocketFrame,
    /// Optional live target chest world position (falls back to `fallback_aim_direction`).
    pub aim_target_world: Option<Vec3>,
    /// Fallback world aim direction (e.g. archer facing vector) when no target chest is present.
    pub fallback_aim_direction: Vec3,
    /// Smooth bell-curve blend in `[0.0, 1.0]` peaking at `release_s`.
    pub aim_blend: f32,
    /// True while drawing the bowstring (`from_s + 0.15 <= t < release_s`).
    pub is_drawing: bool,
    /// Upper bow limb string attachment in normalized bow local space (metres).
    pub bowstring_top_local: Vec3,
    /// Lower bow limb string attachment in normalized bow local space (metres).
    pub bowstring_bottom_local: Vec3,
    /// Arrow rest muzzle point in normalized bow local space (metres).
    pub arrow_rest_local: Vec3,
    /// Wielder proportional weapon scale factor.
    pub weapon_scale: f32,
}

/// World-space bow transform, bowstring endpoints, clamped draw point, and nocked arrow ray.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BowAimResult {
    /// Rigid orthonormal world-space frame for the bow riser (anchored at `LeftHand`).
    pub bow_frame: SocketFrame,
    /// Upper bow limb string attachment in world space.
    pub string_top_world: Vec3,
    /// Lower bow limb string attachment in world space.
    pub string_bottom_world: Vec3,
    /// Current bowstring nock point in world space (pulled toward `RightHand` while drawing,
    /// resting midpoint between limb tips when idle or post-release).
    pub string_nock_world: Vec3,
    /// Clamped bowstring pull distance behind the riser along `-Z_w`, in metres (`0.0` at rest).
    pub draw_length_m: f32,
    /// World-space arrow rest muzzle point (`M_bow * arrow_rest_local`).
    pub arrow_rest_world: Vec3,
    /// Unit vector from `string_nock_world` through `arrow_rest_world` for a nocked arrow.
    pub arrow_direction: Vec3,
}

/// Solves bow riser orientation toward the target while anchoring at `LeftHand` and computes
/// bowstring pull geometry toward `RightHand` (`planning/battle-weapon-rigging-architecture.md`,
/// Section 4.3).
#[must_use]
pub fn solve_bow_aim(input: &BowAimInput) -> BowAimResult {
    let scale = if input.weapon_scale.is_finite() && input.weapon_scale > 0.0 {
        input.weapon_scale
    } else {
        1.0
    };
    let natural_z = input.left_hand.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    let natural_y = input.left_hand.rotation.rotate(Vec3::UP);

    let desired_z = input
        .aim_target_world
        .and_then(|target| (target - input.left_hand.origin).normalized())
        .or_else(|| input.fallback_aim_direction.normalized())
        .unwrap_or(natural_z);

    let blend = input.aim_blend.clamp(0.0, 1.0);
    let turn = Quat::IDENTITY.slerp(Quat::from_to(natural_z, desired_z), blend);
    let z_axis = turn.rotate(natural_z).normalized().unwrap_or(desired_z);

    let y_proj = natural_y - z_axis * natural_y.dot(z_axis);
    let y_axis_raw = y_proj
        .normalized()
        .or_else(|| (Vec3::UP - z_axis * Vec3::UP.dot(z_axis)).normalized())
        .unwrap_or(Vec3::UP);
    let x_axis = y_axis_raw
        .cross(z_axis)
        .normalized()
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    let y_axis = z_axis.cross(x_axis);

    let bow_frame = SocketFrame {
        origin: input.left_hand.origin,
        rotation: Quat::from_basis(x_axis, y_axis, z_axis),
    };
    let m_bow = bow_frame.matrix(scale);
    let string_top_world = m_bow.transform_point(input.bowstring_top_local);
    let string_bottom_world = m_bow.transform_point(input.bowstring_bottom_local);
    let arrow_rest_world = m_bow.transform_point(input.arrow_rest_local);
    let rest_nock_world = (string_top_world + string_bottom_world) * 0.5;

    let (string_nock_world, draw_length_m, arrow_direction) = if input.is_drawing {
        let raw_pull = (bow_frame.origin - input.right_hand.origin).dot(z_axis);
        let draw_length_m = raw_pull.clamp(BOW_MIN_DRAW_M * scale, BOW_MAX_DRAW_M * scale);
        let rel_rest = input.right_hand.origin - arrow_rest_world;
        let max_x = (BOW_MAX_LATERAL_X_M * scale).min(draw_length_m * BOW_MAX_LATERAL_DRAW_SHARE);
        let max_y = (BOW_MAX_LATERAL_Y_M * scale).min(draw_length_m * BOW_MAX_LATERAL_DRAW_SHARE);
        let lat_x = rel_rest.dot(x_axis).clamp(-max_x, max_x);
        let lat_y = rel_rest.dot(y_axis).clamp(-max_y, max_y);
        let nock = arrow_rest_world - z_axis * draw_length_m + x_axis * lat_x + y_axis * lat_y;
        let dir = (arrow_rest_world - nock).normalized().unwrap_or(z_axis);
        (nock, draw_length_m, dir)
    } else {
        (rest_nock_world, 0.0, z_axis)
    };

    BowAimResult {
        bow_frame,
        string_top_world,
        string_bottom_world,
        string_nock_world,
        draw_length_m,
        arrow_rest_world,
        arrow_direction,
    }
}
