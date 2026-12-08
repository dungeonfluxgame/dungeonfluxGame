//! The development battlefield page: a DungeonFlux fight drawn over a Gaussian-splat level with the
//! vendored CounterSplat renderer (`vendor/countersplat`), served by `df-battle` (crate
//! `df-battle-host`) on its own port. The host owns the fight; the page only draws what the host
//! sends (planning/tactical-combat.md, "Development battlefield").
//!
//! The wire types in [`wire`] build on every target, so the host shares them, and so do the frame
//! pacing in [`pacing`], the camera follow in [`director`] and its arithmetic in [`follow`], the
//! look's address parameters (tilt-shift, colour grade, motion blur) in [`look`], the colour
//! grade's presets in [`grade`], the motion blur's settings in [`shutter`], the figures' movement
//! in [`motion`] and their shapes in [`figures`], the line-of-fire, area and inspect marks in
//! [`effects`] and the inspect mode's square picking in [`pick`], the effect library in [`vfx`],
//! its timing in [`vfx_play`] and pieces in [`vfx_shapes`], the missiles in [`projectiles`] and
//! the figures' art in [`sprites`], so they are tested natively; the page itself is WebAssembly
//! only.

pub mod director;
pub mod effects;
pub mod figures;
pub mod follow;
pub mod grade;
pub mod look;
pub mod motion;
pub mod pacing;
pub mod pick;
pub mod projectiles;
pub mod shutter;
pub mod sprites;
pub mod timeline;
pub mod vfx;
pub mod vfx_play;
pub mod vfx_shapes;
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
#[cfg(test)]
mod projectiles_tests;
#[cfg(test)]
mod shutter_tests;
#[cfg(test)]
mod sprites_tests;
#[cfg(test)]
mod vfx_play_tests;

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
mod motion_blur;
#[cfg(target_arch = "wasm32")]
mod overlay;
#[cfg(target_arch = "wasm32")]
mod perf;
#[cfg(target_arch = "wasm32")]
mod post;
#[cfg(target_arch = "wasm32")]
mod splat;
#[cfg(target_arch = "wasm32")]
mod vfx_stage;
