//! Battle dice: the server throws its own dice in a tray with real physics so the page can show
//! them tumbling, and every die comes to rest showing the number the server already rolled
//! (planning/battle-lua.md; the rules' seeded `host.roll` and `host.request_draw` decide every
//! value, and replays depend on them).
//!
//! - [`wire`]: what the page is sent (each die's kind, numbers and frames), on every target.
//! - [`solids`]: the dice's shapes and printed numbers, shared by the physics and the page.
//! - [`playback`]: a track's pose at any moment, for the page.
//! - [`throw_dice`] (native only): launches from a seed, the [`DiceTumble`] port, the relabel.
//!   [`JoltTumbler`] is its Jolt Physics adapter (C++, built by CMake, never in the page's
//!   module) and [`FakeTumbler`] its fake.

pub mod playback;
pub mod solids;
pub mod wire;

#[cfg(not(target_arch = "wasm32"))]
mod fake;
#[cfg(not(target_arch = "wasm32"))]
mod jolt;
#[cfg(not(target_arch = "wasm32"))]
mod throw;

#[cfg(not(target_arch = "wasm32"))]
pub use fake::{FAKE_TUMBLE_FRAMES, FakeTumbler};
#[cfg(not(target_arch = "wasm32"))]
pub use jolt::JoltTumbler;
#[cfg(not(target_arch = "wasm32"))]
pub use throw::{
    DiceTumble, DieRoll, Launch, MAXIMUM_DICE, MAXIMUM_TRACK_FRAMES, ThrowError, Tumble,
    TumbleError, dice_for, launches, relabelled, throw_dice,
};

#[cfg(test)]
mod solids_tests;
#[cfg(test)]
mod throw_tests;
