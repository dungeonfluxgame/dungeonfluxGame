//! The standard skeleton `biped`: our own bone ids, modelled on the VRM 1.0 humanoid set
//! (fingers not yet), their hierarchy and the reference rest pose every clip is measured from: a
//! T-pose facing +Z, y up, the figure's left at +X (planning/battle-models.md, "The standard
//! skeleton and retargeting").

use serde::{Deserialize, Serialize};

use crate::math::Vec3;

/// One bone of the standard skeleton.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandardBone {
    Hips,
    Spine,
    Chest,
    UpperChest,
    Neck,
    Head,
    LeftShoulder,
    LeftUpperArm,
    LeftLowerArm,
    LeftHand,
    RightShoulder,
    RightUpperArm,
    RightLowerArm,
    RightHand,
    LeftUpperLeg,
    LeftLowerLeg,
    LeftFoot,
    LeftToes,
    RightUpperLeg,
    RightLowerLeg,
    RightFoot,
    RightToes,
}

/// How many standard bones there are.
pub const BONE_COUNT: usize = 22;

impl StandardBone {
    /// Every bone, each after its parent.
    pub const ALL: [Self; BONE_COUNT] = [
        Self::Hips,
        Self::Spine,
        Self::Chest,
        Self::UpperChest,
        Self::Neck,
        Self::Head,
        Self::LeftShoulder,
        Self::LeftUpperArm,
        Self::LeftLowerArm,
        Self::LeftHand,
        Self::RightShoulder,
        Self::RightUpperArm,
        Self::RightLowerArm,
        Self::RightHand,
        Self::LeftUpperLeg,
        Self::LeftLowerLeg,
        Self::LeftFoot,
        Self::LeftToes,
        Self::RightUpperLeg,
        Self::RightLowerLeg,
        Self::RightFoot,
        Self::RightToes,
    ];

    /// The bones every rig must have (VRM 1.0's required humanoid bones); the rest are optional
    /// and, when missing, their turn is carried by the next bone down the chain.
    pub const REQUIRED: [Self; 15] = [
        Self::Hips,
        Self::Spine,
        Self::Head,
        Self::LeftUpperArm,
        Self::LeftLowerArm,
        Self::LeftHand,
        Self::RightUpperArm,
        Self::RightLowerArm,
        Self::RightHand,
        Self::LeftUpperLeg,
        Self::LeftLowerLeg,
        Self::LeftFoot,
        Self::RightUpperLeg,
        Self::RightLowerLeg,
        Self::RightFoot,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Hips => "hips",
            Self::Spine => "spine",
            Self::Chest => "chest",
            Self::UpperChest => "upper_chest",
            Self::Neck => "neck",
            Self::Head => "head",
            Self::LeftShoulder => "left_shoulder",
            Self::LeftUpperArm => "left_upper_arm",
            Self::LeftLowerArm => "left_lower_arm",
            Self::LeftHand => "left_hand",
            Self::RightShoulder => "right_shoulder",
            Self::RightUpperArm => "right_upper_arm",
            Self::RightLowerArm => "right_lower_arm",
            Self::RightHand => "right_hand",
            Self::LeftUpperLeg => "left_upper_leg",
            Self::LeftLowerLeg => "left_lower_leg",
            Self::LeftFoot => "left_foot",
            Self::LeftToes => "left_toes",
            Self::RightUpperLeg => "right_upper_leg",
            Self::RightLowerLeg => "right_lower_leg",
            Self::RightFoot => "right_foot",
            Self::RightToes => "right_toes",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|bone| bone.key() == key)
    }

    /// Its place in `ALL`.
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn parent(self) -> Option<Self> {
        Some(match self {
            Self::Hips => return None,
            Self::Spine | Self::LeftUpperLeg | Self::RightUpperLeg => Self::Hips,
            Self::Chest => Self::Spine,
            Self::UpperChest => Self::Chest,
            Self::Neck | Self::LeftShoulder | Self::RightShoulder => Self::UpperChest,
            Self::Head => Self::Neck,
            Self::LeftUpperArm => Self::LeftShoulder,
            Self::LeftLowerArm => Self::LeftUpperArm,
            Self::LeftHand => Self::LeftLowerArm,
            Self::RightUpperArm => Self::RightShoulder,
            Self::RightLowerArm => Self::RightUpperArm,
            Self::RightHand => Self::RightLowerArm,
            Self::LeftLowerLeg => Self::LeftUpperLeg,
            Self::LeftFoot => Self::LeftLowerLeg,
            Self::LeftToes => Self::LeftFoot,
            Self::RightLowerLeg => Self::RightUpperLeg,
            Self::RightFoot => Self::RightLowerLeg,
            Self::RightToes => Self::RightFoot,
        })
    }

    /// The child the bone points at (its direction runs from its joint to that child's), or
    /// `None` for a bone at the end of a chain, whose direction comes from its tip.
    pub fn tail(self) -> Option<Self> {
        Some(match self {
            Self::Hips => Self::Spine,
            Self::Spine => Self::Chest,
            Self::Chest => Self::UpperChest,
            Self::UpperChest => Self::Neck,
            Self::Neck => Self::Head,
            Self::LeftShoulder => Self::LeftUpperArm,
            Self::LeftUpperArm => Self::LeftLowerArm,
            Self::LeftLowerArm => Self::LeftHand,
            Self::RightShoulder => Self::RightUpperArm,
            Self::RightUpperArm => Self::RightLowerArm,
            Self::RightLowerArm => Self::RightHand,
            Self::LeftUpperLeg => Self::LeftLowerLeg,
            Self::LeftLowerLeg => Self::LeftFoot,
            Self::LeftFoot => Self::LeftToes,
            Self::RightUpperLeg => Self::RightLowerLeg,
            Self::RightLowerLeg => Self::RightFoot,
            Self::RightFoot => Self::RightToes,
            Self::Head | Self::LeftHand | Self::RightHand | Self::LeftToes | Self::RightToes => {
                return None;
            }
        })
    }

    /// The bone's direction in the reference T-pose (unit length).
    pub fn rest_direction(self) -> Vec3 {
        // The foot runs from the ankle down and forward to the ball of the foot.
        const FOOT: Vec3 = Vec3::new(0.0, -0.5, 0.866_025_4);
        match self {
            Self::Hips | Self::Spine | Self::Chest | Self::UpperChest | Self::Neck | Self::Head => {
                Vec3::UP
            }
            Self::LeftShoulder | Self::LeftUpperArm | Self::LeftLowerArm | Self::LeftHand => {
                Vec3::new(1.0, 0.0, 0.0)
            }
            Self::RightShoulder | Self::RightUpperArm | Self::RightLowerArm | Self::RightHand => {
                Vec3::new(-1.0, 0.0, 0.0)
            }
            Self::LeftUpperLeg | Self::LeftLowerLeg | Self::RightUpperLeg | Self::RightLowerLeg => {
                Vec3::new(0.0, -1.0, 0.0)
            }
            Self::LeftFoot | Self::RightFoot => FOOT,
            Self::LeftToes | Self::RightToes => Vec3::new(0.0, 0.0, 1.0),
        }
    }
}
