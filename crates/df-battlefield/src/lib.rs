//! The development battlefield page: a DungeonFlux fight drawn over a Gaussian-splat level with the
//! vendored CounterSplat renderer (`vendor/countersplat`), served by `df-battle` (crate
//! `df-battle-host`) on its own port. The host owns the fight; the page only draws what the host
//! sends (planning/tactical-combat.md, "Development battlefield").
//!
//! The wire types in [`wire`] build on every target, so the host shares them, and so does the
//! frame pacing in [`pacing`], so it is tested natively; the page itself is WebAssembly only.

pub mod pacing;
pub mod wire;

#[cfg(test)]
mod pacing_tests;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod camera;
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
