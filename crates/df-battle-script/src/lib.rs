//! The battle's ECS world and Lua host (`planning/battle-lua.md`): CounterSplat's ECS and its
//! `ecs.*` Lua bridge, the `host` API, `require` over `rules/`, `data/` and `scripts/`, live
//! reload of saved files, the Lua test runner and the snapshot the page draws. Lua runs on the
//! server only.

mod battle;
mod dice;
mod engine;
mod grid;
mod host_api;
mod limits;
mod modules;
mod runtime;
mod snapshot;
mod watch;

#[cfg(test)]
mod lua_tests;

pub use grid::{BattleGrid, Cover, FlatGrid, GridSquare};
pub use runtime::{BattleConfig, BattleError, BattleRuntime};
pub use snapshot::{BattleSnapshot, CombatantSnapshot, FeedEvent, GridSnapshot, ReloadStatus};
