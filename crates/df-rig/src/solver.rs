//! Two-handed weapon coupling, zero-iteration analytic 2-bone off-hand arm IK, and bow aiming
//! solver (`planning/battle-weapon-rigging-architecture.md`, Section 4). Pure Rust, deterministic,
//! and allocation-free on standard humanoid skeletons.

use crate::math::{Mat4, Quat, Transform, Vec3};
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

/// Tuning bounds for analytic 2-bone off-hand arm IK (`LeftUpperArm -> LeftLowerArm -> LeftHand`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TwoBoneIkConfig {
    /// Drift below this threshold (metres) leaves the animation pose untouched.
    pub deadzone_m: f32,
    /// Drift at or above this threshold (metres) applies full `1.0` IK correction.
    pub full_blend_m: f32,
    /// Maximum reach fraction of `(L1 + L2)` to avoid full-extension elbow singularity.
    pub max_reach_share: f32,
}

impl Default for TwoBoneIkConfig {
    fn default() -> Self {
        Self {
            deadzone_m: 0.05,
            full_blend_m: 0.10,
            max_reach_share: 0.992,
        }
    }
}

/// Result metrics from [`solve_two_bone_arm_ik`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TwoBoneIkOutcome {
    /// Whether IK modified the left arm chain (`blend > 0.0`).
    pub applied: bool,
    /// Applied blend weight in `[0.0, 1.0]`.
    pub blend: f32,
    /// Distance between left palm and target before IK, in world metres.
    pub initial_drift_m: f32,
    /// Residual distance between left palm and target after IK, in world metres.
    pub final_error_m: f32,
}

/// Method B: zero-iteration analytic law-of-cosines 2-bone IK on `LeftUpperArm -> LeftLowerArm ->
/// LeftHand` so the left palm meets `target_palm_world` on a short-hilted two-handed weapon.
/// Updates `locals` and the affected left-arm subtree in `worlds` in place.
pub fn solve_two_bone_arm_ik(
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    figure_placed: &Mat4,
    target_palm_world: Vec3,
    config: TwoBoneIkConfig,
) -> TwoBoneIkOutcome {
    let (Some(upper), Some(lower), Some(hand), Some(local_palm)) = (
        profile.node(StandardBone::LeftUpperArm),
        profile.node(StandardBone::LeftLowerArm),
        profile.node(StandardBone::LeftHand),
        profile.socket_local_offset(WeaponSocket::LeftHand),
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

    let blend = if config.full_blend_m <= config.deadzone_m {
        1.0
    } else {
        ((initial_drift_m - config.deadzone_m) / (config.full_blend_m - config.deadzone_m))
            .clamp(0.0, 1.0)
    };
    let target_palm_rig = placed_inv.transform_point(target_palm_world);
    let max_reach_share = config.max_reach_share.clamp(0.5, 0.999);
    let chain = ArmChain {
        upper,
        lower,
        hand,
        local_palm,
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
        ArmPassParams {
            palm_target: target_palm_rig,
            blend,
            max_reach_share,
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

fn unapplied_outcome(drift_m: f32) -> TwoBoneIkOutcome {
    TwoBoneIkOutcome {
        applied: false,
        blend: 0.0,
        initial_drift_m: drift_m,
        final_error_m: drift_m,
    }
}

#[derive(Clone, Copy)]
struct ArmChain {
    upper: usize,
    lower: usize,
    hand: usize,
    local_palm: Vec3,
}

#[derive(Clone, Copy)]
struct ArmPassParams {
    palm_target: Vec3,
    blend: f32,
    max_reach_share: f32,
}

fn apply_analytic_two_bone_pass(
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    chain: ArmChain,
    params: ArmPassParams,
) -> bool {
    let ArmChain {
        upper,
        lower,
        hand,
        local_palm,
    } = chain;
    let ArmPassParams {
        palm_target,
        blend,
        max_reach_share,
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
    let min_reach = (l1 - l2).abs() + 1e-3 * (l1 + l2);
    let max_reach = (l1 + l2) * max_reach_share;
    let reach = to_target.length().clamp(min_reach, max_reach);

    let cos_a = ((l1 * l1 + reach * reach - l2 * l2) / (2.0 * l1 * reach)).clamp(-1.0, 1.0);
    let sin_a = (1.0 - cos_a * cos_a).max(0.0).sqrt();

    let pole = stable_elbow_pole(upper_vec, dir, l1, profile, worlds, upper);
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
fn stable_elbow_pole(
    upper_vec: Vec3,
    dir: Vec3,
    l1: f32,
    profile: &RigProfile,
    worlds: &[Mat4],
    upper_node: usize,
) -> Vec3 {
    let projected = upper_vec - dir * upper_vec.dot(dir);
    if projected.length() > 1e-3 * l1
        && let Some(unit) = projected.normalized()
    {
        return unit;
    }
    let std_rot = worlds[upper_node].rotation_quat()
        * profile
            .aligned_rotation(StandardBone::LeftUpperArm)
            .inverse();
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

fn recompute_subtree_worlds(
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
