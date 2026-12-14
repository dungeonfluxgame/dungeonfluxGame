//! [`NativeIkSolver`]: the IK port on this crate's own pure-Rust solvers, no third-party code.
//! Arm and leg IK and the joint guard are `solver.rs`'s; foot placement and aim follow the same
//! algorithms as the Keel adapter (probe, pelvis drop, 2-bone leg solve; cyclic coordinate
//! descent with swing-twist limits), so either backend gives the same pose within tolerance.

use std::f32::consts::{FRAC_PI_4, PI};

use super::{
    AimIkOutcome, AimIkRequest, AimSetup, FootPlacementOutcome, FootPlacementRequest, FootPlant,
    IkBackend, IkGround, IkPose, IkSolver, RigFootRequest, angle_deg, arc, knee_forward, leg_nodes,
    rig_ground_hit,
};
use crate::math::{Mat4, Quat, Vec3};
use crate::pose::StandardPose;
use crate::solver::{
    LegIkConfig, LegSide, TwoBoneIkConfig, TwoBoneIkOutcome, enforce_humanoid_limits, leg_bones,
    recompute_subtree_worlds, solve_two_bone_arm_ik, solve_two_bone_leg_ik,
};

/// The pure-Rust IK backend ([`IkBackend::Native`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeIkSolver;

impl IkSolver for NativeIkSolver {
    fn backend(&self) -> IkBackend {
        IkBackend::Native
    }

    fn solve_arm(
        &self,
        pose: &mut IkPose<'_>,
        target_palm_world: Vec3,
        config: TwoBoneIkConfig,
    ) -> TwoBoneIkOutcome {
        solve_two_bone_arm_ik(
            pose.rig,
            pose.profile,
            pose.locals,
            pose.worlds,
            &pose.placed,
            target_palm_world,
            config,
        )
    }

    fn solve_leg(
        &self,
        pose: &mut IkPose<'_>,
        target_ankle_world: Vec3,
        pole_forward_world: Vec3,
        config: LegIkConfig,
    ) -> TwoBoneIkOutcome {
        solve_two_bone_leg_ik(
            pose.rig,
            pose.profile,
            pose.locals,
            pose.worlds,
            &pose.placed,
            target_ankle_world,
            pole_forward_world,
            config,
        )
    }

    fn place_feet(
        &self,
        pose: &mut IkPose<'_>,
        ground: &dyn IkGround,
        request: &FootPlacementRequest,
    ) -> Option<FootPlacementOutcome> {
        let rig_request = RigFootRequest::new(request, &pose.placed)?;
        let inverse = pose.placed.inverse_affine()?;
        let (hips, legs) = leg_nodes(pose)?;
        let up = rig_request.up;
        // Probe under each animated ankle: the ground's height from the base, and its normal.
        let probes = legs.map(|[_, _, foot]| {
            let ankle = pose.worlds[foot].translation();
            let hit = rig_ground_hit(
                ground,
                &pose.placed,
                &inverse,
                ankle + up * rig_request.probe_above,
                rig_request.probe_above + rig_request.probe_below,
                rig_request.per_metre,
            )
            .filter(|(_, rig)| angle_deg(rig.normal, up).to_radians() <= rig_request.max_slope_rad);
            match hit {
                Some((world, rig)) => (
                    Some(world),
                    rig.point
                        .dot(up)
                        .clamp(-rig_request.max_foot_offset, rig_request.max_foot_offset),
                    rig.normal,
                ),
                None => (None, 0.0, up),
            }
        });
        // Drop the pelvis far enough for the lowest foot.
        let pelvis = probes[0].1.min(probes[1].1).clamp(
            -rig_request.max_pelvis_offset,
            rig_request.max_pelvis_offset,
        );
        let parent = pose
            .rig
            .parent(hips)
            .map_or(Mat4::IDENTITY, |parent| pose.worlds[parent]);
        let shift = parent.inverse_affine()?.transform_vector(up * pelvis);
        pose.locals[hips].translation = pose.locals[hips].translation + shift;
        recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, hips);

        let mut plants = [None; 2];
        for (index, (side, [_, shin, foot])) in [LegSide::Left, LegSide::Right]
            .into_iter()
            .zip(legs)
            .enumerate()
        {
            let (contact, offset, normal) = probes[index];
            let anim = pose.worlds[foot];
            let target = anim.translation()
                + up * (offset - pelvis)
                + (normal - up) * rig_request.sole_height;
            let thigh = leg_bones(side).0;
            let pole = knee_forward(pose.profile, pose.worlds, thigh);
            let solved = solve_two_bone_leg_ik(
                pose.rig,
                pose.profile,
                pose.locals,
                pose.worlds,
                &Mat4::IDENTITY,
                target,
                pole,
                LegIkConfig {
                    side,
                    max_reach_share: 0.999,
                    ..LegIkConfig::default()
                },
            );
            if rig_request.align_to_ground {
                let turned = (arc(up, normal) * anim.rotation_quat()).normalized();
                let parent_rot = pose.worlds[shin].rotation_quat();
                pose.locals[foot].rotation = (parent_rot.inverse() * turned).normalized();
                recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, foot);
            }
            plants[index] = Some(FootPlant {
                contact,
                offset_m: offset / rig_request.per_metre,
                ankle_world: pose.placed.transform_point(target),
                error_m: solved.final_error_m / rig_request.per_metre,
            });
        }
        let [Some(left), Some(right)] = plants else {
            return None;
        };
        Some(FootPlacementOutcome {
            pelvis_offset_m: pelvis / rig_request.per_metre,
            left,
            right,
        })
    }

    fn aim(&self, pose: &mut IkPose<'_>, request: &AimIkRequest<'_>) -> AimIkOutcome {
        let Some(setup) = AimSetup::new(pose, request) else {
            return AimIkOutcome {
                applied: false,
                initial_error_deg: 0.0,
                final_error_deg: 0.0,
                iterations: 0,
            };
        };
        let rest: Vec<Quat> = setup
            .nodes
            .iter()
            .map(|&node| pose.locals[node].rotation)
            .collect();
        let axes = setup.bone_axes(pose.worlds);
        let limit = request.max_turn_per_bone_deg.to_radians().clamp(0.0, PI);
        let tolerance = setup.reach * request.tolerance_deg.to_radians();
        let tip = |worlds: &[Mat4]| {
            worlds[setup.aim_node].translation()
                + setup.front(worlds).normalized().unwrap_or(Vec3::UP) * setup.reach
        };
        let mut error = (tip(pose.worlds) - setup.target).length();
        let mut iterations = 0;
        while iterations < request.max_iterations && error > tolerance {
            iterations += 1;
            for (index, &node) in setup.nodes.iter().enumerate().rev() {
                let pivot = pose.worlds[node].translation();
                let delta = limit_turn(
                    arc(tip(pose.worlds) - pivot, setup.target - pivot),
                    FRAC_PI_4,
                );
                let parent_rot = pose
                    .rig
                    .parent(node)
                    .map_or(Quat::IDENTITY, |parent| pose.worlds[parent].rotation_quat());
                let wanted = (delta * pose.worlds[node].rotation_quat()).normalized();
                let local = parent_rot.inverse() * wanted;
                let relative = rest[index].inverse() * local;
                pose.locals[node].rotation =
                    (rest[index] * cone_twist(relative, axes[index], limit, limit)).normalized();
                recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, node);
            }
            error = (tip(pose.worlds) - setup.target).length();
        }
        AimIkOutcome {
            applied: true,
            initial_error_deg: setup.initial_error_deg,
            final_error_deg: setup.error_deg(pose.worlds),
            iterations,
        }
    }

    fn enforce_limits(&self, pose: &mut StandardPose) {
        enforce_humanoid_limits(pose);
    }
}

/// `turn` limited to `most` radians about its own axis.
fn limit_turn(turn: Quat, most: f32) -> Quat {
    let (axis, angle) = axis_angle(turn);
    if angle > most {
        Quat::from_axis_angle(axis, most)
    } else {
        turn
    }
}

/// `turn`'s axis and angle in `[0, 2 pi]` (any axis for no turn).
fn axis_angle(turn: Quat) -> (Vec3, f32) {
    let w = turn.w.clamp(-1.0, 1.0);
    let sin_sq = (1.0 - w * w).max(0.0);
    let angle = 2.0 * w.acos();
    if sin_sq >= 1e-12 {
        let sin = sin_sq.sqrt();
        (Vec3::new(turn.x / sin, turn.y / sin, turn.z / sin), angle)
    } else {
        (Vec3::new(1.0, 0.0, 0.0), angle)
    }
}

/// `angle` wrapped into `(-pi, pi]`.
fn wrap(angle: f32) -> f32 {
    let mut angle = angle;
    while angle > PI {
        angle -= 2.0 * PI;
    }
    while angle <= -PI {
        angle += 2.0 * PI;
    }
    angle
}

/// The nearest turn to `relative` whose swing of `axis` stays within `cone` radians and whose
/// twist about it within `twist` radians either way.
fn cone_twist(relative: Quat, axis: Vec3, cone: f32, twist: f32) -> Quat {
    let along = Vec3::new(relative.x, relative.y, relative.z).dot(axis);
    let projected = axis * along;
    let raw = Quat {
        x: projected.x,
        y: projected.y,
        z: projected.z,
        w: relative.w,
    };
    let twist_turn = if raw.dot(raw) < 1e-12 {
        Quat::IDENTITY
    } else {
        raw.normalized()
    };
    let swing = (relative * twist_turn.inverse()).normalized();
    let twist_angle = wrap(
        2.0 * Vec3::new(twist_turn.x, twist_turn.y, twist_turn.z)
            .dot(axis)
            .atan2(twist_turn.w),
    );
    let twist_turn = Quat::from_axis_angle(axis, twist_angle.clamp(-twist, twist));
    let (swing_axis, swing_angle) = axis_angle(swing);
    let swing_angle = wrap(swing_angle);
    let swing = if swing_angle.abs() > cone {
        Quat::from_axis_angle(swing_axis, cone * swing_angle.signum())
    } else {
        swing
    };
    (swing * twist_turn).normalized()
}

/// Whether `relative` already lies within [`cone_twist`]'s limits (tests check both backends'
/// aim turns with it).
#[cfg(test)]
pub(crate) fn within_cone_twist(relative: Quat, axis: Vec3, cone: f32, twist: f32) -> bool {
    cone_twist(relative, axis, cone, twist).angle_to(relative) <= 2e-3
}
