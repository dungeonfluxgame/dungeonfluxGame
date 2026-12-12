//! Rigged battle figures (planning/battle-models.md): read a skinned GLB ([`RiggedModel`]) and a
//! clip GLB ([`RigClip`]), match a rig's bones to the standard skeleton `biped`
//! ([`StandardBone`]) by its naming convention ([`Conventions`], from
//! `assets/battle/models/skeletons.json`), build its [`RigProfile`], turn any rig's clip into a
//! [`StandardClip`], and play a [`StandardPose`] on any rig (the retarget,
//! [`RigProfile::pose_locals`]), so every humanoid shares one clip library. Pure Rust, no GPU and
//! no I/O: native and wasm32. The GLB reader is our own, over serde_json; the public API uses
//! only this crate's types.

mod clip;
mod convention;
mod error;
mod glb;
mod math;
mod pose;
mod profile;
mod rig;
mod skeleton;
mod socket;
mod solver;
mod weapon;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod party_tests;
#[cfg(test)]
mod profile_tests;
#[cfg(test)]
mod rig_tests;
#[cfg(test)]
mod socket_tests;
#[cfg(test)]
mod solver_tests;
#[cfg(test)]
mod weapon_tests;

pub use clip::{CLIP_FORMAT, StandardClip};
pub use convention::{Convention, Conventions};
pub use error::{ClipCause, ConventionCause, GlbCause, RigError, WeaponCause};
pub use glb::{DEFAULT_FACING_TURN_DEGREES, rotate_glb_root_nodes_y, turn_glb_y};
pub use math::{Mat4, Quat, Transform, Vec3};
pub use pose::StandardPose;
pub use profile::RigProfile;
pub use rig::{Picture, PictureKind, Rig, RigClip, RiggedModel, RigidMesh, Skin, SkinnedMesh};
pub use skeleton::{BONE_COUNT, StandardBone};
pub use socket::{
    HandMetric, HandTipKind, SOCKET_COUNT, SocketFrame, SocketId, WeaponSocket,
    wielder_weapon_scale,
};
pub use solver::{
    BowAimInput, BowAimResult, TwoBoneIkConfig, TwoBoneIkOutcome, solve_bow_aim,
    solve_two_bone_arm_ik, solve_two_hand_chord,
};
pub use weapon::{WEAPON_CLASS_COUNT, WeaponClass, WeaponMeta, normalize_weapon_glb};
