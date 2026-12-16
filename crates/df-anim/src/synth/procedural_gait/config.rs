//! Tuning constants and small math/indexing helpers shared across the procedural gait planner.
use std::f32::consts::PI;

use df_rig::{StandardBone, Vec3};

use super::Footstep;
use crate::synth::params::Side;

/// How often [`super::GaitCycle::of_clip`] samples a clip, a second (the imported clips' rate),
/// and the last share of a cycle over which it closes a clip's loop.
pub(super) const CLIP_SAMPLES_PER_S: f32 = 30.0;
pub(super) const SEAM_SHARE: f32 = 0.25;

/// The most one step may climb or drop from the other foot's ground, as a share of the leg: a
/// walk takes a stair a tread at a time, a run may bound up two.
pub(super) const STEP_RISE_SHARE: f32 = 0.5;
pub(super) const RUN_STEP_RISE_SHARE: f32 = 0.6;

/// How much longer a step takes, and how much shorter it is, per leg length it climbs or drops.
pub(super) const CLIMB_STEP_SLOWING: f32 = 1.1;
pub(super) const RUN_CLIMB_STEP_SLOWING: f32 = 0.3;
pub(super) const CLIMB_STEP_SHORTENING: f32 = 1.5;
pub(super) const RUN_CLIMB_STEP_SHORTENING: f32 = 1.5;

/// How a slowed step shortens: its length goes with this power of its speed's share. A run
/// keeps its cadence (its stride takes most of a change of speed), and a walk driven over its
/// clip's speed quickens more than it lengthens (its legs are already near their reach).
pub(super) const SPEED_STRIDE_POWER: f32 = 0.6;
pub(super) const RUN_SPEED_STRIDE_POWER: f32 = 0.8;
pub(super) const FAST_WALK_STRIDE_POWER: f32 = 0.2;

/// Each level of a walk's and of a run's speed, as shares of its clip's own (the stroll, the
/// walk and the brisk walk; the jog, the run and the sprint), and the most of its clip's speed
/// a gait is driven to.
pub(super) const WALK_LEVEL_SHARES: [f32; 3] = [0.62, 1.0, 1.3];
pub(super) const RUN_LEVEL_SHARES: [f32; 3] = [0.62, 1.0, 1.25];
pub(super) const MOST_SPEED_SHARE: f32 = 1.35;

/// How fast a figure leaves and comes to a stand, as a share of its walk clip's speed (its
/// first and last steps), and how fast a paced figure gains and loses speed unless told, in
/// metres a second squared.
pub(super) const STAND_SPEED_SHARE: f32 = 0.5;
pub(super) const PACED_ACCELERATION_M_S2: f32 = 2.5;
pub(super) const PACED_DECELERATION_M_S2: f32 = 3.5;

/// How far the hips give toward an even pace where the pace changes between steps (the body
/// sits back of its feet as it brakes and ahead of them as it gains): the share of the way
/// from where the clip has them as a foot lands to midway between the landings either side.
pub(super) const HIPS_PACE_EASE_SHARE: f32 = 0.5;

/// How far from the fastest walk's speed to the slowest run's the walk turns into the run.
pub(super) const GAIT_CHANGE_SHARE: f32 = 0.2;

/// How long a walk that came to a stand holds it, in seconds.
pub(super) const STAND_SETTLE_S: f32 = 0.3;

/// The trunk's lean per metre a second squared the figure gains (back as it brakes) and per
/// metre a second a run goes over the fastest walk, in degrees, and the most of the first.
pub(super) const LEAN_PER_ACCEL_DEG: f32 = 3.0;
pub(super) const MOST_ACCEL_LEAN_DEG: f32 = 11.0;

/// Likewise back against braking (a braking runner sits back further than a starting one
/// leans in).
pub(super) const LEAN_PER_BRAKING_DEG: f32 = 7.0;
pub(super) const MOST_BRAKING_LEAN_DEG: f32 = 18.0;
pub(super) const LEAN_PER_RUN_SPEED_DEG: f32 = 2.0;

/// The trunk's further lean per share a run's effort goes over the run clip's speed, in degrees
/// (a sprint drives forward; a run at the clip's pace does not).
pub(super) const LEAN_PER_SPRINT_SHARE_DEG: f32 = 28.0;

/// How many steps from where a walk stops its steps start sharing what is left of the way, and
/// how much longer than a step here one of them may be before another step is taken instead.
pub(super) const STOP_SHARING_STEPS: f32 = 6.0;
pub(super) const STOP_LONGER_STEP_SHARE: f32 = 0.25;

/// The share of a swing out of or into a stand over which the foot's lift eases.
pub(super) const STAND_SWING_EASE_SHARE: f32 = 0.35;

/// How the arms' swing goes with the pace's share of the clip's speed (a power of it), the
/// least and the most of it, and the bones it turns.
pub(super) const ARM_SWING_POWER: f32 = 0.7;
pub(super) const LEAST_ARM_SWING_SHARE: f32 = 0.6;
pub(super) const MOST_ARM_SWING_SHARE: f32 = 1.4;

/// How much wider the arms swing per share the effort goes over the clip's speed.
pub(super) const FAST_ARM_SWING_GAIN: f32 = 1.6;
pub(super) const ARM_BONES: [StandardBone; 6] = [
    StandardBone::LeftShoulder,
    StandardBone::LeftUpperArm,
    StandardBone::LeftLowerArm,
    StandardBone::RightShoulder,
    StandardBone::RightUpperArm,
    StandardBone::RightLowerArm,
];

/// Each leg's bones: `(upper, lower, foot, toes)`, left first then right.
pub(super) const LEG_BONES: [(StandardBone, StandardBone, StandardBone, StandardBone); 2] = [
    (
        StandardBone::LeftUpperLeg,
        StandardBone::LeftLowerLeg,
        StandardBone::LeftFoot,
        StandardBone::LeftToes,
    ),
    (
        StandardBone::RightUpperLeg,
        StandardBone::RightLowerLeg,
        StandardBone::RightFoot,
        StandardBone::RightToes,
    ),
];

/// How many samples every cycle is laid out on inside a plan: the left foot lands at 0, the
/// right half way, so two gaits share one clock.
pub(super) const CANON_SAMPLES: usize = 32;

/// The least change of level that counts as a step up or down, how far the ground under a
/// sole may stray from one plane, how finely a stride is searched back for a foothold, and how
/// far the toes stop short of whatever rises ahead, in metres for the standard figure
/// (`FIGURE_HIP_HEIGHT_M` at the hips): a figure of another size has each by its own size
/// (see `Body::sized`).
pub(super) const LEVEL_STEP_M: f32 = 0.02;
pub(super) const SOLE_PLANE_M: f32 = 0.015;
pub(super) const FOOTHOLD_SEARCH_M: f32 = 0.02;
pub(super) const TOE_GAP_M: f32 = 0.02;

/// The shortest step and the longest a foot may reach for a foothold, as shares of the leg;
/// the sole's reach behind the ankle and past the toe joint, as shares of the ankle-to-toe length.
pub(super) const SHORTEST_STEP_SHARE: f32 = 0.2;

/// The least a foot lands aside of the way, as a share of the leg; the slope under which a
/// foothold is a level tread; and the most a planted foot's heel rises, in degrees.
pub(super) const LEAST_STEP_WIDTH_SHARE: f32 = 0.035;
pub(super) const LEVEL_TREAD_DEG: f32 = 2.0;
pub(super) const MOST_HEEL_RISE_DEG: f32 = 55.0;

/// How near where it then stands a clip's ankle is, as a share of the leg, once it has landed.
pub(super) const ARRIVED_SHARE: f32 = 0.05;
pub(super) const LONGEST_STEP_SHARE: f32 = 0.9;
pub(super) const HEEL_SHARE: f32 = 0.45;
pub(super) const TIP_SHARE: f32 = 0.7;

/// How far behind the toe joint the ball of the foot reaches, as a share of the ankle-to-toe
/// length: what of a sole a tread shorter than it must carry.
pub(super) const BALL_SHARE: f32 = 0.3;

/// A swinging sole's margin over anything under it, in metres for the standard figure (by
/// its size for another, like the distances above); how many shares of a swing's
/// time its lift is planned at, and over how many of them a lift eases in and out; and how
/// fast a foot stepping up starts across the ground, as a share of its even pace.
pub(super) const SOLE_MARGIN_M: f32 = 0.03;
pub(super) const LIFT_SAMPLES: usize = 24;
pub(super) const LIFT_SPREAD: usize = 6;

/// How many finer places each side of a lift sample the sole is checked at.
pub(super) const LIFT_FINER: i32 = 3;
pub(super) const LATE_SWING_SHARE: f32 = 0.35;

/// The least of its height a shortened swing keeps.
pub(super) const LEAST_SWING_HEIGHT_SHARE: f32 = 0.35;

/// A knee's hinge in its thigh's standard frame (a positive turn folds the shin back), and how
/// near straight a leg is posed, as a share of its full length.
pub(super) const KNEE_AXIS: Vec3 = Vec3::new(1.0, 0.0, 0.0);
// Reserve a small amount of flexion at full reach. An overextended
// two-link leg otherwise snaps from straight into its swing in one frame.
pub(super) const LEG_REACH_SHARE: f32 = 0.993;

/// How far a leg may reach, as a share of its length, and how the hips' drop to keep it there
/// is sampled and spread, in seconds; the most the hips drop, as a share of the leg.
pub(super) const REACH_SHARE: f32 = 0.995;

/// Likewise in a run, whose legs never lock straight: at the speed its hips leave a planted
/// foot, a leg at its full reach is straight for one frame and bent the next.
pub(super) const RUN_REACH_SHARE: f32 = 0.97;
pub(super) const DROP_SAMPLE_S: f32 = 1.0 / 240.0;
pub(super) const DROP_SPREAD_S: f32 = 0.2;
pub(super) const MOST_DROP_SHARE: f32 = 0.3;

/// The trunk's lean per unit of grade, in degrees, and the foot pitch below which a planted
/// foot is simply flat.
pub(super) const LEAN_PER_GRADE_DEG: f32 = 20.0;
pub(super) const FLAT_FOOT_DEG: f32 = 3.0;

/// A level step shorter than this share of its stride is a stutter, shared out over the steps
/// before it unless that would shorten them below the second share.
pub(super) const STUTTER_SHARE: f32 = 0.75;
pub(super) const LEAST_SHARED_SCALE: f32 = 0.6;

/// How far either side of a footstep the ground under the hips eases from one slope to the
/// next, as a share of a step, and the shortest stride (as a share of the clip's) the hips'
/// dip between steps still shrinks to.
pub(super) const HIPS_GROUND_EASE_SHARE: f32 = 0.5;

/// How far behind themselves the hips take their ground from, as a share of how far they are
/// behind a landing foot: the body rises onto a step after its foot is on it.
pub(super) const HIPS_RISE_LAG_SHARE: f32 = 0.4;
pub(super) const LEAST_BOB_STRIDE: f32 = 0.4;

/// How far one sample of a clip's hips may stand off its neighbours before it is taken for a
/// glitch, as a share of the hip height.
pub(super) const SPIKE_SHARE: f32 = 0.015;

/// A value two gaits' tracks are mixed in.
pub(super) trait Mix: Copy {
    fn mix(self, other: Self, share: f32) -> Self;
}

impl Mix for f32 {
    fn mix(self, other: Self, share: f32) -> Self {
        self + (other - self) * share
    }
}

impl Mix for Vec3 {
    fn mix(self, other: Self, share: f32) -> Self {
        self + (other - self) * share
    }
}

/// Smooth 0-to-1 ease with zero slope and curvature at both ends.
pub(super) fn smootherstep(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * share * (share * (share * 6.0 - 15.0) + 10.0)
}

/// Raised-cosine falloff from `1` at `0` to `0` at `>= 1`.
pub(super) fn raised_cosine(distance: f32) -> f32 {
    0.5 + 0.5 * (PI * distance.min(1.0)).cos()
}

/// Piecewise-linear lookup of `value(index)` against `steps[..].along` (clamped at both ends).
pub(super) fn sample_along(steps: &[Footstep], along: f32, value: impl Fn(usize) -> f32) -> f32 {
    let after = steps.partition_point(|step| step.along < along);
    match (after.checked_sub(1), steps.get(after)) {
        (Some(before), Some(next)) => {
            let span = (next.along - steps[before].along).max(1e-3);
            let share = (along - steps[before].along) / span;
            let start = value(before);
            start + (value(after) - start) * share
        }
        (None, Some(_)) => value(0),
        (Some(before), None) => value(before),
        (None, None) => 0.0,
    }
}

/// Upper-middle element of a non-empty `f32` slice (sorted in place with [`f32::total_cmp`]).
pub(super) fn median(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

pub(super) fn side_index(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}

pub(super) fn other(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    }
}
