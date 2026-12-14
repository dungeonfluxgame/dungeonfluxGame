//! Per-bone layer weights: how much of a layer reaches each standard bone, `0.0..=1.0`.
use df_rig::{BONE_COUNT, StandardBone};

/// A continuous weight for each standard bone (see the module).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneMask {
    weights: [f32; BONE_COUNT],
}

const LEGS: [StandardBone; 8] = [
    StandardBone::LeftUpperLeg,
    StandardBone::LeftLowerLeg,
    StandardBone::LeftFoot,
    StandardBone::LeftToes,
    StandardBone::RightUpperLeg,
    StandardBone::RightLowerLeg,
    StandardBone::RightFoot,
    StandardBone::RightToes,
];
const LEFT_ARM: [StandardBone; 4] = [
    StandardBone::LeftShoulder,
    StandardBone::LeftUpperArm,
    StandardBone::LeftLowerArm,
    StandardBone::LeftHand,
];
const RIGHT_ARM: [StandardBone; 4] = [
    StandardBone::RightShoulder,
    StandardBone::RightUpperArm,
    StandardBone::RightLowerArm,
    StandardBone::RightHand,
];
const TORSO_UP: [StandardBone; 5] = [
    StandardBone::Spine,
    StandardBone::Chest,
    StandardBone::UpperChest,
    StandardBone::Neck,
    StandardBone::Head,
];

impl BoneMask {
    /// Every bone at zero.
    pub const NONE: Self = Self {
        weights: [0.0; BONE_COUNT],
    };
    /// Every bone at one.
    pub const FULL_BODY: Self = Self {
        weights: [1.0; BONE_COUNT],
    };
    /// The hips and both legs.
    pub const LOWER_BODY: Self = Self::NONE
        .with_bones_const(&LEGS, 1.0)
        .with_bones_const(&[StandardBone::Hips], 1.0);
    /// Both legs, without the hips.
    pub const LEGS_ONLY: Self = Self::NONE.with_bones_const(&LEGS, 1.0);
    /// The spine, head and both arms, at full weight.
    pub const UPPER_BODY: Self = Self::NONE
        .with_bones_const(&TORSO_UP, 1.0)
        .with_bones_const(&LEFT_ARM, 1.0)
        .with_bones_const(&RIGHT_ARM, 1.0);
    /// The upper body feathered into the hips: hips 0.2, spine 0.5, chest 0.85, the rest 1.
    pub const FEATHERED_UPPER: Self = Self::UPPER_BODY
        .with_bones_const(&[StandardBone::Hips], 0.2)
        .with_bones_const(&[StandardBone::Spine], 0.5)
        .with_bones_const(&[StandardBone::Chest], 0.85);
    pub const LEFT_ARM: Self = Self::NONE.with_bones_const(&LEFT_ARM, 1.0);
    pub const RIGHT_ARM: Self = Self::NONE.with_bones_const(&RIGHT_ARM, 1.0);
    /// The spine, neck and head.
    pub const SPINE_AND_HEAD: Self = Self::NONE.with_bones_const(&TORSO_UP, 1.0);
    /// The neck and head.
    pub const HEAD_ONLY: Self =
        Self::NONE.with_bones_const(&[StandardBone::Neck, StandardBone::Head], 1.0);

    const fn with_bones_const(mut self, bones: &[StandardBone], weight: f32) -> Self {
        let mut index = 0;
        while index < bones.len() {
            self.weights[bones[index] as usize] = weight;
            index += 1;
        }
        self
    }

    /// This mask with `bone` at `weight` (clamped to `0..=1`).
    #[must_use]
    pub fn with_bone(mut self, bone: StandardBone, weight: f32) -> Self {
        self.weights[bone.index()] = clamp_unit(weight);
        self
    }

    /// One minus each weight.
    #[must_use]
    pub fn invert(self) -> Self {
        Self {
            weights: self.weights.map(|weight| 1.0 - weight),
        }
    }

    /// Each weight times `factor`, clamped to `0..=1`.
    #[must_use]
    pub fn scale(self, factor: f32) -> Self {
        Self {
            weights: self.weights.map(|weight| clamp_unit(weight * factor)),
        }
    }

    /// The mask `share` of the way from this one to `other` (0 is this, 1 is `other`).
    #[must_use]
    pub fn toward(self, other: Self, share: f32) -> Self {
        let share = clamp_unit(share);
        Self {
            weights: std::array::from_fn(|bone| {
                self.weights[bone] + (other.weights[bone] - self.weights[bone]) * share
            }),
        }
    }

    pub fn weight(&self, bone: StandardBone) -> f32 {
        self.weights[bone.index()]
    }
}

impl Default for BoneMask {
    fn default() -> Self {
        Self::FULL_BODY
    }
}

fn clamp_unit(weight: f32) -> f32 {
    if weight.is_finite() {
        weight.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
