//! Size, count and time bounds of the battle runtime. They only guard against mistakes in scripts.
use std::time::Duration;

/// How often the owner thread looks for saved files while no call arrives.
pub(crate) const RELOAD_POLL: Duration = Duration::from_millis(250);

/// Most events `battle.feed` keeps; older ones are dropped first.
pub(crate) const FEED_EVENTS: usize = 64;

/// Most `turns.tick()` calls one `step()` makes while waiting for the next combatant's turn.
pub(crate) const MAXIMUM_TICKS_PER_STEP: u32 = 200;

/// Most dice one `host.roll` or `host.request_draw` throws.
pub(crate) const MAXIMUM_DICE_PER_ROLL: i64 = 1_000;

/// Most sides a die may have.
pub(crate) const MAXIMUM_DIE_SIDES: i64 = 1_000;

/// Approximate Lua instructions one host call may run; it stops an endless loop in a script.
pub(crate) const INSTRUCTION_BUDGET: u64 = 200_000_000;

/// Most memory the Lua allocator may hold.
pub(crate) const MEMORY_LIMIT_BYTES: usize = 512 * 1024 * 1024;

/// Calls waiting for the owner thread before a caller is told it is busy.
pub(crate) const COMMAND_QUEUE_CAPACITY: usize = 64;
