use df_rig::{Mat4, Quat, StandardBone, Transform, Vec3};

use super::engine::FootPlacementEngine;
use super::geometry::body_mass;
use super::types::{FootPlacementFrame, LegNodes, Plan};
use crate::pacing::{GRADE_REACH_SHARE, ground_grade};

/// How much of an arm's swing and elbow bend a slowed gait lets go, per share of stride lost,
/// and the most it lets go: a climber's arms swing less and hang straighter.
const ARM_RELAX_PER_SLOWDOWN: f32 = 1.2;
const ARM_RELAX_MOST: f32 = 0.7;

impl FootPlacementEngine {
    /// The pelvis offset between the planted feet's heights, and the highest offset that keeps
    /// every planted hip within reach of its ankle.
    pub(super) fn pelvis_target(
        &self,
        placed: &Mat4,
        worlds: &[Mat4],
        legs: &[&LegNodes; 2],
        plans: &[Plan; 2],
    ) -> (f32, f32) {
        // Only planted feet carry the body: a swinging foot out of reach stays out of reach
        // rather than pulling the pelvis down after it. The pelvis sits between its planted
        // feet's heights, as a climber straightens the lower leg and bends the upper one; the
        // ceiling below keeps the lower foot within reach.
        let (offset_sum, offset_count) = plans
            .iter()
            .filter(|plan| plan.planted)
            .fold((0.0_f32, 0_u32), |(sum, count), plan| {
                (sum + (plan.target.y - plan.animated_ankle.y), count + 1)
            });
        // In flight the body follows the animation's own arc, at the legs' rates.
        let desired = if offset_count == 0 {
            0.0
        } else {
            offset_sum / offset_count as f32
        };
        let mut ceiling = f32::MAX;
        for (leg, plan) in legs.iter().zip(plans).filter(|(_, plan)| plan.planted) {
            let hip = placed.transform_point(worlds[leg.upper].translation());
            let knee = placed.transform_point(worlds[leg.lower].translation());
            let length = (knee - hip).length() + (plan.animated_ankle - knee).length();
            let reach = length * self.config.max_reach_share;
            let across = Vec3::new(plan.target.x - hip.x, 0.0, plan.target.z - hip.z).length();
            let most_drop = (reach * reach - across * across).max(0.0).sqrt();
            ceiling = ceiling.min(plan.target.y + most_drop - hip.y);
        }
        let desired = if desired.is_finite() { desired } else { 0.0 };
        let ceiling = if ceiling.is_finite() {
            ceiling
        } else {
            f32::MAX
        };
        (desired.min(ceiling), ceiling)
    }

    pub(super) fn spring_pelvis(&mut self, desired: f32, dt_s: f32) {
        if !self.started || dt_s <= 0.0 {
            self.pelvis_offset_m = desired;
            self.pelvis_velocity = 0.0;
            return;
        }
        let stiffness = self.config.pelvis_stiffness.max(1.0);
        let damping = 2.0 * stiffness.sqrt();
        let acceleration =
            stiffness * (desired - self.pelvis_offset_m) - damping * self.pelvis_velocity;
        self.pelvis_velocity = (self.pelvis_velocity + acceleration * dt_s).clamp(
            -self.config.pelvis_drop_m_s * self.size,
            self.config.pelvis_rise_m_s * self.size,
        );
        self.pelvis_offset_m += self.pelvis_velocity * dt_s;
    }

    /// Leans the trunk so the centre of mass moves over the uphill foot on a grade: the body's
    /// centre of mass (from segment masses) should stand `balance_grade_share` of its height
    /// times the grade's tangent ahead of where the animation (made on level ground) holds it,
    /// and the upper body, pivoting at the lower spine, carries it there. The lean follows on a
    /// critically damped spring; the head turns back by half of it to keep the eyes level, and
    /// the upper arms by all of it so they still hang and swing as animated.
    pub(super) fn balance_trunk(
        &mut self,
        frame: &FootPlacementFrame<'_>,
        placed: &Mat4,
        front: Vec3,
        dt_s: f32,
        locals: &mut [Transform],
        worlds: &mut Vec<Mat4>,
    ) {
        let (Some(spine), Some(chest)) = (
            frame.profile.node(StandardBone::Spine),
            frame.profile.node(StandardBone::Chest),
        ) else {
            return;
        };
        let Some(mass) = body_mass(frame.profile, worlds, placed) else {
            return;
        };
        let hips = placed.transform_point(
            frame
                .profile
                .node(StandardBone::Hips)
                .map_or(Vec3::ZERO, |hips| worlds[hips].translation()),
        );
        let reach_m = GRADE_REACH_SHARE * frame.profile.hip_height_m() * mass.scale;
        let grade = ground_grade(frame.terrain, hips, front, reach_m);
        let com_height_m =
            mass.whole.y - frame.terrain.sample(mass.whole.x, mass.whole.z).height_y_m;
        let shift_m = self.config.balance_grade_share * com_height_m.max(0.0) * grade;
        let pivot = placed.transform_point(worlds[spine].translation());
        let lever_m = (mass.upper.y - pivot.y).max(0.05);
        let goal = (shift_m / (mass.upper_share * lever_m))
            .clamp(-1.0, 1.0)
            .asin()
            .clamp(
                -self.config.lean_back_limit_rad,
                self.config.lean_forward_limit_rad,
            );
        if !self.started || dt_s <= 0.0 {
            self.lean_rad = goal;
            self.lean_velocity = 0.0;
        } else {
            let stiffness = self.config.lean_stiffness.max(1.0);
            let acceleration =
                stiffness * (goal - self.lean_rad) - 2.0 * stiffness.sqrt() * self.lean_velocity;
            self.lean_velocity += acceleration * dt_s;
            self.lean_rad += self.lean_velocity * dt_s;
        }
        // Forward is a turn about the figure's right-to-left axis that carries up toward front.
        let axis = Vec3::UP
            .cross(front)
            .normalized()
            .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
        let placed_rotation = placed.rotation_quat();
        let turn_rig = |radians: f32| {
            (placed_rotation.inverse() * Quat::from_axis_angle(axis, radians) * placed_rotation)
                .normalized()
        };
        // The arms hang and swing under gravity, not with the trunk: each upper arm turns back
        // by the whole lean so it keeps the animation's swing in the world.
        let bone = |bone| frame.profile.node(bone);
        let mut worlds_dirty = false;
        if self.lean_rad.abs() > 1e-6 {
            for (node, share) in [
                (Some(spine), 0.6),
                (Some(chest), 0.4),
                (bone(StandardBone::Head), -0.5),
                (bone(StandardBone::LeftUpperArm), -1.0),
                (bone(StandardBone::RightUpperArm), -1.0),
            ] {
                let Some(node) = node else {
                    continue;
                };
                if worlds_dirty {
                    frame.rig.world_matrices(locals, worlds);
                }
                let node_world = worlds[node].rotation_quat();
                let parent_world = frame
                    .rig
                    .parent(node)
                    .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
                locals[node].rotation =
                    (parent_world.inverse() * turn_rig(self.lean_rad * share) * node_world)
                        .normalized();
                worlds_dirty = true;
            }
        }
        // A slowed gait swings its arms less and lets the elbows hang straighter.
        let stride_scale = if frame.stride_scale.is_finite() {
            frame.stride_scale
        } else {
            1.0
        };
        let relax = ((1.0 - stride_scale) * ARM_RELAX_PER_SLOWDOWN).clamp(0.0, ARM_RELAX_MOST);
        if relax > 0.0 {
            let turn_toward =
                |locals: &mut [Transform], worlds: &[Mat4], node: usize, turn: Quat| {
                    let parent_world = frame
                        .rig
                        .parent(node)
                        .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
                    locals[node].rotation =
                        (parent_world.inverse() * turn * worlds[node].rotation_quat()).normalized();
                };
            let arms = [
                (
                    StandardBone::LeftUpperArm,
                    StandardBone::LeftLowerArm,
                    StandardBone::LeftHand,
                ),
                (
                    StandardBone::RightUpperArm,
                    StandardBone::RightLowerArm,
                    StandardBone::RightHand,
                ),
            ];
            for (upper, lower, hand) in arms {
                let (Some(upper), Some(lower), Some(hand)) = (bone(upper), bone(lower), bone(hand))
                else {
                    continue;
                };
                // The swing: the upper arm's pitch from hanging straight down, in the world.
                if worlds_dirty {
                    frame.rig.world_matrices(locals, worlds);
                    worlds_dirty = false;
                }
                let world = |node: usize| placed.transform_point(worlds[node].translation());
                let arm = world(lower) - world(upper);
                let pitch = arm.dot(front).atan2(-arm.y);
                turn_toward(locals, worlds, upper, turn_rig(pitch * relax));
                // The elbow: the forearm turns toward the upper arm's line.
                frame.rig.world_matrices(locals, worlds);
                let bone_at = |node: usize| worlds[node].translation();
                let (Some(upper_line), Some(forearm)) = (
                    (bone_at(lower) - bone_at(upper)).normalized(),
                    (bone_at(hand) - bone_at(lower)).normalized(),
                ) else {
                    continue;
                };
                let bend = forearm.dot(upper_line).clamp(-1.0, 1.0).acos();
                if let Some(hinge) = forearm.cross(upper_line).normalized() {
                    turn_toward(
                        locals,
                        worlds,
                        lower,
                        Quat::from_axis_angle(hinge, bend * relax),
                    );
                    worlds_dirty = true;
                }
            }
        }
        if worlds_dirty {
            frame.rig.world_matrices(locals, worlds);
        }
    }

    /// Tilts `leg`'s foot toward its ground's normal, returning the applied pitch and roll.
    #[allow(clippy::too_many_arguments, reason = "one foot's inputs")]
    pub(super) fn tilt_foot(
        &mut self,
        frame: &FootPlacementFrame<'_>,
        leg: &LegNodes,
        index: usize,
        plan: &Plan,
        front: Vec3,
        dt_s: f32,
        locals: &mut [Transform],
        worlds: &mut Vec<Mat4>,
    ) -> (f32, f32) {
        let side = Vec3::UP
            .cross(front)
            .normalized()
            .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
        let normal = plan.ground.normal;
        let pitch_goal = (-normal.dot(front)).atan2(normal.y).clamp(
            -self.config.ankle_pitch_limit_rad,
            self.config.ankle_pitch_limit_rad,
        ) * plan.tilt_weight;
        let roll_goal = (-normal.dot(side)).atan2(normal.y).clamp(
            -self.config.ankle_roll_limit_rad,
            self.config.ankle_roll_limit_rad,
        ) * plan.tilt_weight;
        let state = &mut self.feet[index];
        let follow = if self.started && dt_s > 0.0 {
            1.0 - (-self.config.tilt_rate * dt_s).exp()
        } else {
            1.0
        };
        state.pitch_rad += (pitch_goal - state.pitch_rad) * follow;
        state.roll_rad += (roll_goal - state.roll_rad) * follow;
        let (pitch, roll) = (state.pitch_rad, state.roll_rad);
        let placed_rotation = frame.figure_placed.rotation_quat();
        let tilt_world = Quat::from_axis_angle(front, roll) * Quat::from_axis_angle(side, -pitch);
        let tilt_rig = (placed_rotation.inverse() * tilt_world * placed_rotation).normalized();
        let foot_world = worlds[leg.foot].rotation_quat();
        let parent_world = frame
            .rig
            .parent(leg.foot)
            .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
        locals[leg.foot].rotation = (parent_world.inverse() * tilt_rig * foot_world).normalized();
        frame.rig.world_matrices(locals, worlds);
        (pitch, roll)
    }
}
