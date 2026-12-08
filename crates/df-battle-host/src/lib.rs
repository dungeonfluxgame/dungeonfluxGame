//! The battle dev host (`df-battle serve`): it serves the development battlefield page, the levels
//! of a CounterSplat level catalog and a fight it stages on each level with `df-rules`
//! (planning/tactical-combat.md, "Development battlefield"). It runs beside the table host, on its
//! own loopback port; it never touches the table's state.
//!
//! The host owns the fight; the page only draws the [`df_battlefield::wire::BattleView`] it is
//! sent. CounterSplat's asset types stay inside [`level`] and [`floor`].

pub mod battle;
pub mod catalog;
pub mod dice;
pub mod floor;
pub mod level;
pub mod limits;
pub mod options;
pub mod roster;
pub mod routes;
pub mod serve;
pub mod srd;

#[cfg(test)]
mod battle_tests;
#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod floor_tests;
#[cfg(test)]
mod routes_tests;
