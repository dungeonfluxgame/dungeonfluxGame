//! Hero library, chronicle carry-over, passport management, and public lobby profile wire types.

use serde::{Deserialize, Serialize};

use crate::look::wire::HeroPack;

/// Maximum number of completed-adventure chronicle entries retained per hero.
pub const MAX_HERO_CHRONICLE_ENTRIES: usize = 8;

/// One completed-adventure memory kept in a hero's personal chronicle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeroChronicleEntry {
    pub adventure_id: String,
    pub title: String,
    pub summary: String,
    pub recorded_at_ms: u64,
    /// Optional lingering fears, scars, or marks earned during this adventure.
    #[serde(default)]
    pub fears_and_scars: Vec<String>,
}

/// One catalog item carried over by a hero between campaigns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarriedItem {
    pub item_id: String,
    pub name: String,
    pub qty: u32,
}

/// Optional cross-campaign progression and loot carried over on a saved hero.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HeroCarryOver {
    #[serde(default)]
    pub gold_cp: u64,
    #[serde(default)]
    pub xp: u64,
    #[serde(default)]
    pub items: Vec<CarriedItem>,
}

impl HeroCarryOver {
    pub fn is_empty(&self) -> bool {
        self.gold_cp == 0 && self.xp == 0 && self.items.is_empty()
    }
}

/// End-of-run offer shown to a seated player so they can keep or discard the adventure's memory
/// and earned loot on their saved hero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingChronicleOffer {
    pub hero_id: u64,
    pub adventure_id: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub earned_carry_over: HeroCarryOver,
    /// Optional fears, scars, or lingering marks from the run that can be kept on the hero.
    #[serde(default)]
    pub fears_and_scars: Vec<String>,
}

/// `path::PLAY_HERO_CHRONICLE`: player's choice at the end of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChronicleDecision {
    /// True to append this run's memory to the hero's permanent backstory chronicle; false to
    /// treat the run as if it never happened.
    pub keep_story: bool,
    /// True to also carry over earned gold/XP/items into future campaigns.
    #[serde(default)]
    pub keep_items: bool,
}

/// `path::PLAY_HERO_RENAME`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroRenameRequest {
    pub hero: u64,
    pub name: String,
}

/// `path::PLAY_HERO_DELETE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroDeleteRequest {
    pub hero: u64,
}

/// `path::PLAY_HERO_EXPORT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroExportRequest {
    pub hero: u64,
}

/// `path::PLAY_HERO_EXPORT` reply: a portable `DFHERO1:...` passport code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeroPassportReply {
    pub hero: u64,
    pub code: String,
}

/// `path::PLAY_HERO_IMPORT`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroImportRequest {
    pub code: String,
}

/// `path::PLAY_HERO_ACCOUNT`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroAccountLinkRequest {
    pub hero: u64,
    pub account_id: String,
}

/// A hero the player may play, as the hero list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeroCard {
    pub id: u64,
    pub name: String,
    pub species: String,
    pub class: String,
    /// The portrait in the media library, once one is made.
    pub portrait: Option<String>,
    /// The pictures made at lock-in (the headshot the hero list shows).
    #[serde(default)]
    pub pack: HeroPack,
    /// When the hero last played, in milliseconds since the Unix epoch.
    pub last_played_ms: Option<u64>,
    /// Completed-adventure memories kept in this hero's permanent backstory.
    #[serde(default)]
    pub chronicle: Vec<HeroChronicleEntry>,
    /// Cross-campaign carried gold, XP, and items kept on this hero.
    #[serde(default)]
    pub carry_over: HeroCarryOver,
    /// Optional DungeonFlux account identifier linked to this hero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Persistent fears, scars, and campaign marks carried by this hero.
    #[serde(default)]
    pub fears_and_scars: Vec<String>,
}

/// `path::PLAY_HEROES`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeroesReply {
    pub heroes: Vec<HeroCard>,
}

/// The hero a player plays at the table, as the lobby shows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableHero {
    pub id: u64,
    pub name: String,
    pub species: String,
    pub class: String,
    /// The approved portrait: the version kept at lock-in.
    pub portrait: Option<String>,
    /// The pictures made from it at lock-in: sheet, headshot, half-body portrait, ready pose.
    pub pack: HeroPack,
}

/// One ability score of a seated party hero's public lobby profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatHeroAbility {
    /// Short key (`"STR"`, `"DEX"`, `"CON"`, `"INT"`, `"WIS"`, `"CHA"`).
    pub key: String,
    pub score: u8,
    pub modifier: i8,
}

/// Audience-safe public character sheet summary for a seated party hero in the lobby waiting
/// screen: portrait, core combat stats, ability scores, background, outlook, skills, languages,
/// gear, and public backstory. Never carries private account IDs, emails, keys, or secret notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatHeroProfile {
    /// Seat number holding this hero (`1..=6`; `0` when omitted by older fixtures).
    #[serde(default)]
    pub seat: u64,
    /// Hero library id.
    pub hero_id: u64,
    pub name: String,
    pub species: String,
    pub class: String,
    pub level: u8,
    /// Public portrait filename in the media library, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<String>,
    /// Derived maximum Hit Points, when a legal build exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_hp: Option<u32>,
    /// Derived Armor Class, when a legal build exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor_class: Option<i16>,
    /// Short note explaining Armor Class (for example, `"Chain Mail + Shield"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor_note: Option<String>,
    /// Derived Initiative modifier, when a legal build exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initiative: Option<i16>,
    /// Derived walking speed in feet, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_feet: Option<u16>,
    /// Core ability scores (`STR` through `CHA`) with modifiers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ability_scores: Vec<SeatHeroAbility>,
    /// Background name, when chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Origin feats granted by background or species.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origin_feats: Vec<String>,
    /// Alignment or outlook, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outlook: Option<String>,
    /// Proficient skills formatted with their check bonuses (for example, `"Perception +4"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    /// Languages the hero speaks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    /// Starting kit and key carried gear summary.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equipment: Vec<String>,
    /// Public quick-hit backstory summary, when written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backstory_summary: Option<String>,
    /// Public detailed backstory, when written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backstory_detail: Option<String>,
}
