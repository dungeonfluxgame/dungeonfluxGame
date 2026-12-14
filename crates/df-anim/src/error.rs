//! The crate's one error type: what a caller asked for that cannot be built or run.
use std::error::Error;
use std::fmt::{self, Display, Formatter};

use df_rig::{RigError, WeaponClass};

use crate::motion_database::MotionMove;
use crate::ragdoll::{RagdollBackend, RagdollReflex};

/// Why an animation request failed.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimError {
    /// A blend space was given no samples.
    EmptyBlendSpace,
    /// A time warp's beats cover no playback time or run backwards.
    InvalidTimeWarp,
    /// A retime's durations or impact times are not finite, positive and ordered.
    InvalidRetime,
    /// No layer has this id.
    UnknownLayer { layer: u32 },
    /// The ragdoll backend is not built into this binary.
    RagdollBackendUnavailable { backend: RagdollBackend },
    /// Reflexes need the Rapier backend and a collapse or knockback ragdoll.
    ReflexUnavailable {
        backend: RagdollBackend,
        reflex: RagdollReflex,
    },
    /// The physics engine refused the terrain patch's mesh.
    TerrainMesh,
    /// A clip could not be written or read back through df-rig's clip format.
    ClipFormat,
    /// A preview request is not valid JSON of the expected shape.
    InvalidPreviewRequest { line: usize, column: usize },
    /// A motion machine was given no walk or run to travel by.
    NoGaits,
    /// A motion machine's gait clip does not step (no planted speed, or a foot never lifts).
    NotAGait { clip: String },
    /// A motion database's index or its clip files are not valid: every problem found, in the
    /// index's order.
    InvalidMotionDatabase { causes: Vec<MotionDatabaseCause> },
    /// A motion database has no clip for this move: neither the weapon class's own nor one
    /// for any weapon (`weapon` is `None` when no class was asked for).
    NoMotion {
        weapon: Option<WeaponClass>,
        motion: MotionMove,
    },
    /// The clip that answers this move has not been given to the motion database yet
    /// (`crate::MotionDatabase::insert`): record `id`, whose clip file the index names
    /// `file`. Not a fault: the move plays once the clip is in.
    MotionNotLoaded { id: String, file: String },
    /// A motion database's index holds no record of this id.
    UnknownMotionRecord { id: String },
    /// This move is a stance or a gait: the machine stands and travels by it and cannot play
    /// it as an action.
    NotAnAction { motion: MotionMove },
    /// This move is not an attack to pair defences with: it comes in on no line, or its clip
    /// has no release time.
    NotAnAttack { motion: MotionMove },
}

/// What is wrong with a motion database (`crate::MotionDatabase`). An `id` is the entry's.
#[derive(Debug, Clone, PartialEq)]
pub enum MotionDatabaseCause {
    /// The index is not JSON of the index's shape (a key it does not have counts), at this
    /// line and column.
    UnreadableJson { line: usize, column: usize },
    /// The index's `format` is not `crate::MOTION_DATABASE_FORMAT`.
    UnknownFormat,
    /// An entry's `kind` is not one of the kinds.
    UnknownKind { id: String, key: String },
    /// An entry's `weapon_class` is not a df-rig weapon class key.
    UnknownWeaponClass { id: String, key: String },
    /// An entry's `move` is not a combat move id or one of the other move keys.
    UnknownMove { id: String, key: String },
    /// An entry's `kind` is not its move's.
    KindMismatch { id: String },
    /// Two entries share this id.
    DuplicateId { id: String },
    /// Entry `id` is for the weapon class and move entry `other` already holds.
    DuplicateMotion { id: String, other: String },
    /// The caller's loader has no such clip file.
    MissingFile { id: String, file: String },
    /// An entry's clip file is not a standard clip.
    InvalidClip { id: String, source: RigError },
    /// A locomotion entry's clip has no planted speed: it was not cut to a gait cycle.
    NoPlantedSpeed { id: String },
    /// A locomotion entry's clip never lifts and lands its left foot: it does not step.
    NoStep { id: String },
    /// An entry's `release_s` is not a time inside its clip.
    InvalidRelease { id: String },
    /// An entry's `spell` names a hands, direction or effort key that is none.
    UnknownSpellShape { id: String, key: String },
    /// A spell entry has no `spell` shape, or an entry that is no spell has one.
    SpellShapeMismatch { id: String },
    /// An entry is take `variant` of a weapon class and move with no take before it.
    MissingVariant { id: String },
    /// An entry's `fit.loop` is not a stretch of frames inside its clip.
    InvalidLoop { id: String },
}

impl Display for AnimError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyBlendSpace => formatter.write_str("the blend space has no samples"),
            Self::InvalidTimeWarp => formatter.write_str("the time warp's beats are invalid"),
            Self::InvalidRetime => {
                formatter.write_str("the retime's durations or impact times are invalid")
            }
            Self::UnknownLayer { layer } => write!(formatter, "no animation layer {layer}"),
            Self::RagdollBackendUnavailable { backend } => {
                write!(formatter, "ragdoll backend {backend:?} is not available")
            }
            Self::ReflexUnavailable { backend, reflex } => write!(
                formatter,
                "{reflex:?} reflexes need the Rapier backend and a collapse or knockback \
                 ragdoll (got {backend:?})"
            ),
            Self::TerrainMesh => formatter.write_str("the terrain patch mesh was refused"),
            Self::ClipFormat => formatter.write_str("the clip could not be encoded"),
            Self::NoGaits => formatter.write_str("the motion machine has no walk or run"),
            Self::NotAGait { clip } => write!(formatter, "clip {clip} is not a walk or run"),
            Self::InvalidMotionDatabase { causes } => {
                write!(formatter, "the motion database is not valid: {causes:?}")
            }
            Self::NoMotion { weapon, motion } => write!(
                formatter,
                "the motion database has no {} for {}",
                motion.key(),
                weapon.map_or("any weapon", WeaponClass::key)
            ),
            Self::NotAnAttack { motion } => write!(
                formatter,
                "{} is not an attack with a release time",
                motion.key()
            ),
            Self::MotionNotLoaded { id, file } => write!(
                formatter,
                "motion {id} is not loaded yet (clip file {file})"
            ),
            Self::UnknownMotionRecord { id } => {
                write!(formatter, "the motion database has no record {id}")
            }
            Self::NotAnAction { motion } => write!(
                formatter,
                "{} is a stance or a gait, not an action",
                motion.key()
            ),
            Self::InvalidPreviewRequest { line, column } => {
                write!(
                    formatter,
                    "invalid preview request at line {line}, column {column}"
                )
            }
        }
    }
}

impl Error for AnimError {}
