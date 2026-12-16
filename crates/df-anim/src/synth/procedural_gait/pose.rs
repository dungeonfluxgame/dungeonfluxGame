//! Frame evaluation: blending clip poses, effort-scaled arm swing, grade/acceleration lean,
//! analytic two-link leg IK, and foot/toe world orientation.
use df_rig::{Mat4, Quat, Rig, RigProfile, StandardBone, StandardPose, Transform, Vec3};

use super::config::{
    ARM_BONES, ARM_SWING_POWER, FAST_ARM_SWING_GAIN, KNEE_AXIS, LEAN_PER_ACCEL_DEG,
    LEAN_PER_BRAKING_DEG, LEAN_PER_GRADE_DEG, LEAN_PER_RUN_SPEED_DEG, LEAN_PER_SPRINT_SHARE_DEG,
    LEAST_ARM_SWING_SHARE, LEG_BONES, MOST_ACCEL_LEAN_DEG, MOST_ARM_SWING_SHARE,
    MOST_BRAKING_LEAN_DEG, Mix, WALK_LEVEL_SHARES, side_index,
};
use super::{FootAt, ProceduralGait, ProceduralGaitFrame};
use crate::foot_placement::FootPhases;
use crate::synth::params::{HEAD_PITCH, Params, SIDES, SPINE_PITCH};

impl ProceduralGait {
    /// Poses the figure at `time_s`: writes the rig's node `locals` and `worlds` (under the
    /// returned placement).
    pub fn pose_at(
        &self,
        rig: &Rig,
        profile: &RigProfile,
        time_s: f32,
        locals: &mut Vec<Transform>,
        worlds: &mut Vec<Mat4>,
    ) -> ProceduralGaitFrame {
        let time_s = time_s.clamp(0.0, self.duration_s.max(0.0));
        let (step, share, clock) = self.clock_at(time_s);
        let body = &self.body;
        let (index, between) = self.gaits[0].sample(clock);
        let of = |gait: usize| self.poses[gait][index].blend(&self.poses[gait][index + 1], between);
        let mix = self.mix_at(step, share);
        let mut pose = of(0);
        if mix > 0.0 && self.poses.len() > 1 {
            pose = pose.blend(&of(1), mix.min(1.0));
        }
        // The body shows the effort: the pace this would be on the level, whatever a climb
        // leaves of it.
        let effort = |at: usize| {
            let at = at.min(self.steps.len() - 1);
            self.hips_speed[at] * self.climb_slowing(&self.steps, at)
        };
        let speed = effort(step) + (effort(step + 1) - effort(step)) * share;
        self.apply_arm_swing(&mut pose, speed, mix);
        let standing = self.stand_at(step, share);
        if let Some(stand) = self.stand.as_ref().filter(|_| standing > 0.0) {
            pose = pose.blend(stand, standing);
        }
        self.apply_trunk_lean(&mut pose, step, share, speed, mix);
        pose.set_hips_travel(Vec3::ZERO);
        let hips = self.hips_at(time_s) - Vec3::UP * self.drop_at(time_s);
        let root = hips - self.heading.rotate(body.hips_rest * body.scale);
        let figure_placed = Transform {
            translation: root,
            rotation: self.heading,
            scale: Vec3::splat(body.scale),
        }
        .matrix();
        profile.pose_locals(rig, &pose, locals);
        rig.world_matrices(locals, worlds);
        let feet = SIDES.map(|side| self.foot_at(side, time_s));
        self.solve_legs(profile, &mut pose, root, feet, worlds);
        profile.pose_locals(rig, &pose, locals);
        rig.world_matrices(locals, worlds);
        self.orient_feet(rig, profile, feet, locals, worlds);
        rig.world_matrices(locals, worlds);
        ProceduralGaitFrame {
            figure_placed,
            root,
            scale: body.scale,
            phases: FootPhases {
                left: feet[0].phase,
                right: feet[1].phase,
            },
        }
    }

    /// Scales the arm swing with effort: less at a pace slower than the clip's, wider above it.
    fn apply_arm_swing(&self, pose: &mut StandardPose, speed: f32, mix: f32) {
        let clip_speed = match self.speeds.get(1) {
            Some(run) if mix > 0.0 => self.speeds[0].mix(*run, mix.min(1.0)),
            _ => self.speeds[0],
        };
        let swing = (speed / clip_speed.max(1e-3)).max(0.0);
        let swing = if swing > 1.0 {
            1.0 + FAST_ARM_SWING_GAIN * (swing - 1.0)
        } else {
            swing.powf(ARM_SWING_POWER)
        }
        .clamp(LEAST_ARM_SWING_SHARE, MOST_ARM_SWING_SHARE);
        for bone in ARM_BONES {
            let mid = match self.arms_mid.get(1) {
                Some(run) if mix > 0.0 => self.arms_mid[0]
                    .rotation(bone)
                    .slerp(run.rotation(bone), mix.min(1.0)),
                _ => self.arms_mid[0].rotation(bone),
            };
            pose.set_rotation(bone, pose.rotation(bone).slerp(mid, 1.0 - swing));
        }
    }

    /// Leans the trunk into the grade, acceleration/braking, and running effort.
    fn apply_trunk_lean(
        &self,
        pose: &mut StandardPose,
        step: usize,
        share: f32,
        speed: f32,
        mix: f32,
    ) {
        let span_rate = |num: fn(&Self, usize, usize) -> f32,
                         den: fn(&Self, usize, usize) -> f32| {
            let rate = |at: usize| {
                let (before, after) = (at.saturating_sub(1), (at + 1).min(self.steps.len() - 1));
                num(self, before, after) / den(self, before, after).max(1e-3)
            };
            let start = rate(step);
            start + (rate(step + 1) - start) * share
        };
        let grade = span_rate(
            |gait, before, after| gait.steps[after].ground_y - gait.steps[before].ground_y,
            |gait, before, after| gait.steps[after].along - gait.steps[before].along,
        );
        let gain = span_rate(
            |gait, before, after| gait.hips_speed[after] - gait.hips_speed[before],
            |gait, before, after| gait.steps[after].contact_s - gait.steps[before].contact_s,
        );
        let over = (speed - WALK_LEVEL_SHARES[2] * self.speeds[0]).max(0.0);
        let lean_deg = LEAN_PER_GRADE_DEG * grade.clamp(-0.3, 0.8)
            + (LEAN_PER_ACCEL_DEG * gain.max(0.0)).min(MOST_ACCEL_LEAN_DEG)
            + (LEAN_PER_BRAKING_DEG * gain.min(0.0)).max(-MOST_BRAKING_LEAN_DEG)
            + (LEAN_PER_RUN_SPEED_DEG * over
                + LEAN_PER_SPRINT_SHARE_DEG
                    * (speed / self.speeds[self.speeds.len() - 1].max(1e-3) - 1.0).max(0.0))
                * self.running(mix);
        let mut lean = Params::zero();
        lean.set(SPINE_PITCH, lean_deg);
        lean.set(HEAD_PITCH, -0.6 * lean_deg);
        let lean = lean.build();
        for bone in [
            StandardBone::Spine,
            StandardBone::Chest,
            StandardBone::UpperChest,
            StandardBone::Neck,
            StandardBone::Head,
        ] {
            pose.turn(bone, lean.rotation(bone));
        }
    }

    /// Solves each leg to its planned ankle by its hip and a pure hinge at its knee so the
    /// joint guard (`df_rig::enforce_humanoid_limits`) leaves the pose unchanged.
    fn solve_legs(
        &self,
        profile: &RigProfile,
        pose: &mut StandardPose,
        root: Vec3,
        feet: [FootAt; 2],
        worlds: &[Mat4],
    ) {
        let hips_turn = pose.rotation(StandardBone::Hips);
        for (side, foot) in SIDES.into_iter().zip(feet) {
            let index = side_index(side);
            let (upper_bone, lower_bone, _, _) = LEG_BONES[index];
            let Some(joint) = profile.node(upper_bone) else {
                continue;
            };
            let in_figure = self.heading.inverse().rotate(foot.ankle - root)
                * (1.0 / self.body.scale.max(1e-6));
            let (thigh_turn, fold) = self
                .body
                .leg_turn(index, in_figure - worlds[joint].translation());
            pose.set_rotation(upper_bone, (hips_turn.inverse() * thigh_turn).normalized());
            pose.set_rotation(lower_bone, Quat::from_axis_angle(KNEE_AXIS, fold));
        }
    }

    /// Sets each foot and toes to face the way and pitch as planned, whatever the leg does.
    fn orient_feet(
        &self,
        rig: &Rig,
        profile: &RigProfile,
        feet: [FootAt; 2],
        locals: &mut Vec<Transform>,
        worlds: &mut Vec<Mat4>,
    ) {
        let pitched = |radians: f32| Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), radians);
        for (side, foot) in SIDES.into_iter().zip(feet) {
            let index = side_index(side);
            let (_, _, foot_bone, toes_bone) = LEG_BONES[index];
            let turns = [
                (foot_bone, pitched(foot.pitch) * self.body.foot_rest[index]),
                (
                    toes_bone,
                    pitched(foot.toes_pitch) * self.body.toes_rest[index],
                ),
            ];
            for (bone, rotation) in turns {
                let Some(node) = profile.node(bone) else {
                    continue;
                };
                rig.world_matrices(locals, worlds);
                let parent = rig
                    .parent(node)
                    .map_or(Quat::IDENTITY, |parent| worlds[parent].rotation_quat());
                locals[node].rotation = (parent.inverse() * rotation).normalized();
            }
        }
    }
}
