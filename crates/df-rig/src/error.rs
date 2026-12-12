//! Why a rig, a convention table or a clip could not be read.
use std::fmt;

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

/// What is wrong with a convention table.
#[derive(Debug, Clone, PartialEq)]
pub enum ConventionCause {
    /// The JSON does not have the table's shape, at this line and column.
    UnreadableJson { line: usize, column: usize },
    /// A convention names a bone the standard skeleton does not have.
    UnknownBone { convention: String, bone: String },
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

impl fmt::Display for RigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGlb { cause } => write!(formatter, "not a readable rig file: {cause:?}"),
            Self::NotSkinned => write!(formatter, "the file holds no skinned mesh"),
            Self::NoAnimation => write!(formatter, "the file holds no animation"),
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
        }
    }
}

impl std::error::Error for RigError {}
