//! The development battlefield page: a DungeonFlux fight drawn over a Gaussian-splat level with the
//! vendored CounterSplat renderer (`vendor/countersplat`), served by `df-battle` (crate
//! `df-battle-host`) on its own port. The host owns the fight; the page only draws what the host
//! sends (planning/tactical-combat.md, "Development battlefield").
//!
//! The wire types in [`wire`] build on every target, so the host shares them, and so do the frame
//! pacing in [`pacing`], the camera follow in [`director`] and its arithmetic in [`follow`], the
//! tilt-shift look's address parameters in [`look`], the figures' movement in
//! [`motion`] and their shapes in [`figures`], the line-of-fire, area and inspect marks in
//! [`effects`] and the inspect mode's square picking in [`pick`], so they are tested natively; the
//! page itself is WebAssembly only.

pub mod director;
pub mod effects;
pub mod figures;
pub mod follow;
pub mod look;
pub mod motion;
pub mod pacing;
pub mod pick;
pub mod wire;

#[cfg(test)]
mod director_tests;
#[cfg(test)]
mod effects_tests;
#[cfg(test)]
mod figures_tests;
#[cfg(test)]
mod follow_tests;
#[cfg(test)]
mod look_tests;
#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod pacing_tests;
#[cfg(test)]
mod pick_tests;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod camera;
#[cfg(target_arch = "wasm32")]
mod controls;
#[cfg(target_arch = "wasm32")]
mod fetch;
#[cfg(target_arch = "wasm32")]
mod hud;
#[cfg(target_arch = "wasm32")]
mod overlay;
#[cfg(target_arch = "wasm32")]
mod perf;
#[cfg(target_arch = "wasm32")]
mod splat;
#[cfg(target_arch = "wasm32")]
mod tilt;
