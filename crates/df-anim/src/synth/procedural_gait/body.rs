//! Rig-derived leg geometry, standing scale, and two-link analytic leg IK.
use df_rig::{KNEE_MAX_FLEXION_DEG, Quat, Rig, RigProfile, StandardBone, StandardPose, Vec3};

use super::config::{HEEL_SHARE, KNEE_AXIS, LEG_BONES, LEG_REACH_SHARE, TIP_SHARE, side_index};
use crate::body::FIGURE_HIP_HEIGHT_M;
use crate::synth::params::Side;

/// The rig's legs in the world at its standing scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Body {
    pub(super) scale: f32,
    /// The figure's size: its hip height over the standard figure's.
    pub(super) size: f32,
    /// The hips' rest position over the root, in the rig.
    pub(super) hips_rest: Vec3,
    pub(super) leg: f32,
    pub(super) ankle_height: f32,
    /// The ankle-to-toe joint, and how far the sole reaches behind the ankle and past the toe.
    pub(super) toe: Vec3,
    pub(super) heel_m: f32,
    pub(super) tip_m: f32,
    /// Each foot's and toes' rest orientation in the rig (flat on the ground, facing +Z).
    pub(super) foot_rest: [Quat; 2],
    pub(super) toes_rest: [Quat; 2],
    /// Each leg at rest in the rig: from the hip joint to the knee, and on to the ankle.
    pub(super) thigh: [Vec3; 2],
    pub(super) shin: [Vec3; 2],
}

impl Body {
    pub(super) fn of(rig: &Rig, profile: &RigProfile, hip_height_m: f32) -> Option<Self> {
        let mut locals = Vec::new();
        let mut worlds = Vec::new();
        profile.pose_locals(rig, &StandardPose::REST, &mut locals);
        rig.world_matrices(&locals, &mut worlds);
        let at = |bone| profile.node(bone).map(|node| worlds[node].translation());
        let facing = |bone| {
            profile
                .node(bone)
                .map_or(Quat::IDENTITY, |node| worlds[node].rotation_quat())
        };
        let hips = at(StandardBone::Hips)?;
        let scale = hip_height_m.max(0.1) / profile.hip_height_m().max(1e-3);
        let mut leg = 0.0;
        let mut ankle_height = 0.0;
        let mut toe = Vec3::ZERO;
        let mut toes = 0.0;
        let (mut thigh, mut shin) = ([Vec3::ZERO; 2], [Vec3::ZERO; 2]);
        for (side, (upper, lower, foot, toes_bone)) in LEG_BONES.into_iter().enumerate() {
            let (hip, knee, ankle) = (at(upper)?, at(lower)?, at(foot)?);
            (thigh[side], shin[side]) = (knee - hip, ankle - knee);
            leg += 0.5 * ((knee - hip).length() + (ankle - knee).length());
            ankle_height += 0.5 * ankle.y;
            if let Some(tip) = at(toes_bone) {
                toe = toe + (tip - ankle);
                toes += 1.0;
            }
        }
        // The toe joint straight ahead of the ankle, on the ground side of it.
        let toe = if toes > 0.0 {
            let toe = toe * (1.0 / toes);
            Vec3::new(0.0, toe.y, toe.z.abs().max(0.02))
        } else {
            Vec3::new(0.0, -0.5 * ankle_height, 0.16 * leg)
        };
        Some(Self {
            scale,
            size: hip_height_m.max(0.1) / FIGURE_HIP_HEIGHT_M,
            hips_rest: hips,
            leg: leg * scale,
            ankle_height: ankle_height * scale,
            toe: toe * scale,
            heel_m: HEEL_SHARE * toe.z * scale,
            tip_m: TIP_SHARE * toe.z * scale,
            foot_rest: [
                facing(StandardBone::LeftFoot),
                facing(StandardBone::RightFoot),
            ],
            toes_rest: [
                facing(StandardBone::LeftToes),
                facing(StandardBone::RightToes),
            ],
            thigh,
            shin,
        })
    }

    // A shared stride keeps the rhythm even. Each hip, however, must be
    // constrained by the length of the leg that actually supports it.
    pub(super) fn reach(&self, side: Side) -> f32 {
        let i = side_index(side);
        (self.thigh[i].length() + self.shin[i].length()) * self.scale
    }

    /// A distance given in metres for the standard figure, for this one: by its size.
    pub(super) fn sized(&self, standard_m: f32) -> f32 {
        standard_m * self.size
    }

    /// How leg `side` reaches an ankle `target` from its hip joint (in the figure, in the
    /// rig's units): the thigh's turn from rest and the knee's fold about its hinge. The knee
    /// is a pure hinge and bends ahead (its axis kept across the figure), and the leg stops
    /// just short of straight or at its fullest fold when the target is out of reach.
    pub(super) fn leg_turn(&self, side: usize, target: Vec3) -> (Quat, f32) {
        let (thigh, shin) = (self.thigh[side], self.shin[side]);
        // |thigh + fold(shin)|^2 = fixed + 2 (even cos(fold) + odd sin(fold)).
        let even = thigh.y * shin.y + thigh.z * shin.z;
        let odd = thigh.z * shin.y - thigh.y * shin.z;
        let swing = (even * even + odd * odd).sqrt().max(1e-9);
        let fixed = thigh.dot(thigh) + shin.dot(shin) + 2.0 * thigh.x * shin.x;
        let longest = (fixed + 2.0 * swing).max(0.0).sqrt() * LEG_REACH_SHARE;
        let distance = target.length().min(longest);
        let cosine = (0.5 * (distance * distance - fixed) / swing).clamp(-1.0, 1.0);
        let fold = (odd.atan2(even) + cosine.acos()).clamp(0.0, KNEE_MAX_FLEXION_DEG.to_radians());
        let folded = thigh + Quat::from_axis_angle(KNEE_AXIS, fold).rotate(shin);
        let Some(along) = target.normalized() else {
            return (Quat::IDENTITY, fold);
        };
        let aimed = Quat::from_to(folded, along);
        // Swivel about the leg's line until the hinge lies across the figure.
        let across = |vector: Vec3| vector - along * vector.dot(along);
        let (hinge, wanted) = (across(aimed.rotate(KNEE_AXIS)), across(KNEE_AXIS));
        let swivel = along.dot(hinge.cross(wanted)).atan2(hinge.dot(wanted));
        (Quat::from_axis_angle(along, swivel) * aimed, fold)
    }
}
