//! Sampled walk/run cycle (`GaitCycle`) and its mean arm pose.
use df_rig::{Quat, StandardBone, StandardClip, StandardPose};

use super::config::{ARM_BONES, CLIP_SAMPLES_PER_S, SEAM_SHARE};
use crate::body::BodyProportions;
use crate::foot_placement::{FootPhases, ankle_holds_of_poses, foot_phases_of_poses};
use crate::rotation::smoothstep;

/// One cycle of a walk or run (two steps), sampled: the motion a [`super::ProceduralGait`] warps
/// onto its footsteps.
#[derive(Debug, Clone, PartialEq)]
pub struct GaitCycle {
    pub(super) poses: Vec<StandardPose>,
    pub(super) phases: Vec<FootPhases>,
    /// Each sample's feet as the ground holds their ankles: planted for the part of a stance
    /// the ankle does not roll through.
    holds: Vec<FootPhases>,
    pub(super) frame_s: f32,
    pub(super) speed_hip_heights_per_s: f32,
}

impl GaitCycle {
    /// A cycle from its `poses` and their foot `phases`, `frame_s` apart, the last the first
    /// again, played in place along +Z; `speed_hip_heights_per_s` is its ground speed.
    pub fn new(
        poses: Vec<StandardPose>,
        phases: Vec<FootPhases>,
        frame_s: f32,
        speed_hip_heights_per_s: f32,
    ) -> Self {
        Self {
            poses,
            holds: phases.clone(),
            phases,
            frame_s,
            speed_hip_heights_per_s,
        }
    }

    /// The cycle of `clip`, a looping walk or run played in place, sampled 30 times a second
    /// for a figure whose hips stand `hip_height_m` high; `None` for a clip with no planted
    /// speed (it does not walk). A clip whose last frame is not its first again (an imported
    /// walk cut a little off its loop) is closed: over the cycle's last quarter each bone
    /// turns the rest of the way round to where the cycle starts, so the loop has no seam.
    pub fn of_clip(clip: &StandardClip, hip_height_m: f32) -> Option<Self> {
        let speed = clip.planted_speed_hip_heights_per_s()?;
        let frames = (clip.duration_s() * CLIP_SAMPLES_PER_S).round().max(1.0) as usize;
        let frame_s = clip.duration_s() / frames as f32;
        let (first, last) = (
            clip.sample(0.0, false),
            clip.sample(clip.duration_s(), false),
        );
        let poses: Vec<_> = (0..=frames)
            .map(|frame| {
                let share = frame as f32 / frames as f32;
                let closed = smoothstep((share - (1.0 - SEAM_SHARE)) / SEAM_SHARE);
                if frame == frames || closed <= 0.0 {
                    return clip.sample(frame as f32 * frame_s, true);
                }
                let mut pose = clip.sample(frame as f32 * frame_s, false);
                for bone in StandardBone::ALL {
                    let round = first.rotation(bone) * last.rotation(bone).inverse();
                    let turned = Quat::IDENTITY.slerp(round, closed) * pose.rotation(bone);
                    pose.set_rotation(bone, turned.normalized());
                }
                let travel = (first.hips_travel() - last.hips_travel()) * closed;
                pose.set_hips_travel(pose.hips_travel() + travel);
                pose
            })
            .collect();
        let proportions = BodyProportions::standard(hip_height_m);
        let phases = foot_phases_of_poses(
            &poses,
            &proportions,
            frame_s,
            Some(speed * hip_height_m),
            true,
        );
        let holds = ankle_holds_of_poses(&poses, &proportions, frame_s, speed * hip_height_m);
        Some(Self {
            holds,
            ..Self::new(poses, phases, frame_s, speed)
        })
    }

    /// Each sample's feet as the ground holds their ankles (the last the first again): of a
    /// cycle read from a clip, a foot is planted only while its ankle slides back with the
    /// ground, not while it comes down or rolls up onto its toes; of a cycle made with its
    /// phases, those phases. What a foot placement locks the ankles by.
    pub(crate) fn holds(&self) -> &[FootPhases] {
        &self.holds
    }

    /// How long the cycle takes at its own speed, in seconds.
    pub(crate) fn duration_s(&self) -> f32 {
        self.frame_s * self.poses.len().saturating_sub(1) as f32
    }

    /// The pose `share` of the way through the cycle (wrapping).
    pub(crate) fn pose(&self, share: f32) -> StandardPose {
        let Some(last) = self.poses.len().checked_sub(1).filter(|&last| last > 0) else {
            return self.poses.first().cloned().unwrap_or(StandardPose::REST);
        };
        let at = share.rem_euclid(1.0) * last as f32;
        let sample = (at.floor() as usize).min(last - 1);
        self.poses[sample].blend(&self.poses[sample + 1], at - sample as f32)
    }

    pub(crate) fn speed_hip_heights_per_s(&self) -> f32 {
        self.speed_hip_heights_per_s
    }

    /// The share of the cycle at which the left foot lands (the first sample it is planted
    /// at after one it swings at); `None` for a cycle whose left foot never lifts and lands.
    pub(crate) fn left_landing_share(&self) -> Option<f32> {
        let last = self.phases.len().checked_sub(1).filter(|last| *last > 0)?;
        let lands = |sample: usize| self.phases[sample % last].left.is_stance();
        (1..=last)
            .find(|&sample| lands(sample) && !lands(sample - 1))
            .map(|sample| sample as f32 / last as f32)
    }
}

/// A pose with each arm bone at the middle of its turns over `cycle` (the rest pose elsewhere).
pub(super) fn arms_middle(cycle: &[StandardPose]) -> StandardPose {
    let mut middle = StandardPose::REST;
    for bone in ARM_BONES {
        let first = cycle
            .first()
            .map_or(Quat::IDENTITY, |pose| pose.rotation(bone));
        let mut sum = [0.0_f32; 4];
        for pose in cycle {
            let turn = pose.rotation(bone);
            let sign = if turn.dot(first) < 0.0 { -1.0 } else { 1.0 };
            for (total, part) in sum.iter_mut().zip([turn.x, turn.y, turn.z, turn.w]) {
                *total += sign * part;
            }
        }
        let mean = Quat {
            x: sum[0],
            y: sum[1],
            z: sum[2],
            w: sum[3],
        };
        middle.set_rotation(bone, mean.normalized());
    }
    middle
}
