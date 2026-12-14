//! Why a rig, a convention table, a motion file or a clip could not be read.
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::skeleton::StandardBone;

/// Why a rig, a convention table or a clip could not be read or matched.
#[derive(Debug, Clone, PartialEq)]
pub enum RigError {
    /// The bytes are not a GLB this crate reads.
    InvalidGlb { cause: GlbCause },
    /// The GLB holds no skin, or no mesh drawn with one.
    NotSkinned,
    /// The GLB holds no animation.
    NoAnimation,
    /// The text is not a BVH motion file this crate reads.
    InvalidBvh { cause: BvhCause },
    /// The convention table (`skeletons.json`) has no convention of this name.
    UnknownConvention { name: String },
    /// The convention table is not valid.
    InvalidConventions { cause: ConventionCause },
    /// The rig lacks standard bones every biped needs (the convention names none of its nodes).
    MissingBones { bones: Vec<StandardBone> },
    /// A standard clip file is not valid.
    InvalidClip { cause: ClipCause },
    /// A weapon mesh or normalization target could not be normalized.
    InvalidWeapon { cause: WeaponCause },
    /// A hand could not be measured, or a weapon not fitted to it (`crate::HandMeasure`).
    InvalidHold { cause: HoldCause },
    /// A rig fit could not be made, read or applied (`crate::RigFit`).
    InvalidFit { cause: FitCause },
}

/// What is wrong with a GLB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlbCause {
    /// It does not start with the GLB magic.
    NotGlb,
    UnsupportedVersion,
    /// A chunk or the header runs past the end of the file.
    Truncated,
    /// The JSON chunk is not glTF JSON, at this line and column.
    UnreadableJson {
        line: usize,
        column: usize,
    },
    /// A buffer is outside the file (an external `uri`).
    ExternalBuffer,
    /// An index names a part the file does not have.
    MissingPart,
    /// An accessor reaches past its buffer view.
    OutOfRange,
    /// An accessor of a type, width or encoding (sparse) this crate does not read.
    UnsupportedAccessor,
    /// A skinned mesh of more than one primitive, or not of triangles.
    UnsupportedMesh,
    /// An animation channel with cubic-spline interpolation.
    UnsupportedInterpolation,
    /// The node tree has a loop or a node with two parents.
    InvalidHierarchy,
}

/// What is wrong with a BVH motion file. A `line` counts from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BvhCause {
    /// It does not start with `HIERARCHY` and a `ROOT` joint.
    NotBvh,
    /// The text ends inside the hierarchy, or before the motion's last number.
    Truncated,
    /// A word the format does not allow where it stands, on this line.
    UnexpectedWord { line: usize },
    /// A number that does not read or is not finite, on this line.
    InvalidNumber { line: usize },
    /// A channel that is not a position or a rotation on X, Y or Z, or more channels on one
    /// joint than the format's six, on this line.
    UnsupportedChannel { line: usize },
    /// More joints than a rig may have.
    TooManyJoints,
    /// No frames, a frame time that is not positive, or a motion longer than a clip may be.
    InvalidTiming,
    /// More numbers after the motion's last frame, the first on this line.
    TrailingNumbers { line: usize },
}

/// What is wrong with a convention table.
#[derive(Debug, Clone, PartialEq)]
pub enum ConventionCause {
    /// The JSON does not have the table's shape, at this line and column.
    UnreadableJson { line: usize, column: usize },
    /// A convention names a bone the standard skeleton does not have.
    UnknownBone { convention: String, bone: String },
    /// A convention's `unit_m` is not a positive length.
    InvalidUnit { convention: String },
    /// A convention's `rest` gives this node a place that is not finite, or a rotation of no
    /// length.
    InvalidRest { convention: String, node: String },
}

/// What is wrong with a standard clip.
#[derive(Debug, Clone, PartialEq)]
pub enum ClipCause {
    /// The JSON does not have the clip's shape, at this line and column.
    UnreadableJson { line: usize, column: usize },
    /// It names a bone the standard skeleton does not have.
    UnknownBone { bone: String },
    /// A frame's rotations do not match its bone list.
    FrameWidth,
    /// It has no frames, or a frame time that is not positive.
    Empty,
    /// Its `format` is not `clip::CLIP_FORMAT`.
    UnknownFormat,
    /// It holds no gait cycle to cut: it is shorter than a cycle, or it does not travel.
    NoGaitCycle,
}

/// What is wrong with a weapon mesh or normalization request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponCause {
    /// The target length is not finite or not positive.
    InvalidTargetLength,
    /// The GLB holds no renderable triangle geometry.
    EmptyMesh,
    /// The mesh collapses to zero extent along its primary axis.
    DegenerateExtent,
}

/// What is wrong with a hand, or with a request to hold something in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldCause {
    /// A scale, radius or height that is not a finite positive number.
    InvalidSize,
    /// No skin vertex is weighted more than half to the hand bone and the bones below it.
    NoHandSkin,
    /// The hand's skin does not join skin of the arm, so there is no wrist to walk it from.
    NoWrist,
    /// No skin lies past the knuckles.
    NoFingers,
    /// The fingers' skin has no extent to tell their line, or the way across them, from.
    DegenerateHand,
}

/// What is wrong with a rig fit, or with a request to make or apply one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitCause {
    /// The intended height is not a finite positive number of metres.
    InvalidHeight,
    /// The JSON does not have a rig fit's shape, at this line and column.
    UnreadableJson { line: usize, column: usize },
    /// Its `format` is not `crate::RIG_FIT_FORMAT`.
    UnknownFormat,
    /// The fit maps no complete skeleton (a required bone has no node), so it names no
    /// convention and renames nothing.
    Unmapped,
    /// The fit names a node the file does not have: it was made from another file.
    ForeignFile,
}

impl fmt::Display for RigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGlb { cause } => write!(formatter, "not a readable rig file: {cause:?}"),
            Self::NotSkinned => write!(formatter, "the file holds no skinned mesh"),
            Self::NoAnimation => write!(formatter, "the file holds no animation"),
            Self::InvalidBvh { cause } => write!(formatter, "not a readable BVH file: {cause:?}"),
            Self::UnknownConvention { name } => {
                write!(formatter, "no bone naming convention named {name}")
            }
            Self::InvalidConventions { cause } => {
                write!(formatter, "the convention table is not valid: {cause:?}")
            }
            Self::MissingBones { bones } => {
                let keys: Vec<&str> = bones.iter().map(|bone| bone.key()).collect();
                write!(formatter, "the rig lacks bones {}", keys.join(", "))
            }
            Self::InvalidClip { cause } => write!(formatter, "the clip is not valid: {cause:?}"),
            Self::InvalidWeapon { cause } => {
                write!(formatter, "the weapon mesh is not valid: {cause:?}")
            }
            Self::InvalidHold { cause } => {
                write!(formatter, "the hand cannot hold it: {cause:?}")
            }
            Self::InvalidFit { cause } => write!(formatter, "the rig fit is not valid: {cause:?}"),
        }
    }
}

impl std::error::Error for RigError {}
