//! The battle dev host (`df-battle serve`): it serves the development battlefield page, the levels
//! of a CounterSplat level catalog and, on each level the page shows, a battle run by the Lua
//! battle scripts through `df-battle-script` (planning/tactical-combat.md, "Development
//! battlefield"; planning/battle-lua.md). It runs beside the table host, on its own loopback port;
//! it never touches the table's state.
//!
//! The host owns the battle; the page only draws the [`df_battlefield::wire::BattleView`] it is
//! sent. CounterSplat's asset types stay inside [`level`] and [`floor`].
//!
//! What a table builds on (planning/battle-integration.md): [`routes::BattleHost`] (`new`,
//! `start`, `outcome`, `events`, `stop`) with [`routes::BattleSettings`],
//! [`routes::BattleHostError`] and [`routes::BattleOutcome`]; [`routes::play_router`], the routes
//! it mounts; and [`hand::seats::HeroSeats`], the port where it binds phones to heroes.
//! [`routes::dev_router`], [`hand::seats::OpenSeats`] and [`serve::dev_server_router`] are the
//! development host's own.

pub mod arena;
pub mod audio;
pub mod catalog;
pub mod cloth;
pub mod custom_model;
pub mod dice;
pub mod encounter;
pub mod environments;
pub mod feed;
mod feed_words;
pub mod finisher;
pub mod floor;
pub mod gauntlet;
pub mod grpc;
pub mod hand;
pub mod intro;
pub mod level;
pub mod limits;
pub mod mcp;
pub mod models;
pub mod motions;
pub mod narration;
pub mod narration_facts;
pub mod options;
pub mod party;
pub mod replay;
pub mod routes;
pub mod scene;
pub mod serve;
pub mod sight;
pub mod spend;
pub mod standee;
pub mod tempo;
pub mod vfx;
pub mod view;
pub mod weapons;

#[cfg(test)]
mod audio_tests;
#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod dice_tests;
#[cfg(test)]
mod feed_words_tests;
#[cfg(test)]
mod finisher_tests;
#[cfg(test)]
mod floor_tests;
#[cfg(test)]
mod grpc_tests;
#[cfg(test)]
mod hand_roll_tests;
#[cfg(test)]
mod hand_tests;
#[cfg(test)]
mod intro_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod models_tests;
#[cfg(test)]
mod motions_tests;
#[cfg(test)]
mod narration_facts_tests;
#[cfg(test)]
mod narration_tests;
#[cfg(test)]
mod party_tests;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod routes_tests;
#[cfg(test)]
mod scene_tests;
#[cfg(test)]
mod sight_tests;
#[cfg(test)]
mod tempo_tests;
#[cfg(test)]
mod vfx_tests;
#[cfg(test)]
mod view_tests;
