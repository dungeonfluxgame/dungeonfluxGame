use df_rig::{StandardBone, StandardPose, Vec3};

use crate::body::BodyProportions;

/// How high above its lowest point in a clip an ankle may stand, as a share of hip height, and
/// still count as planted.
const PLANTED_LIFT_SHARE: f32 = 0.06;
/// How fast a planted ankle of a walk played in place may still move forward, as a share of the
/// walk's planted speed (a planted foot slides back; a swinging one moves forward).
const PLANTED_FORWARD_SHARE: f32 = 0.1;
/// How fast an ankle the ground holds slides back at the least in a walk played in place, as a
/// share of the walk's planted speed. A held ankle slides back as fast as the ground passes;
/// one that slides back slower is coming down onto the ground or rolling up off it over the
/// ball of its foot, and is the animation's to carry, not the ground's to hold.
const HELD_BACK_SHARE: f32 = 0.75;
/// How fast a planted ankle of a motion played where it stands may still move across the
/// ground, in hip heights a second: faster, the foot is stepping or shuffling, however low.
const PLANTED_DRIFT_SHARE_PER_S: f32 = 0.5;

/// Where a foot is in its step: planted, or swinging toward its next plant (progress 0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FootPhase {
    Stance { progress: f32 },
    Swing { progress: f32 },
}

impl FootPhase {
    pub fn is_stance(self) -> bool {
        matches!(self, Self::Stance { .. })
    }
}

/// Both feet's phases.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootPhases {
    pub left: FootPhase,
    pub right: FootPhase,
}

impl FootPhases {
    /// Both feet planted.
    pub const STANDING: Self = Self {
        left: FootPhase::Stance { progress: 0.0 },
        right: FootPhase::Stance { progress: 0.0 },
    };
}

/// Each of `poses`' foot phases, read from the motion itself, for clips that come without
/// phases (imported ones). A foot is planted while its ankle stays within a small lift of its
/// lowest point across the poses and, in a walk played in place along +Z (`planted_speed_m_s`,
/// its ground speed), while it slides back rather than swings forward; in a motion played
/// where it stands (no planted speed), while it moves across the ground slower than half a hip
/// height a second (a faster foot steps or shuffles, however low). Each stance or swing
/// runs its progress from 0 to 1 over its frames, `frame_s` apart; `looping` poses (the last the
/// first again) wrap a stance or swing across the seam. A foot that never lifts or moves (an
/// idle, a strike from set feet) stands throughout.
pub fn foot_phases_of_poses(
    poses: &[StandardPose],
    proportions: &BodyProportions,
    frame_s: f32,
    planted_speed_m_s: Option<f32>,
    looping: bool,
) -> Vec<FootPhases> {
    let most_forward_share = PLANTED_FORWARD_SHARE;
    phases_of_poses(
        poses,
        proportions,
        frame_s,
        planted_speed_m_s,
        looping,
        most_forward_share,
    )
}

/// As [`foot_phases_of_poses`] for a walk or run played in place at `planted_speed_m_s`, but a
/// foot counts as planted only while the ground holds its ankle: while the ankle slides back
/// about as fast as the ground passes. The start of a stance (the foot still coming down) and
/// its end (the heel rolling up onto the toes, the ankle carried forward over them) are not
/// held. These are the phases a foot placement locks an ankle by: an ankle locked through
/// its roll is left behind by the body, its leg pulled straight.
pub(crate) fn ankle_holds_of_poses(
    poses: &[StandardPose],
    proportions: &BodyProportions,
    frame_s: f32,
    planted_speed_m_s: f32,
) -> Vec<FootPhases> {
    phases_of_poses(
        poses,
        proportions,
        frame_s,
        Some(planted_speed_m_s),
        true,
        -HELD_BACK_SHARE,
    )
}

/// [`foot_phases_of_poses`], with the fastest a planted ankle of a walk played in place may
/// move forward as a share of the walk's planted speed (negative: the least it slides back).
fn phases_of_poses(
    poses: &[StandardPose],
    proportions: &BodyProportions,
    frame_s: f32,
    planted_speed_m_s: Option<f32>,
    looping: bool,
    most_forward_share: f32,
) -> Vec<FootPhases> {
    let lift_m = PLANTED_LIFT_SHARE * proportions.hip_height_m();
    let count = poses.len();
    // The frame after `frame`, wrapping a loop past its repeated last frame; `None` at the end
    // of a clip that does not loop.
    let next_of = |frame: usize| match frame + 1 {
        next if next < count => Some(next),
        _ if looping && count > 1 => Some(1),
        _ => None,
    };
    let side_phases = |ankle: StandardBone| {
        let ankles: Vec<Vec3> = poses
            .iter()
            .map(|pose| proportions.joint_positions(pose)[ankle.index()])
            .collect();
        let lowest = ankles.iter().map(|at| at.y).fold(f32::INFINITY, f32::min);
        let planted: Vec<bool> = (0..count)
            .map(|frame| {
                let low = ankles[frame].y - lowest <= lift_m;
                let sliding_back = match (planted_speed_m_s, frame_s > 0.0) {
                    (Some(speed_m_s), true) if speed_m_s > 0.0 => {
                        let (from, to) = match next_of(frame) {
                            Some(next) => (frame, next),
                            None => (frame.saturating_sub(1), frame),
                        };
                        let forward_m_s = (ankles[to].z - ankles[from].z) / frame_s;
                        forward_m_s <= most_forward_share * speed_m_s
                    }
                    (None, true) => {
                        let (from, to) = match next_of(frame) {
                            Some(next) => (frame, next),
                            None => (frame.saturating_sub(1), frame),
                        };
                        let moved = ankles[to] - ankles[from];
                        let across_m_s = Vec3::new(moved.x, 0.0, moved.z).length() / frame_s;
                        across_m_s <= PLANTED_DRIFT_SHARE_PER_S * proportions.hip_height_m()
                    }
                    _ => true,
                };
                low && sliding_back
            })
            .collect();
        phase_runs(&planted, looping)
    };
    let left = side_phases(StandardBone::LeftFoot);
    let right = side_phases(StandardBone::RightFoot);
    left.into_iter()
        .zip(right)
        .map(|(left, right)| FootPhases { left, right })
        .collect()
}

/// Turns each frame's planted flag into a phase whose progress runs 0 to 1 across its run of
/// frames; `looping` runs wrap from the last frame (the first again) to the first.
fn phase_runs(planted: &[bool], looping: bool) -> Vec<FootPhase> {
    // A looping clip's last frame repeats its first; runs are found over the frames before it.
    let cycle = if looping && planted.len() > 1 {
        planted.len() - 1
    } else {
        planted.len()
    };
    let mut phases = vec![FootPhase::Stance { progress: 0.0 }; planted.len()];
    if cycle == 0 {
        return phases;
    }
    // Start at a change of phase so no run is cut in two (any frame when nothing changes).
    let start = if looping {
        (0..cycle)
            .find(|&frame| planted[frame] != planted[(frame + cycle - 1) % cycle])
            .unwrap_or(0)
    } else {
        0
    };
    let mut offset = 0;
    while offset < cycle {
        let first = (start + offset) % cycle;
        let mut length = 1;
        while offset + length < cycle
            && planted[(start + offset + length) % cycle] == planted[first]
        {
            length += 1;
        }
        for step in 0..length {
            let progress = step as f32 / length as f32;
            phases[(start + offset + step) % cycle] = if planted[first] {
                FootPhase::Stance { progress }
            } else {
                FootPhase::Swing { progress }
            };
        }
        offset += length;
    }
    if cycle < planted.len() {
        phases[cycle] = phases[0];
    }
    phases
}
