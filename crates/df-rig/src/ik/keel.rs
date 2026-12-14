//! [`KeelIkSolver`]: the IK port over `sylphx-keel-anim`'s IK (`keel_anim::ik`). Every Keel type
//! stays in this file. Each solve mirrors the rig into a Keel skeleton (same joint indices, bind
//! pose = the incoming pose, plus a virtual tip joint where a solve needs one: the palm socket on
//! the hand, the aim point ahead of the head), solves in rig space and copies the moved joints'
//! locals back.

use std::f32::consts::{FRAC_PI_4, PI};

use keel_anim::ik::{
    CcdParams, FootLeg, FootPlacement, FootPlacementDesc, GroundHit, IkChain, IkRig, JointLimit,
    TwoBoneIk,
};
use keel_anim::{Joint, Skeleton, SkeletonPose, TransformSample};
use keel_math::{Mat4 as KeelMat4, Quat as KeelQuat, Vec3 as KeelVec3};

use super::{
    AimIkOutcome, AimIkRequest, AimSetup, FootPlacementOutcome, FootPlacementRequest, FootPlant,
    GroundContact, IkBackend, IkGround, IkPose, IkSolver, RigFootRequest, knee_forward, leg_nodes,
    rig_ground_hit,
};
use crate::math::{Quat, Transform, Vec3};
use crate::pose::StandardPose;
use crate::solver::{
    HUMAN_HINGES, LegIkConfig, LegSide, TwoBoneIkConfig, TwoBoneIkOutcome, arm_bones,
    clamp_collarbones, drift_blend, leg_bones, reach_bounds, recompute_subtree_worlds,
    stable_elbow_pole, unapplied_outcome,
};

/// How far ahead of each knee foot placement puts its pole, in leg lengths. Keel bends a knee
/// toward `knee + forward`, measured from the hip; this far out the thigh's own direction in that
/// sum turns the bend plane by under 1e-4 rad, so the knee bends toward its front exactly as the
/// native backend's.
const KNEE_POLE_REACH: f32 = 1e4;

/// The `sylphx-keel-anim` IK backend ([`IkBackend::Keel`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeelIkSolver;

fn keel_vec(v: Vec3) -> KeelVec3 {
    KeelVec3::new(v.x, v.y, v.z)
}

fn rig_vec(v: KeelVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

fn keel_quat(q: Quat) -> KeelQuat {
    KeelQuat::from_xyzw(q.x, q.y, q.z, q.w)
}

fn rig_quat(q: KeelQuat) -> Quat {
    Quat {
        x: q.x,
        y: q.y,
        z: q.z,
        w: q.w,
    }
}

fn sample(transform: &Transform) -> TransformSample {
    TransformSample {
        translation: transform.translation.to_array(),
        rotation: transform.rotation.to_array(),
        scale: transform.scale.to_array(),
    }
}

/// The rig mirrored as a Keel skeleton (see the module).
struct Scene {
    skeleton: Skeleton,
    pose: SkeletonPose,
}

impl Scene {
    /// `rig`'s nodes as joints posed by `locals`, then one virtual joint per `(parent node, local
    /// place)` in `tips`, numbered from `rig.len()`.
    fn new(pose: &IkPose<'_>, tips: &[(usize, Vec3)]) -> Option<Self> {
        let nodes = pose.rig.len();
        if pose.locals.len() < nodes || nodes + tips.len() > usize::from(u16::MAX) {
            return None;
        }
        let joint = |node: usize| u16::try_from(node).ok();
        let mut joints = Vec::with_capacity(nodes + tips.len());
        for node in 0..nodes {
            joints.push(Joint {
                name: String::new(),
                parent: pose.rig.parent(node).and_then(joint),
                bind_local: sample(&pose.locals[node]),
            });
        }
        for &(parent, place) in tips {
            joints.push(Joint {
                name: String::new(),
                parent: Some(joint(parent)?),
                bind_local: sample(&Transform {
                    translation: place,
                    ..Transform::IDENTITY
                }),
            });
        }
        let skeleton = Skeleton { joints };
        let pose = SkeletonPose::bind_pose(&skeleton);
        Some(Self { skeleton, pose })
    }

    fn rotation(&self, node: usize) -> Quat {
        Quat::from_array(self.pose.locals[node].rotation)
    }
}

fn joint(node: usize) -> Option<u16> {
    u16::try_from(node).ok()
}

/// Turns `node`'s local rotation `blend` of the way from `before` to Keel's solved one.
fn blend_back(pose: &mut IkPose<'_>, scene: &Scene, node: usize, before: Quat, blend: f32) {
    pose.locals[node].rotation = before.slerp(scene.rotation(node), blend).normalized();
}

impl KeelIkSolver {
    /// The arm solve, or `Err(drift)` for no change.
    fn arm(
        pose: &mut IkPose<'_>,
        target_palm_world: Vec3,
        config: TwoBoneIkConfig,
    ) -> Result<TwoBoneIkOutcome, f32> {
        let (upper_bone, lower_bone, hand_bone, palm_socket) = arm_bones(config.side);
        let fits = |node: usize| node < pose.locals.len() && node < pose.worlds.len();
        let (Some(upper), Some(lower), Some(hand), Some(local_palm)) = (
            pose.profile.node(upper_bone).filter(|&node| fits(node)),
            pose.profile.node(lower_bone).filter(|&node| fits(node)),
            pose.profile.node(hand_bone).filter(|&node| fits(node)),
            pose.profile.socket_local_offset(palm_socket),
        ) else {
            return Err(0.0);
        };
        let palm_world = |pose: &IkPose<'_>| {
            pose.placed
                .transform_point(pose.worlds[hand].transform_point(local_palm))
        };
        let initial_drift_m = (target_palm_world - palm_world(pose)).length();
        if !initial_drift_m.is_finite() || initial_drift_m <= config.deadzone_m {
            return Err(initial_drift_m);
        }
        let placed_inv = pose.placed.inverse_affine().ok_or(initial_drift_m)?;
        let blend = drift_blend(initial_drift_m, config.deadzone_m, config.full_blend_m);
        let shoulder = pose.worlds[upper].translation();
        let elbow = pose.worlds[lower].translation();
        let upper_vec = elbow - shoulder;
        let l1 = upper_vec.length();
        let l2 = (pose.worlds[hand].transform_point(local_palm) - elbow).length();
        if l1 <= 1e-5 || l2 <= 1e-5 {
            return Err(initial_drift_m);
        }
        let to_target = placed_inv.transform_point(target_palm_world) - shoulder;
        let dir = to_target.normalized().ok_or(initial_drift_m)?;
        let (min_reach, max_reach) = reach_bounds(l1, l2, config.max_reach_share);
        let target = shoulder + dir * to_target.length().clamp(min_reach, max_reach);
        let pole = stable_elbow_pole(
            upper_vec,
            dir,
            l1,
            pose.profile,
            pose.worlds,
            upper_bone,
            upper,
        );

        let mut scene = Scene::new(pose, &[(hand, local_palm)]).ok_or(initial_drift_m)?;
        let palm = joint(pose.rig.len()).ok_or(initial_drift_m)?;
        let limb = TwoBoneIk::new(
            &scene.skeleton,
            joint(upper).ok_or(initial_drift_m)?,
            joint(lower).ok_or(initial_drift_m)?,
            palm,
        )
        .map_err(|_| initial_drift_m)?;
        let report = IkRig::new(&scene.skeleton).solve_two_bone(
            &limb,
            &mut scene.pose,
            keel_vec(target),
            Some(keel_vec(shoulder + pole)),
            None,
        );
        if !report.error.is_finite() {
            return Err(initial_drift_m);
        }
        let before = [pose.locals[upper].rotation, pose.locals[lower].rotation];
        blend_back(pose, &scene, upper, before[0], blend);
        blend_back(pose, &scene, lower, before[1], blend);
        recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, upper);
        Ok(TwoBoneIkOutcome {
            applied: true,
            blend,
            initial_drift_m,
            final_error_m: (target_palm_world - palm_world(pose)).length(),
        })
    }

    /// The leg solve, or `Err(drift)` for no change.
    fn leg(
        pose: &mut IkPose<'_>,
        target_ankle_world: Vec3,
        pole_forward_world: Vec3,
        config: LegIkConfig,
    ) -> Result<TwoBoneIkOutcome, f32> {
        let (upper_bone, lower_bone, foot_bone) = leg_bones(config.side);
        let fits = |node: usize| node < pose.locals.len() && node < pose.worlds.len();
        let (Some(upper), Some(lower), Some(foot)) = (
            pose.profile.node(upper_bone).filter(|&node| fits(node)),
            pose.profile.node(lower_bone).filter(|&node| fits(node)),
            pose.profile.node(foot_bone).filter(|&node| fits(node)),
        ) else {
            return Err(0.0);
        };
        let ankle_world =
            |pose: &IkPose<'_>| pose.placed.transform_point(pose.worlds[foot].translation());
        let initial_drift_m = (target_ankle_world - ankle_world(pose)).length();
        if !initial_drift_m.is_finite() || initial_drift_m <= config.deadzone_m {
            return Err(initial_drift_m);
        }
        let placed_inv = pose.placed.inverse_affine().ok_or(initial_drift_m)?;
        let blend = drift_blend(initial_drift_m, config.deadzone_m, config.full_blend_m);
        let hip = pose.worlds[upper].translation();
        let knee = pose.worlds[lower].translation();
        let l1 = (knee - hip).length();
        let l2 = (pose.worlds[foot].translation() - knee).length();
        if l1 <= 1e-5 || l2 <= 1e-5 {
            return Err(initial_drift_m);
        }
        let to_target = placed_inv.transform_point(target_ankle_world) - hip;
        let dir = to_target.normalized().ok_or(initial_drift_m)?;
        let (min_reach, max_reach) = reach_bounds(l1, l2, config.max_reach_share);
        let target = hip + dir * to_target.length().clamp(min_reach, max_reach);
        let pole = placed_inv
            .transform_vector(pole_forward_world)
            .normalized()
            .map(|forward| keel_vec(hip + forward));
        let foot_world_rot = pose.worlds[foot].rotation_quat();

        let mut scene = Scene::new(pose, &[]).ok_or(initial_drift_m)?;
        let limb = TwoBoneIk::new(
            &scene.skeleton,
            joint(upper).ok_or(initial_drift_m)?,
            joint(lower).ok_or(initial_drift_m)?,
            joint(foot).ok_or(initial_drift_m)?,
        )
        .map_err(|_| initial_drift_m)?;
        let report = IkRig::new(&scene.skeleton).solve_two_bone(
            &limb,
            &mut scene.pose,
            keel_vec(target),
            pole,
            Some(keel_quat(foot_world_rot)),
        );
        if !report.error.is_finite() {
            return Err(initial_drift_m);
        }
        let before = [pose.locals[upper].rotation, pose.locals[lower].rotation];
        blend_back(pose, &scene, upper, before[0], blend);
        blend_back(pose, &scene, lower, before[1], blend);
        recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, upper);
        // The foot keeps its world orientation however far the blend moved the shin.
        let shin_rot = pose.worlds[lower].rotation_quat();
        pose.locals[foot].rotation = (shin_rot.inverse() * foot_world_rot).normalized();
        recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, foot);
        Ok(TwoBoneIkOutcome {
            applied: true,
            blend,
            initial_drift_m,
            final_error_m: (target_ankle_world - ankle_world(pose)).length(),
        })
    }
}

impl IkSolver for KeelIkSolver {
    fn backend(&self) -> IkBackend {
        IkBackend::Keel
    }

    fn solve_arm(
        &self,
        pose: &mut IkPose<'_>,
        target_palm_world: Vec3,
        config: TwoBoneIkConfig,
    ) -> TwoBoneIkOutcome {
        Self::arm(pose, target_palm_world, config).unwrap_or_else(unapplied_outcome)
    }

    fn solve_leg(
        &self,
        pose: &mut IkPose<'_>,
        target_ankle_world: Vec3,
        pole_forward_world: Vec3,
        config: LegIkConfig,
    ) -> TwoBoneIkOutcome {
        Self::leg(pose, target_ankle_world, pole_forward_world, config)
            .unwrap_or_else(unapplied_outcome)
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
        let mut scene = Scene::new(pose, &[])?;
        let mut feet = Vec::with_capacity(2);
        for (side, [thigh, shin, foot]) in [LegSide::Left, LegSide::Right].into_iter().zip(legs) {
            let leg_length = (pose.worlds[shin].translation() - pose.worlds[thigh].translation())
                .length()
                + (pose.worlds[foot].translation() - pose.worlds[shin].translation()).length();
            let forward = knee_forward(pose.profile, pose.worlds, leg_bones(side).0);
            feet.push(FootLeg {
                limb: TwoBoneIk::new(&scene.skeleton, joint(thigh)?, joint(shin)?, joint(foot)?)
                    .ok()?,
                sole_height: rig_request.sole_height,
                knee_forward: Some(keel_vec(forward * (KNEE_POLE_REACH * leg_length))),
            });
        }
        let mut placement = FootPlacement::new(FootPlacementDesc {
            pelvis: joint(hips)?,
            legs: feet,
            up: keel_vec(rig_request.up),
            probe_above: rig_request.probe_above,
            probe_below: rig_request.probe_below,
            max_pelvis_offset: rig_request.max_pelvis_offset,
            max_foot_offset: rig_request.max_foot_offset,
            max_slope: rig_request.max_slope_rad,
            pelvis_smoothing: 0.0,
            foot_smoothing: 0.0,
            align_to_ground: rig_request.align_to_ground,
        });
        let placed = pose.placed;
        let per_metre = rig_request.per_metre;
        let probe = |origin: KeelVec3, _down: KeelVec3, max_distance: f32| {
            rig_ground_hit(
                ground,
                &placed,
                &inverse,
                rig_vec(origin),
                max_distance,
                per_metre,
            )
            .map(|(_, rig)| GroundHit {
                point: keel_vec(rig.point),
                normal: keel_vec(rig.normal),
            })
        };
        let report = placement.solve(
            &mut IkRig::new(&scene.skeleton),
            &mut scene.pose,
            KeelMat4::IDENTITY,
            &probe,
            &[],
            0.0,
        );
        pose.locals[hips].translation = Vec3::from_array(scene.pose.locals[hips].translation);
        for node in legs.into_iter().flatten() {
            pose.locals[node].rotation = scene.rotation(node);
        }
        recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, hips);
        let plant = |index: usize| -> Option<FootPlant> {
            let foot = report.feet.get(index)?;
            let contact = foot.hit.and_then(|hit| {
                Some(GroundContact {
                    point: placed.transform_point(rig_vec(hit.point)),
                    normal: placed.transform_vector(rig_vec(hit.normal)).normalized()?,
                })
            });
            Some(FootPlant {
                contact,
                offset_m: foot.offset / per_metre,
                ankle_world: placed.transform_point(rig_vec(foot.ankle)),
                error_m: foot.error / per_metre,
            })
        };
        Some(FootPlacementOutcome {
            pelvis_offset_m: report.pelvis_offset / per_metre,
            left: plant(0)?,
            right: plant(1)?,
        })
    }

    fn aim(&self, pose: &mut IkPose<'_>, request: &AimIkRequest<'_>) -> AimIkOutcome {
        let unapplied = AimIkOutcome {
            applied: false,
            initial_error_deg: 0.0,
            final_error_deg: 0.0,
            iterations: 0,
        };
        let Some(setup) = AimSetup::new(pose, request) else {
            return unapplied;
        };
        let unapplied = AimIkOutcome {
            initial_error_deg: setup.initial_error_deg,
            final_error_deg: setup.initial_error_deg,
            ..unapplied
        };
        // The virtual tip: the aim bone's front, as far ahead as the target.
        let unit_reach = pose.worlds[setup.aim_node]
            .transform_vector(setup.front_local)
            .length();
        if unit_reach <= 1e-9 {
            return unapplied;
        }
        let tip_place = setup.front_local * (setup.reach / unit_reach);
        let Some(mut scene) = Scene::new(pose, &[(setup.aim_node, tip_place)]) else {
            return unapplied;
        };
        let Some(mut joints) = setup
            .nodes
            .iter()
            .map(|&node| joint(node))
            .collect::<Option<Vec<u16>>>()
        else {
            return unapplied;
        };
        let Some(tip) = joint(pose.rig.len()) else {
            return unapplied;
        };
        joints.push(tip);
        let Ok(mut chain) = IkChain::new(&scene.skeleton, &joints) else {
            return unapplied;
        };
        let limit = request.max_turn_per_bone_deg.to_radians().clamp(0.0, PI);
        for (index, axis) in setup.bone_axes(pose.worlds).into_iter().enumerate() {
            chain = chain.with_limit(
                index,
                JointLimit::ConeTwist {
                    axis: keel_vec(axis),
                    cone: limit,
                    twist_min: -limit,
                    twist_max: limit,
                },
            );
        }
        let report = IkRig::new(&scene.skeleton).solve_ccd(
            &chain,
            &mut scene.pose,
            keel_vec(setup.target),
            &CcdParams {
                max_iterations: request.max_iterations,
                tolerance: setup.reach * request.tolerance_deg.to_radians(),
                max_step: FRAC_PI_4,
            },
        );
        if !report.error.is_finite() {
            return unapplied;
        }
        for &node in &setup.nodes {
            pose.locals[node].rotation = scene.rotation(node);
        }
        recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, setup.nodes[0]);
        AimIkOutcome {
            applied: true,
            initial_error_deg: setup.initial_error_deg,
            final_error_deg: setup.error_deg(pose.worlds),
            iterations: report.iterations,
        }
    }

    fn enforce_limits(&self, pose: &mut StandardPose) {
        // The collarbones' box of reach has no Keel joint limit (its cone is round): both
        // backends share this crate's clamp.
        clamp_collarbones(pose);
        for (bone, axis, most_deg) in HUMAN_HINGES {
            let turn = pose.rotation(bone);
            let finite = [turn.x, turn.y, turn.z, turn.w]
                .iter()
                .all(|part| part.is_finite());
            let limit = JointLimit::Hinge {
                axis: keel_vec(axis),
                min: 0.0,
                max: most_deg.to_radians(),
            };
            let kept = if finite {
                rig_quat(limit.clamp(keel_quat(turn)))
            } else {
                Quat::IDENTITY
            };
            pose.set_rotation(bone, kept);
        }
    }
}
