mod battle;
mod combatant;
mod init;
mod pathing;
mod spec;

/// Most combatants one battle admits. Spawn lists, per-actor records keyed by another combatant
/// and decoded snapshots share this bound, so every admitted battle round-trips.
pub(super) const MAXIMUM_COMBATANTS: usize = 64;
/// Most cells the combatants of one battle can occupy: each is at most Huge (3 by 3 cells).
pub(super) const MAXIMUM_OCCUPIED_CELLS: usize = MAXIMUM_COMBATANTS * 9;
/// Most outstanding Help effects one battle retains; Help refuses a new one beyond this.
pub(super) const MAXIMUM_HELP_EFFECTS: usize = 64;

pub use battle::{Battle, CreatureExperience, EncounterExperience, PendingReaction};
pub use combatant::{Budget, Combatant, Health};
pub(crate) use combatant::{Effect, HelpEffect, PendingMove};
pub use init::begin;
pub(super) use init::{begin_faces, validate_source_profile};
pub use spec::{CombatantSpec, CreatureKind, Side, Size};
