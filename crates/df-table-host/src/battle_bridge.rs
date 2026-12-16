//! Integration bridge between the Lua tactical combat engine (`df-battle-script`) and Narrative
//! Engine v2 (`df-narrative` + `persona::story`).
//!
//! Translates live Lua `FeedEvent`s into typed [`df_narrative::CombatFeedEvent`]s, drives
//! [`df_narrative::CombatEventDigest`] to detect tactical combos and mid-fight foreshadowed
//! surprises, updates [`Story::steering`], and provides the playable 5-wave Level 20 brutal combat
//! gauntlet (*The Crucible of the Ashen Crown*).

mod ashen_crown;
mod gauntlet;
mod sync;
#[cfg(test)]
mod tests;

pub use crate::persona::story::Story;

pub use self::ashen_crown::ashen_crown_gauntlet;
pub use self::gauntlet::{
    GauntletRunReport, SyncedWaveResult, WaveRunResult, run_ashen_crown_gauntlet,
    run_gauntlet_wave, run_gauntlet_wave_synced, translate_feed_event,
};
pub(crate) use self::gauntlet::set_battle_bridge_logging_enabled;
pub use self::sync::{
    BagSyncResources, TabletopHeroSync, apply_battle_state_to_tabletop, extract_bag_resources,
    hero_state_from_tabletop, inventory_consumptions_from_battle, vitals_changes_from_battle,
};
