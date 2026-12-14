//! The battle's ECS world and Lua host (`planning/battle-lua.md`): CounterSplat's ECS and its
//! `ecs.*` Lua bridge, the `host` API (with `host.motion` over df-anim's motion database),
//! `require` over `rules/`, `data/` and `scripts/`, live reload of saved files, the Lua test
//! runner, the snapshot the page draws, and the checkpoints and tick traces a replay is made of.
//! Lua runs on the server only.

mod battle;
mod checkpoint;
mod dice;
mod engine;
mod grid;
mod host_api;
mod limits;
mod modules;
mod motion;
mod runtime;
mod snapshot;
mod sync;
mod trace;
mod watch;

#[cfg(test)]
mod checkpoint_tests;
#[cfg(test)]
mod hand_draw_tests;
#[cfg(test)]
mod lua_tests;

pub use checkpoint::BattleCheckpoint;
pub use grid::{BattleGrid, Cover, FlatGrid, GridSquare};
pub use motion::{
    BattleMotions, MOTION_CUES_FIELD, MotionCue, MotionLoadError, MotionRefusalReason,
    TableWeapons, WeaponClasses, motion_cues,
};
pub use runtime::{BattleConfig, BattleError, BattleRuntime};
pub use snapshot::{BattleSnapshot, CombatantSnapshot, FeedEvent, GridSnapshot, ReloadStatus};
pub use sync::{HeroBattleState, MAX_EXHAUSTION_LEVEL, extract_hero_states};
pub use trace::{Decision, DiceRoll, TickTrace};
