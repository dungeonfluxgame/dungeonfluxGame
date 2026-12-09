//! A pose of the standard skeleton: each bone's rotation as a change from the standard rest pose
//! (in its parent's frame), and the hips' travel from their rest place in hip heights. Poses
//! blend bone by bone, so crossfades and layered motions happen before the retarget.
use crate::math::{Quat, Vec3};
use crate::skeleton::{BONE_COUNT, StandardBone};

/// A pose of the standard skeleton (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct StandardPose {
    rotations: [Quat; BONE_COUNT],
    hips_travel: Vec3,
}

impl Default for StandardPose {
    fn default() -> Self {
        Self::REST
    }
}

impl StandardPose {
    /// The standard rest pose: the reference T-pose.
    pub const REST: Self = Self {
        rotations: [Quat::IDENTITY; BONE_COUNT],
        hips_travel: Vec3::ZERO,
    };

    /// `bone`'s change from rest, in its parent's frame.
    pub fn rotation(&self, bone: StandardBone) -> Quat {
        self.rotations[bone.index()]
    }

    pub fn set_rotation(&mut self, bone: StandardBone, rotation: Quat) {
        self.rotations[bone.index()] = rotation;
    }

    /// Turns `bone` further by `turn`, given in its parent's frame.
    pub fn turn(&mut self, bone: StandardBone, turn: Quat) {
        let rotation = &mut self.rotations[bone.index()];
        *rotation = (turn * *rotation).normalized();
    }

    /// How far the hips are from their rest place, in hip heights.
    pub fn hips_travel(&self) -> Vec3 {
        self.hips_travel
    }

    pub fn set_hips_travel(&mut self, travel: Vec3) {
        self.hips_travel = travel;
    }

    /// The pose `share` of the way from this one to `other` (0 is this, 1 is `other`).
    pub fn blend(&self, other: &Self, share: f32) -> Self {
        let share = share.clamp(0.0, 1.0);
        Self {
            rotations: std::array::from_fn(|index| {
                self.rotations[index].slerp(other.rotations[index], share)
            }),
            hips_travel: self.hips_travel.lerp(other.hips_travel, share),
        }
    }
}
