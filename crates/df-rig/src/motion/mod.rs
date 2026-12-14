//! The motion-blending port (`planning/coding-style.md`, "Swappable boundaries"): how one
//! [`StandardPose`] stream changes into another, behind one trait, [`MotionBlender`], over this
//! crate's own types. A switch between motions is inertialized: the incoming motion plays at once
//! and the outgoing pose's offset from it, with its velocity, decays to nothing over the
//! transition on a quintic curve, so a figure that changes what it does mid-swing keeps its
//! momentum instead of the kink a linear crossfade puts in every bone. Two real backends implement
//! it: [`KeelMotionBlender`], the production adapter over `sylphx-keel-anim` (its types never leave
//! `motion/keel.rs`), and [`NativeMotionBlender`], a faithful pure-Rust fallback. Which one runs is
//! a value, [`MotionBackend`].
//!
//! Every call is stateless: a transition is described whole ([`MotionTransition`]) and evaluated
//! at any time after its switch, so a caller replaying a clock (a paused battle, a rewound view)
//! gets the same pose for the same time.

mod keel;
mod native;

#[cfg(test)]
mod tests;

pub use keel::KeelMotionBlender;
pub use native::NativeMotionBlender;

use crate::pose::StandardPose;

/// Which motion library blends (see the module). The default is the production backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MotionBackend {
    /// [`KeelMotionBlender`], over `sylphx-keel-anim`.
    #[default]
    Keel,
    /// [`NativeMotionBlender`], this crate's own pure-Rust blending.
    Native,
}

impl MotionBackend {
    /// This backend's blender. Both are stateless, so one shared instance serves every figure.
    #[must_use]
    pub fn blender(self) -> &'static dyn MotionBlender {
        match self {
            Self::Keel => &KeelMotionBlender,
            Self::Native => &NativeMotionBlender,
        }
    }
}

/// One switch between motions, sampled around its moment: the outgoing motion one frame before
/// the switch and at it, the incoming one at it and one frame after, `frame_s` apart (the two
/// pairs give each bone's velocity). The outgoing offset settles within `duration_s`.
#[derive(Debug, Clone, Copy)]
pub struct MotionTransition<'a> {
    pub from_prev: &'a StandardPose,
    pub from: &'a StandardPose,
    pub to: &'a StandardPose,
    pub to_next: &'a StandardPose,
    pub frame_s: f32,
    pub duration_s: f32,
}

/// Motion blending (see the module). Poses are matched bone by bone; the hips' travel blends as
/// the hips' translation.
pub trait MotionBlender: Send + Sync + std::fmt::Debug {
    /// Which backend this is.
    fn backend(&self) -> MotionBackend;

    /// Adds `transition`'s outgoing offset, decayed to `elapsed_s` seconds after the switch, to
    /// `pose` (the incoming motion sampled at that time). From `duration_s` on (or sooner, when
    /// the offset would otherwise overshoot) it adds nothing.
    fn inertialize(
        &self,
        transition: &MotionTransition<'_>,
        elapsed_s: f32,
        pose: &mut StandardPose,
    );

    /// Lays `additive`'s change from `reference` over `base`, `weight` of it (clamped to 0..1).
    fn add_layer(
        &self,
        base: &mut StandardPose,
        additive: &StandardPose,
        reference: &StandardPose,
        weight: f32,
    );

    /// The weighted blend of `parts` (weights renormalized; negative weights count as zero).
    fn blend(&self, parts: &[(&StandardPose, f32)]) -> StandardPose;
}
