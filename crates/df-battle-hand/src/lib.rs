//! The battle hand (planning/battle-lua.md, "Handheld control"): the phone page a player uses to
//! play one hero's turns in a `df-battle` fight, and the wire types the host and the page share.
//!
//! The page shows only what the server sends: the options the rules offer now, in words, and the
//! squares a move may end on. It sends back an option's id; the server checks it again. No rule
//! runs here. The wire module builds natively, so `df-battle-host` uses it without the page.

pub mod wire;

#[cfg(any(target_arch = "wasm32", test))]
mod present;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod draw;
#[cfg(any(target_arch = "wasm32", test))]
mod fetch;

#[cfg(test)]
mod present_tests;
#[cfg(test)]
mod wire_tests;
