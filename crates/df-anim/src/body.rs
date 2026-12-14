//! Standard body proportions and forward kinematics of a [`StandardPose`] without a rig: each
//! standard bone's joint in the figure's frame (metres, y up, facing +Z, the figure's left at
//! +X, feet on y = 0), for checks, previews and ragdolls built from a pose alone.
use df_rig::{BONE_COUNT, Quat, StandardBone, StandardPose, Vec3};

/// Hip height the standard offsets below are written for, in metres.
const REFERENCE_HIP_HEIGHT_M: f32 = 0.95;
/// The hip height of the standard figure, in metres (1.75 m tall, its hips at 0.53 of that):
/// the figure the foot engines' distances in metres are given for. A figure of another size
/// has them by its own hip height over this one.
pub(crate) const FIGURE_HIP_HEIGHT_M: f32 = 0.9275;

/// A body's rest proportions (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct BodyProportions {
    hip_height_m: f32,
    /// Each bone's joint from its parent's joint in the rest T-pose (the hips' from the origin).
    offsets: [Vec3; BONE_COUNT],
}

fn reference_offset(bone: StandardBone) -> Vec3 {
    match bone {
        StandardBone::Hips => Vec3::new(0.0, REFERENCE_HIP_HEIGHT_M, 0.0),
        StandardBone::Spine => Vec3::new(0.0, 0.10, 0.0),
        StandardBone::Chest | StandardBone::UpperChest => Vec3::new(0.0, 0.12, 0.0),
        StandardBone::Neck => Vec3::new(0.0, 0.14, 0.0),
        StandardBone::Head => Vec3::new(0.0, 0.10, 0.0),
        StandardBone::LeftShoulder => Vec3::new(0.03, 0.10, 0.0),
        StandardBone::RightShoulder => Vec3::new(-0.03, 0.10, 0.0),
        StandardBone::LeftUpperArm => Vec3::new(0.14, 0.0, 0.0),
        StandardBone::RightUpperArm => Vec3::new(-0.14, 0.0, 0.0),
        StandardBone::LeftLowerArm => Vec3::new(0.28, 0.0, 0.0),
        StandardBone::RightLowerArm => Vec3::new(-0.28, 0.0, 0.0),
        StandardBone::LeftHand => Vec3::new(0.26, 0.0, 0.0),
        StandardBone::RightHand => Vec3::new(-0.26, 0.0, 0.0),
        StandardBone::LeftUpperLeg => Vec3::new(0.09, -0.06, 0.0),
        StandardBone::RightUpperLeg => Vec3::new(-0.09, -0.06, 0.0),
        StandardBone::LeftLowerLeg | StandardBone::RightLowerLeg => Vec3::new(0.0, -0.40, 0.0),
        StandardBone::LeftFoot | StandardBone::RightFoot => Vec3::new(0.0, -0.41, 0.0),
        StandardBone::LeftToes | StandardBone::RightToes => Vec3::new(0.0, -0.07, 0.121),
    }
}

/// How far an end bone's tip lies from its joint in the rest pose, at the reference height.
fn reference_tip(bone: StandardBone) -> Option<Vec3> {
    match bone {
        StandardBone::Head => Some(Vec3::new(0.0, 0.21, 0.0)),
        StandardBone::LeftHand => Some(Vec3::new(0.18, 0.0, 0.0)),
        StandardBone::RightHand => Some(Vec3::new(-0.18, 0.0, 0.0)),
        StandardBone::LeftToes | StandardBone::RightToes => Some(Vec3::new(0.0, 0.0, 0.06)),
        _ => None,
    }
}

impl BodyProportions {
    /// Standard adult proportions scaled to `hip_height_m` (0.95 when not finite and positive).
    pub fn standard(hip_height_m: f32) -> Self {
        let hip_height_m = if hip_height_m.is_finite() && hip_height_m > 0.05 {
            hip_height_m
        } else {
            REFERENCE_HIP_HEIGHT_M
        };
        let scale = hip_height_m / REFERENCE_HIP_HEIGHT_M;
        Self {
            hip_height_m,
            offsets: StandardBone::ALL.map(|bone| reference_offset(bone) * scale),
        }
    }

    pub fn hip_height_m(&self) -> f32 {
        self.hip_height_m
    }

    fn scale(&self) -> f32 {
        self.hip_height_m / REFERENCE_HIP_HEIGHT_M
    }

    /// Each bone's world turn from rest in `pose`, parents first.
    pub fn world_turns(pose: &StandardPose) -> [Quat; BONE_COUNT] {
        let mut turns = [Quat::IDENTITY; BONE_COUNT];
        for bone in StandardBone::ALL {
            let parent = bone
                .parent()
                .map_or(Quat::IDENTITY, |parent| turns[parent.index()]);
            turns[bone.index()] = (parent * pose.rotation(bone)).normalized();
        }
        turns
    }

    /// Each bone's joint in the figure's frame for `pose`.
    pub fn joint_positions(&self, pose: &StandardPose) -> [Vec3; BONE_COUNT] {
        let turns = Self::world_turns(pose);
        let mut joints = [Vec3::ZERO; BONE_COUNT];
        for bone in StandardBone::ALL {
            joints[bone.index()] = match bone.parent() {
                None => self.offsets[bone.index()] + pose.hips_travel() * self.hip_height_m,
                Some(parent) => {
                    joints[parent.index()]
                        + turns[parent.index()].rotate(self.offsets[bone.index()])
                }
            };
        }
        joints
    }

    /// The tip of end bone `bone` (head top, fingertip, toe tip) for `pose`; `None` for a bone
    /// with a child.
    pub fn tip_position(&self, pose: &StandardPose, bone: StandardBone) -> Option<Vec3> {
        let tip = reference_tip(bone)? * self.scale();
        let turns = Self::world_turns(pose);
        Some(self.joint_positions(pose)[bone.index()] + turns[bone.index()].rotate(tip))
    }
}
