use df_rig::{LegIkConfig, LegSide, Mat4, StandardBone, Transform, Vec3, solve_two_bone_leg_ik};

use super::geometry::{knee_pole, slewed, sole_heights};
use super::types::{
    FEET_HANDOVER_S, FootPlacementConfig, FootPlacementFrame, FootPlacementReport, FootReport,
    FootState, LegNodes, leg_nodes,
};
use crate::body::FIGURE_HIP_HEIGHT_M;
use crate::rotation::smoothstep;
use crate::terrain::TerrainSurface;

/// The per-figure solver (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct FootPlacementEngine {
    pub(super) config: FootPlacementConfig,
    pub(super) pelvis_offset_m: f32,
    pub(super) pelvis_velocity: f32,
    pub(super) lean_rad: f32,
    pub(super) lean_velocity: f32,
    pub(super) feet: [FootState; 2],
    /// Each knee's pole a frame ago, left then right.
    poles: [Option<Vec3>; 2],
    pub(super) started: bool,
    /// How much of the placement shows, 0 (the pose as animated: a body off its feet) to 1;
    /// `None` before the first frame.
    held_share: Option<f32>,
    /// How high the rig's ankle and toe joints stand over the ground at rest, in the rig's
    /// own units: its sole. Read from the rig on the first frame.
    pub(super) sole: Option<(f32, f32)>,
    /// The figure's size this frame: its hip height in the world over the standard figure's.
    pub(super) size: f32,
}

impl FootPlacementEngine {
    pub fn new(config: FootPlacementConfig) -> Self {
        Self {
            config,
            pelvis_offset_m: 0.0,
            pelvis_velocity: 0.0,
            lean_rad: 0.0,
            lean_velocity: 0.0,
            feet: [FootState::default(); 2],
            poles: [None; 2],
            started: false,
            held_share: None,
            sole: None,
            size: 1.0,
        }
    }

    /// Forgets locks, tilts and the pelvis spring (after a teleport or a cut).
    pub fn reset(&mut self) {
        *self = Self::new(self.config);
    }

    pub fn pelvis_offset_m(&self) -> f32 {
        self.pelvis_offset_m
    }

    /// Places the feet of `frame`'s pose on its terrain, writing the rig's node `locals` and
    /// rig-space `worlds` (see the module). A rig without both legs is left as animated.
    pub fn solve(
        &mut self,
        frame: FootPlacementFrame<'_>,
        locals: &mut Vec<Transform>,
        worlds: &mut Vec<Mat4>,
    ) -> FootPlacementReport {
        let dt_s = if frame.dt_s.is_finite() {
            frame.dt_s.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let placed = frame.figure_placed;
        let scale = Vec3::new(placed.0[0], placed.0[1], placed.0[2])
            .length()
            .max(1e-4);
        let (Some(left), Some(right)) = (
            leg_nodes(frame.profile, LegSide::Left),
            leg_nodes(frame.profile, LegSide::Right),
        ) else {
            frame.profile.pose_locals(frame.rig, frame.pose, locals);
            frame.rig.world_matrices(locals, worlds);
            return self.untouched(&placed, worlds, frame.terrain);
        };
        if self.sole.is_none() {
            self.sole = Some(sole_heights(frame.rig, frame.profile).unwrap_or((0.0, 0.0)));
        }
        let hip_height_world_m = (frame.profile.hip_height_m() * scale).max(1e-4);
        let size = hip_height_world_m / FIGURE_HIP_HEIGHT_M;
        frame.profile.pose_locals(frame.rig, frame.pose, locals);
        frame.rig.world_matrices(locals, worlds);
        // A body off its feet is let go of over the hand-over, and taken up again as slowly.
        let goal = if frame.off_feet { 0.0 } else { 1.0 };
        let was = self.held_share.unwrap_or(goal);
        let most = dt_s / FEET_HANDOVER_S;
        let held_share = was + (goal - was).clamp(-most, most);
        self.held_share = Some(held_share);
        if held_share <= 0.0 {
            // Wholly let go: the feet are planted afresh when the body is back on them.
            let sole = self.sole;
            self.reset();
            self.sole = sole;
            self.held_share = Some(0.0);
            return self.untouched(&placed, worlds, frame.terrain);
        }
        self.size = size;
        let animated = (held_share < 1.0).then(|| locals.clone());
        let root_y = placed.translation().y;
        let front = self.figure_front(&frame, &placed, worlds);
        let plans = [
            self.plan_foot(&frame, &left, 0, frame.phases.left, root_y, front, worlds),
            self.plan_foot(&frame, &right, 1, frame.phases.right, root_y, front, worlds),
        ];
        let (desired, ceiling) = self.pelvis_target(&placed, worlds, &[&left, &right], &plans);
        self.spring_pelvis(desired, dt_s);
        // The spring smooths, but a hip never waits on it to stay within reach of its foot.
        if self.pelvis_offset_m > ceiling {
            self.pelvis_offset_m = ceiling;
            self.pelvis_velocity = self.pelvis_velocity.min(0.0);
        }
        let mut lowered = frame.pose.clone();
        lowered.set_hips_travel(
            frame.pose.hips_travel()
                + Vec3::new(0.0, self.pelvis_offset_m / hip_height_world_m, 0.0),
        );
        frame.profile.pose_locals(frame.rig, &lowered, locals);
        frame.rig.world_matrices(locals, worlds);
        let mut reports = [None, None];
        for (index, (leg, plan)) in [(&left, &plans[0]), (&right, &plans[1])]
            .into_iter()
            .enumerate()
        {
            let hips_front = frame
                .profile
                .bone_front(StandardBone::Hips, worlds)
                .map_or(front, |hips_front| placed.transform_vector(hips_front));
            let pole = slewed(
                self.poles[index],
                knee_pole(
                    hips_front,
                    placed.transform_point(worlds[leg.upper].translation()),
                    placed.transform_point(worlds[leg.lower].translation()),
                    placed.transform_point(worlds[leg.foot].translation()),
                    plan.target,
                ),
                dt_s,
            );
            self.poles[index] = Some(pole);
            solve_two_bone_leg_ik(
                frame.rig,
                frame.profile,
                locals,
                worlds,
                &placed,
                plan.target,
                pole,
                LegIkConfig {
                    side: leg.side,
                    max_reach_share: self.config.max_reach_share,
                    ..LegIkConfig::default()
                },
            );
            let (pitch, roll) =
                self.tilt_foot(&frame, leg, index, plan, front, dt_s, locals, worlds);
            let ankle = placed.transform_point(worlds[leg.foot].translation());
            reports[index] = Some(FootReport {
                target_ankle: plan.target,
                ground: plan.ground,
                planted: plan.planted,
                ankle_pitch_rad: pitch,
                ankle_roll_rad: roll,
                ik_error_m: (ankle - plan.target).length(),
            });
        }
        self.balance_trunk(&frame, &placed, front, dt_s, locals, worlds);
        self.started = true;
        if let Some(animated) = animated {
            let share = smoothstep(held_share);
            for (local, animated) in locals.iter_mut().zip(&animated) {
                local.translation = animated.translation.lerp(local.translation, share);
                local.rotation = animated.rotation.slerp(local.rotation, share).normalized();
            }
            frame.rig.world_matrices(locals, worlds);
            // A body taken up again comes down onto the ground, never through it: a foot
            // the animation still carries lower than this rig's sole stands is held there.
            if !frame.off_feet {
                for leg in [&left, &right] {
                    self.hold_over_ground(&frame, leg, front, locals, worlds);
                }
            }
        }
        let [Some(left_report), Some(right_report)] = reports else {
            return self.untouched(&placed, worlds, frame.terrain);
        };
        let (lag_sum, lag_count) = plans
            .iter()
            .filter(|plan| plan.planted)
            .fold((0.0_f32, 0_u32), |(sum, count), plan| {
                (sum + plan.foothold_shift.dot(front), count + 1)
            });
        let foothold_lag_m = if lag_count == 0 {
            0.0
        } else {
            lag_sum / lag_count as f32
        };
        FootPlacementReport {
            pelvis_offset_m: self.pelvis_offset_m,
            trunk_lean_rad: self.lean_rad,
            foothold_lag_m,
            left: left_report,
            right: right_report,
        }
    }

    /// Raises a foot of the pose in `locals` and `worlds` that stands lower over the ground
    /// than the rig's own sole does at rest (its ankle, or its toe joint) by as much: the
    /// leg folds, the foot keeps its turn.
    fn hold_over_ground(
        &self,
        frame: &FootPlacementFrame<'_>,
        leg: &LegNodes,
        front: Vec3,
        locals: &mut [Transform],
        worlds: &mut [Mat4],
    ) {
        let placed = frame.figure_placed;
        let scale = Vec3::new(placed.0[0], placed.0[1], placed.0[2]).length();
        let (ankle_rest_m, toe_rest_m) = self.sole.unwrap_or((0.0, 0.0));
        let point = |node: usize| placed.transform_point(worlds[node].translation());
        let under = |at: Vec3, rest_m: f32| {
            frame.terrain.sample(at.x, at.z).height_y_m + rest_m * scale - at.y
        };
        let ankle = point(leg.foot);
        let sunk_m = leg
            .toes
            .map_or(0.0, |toes| under(point(toes), toe_rest_m))
            .max(under(ankle, ankle_rest_m));
        if sunk_m <= 0.0 {
            return;
        }
        let target = ankle + Vec3::new(0.0, sunk_m, 0.0);
        let hips_front = frame
            .profile
            .bone_front(StandardBone::Hips, worlds)
            .map_or(front, |hips_front| placed.transform_vector(hips_front));
        let pole = knee_pole(
            hips_front,
            point(leg.upper),
            point(leg.lower),
            ankle,
            target,
        );
        solve_two_bone_leg_ik(
            frame.rig,
            frame.profile,
            locals,
            worlds,
            &placed,
            target,
            pole,
            LegIkConfig {
                side: leg.side,
                max_reach_share: self.config.max_reach_share,
                ..LegIkConfig::default()
            },
        );
    }

    /// The figure's horizontal front in the world.
    fn figure_front(&self, frame: &FootPlacementFrame<'_>, placed: &Mat4, worlds: &[Mat4]) -> Vec3 {
        let front = frame
            .profile
            .bone_front(StandardBone::Hips, worlds)
            .map_or(Vec3::new(0.0, 0.0, 1.0), |front| {
                placed.transform_vector(front)
            });
        Vec3::new(front.x, 0.0, front.z)
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0))
    }

    fn untouched(
        &self,
        placed: &Mat4,
        worlds: &[Mat4],
        terrain: &dyn TerrainSurface,
    ) -> FootPlacementReport {
        let origin = placed.transform_point(worlds.first().map_or(Vec3::ZERO, Mat4::translation));
        let ground = terrain.sample(origin.x, origin.z);
        let foot = FootReport {
            target_ankle: origin,
            ground,
            planted: false,
            ankle_pitch_rad: 0.0,
            ankle_roll_rad: 0.0,
            ik_error_m: 0.0,
        };
        FootPlacementReport {
            pelvis_offset_m: 0.0,
            trunk_lean_rad: 0.0,
            foothold_lag_m: 0.0,
            left: foot,
            right: foot,
        }
    }
}
