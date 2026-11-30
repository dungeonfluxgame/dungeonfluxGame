//! The bounds of the fixture host. They protect against a mistake in a dev run, so they are
//! generous.

use std::time::Duration;

/// Most barrier events one run keeps. A run of one hundred actions notes a few hundred.
pub const MAXIMUM_BARRIER_EVENTS: usize = 1_000_000;
/// The longest one barrier read waits for a first event (`routes`).
pub const LONGEST_BARRIER_WAIT: Duration = Duration::from_secs(3_600);
/// The number of actions in the seeded list of J3 (#1899).
pub const SEEDED_ACTIONS: usize = 100;
