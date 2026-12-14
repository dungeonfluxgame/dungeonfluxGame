//! Battle figure animation over df-rig's standard skeleton (`planning/battle-models.md`): an
//! N-layer pose mixer with per-bone masks, fade envelopes, override, additive and inertialized
//! blending and sync groups ([`AnimMixer`]); parametric blend spaces ([`BlendSpace1D`],
//! [`BlendSpace2D`]); nonlinear retiming that locks an action's impact frame to a required time
//! ([`RetimeSpec::lock_impact`]); a deterministic parametric motion synthesizer for idles, gaits,
//! postures, attacks, spells, defenses and reactions ([`synthesize`]); terrain-aware foot
//! placement on ramps and stairs ([`FootPlacementEngine`] over the [`TerrainSurface`] port);
//! a database of imported base clips indexed by weapon class and move, fitted for the motion
//! machine and the one front door to a figure's motion ([`MotionDatabase`]); and
//! articulated ragdoll physics behind one port ([`RagdollSolver`]) with a `rapier3d` backend and
//! a dependency-free XPBD backend ([`RagdollBackend`]). Pure Rust, no GPU and no I/O: native and
//! wasm32. The public API uses only this crate's and df-rig's types (no Rapier type leaves
//! `ragdoll/rapier.rs`).
#![forbid(unsafe_code)]

mod blend;
mod blend_space;
mod body;
mod clip_io;
mod combat;
mod error;
mod foot_placement;
mod mask;
mod motion_database;
mod pacing;
mod ragdoll;
mod recovery;
mod retime;
mod rotation;
mod state_machine;
mod synth;
mod terrain;

#[cfg(test)]
mod anim_tests;
#[cfg(test)]
mod battle_mix_tests;
#[cfg(test)]
mod combat_tests;
#[cfg(test)]
mod foot_placement_tests;
#[cfg(test)]
mod motion_database_tests;
#[cfg(test)]
mod procedural_gait_tests;
#[cfg(test)]
mod ragdoll_tests;
#[cfg(test)]
mod stance_tests;
#[cfg(test)]
mod state_machine_tests;
#[cfg(test)]
mod synth_tests;

pub use blend::{
    AnimLayer, AnimMixer, ClipPlayback, LayerBlendMode, LayerEnvelope, LayerId, LayerSource,
};
pub use blend_space::{BlendSpace1D, BlendSpace2D};
pub use body::BodyProportions;
pub use clip_io::clip_from_poses;
pub use combat::{BodyRest, CombatCatalog, CombatGroup, CombatMove, HitDirection};
pub use error::{AnimError, MotionDatabaseCause};
pub use foot_placement::{
    FEET_HANDOVER_S, FootPhase, FootPhases, FootPlacementConfig, FootPlacementEngine,
    FootPlacementFrame, FootPlacementReport, FootReport, foot_phases_of_poses, sole_heights,
};
pub use mask::BoneMask;
pub use motion_database::{
    AttackLine, BlockLine, DanceMove, DefenceKind, Evasion, GaitMove, MOTION_DATABASE_FORMAT,
    MotionAnswer, MotionArrival, MotionCycleCut, MotionDatabase, MotionDefence, MotionDirection,
    MotionEntry, MotionFamily, MotionFile, MotionFit, MotionImportFit, MotionIndex, MotionKind,
    MotionLoopCut, MotionMove, MotionRecord, MotionSource, SpellDirection, SpellEffort, SpellHands,
    SpellMove, SpellQuery, SpellShape, StrikeDirection, TauntMove, WeaponMove, loop_cut,
    spell_release_s, spell_shape,
};
pub use pacing::{GaitPace, GaitPacer, GaitPacerConfig, ground_grade};
pub use ragdoll::{
    DownReaction, RAGDOLL_BODY_COUNT, RAGDOLL_POINT_COUNT, RagdollBackend, RagdollBody,
    RagdollMode, RagdollPoint, RagdollPose, RagdollReflex, RagdollSetup, RagdollSolver,
    RapierRagdoll, Readback, ReflexAction, XpbdRagdoll, create_ragdoll,
};
pub use recovery::RagdollRecovery;
pub use retime::{Beat, BeatKind, RetimeSpec, TimeWarp, WeightClass};
pub use state_machine::{
    ActOutcome, ActionBody, ActionStatus, MotionAction, MotionEvent, MotionFrame, MotionMachine,
    MotionMachineConfig, TravelState,
};
pub use synth::{
    AnimKind, AttackStyle, ConditionStyle, DefenseStyle, GaitCycle, GaitFootstep, Handedness,
    LocomotionStyle, PaceCue, PaceLevel, PacePlan, Posture, ProceduralGait, ProceduralGaitFrame,
    ProceduralGaitSpec, SYNTH_DEFAULT_FPS, SpellStyle, SynthClip, SynthRequest, UtilityStyle,
    synth_pose, synthesize,
};
pub use terrain::{
    FlatSurface, HeightFieldSurface, RampSurface, StairSurface, SurfaceHit, TerrainSurface,
    UnevenSurface,
};
