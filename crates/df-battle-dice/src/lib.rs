//! Battle dice: the server rolls every die (planning/battle-lua.md; the rules' seeded
//! `host.roll` and `host.request_draw` decide every value, and replays depend on them) and sends a
//! seeded throw; the page tumbles the dice in a tray with real physics so every die comes to rest
//! showing the number the server already rolled.
//!
//! - [`wire`]: what the page is sent (each die's kind and number, a seed or frames).
//! - [`solids`]: the dice's shapes and printed numbers, shared by the physics and the page.
//! - [`playback`]: a track's pose at any moment, for the page.
//! - [`throw_dice`]: launches from a seed, the [`DiceTumble`] port, the relabel.
//!   [`RapierTumbler`] is its Rapier adapter (pure Rust, on the native host and in the page's
//!   WebAssembly alike) and [`FakeTumbler`] its fake.

pub mod playback;
pub mod solids;
pub mod wire;

mod fake;
mod rapier;
mod throw;

pub use fake::{FAKE_TUMBLE_FRAMES, FakeTumbler};
pub use rapier::RapierTumbler;
pub use throw::{
    DiceTumble, DieRoll, Launch, MAXIMUM_DICE, MAXIMUM_TRACK_FRAMES, SEEDED_SETTLE_MS,
    SEEDED_SETTLE_MS_PER_DIE, ThrowError, Tumble, TumbleError, dice_for, launches, relabelled,
    throw_dice,
};

#[cfg(test)]
mod solids_tests;
#[cfg(test)]
mod throw_tests;
