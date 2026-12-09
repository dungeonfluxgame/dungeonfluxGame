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

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod party_tests;
#[cfg(test)]
mod profile_tests;
#[cfg(test)]
mod rig_tests;

pub use clip::{CLIP_FORMAT, StandardClip};
pub use convention::{Convention, Conventions};
pub use error::{ClipCause, ConventionCause, GlbCause, RigError};
pub use math::{Mat4, Quat, Transform, Vec3};
pub use pose::StandardPose;
pub use profile::RigProfile;
pub use rig::{Picture, PictureKind, Rig, RigClip, RiggedModel, Skin, SkinnedMesh};
pub use skeleton::{BONE_COUNT, StandardBone};
