//! Rigged battle figures (planning/battle-models.md): read a skinned GLB ([`RiggedModel`]) and a
//! clip GLB ([`RigClip`]), match a rig's bones to the standard skeleton `biped`
//! ([`StandardBone`]) by its naming convention ([`Conventions`], from
//! `assets/battle/models/skeletons.json`), build its [`RigProfile`], turn any rig's clip into a
//! [`StandardClip`], and play a [`StandardPose`] on any rig (the retarget,
//! [`RigProfile::pose_locals`]), so every humanoid shares one clip library, its skin weights
//! repaired anatomically on load ([`RiggedModel::repair_skin`]). Its IK sits behind one port,
//! [`IkSolver`], with two backends picked by [`IkBackend`]: [`KeelIkSolver`] over
//! `sylphx-keel-anim` and the pure-Rust [`NativeIkSolver`]; its motion blending (inertialized
//! switches, additive layers, weighted blends) behind another, [`MotionBlender`], picked by
//! [`MotionBackend`]: [`KeelMotionBlender`] and the pure-Rust [`NativeMotionBlender`]. A weapon
//! is fitted to a hand of any size, the fingers closed on it and the off hand kept on it
//! ([`HandMeasure`], [`WeaponHold`], [`steady_off_hand`]). A rigged model of any source is fitted
//! into the standard skeleton when it is made ([`fit_rig`], [`RigFit`]). No GPU and
//! no I/O: native and wasm32. The GLB reader is our own, over serde_json; the public API uses only
//! this crate's types (no Keel type leaves `ik/keel.rs` or `motion/keel.rs`).

mod bvh;
mod clip;
mod convention;
mod decimate;
mod elbow;
mod error;
mod fit;
mod glb;
mod hold;
mod ik;
mod math;
mod motion;
mod onboard;
mod pose;
mod profile;
mod rig;
mod skeleton;
mod skin;
mod socket;
mod solver;
mod weapon;

#[cfg(test)]
mod bvh_tests;
#[cfg(test)]
mod fit_tests;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod hold_tests;
#[cfg(test)]
mod onboard_tests;
#[cfg(test)]
mod party_tests;
#[cfg(test)]
mod profile_tests;
#[cfg(test)]
mod rig_tests;
#[cfg(test)]
mod skin_tests;
#[cfg(test)]
mod socket_tests;
#[cfg(test)]
mod solver_tests;
#[cfg(test)]
mod weapon_tests;

pub use clip::{CLIP_FORMAT, StandardClip};
pub use convention::{Convention, Conventions};
pub use decimate::{decimate_rigid_mesh, decimate_weapon_glb};
pub use elbow::ElbowGuard;
pub use error::{
    BvhCause, ClipCause, ConventionCause, FitCause, GlbCause, HoldCause, RigError, WeaponCause,
};
pub use fit::{GaitCycleCut, GaitCycleFit};
pub use glb::{DEFAULT_FACING_TURN_DEGREES, rotate_glb_root_nodes_y, turn_glb_y};
pub use hold::{
    ClosedHand, ClosedVertex, GripWrists, HandMeasure, OffHandHold, OffHandOutcome, PalmVotes,
    ShieldStrap, WeaponHold, steady_off_hand,
};
pub use ik::{
    AimIkOutcome, AimIkRequest, FootPlacementOutcome, FootPlacementRequest, FootPlant,
    GroundContact, IkBackend, IkGround, IkPose, IkSolver, KeelIkSolver, NativeIkSolver,
    UPPER_BODY_AIM_CHAIN,
};
pub use math::{Mat4, Quat, Transform, Vec3};
pub use motion::{
    KeelMotionBlender, MotionBackend, MotionBlender, MotionTransition, NativeMotionBlender,
};
pub use onboard::{
    Axis, BodyMeasure, FitCheck, FitCheckId, FitMeasures, FitOutcome, FitReport, FitSource,
    FittedHand, FittedNode, FittedSocket, HandSummary, OutlineNode, ProposedBone, RIG_FIT_FORMAT,
    RestPoseKind, RigFit, RigProposal, SkeletonOutline, conform_glb, fit_rig, skeleton_outline,
};
pub use pose::StandardPose;
pub use profile::RigProfile;
pub use rig::{Picture, PictureKind, Rig, RigClip, RiggedModel, RigidMesh, Skin, SkinnedMesh};
pub use skeleton::{BONE_COUNT, StandardBone};
pub use skin::{LEAST_WEIGHT, SkinRepair};
pub use socket::{
    HandMetric, HandTipKind, SOCKET_COUNT, SocketFrame, SocketId, WeaponSocket,
    wielder_weapon_scale,
};
pub use solver::{
    ArmSide, BowAimInput, BowAimResult, CLAVICLE_MAX_ELEVATION_DEG, CLAVICLE_MAX_PROTRACTION_DEG,
    CLAVICLE_MAX_ROLL_DEG, ELBOW_MAX_FLEXION_DEG, KNEE_MAX_FLEXION_DEG, LegIkConfig, LegSide,
    TwoBoneIkConfig, TwoBoneIkOutcome, enforce_humanoid_limits, solve_bow_aim,
    solve_two_bone_arm_ik, solve_two_bone_leg_ik, solve_two_hand_chord,
};
pub use weapon::{
    HandleFit, WEAPON_CLASS_COUNT, WeaponClass, WeaponMeta, measure_weapon_handle,
    normalize_weapon_glb, pack_rigid_mesh_glb, regrip_weapon_glb,
};
