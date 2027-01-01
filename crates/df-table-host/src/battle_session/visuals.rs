//! Hero/NPC combatant visual profiles, SRD 5.2.1 weapon loadouts, and standee/GLB uploads.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use df_playground::media::is_plain_file_name;
use df_playground::path::MEDIA_LINK_PARAM;

use crate::state::AppState;
use crate::world::atlas::WorldAtlas;

use super::BATTLE_SEAT_GRANT_HEADER;
use super::http::http_exchange_raw;
use super::lifecycle::{host_grant_header, now_epoch_ms};
use super::sync::parse_hero_numeric_id;

const MAX_STANDEE_UPLOAD_BYTES: usize = 8 * 1024 * 1024;
const MAX_MODEL_GLB_UPLOAD_BYTES: usize = 24 * 1024 * 1024;

/// Wire-compatible per-combatant SRD 5.2.1 weapon, shield, and focus loadout forwarded to
/// `df-battle-host` for 3D bone-socket attachment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponLoadoutPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_hand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_hand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default)]
    pub versatile_two_handed: bool,
}

impl WeaponLoadoutPayload {
    fn is_empty(&self) -> bool {
        self.main_hand.is_none()
            && self.off_hand.is_none()
            && self.ranged.is_none()
            && self.focus.is_none()
    }
}

/// Wire-compatible per-combatant visual override forwarded to `df-battle-host`
/// (`ALPHA-153`, `ALPHA-154`, `ALPHA-171`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombatantVisualPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standee_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub species_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loadout: Option<WeaponLoadoutPayload>,
}

/// Normalizes a hero sheet's SRD 5.2.1 class field to its closed snake_case key.
fn normalize_srd_class(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "barbarian" => Some("barbarian"),
        "bard" => Some("bard"),
        "cleric" => Some("cleric"),
        "druid" => Some("druid"),
        "fighter" => Some("fighter"),
        "monk" => Some("monk"),
        "paladin" => Some("paladin"),
        "ranger" => Some("ranger"),
        "rogue" => Some("rogue"),
        "sorcerer" => Some("sorcerer"),
        "warlock" => Some("warlock"),
        "wizard" => Some("wizard"),
        _ => None,
    }
}

/// Normalizes a hero sheet's SRD 5.2.1 species field to its closed snake_case key.
fn normalize_srd_species(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "human" => Some("human"),
        "elf" => Some("elf"),
        "dwarf" => Some("dwarf"),
        "halfling" => Some("halfling"),
        "gnome" => Some("gnome"),
        "dragonborn" => Some("dragonborn"),
        "goliath" => Some("goliath"),
        "orc" => Some("orc"),
        "tiefling" => Some("tiefling"),
        _ => None,
    }
}

/// Derives a closed animation style key from a hero's SRD 5.2.1 `class_id` and structured sheet
/// loadout (`attacks[*].id` and `equipment` shield check — zero prose keyword matching).
fn derive_hero_anim_style(class_id: &str, sheet: Option<&serde_json::Value>) -> &'static str {
    let attack_ids: Vec<String> = sheet
        .and_then(|s| s.get("attacks"))
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id").and_then(serde_json::Value::as_str))
                .map(|id| id.trim().to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let has_shield = sheet
        .and_then(|s| s.get("equipment"))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.as_str()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("shield"))
            })
        });
    let has_any = |ids: &[&str]| attack_ids.iter().any(|id| ids.contains(&id.as_str()));
    let has_bow = has_any(&["longbow", "shortbow", "light_crossbow", "heavy_crossbow"]);
    let has_heavy = has_any(&[
        "greataxe",
        "greatsword",
        "maul",
        "halberd",
        "glaive",
        "pike",
    ]);
    let has_rapier = has_any(&["rapier"]);
    let light_melee_count = attack_ids
        .iter()
        .filter(|id| {
            matches!(
                id.as_str(),
                "scimitar" | "shortsword" | "handaxe" | "dagger" | "light_hammer" | "sickle"
            )
        })
        .count();

    match class_id {
        "barbarian" => "berserker",
        "bard" => "bard_flair",
        "cleric" | "druid" => "divine_caster",
        "monk" => "monk",
        "paladin" => "heavy_knight",
        "rogue" => "rogue_prowl",
        "sorcerer" | "warlock" | "wizard" => "arcane_caster",
        "ranger" => {
            if !has_bow && light_melee_count >= 2 && !has_shield {
                "dual_wield"
            } else {
                "archer"
            }
        }
        "fighter" => {
            if has_heavy && !has_shield {
                "berserker"
            } else if has_bow && attack_ids.len() == 1 {
                "archer"
            } else if !has_shield && light_melee_count >= 2 {
                "dual_wield"
            } else if !has_shield && has_rapier {
                "duelist"
            } else {
                "heavy_knight"
            }
        }
        _ => "heavy_knight",
    }
}

/// Closed SRD 5.2.1 weapon properties used strictly by canonical ID to assemble
/// [`WeaponLoadoutPayload`] (zero prose keyword matching).
#[derive(Clone, Copy)]
struct SrdWeaponTraits {
    id: &'static str,
    is_ranged: bool,
    is_thrown: bool,
    is_light: bool,
    is_two_handed: bool,
    is_versatile: bool,
    is_dagger: bool,
}

const CLOSED_SRD_WEAPONS: &[SrdWeaponTraits] = &[
    SrdWeaponTraits {
        id: "club",
        is_ranged: false,
        is_thrown: false,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "dagger",
        is_ranged: false,
        is_thrown: true,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: true,
    },
    SrdWeaponTraits {
        id: "greatclub",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "handaxe",
        is_ranged: false,
        is_thrown: true,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "javelin",
        is_ranged: false,
        is_thrown: true,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "light_hammer",
        is_ranged: false,
        is_thrown: true,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "mace",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "quarterstaff",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: true,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "sickle",
        is_ranged: false,
        is_thrown: false,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "spear",
        is_ranged: false,
        is_thrown: true,
        is_light: false,
        is_two_handed: false,
        is_versatile: true,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "dart",
        is_ranged: true,
        is_thrown: true,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "light_crossbow",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "shortbow",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "sling",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "battleaxe",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: true,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "flail",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "glaive",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "greataxe",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "greatsword",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "halberd",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "lance",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "longsword",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: true,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "maul",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "morningstar",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "pike",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "rapier",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "scimitar",
        is_ranged: false,
        is_thrown: false,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "shortsword",
        is_ranged: false,
        is_thrown: false,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "trident",
        is_ranged: false,
        is_thrown: true,
        is_light: false,
        is_two_handed: false,
        is_versatile: true,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "warhammer",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: true,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "war_pick",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: true,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "whip",
        is_ranged: false,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "blowgun",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "hand_crossbow",
        is_ranged: true,
        is_thrown: false,
        is_light: true,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "heavy_crossbow",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "longbow",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "musket",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: true,
        is_versatile: false,
        is_dagger: false,
    },
    SrdWeaponTraits {
        id: "pistol",
        is_ranged: true,
        is_thrown: false,
        is_light: false,
        is_two_handed: false,
        is_versatile: false,
        is_dagger: false,
    },
];

const CLOSED_SRD_FOCUS_IDS: &[&str] = &[
    "arcane_focus_staff",
    "druidic_focus_wooden_staff",
    "arcane_focus_wand",
    "druidic_focus_yew_wand",
    "arcane_focus_rod",
    "arcane_focus_crystal",
    "arcane_focus_orb",
    "holy_symbol_reliquary",
    "holy_symbol_amulet",
    "holy_symbol_emblem",
    "druidic_focus_sprig_of_mistletoe",
    "spellbook",
];

fn lookup_closed_weapon(raw: &str) -> Option<&'static SrdWeaponTraits> {
    let normalized = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    CLOSED_SRD_WEAPONS
        .iter()
        .find(|weapon| weapon.id == normalized.as_str())
}

fn lookup_closed_focus(raw: &str) -> Option<&'static str> {
    let normalized = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    CLOSED_SRD_FOCUS_IDS
        .iter()
        .copied()
        .find(|&id| id == normalized.as_str())
}

fn starter_loadout_for_class(class_id: &str) -> Option<WeaponLoadoutPayload> {
    let mk = |main: Option<&str>, off: Option<&str>, ranged: Option<&str>, focus: Option<&str>| {
        let versatile = main
            .and_then(lookup_closed_weapon)
            .is_some_and(|w| w.is_versatile)
            && off.is_none();
        WeaponLoadoutPayload {
            main_hand: main.map(ToOwned::to_owned),
            off_hand: off.map(ToOwned::to_owned),
            ranged: ranged.map(ToOwned::to_owned),
            focus: focus.map(ToOwned::to_owned),
            versatile_two_handed: versatile,
        }
    };
    match class_id {
        "barbarian" => Some(mk(Some("greataxe"), None, Some("handaxe"), None)),
        "bard" => Some(mk(Some("rapier"), Some("dagger"), None, None)),
        "cleric" => Some(mk(
            Some("mace"),
            Some("shield"),
            None,
            Some("holy_symbol_amulet"),
        )),
        "druid" => Some(mk(
            Some("quarterstaff"),
            Some("shield"),
            None,
            Some("druidic_focus_wooden_staff"),
        )),
        "fighter" => Some(mk(Some("longsword"), Some("shield"), Some("javelin"), None)),
        "monk" => Some(mk(Some("spear"), None, Some("dagger"), None)),
        "paladin" => Some(mk(
            Some("longsword"),
            Some("shield"),
            Some("javelin"),
            Some("holy_symbol_amulet"),
        )),
        "ranger" => Some(mk(
            Some("scimitar"),
            Some("shortsword"),
            Some("longbow"),
            None,
        )),
        "rogue" => Some(mk(
            Some("shortsword"),
            Some("dagger"),
            Some("shortbow"),
            None,
        )),
        "sorcerer" => Some(mk(Some("dagger"), None, None, Some("arcane_focus_orb"))),
        "warlock" => Some(mk(
            Some("dagger"),
            None,
            Some("light_crossbow"),
            Some("arcane_focus_wand"),
        )),
        "wizard" => Some(mk(Some("quarterstaff"), None, None, Some("spellbook"))),
        _ => None,
    }
}

/// Deterministically derives a hero's [`WeaponLoadoutPayload`] from structured sheet
/// `attacks[*].id` and exact SRD 5.2.1 `equipment` entries
/// (`df_rules::srd_equipment_prices::equipment`), falling back to the closed SRD 5.2.1 class
/// starter kit when a sheet lists no weapons.
pub(super) fn derive_hero_weapon_loadout(
    class_id: Option<&str>,
    sheet: Option<&serde_json::Value>,
) -> Option<WeaponLoadoutPayload> {
    let mut weapon_ids: Vec<&'static str> = sheet
        .and_then(|s| s.get("attacks"))
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id").and_then(serde_json::Value::as_str))
                .filter_map(lookup_closed_weapon)
                .map(|w| w.id)
                .collect()
        })
        .unwrap_or_default();

    let mut has_shield = false;
    let mut focus: Option<&'static str> = None;
    if let Some(items) = sheet
        .and_then(|s| s.get("equipment"))
        .and_then(serde_json::Value::as_array)
    {
        for item in items.iter().filter_map(serde_json::Value::as_str) {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let kebab = trimmed.to_ascii_lowercase().replace(['_', ' '], "-");
            if let Some(entry) = df_rules::srd_equipment_prices::equipment(&kebab) {
                match entry.category {
                    df_rules::srd_equipment_prices::EquipmentCategory::Shield => {
                        has_shield = true;
                    }
                    df_rules::srd_equipment_prices::EquipmentCategory::SimpleWeapon
                    | df_rules::srd_equipment_prices::EquipmentCategory::MartialWeapon => {
                        if let Some(weapon) = lookup_closed_weapon(entry.id)
                            && !weapon_ids.contains(&weapon.id)
                        {
                            weapon_ids.push(weapon.id);
                        }
                    }
                    _ => {}
                }
                if focus.is_none() {
                    focus = lookup_closed_focus(entry.id);
                }
            } else if trimmed.eq_ignore_ascii_case("shield") {
                has_shield = true;
            } else if focus.is_none() {
                focus = lookup_closed_focus(trimmed);
            }
        }
    }

    if weapon_ids.is_empty() && !has_shield && focus.is_none() {
        return class_id.and_then(starter_loadout_for_class);
    }

    let specs: Vec<&'static SrdWeaponTraits> = weapon_ids
        .iter()
        .filter_map(|id| lookup_closed_weapon(id))
        .collect();
    let mut melee: Vec<&'static SrdWeaponTraits> =
        specs.iter().copied().filter(|w| !w.is_ranged).collect();
    melee.sort_by_key(|w| {
        if w.is_two_handed {
            0_u8
        } else if !w.is_thrown && !w.is_dagger {
            1_u8
        } else if !w.is_dagger {
            2_u8
        } else {
            3_u8
        }
    });

    let main = melee.first().copied();
    let mut off_hand = has_shield.then(|| "shield".to_owned());
    if off_hand.is_none()
        && let Some(primary) = main
        && primary.is_light
    {
        if let Some(second) = melee.iter().skip(1).copied().find(|w| w.is_light) {
            off_hand = Some(second.id.to_owned());
        } else if weapon_ids.iter().filter(|&&id| id == primary.id).count() >= 2 {
            off_hand = Some(primary.id.to_owned());
        }
    }
    let ranged = specs
        .iter()
        .copied()
        .find(|w| w.is_ranged)
        .or_else(|| specs.iter().copied().find(|w| w.is_thrown))
        .map(|w| w.id.to_owned());
    let main_hand = main.map(|w| w.id.to_owned());
    let versatile_two_handed = main.is_some_and(|w| w.is_versatile) && off_hand.is_none();

    let loadout = WeaponLoadoutPayload {
        main_hand,
        off_hand,
        ranged,
        focus: focus.map(ToOwned::to_owned),
        versatile_two_handed,
    };
    (!loadout.is_empty()).then_some(loadout)
}

/// Maps a closed SRD 5.2.1 monster stat block id to its default `(anim_style, species_id)`.
fn derive_srd_archetype_visual(statblock_id: &str) -> (Option<&'static str>, Option<&'static str>) {
    match statblock_id.trim() {
        "knight" | "guard" | "guard_captain" | "warrior_infantry" | "warrior_veteran"
        | "hobgoblin_warrior" | "hobgoblin_captain" | "shield_guardian" | "skeleton" => {
            (Some("heavy_knight"), None)
        }
        "berserker" | "tough" | "tough_boss" | "bugbear_warrior" | "gnoll_warrior" | "ogre"
        | "gladiator" | "troll" => (Some("berserker"), None),
        "bandit_captain" | "pirate_captain" | "noble" => (Some("duelist"), None),
        "bandit" | "pirate" | "goblin_boss" => (Some("dual_wield"), None),
        "scout" => (Some("archer"), None),
        "goblin" | "goblin_minion" | "kobold" | "spy" | "assassin" | "bugbear_stalker" => {
            (Some("rogue_prowl"), None)
        }
        "mage" | "archmage" | "cultist" => (Some("arcane_caster"), None),
        "priest" | "priest_acolyte" | "cultist_fanatic" | "druid" => (Some("divine_caster"), None),
        _ => (None, None),
    }
}

#[derive(Debug, Clone)]
pub(super) struct StandeeSource {
    pub(super) combatant_id: String,
    pub(super) file_name: String,
    pub(super) mode: &'static str,
}

#[derive(Debug, Clone)]
pub(super) struct ModelUploadSource {
    pub(super) combatant_id: String,
    pub(super) path: std::path::PathBuf,
}

fn signed_media_url(app: &AppState, media_name: &str) -> Option<String> {
    if !is_plain_file_name(media_name) {
        return None;
    }
    let now_secs = now_epoch_ms() / 1_000;
    let path = match app.session_id() {
        Some(sid) if !sid.is_empty() => format!("/s/{sid}/playground/media/{media_name}"),
        _ => format!("/playground/media/{media_name}"),
    };
    match app.media_links().link(media_name, now_secs) {
        Some(sig) => Some(format!("{path}?{MEDIA_LINK_PARAM}={sig}")),
        None => Some(path),
    }
}

fn signed_portrait_thumbnail_url(app: &AppState, media_name: &str) -> Option<String> {
    let base = signed_media_url(app, media_name)?;
    if base.contains('?') {
        Some(format!("{base}&w=256"))
    } else {
        Some(format!("{base}?w=256"))
    }
}

fn first_existing_media(media_dir: &Path, candidates: &[Option<&str>]) -> Option<String> {
    for candidate in candidates.iter().flatten() {
        let trimmed = candidate.trim();
        if is_plain_file_name(trimmed) && media_dir.join(trimmed).is_file() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn find_npc_portrait_and_condition(
    atlas: &WorldAtlas,
    npc_name: &str,
) -> (Option<String>, Option<String>) {
    let mut portrait = atlas.npc_portrait(npc_name).map(ToOwned::to_owned);
    let mut condition = None;
    if let Some(node) = atlas.current_node() {
        if let Some(state) = &node.room_state
            && let Some(occ) = state
                .occupants
                .iter()
                .find(|o| o.name.eq_ignore_ascii_case(npc_name))
            && portrait.is_none()
        {
            portrait = occ.portrait_media.clone();
        }
        if let Some(npc) = node
            .npcs
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(npc_name))
        {
            if portrait.is_none() {
                portrait = npc.portrait_media.clone();
            }
            condition = npc.visual_condition.clone();
        }
    }
    (portrait, condition)
}

/// Collects seated hero Look Studio portraits/sheets, animation profiles (`class_id`,
/// `species_id`, `anim_style`), ready custom rigged `.glb` models, and active scene NPC portraits
/// into wire-ready [`CombatantVisualPayload`] entries plus upload tasks.
pub(super) async fn collect_hero_and_npc_visuals(
    app: &AppState,
    party_sheets: &[serde_json::Value],
    seated_hero_ids: &BTreeMap<u64, String>,
    npc_combatants: &[(String, String, String)],
    atlas: Option<&WorldAtlas>,
) -> (
    BTreeMap<String, CombatantVisualPayload>,
    Vec<StandeeSource>,
    Vec<ModelUploadSource>,
) {
    let media_dir = crate::media_library::media_directory(app.playground().files());
    let mut visuals: BTreeMap<String, CombatantVisualPayload> = BTreeMap::new();
    let mut uploads: Vec<StandeeSource> = Vec::new();
    let mut model_uploads: Vec<ModelUploadSource> = Vec::new();

    for (&seat, hero_id) in seated_hero_ids {
        let hero_num = parse_hero_numeric_id(hero_id);
        let sheet_json = party_sheets.iter().find(|sheet| {
            sheet.get("id").and_then(serde_json::Value::as_str) == Some(hero_id.as_str())
        });
        let sheet_view = crate::creation::hero_sheet(app, seat).await.ok().flatten();
        let sheet_pack = sheet_view.as_ref().map(|sheet| &sheet.pack);

        let class_id = sheet_json
            .and_then(|s| s.get("class").and_then(serde_json::Value::as_str))
            .or_else(|| sheet_view.as_ref().map(|v| v.class.as_str()))
            .and_then(normalize_srd_class)
            .map(ToOwned::to_owned);
        let species_id = sheet_json
            .and_then(|s| s.get("species").and_then(serde_json::Value::as_str))
            .or_else(|| sheet_view.as_ref().map(|v| v.species.as_str()))
            .and_then(normalize_srd_species)
            .map(ToOwned::to_owned);
        let anim_style = class_id
            .as_deref()
            .map(|class| derive_hero_anim_style(class, sheet_json).to_owned());
        let loadout = derive_hero_weapon_loadout(class_id.as_deref(), sheet_json);

        if let Some(num) = hero_num {
            let glb_path = crate::creation::model_3d::hero_glb_path(app.players_dir(), num);
            // A model whose rig fit fell back stays off the battle: the hero plays as a standee.
            if glb_path.is_file()
                && crate::creation::rig_fit::hero_model_plays_rigged(app.players_dir(), num)
            {
                model_uploads.push(ModelUploadSource {
                    combatant_id: hero_id.clone(),
                    path: glb_path,
                });
            }
        }

        let pack_head = sheet_pack
            .and_then(|pack| pack.headshot.picture())
            .map(ToOwned::to_owned);
        let pack_portrait = sheet_pack
            .and_then(|pack| pack.portrait.picture())
            .map(ToOwned::to_owned);
        let pack_ready = sheet_pack
            .and_then(|pack| pack.ready.picture())
            .map(ToOwned::to_owned);
        let pack_sheet = sheet_pack
            .and_then(|pack| pack.sheet.picture())
            .map(ToOwned::to_owned);
        let approved_portrait = if let Some(num) = hero_num {
            app.seats()
                .open()
                .await
                .ok()
                .and_then(|mut open| open.books().hero(num).and_then(|h| h.portrait.clone()))
        } else {
            None
        };

        let num_head = hero_num.map(|n| format!("head-{n}.png"));
        let num_portrait = hero_num.map(|n| format!("portrait-{n}.png"));
        let num_ready = hero_num.map(|n| format!("ready-{n}.png"));
        let num_ref = hero_num.map(|n| format!("ref-{n}.png"));
        let id_head = format!("head-{hero_id}.png");
        let id_portrait = format!("portrait-{hero_id}.png");
        let id_ref = format!("ref-{hero_id}.png");

        // Never use multi-view turnaround reference sheets (`ref-*` / `pack.sheet`) for circular
        // portraits or minimap tokens (`BL-13`); keep turnaround sheets strictly for standees.
        let portrait_file = first_existing_media(
            &media_dir,
            &[
                pack_head.as_deref(),
                num_head.as_deref(),
                Some(id_head.as_str()),
                pack_portrait.as_deref(),
                approved_portrait.as_deref(),
                num_portrait.as_deref(),
                Some(id_portrait.as_str()),
                pack_ready.as_deref(),
                num_ready.as_deref(),
            ],
        );

        let turnaround_file = first_existing_media(
            &media_dir,
            &[
                pack_sheet.as_deref(),
                num_ref.as_deref(),
                Some(id_ref.as_str()),
            ],
        );
        let bust_fallback = first_existing_media(
            &media_dir,
            &[
                pack_portrait.as_deref(),
                approved_portrait.as_deref(),
                num_portrait.as_deref(),
                Some(id_portrait.as_str()),
                pack_head.as_deref(),
                num_head.as_deref(),
                Some(id_head.as_str()),
            ],
        );

        if let Some(file_name) = turnaround_file {
            uploads.push(StandeeSource {
                combatant_id: hero_id.clone(),
                file_name,
                mode: "turnaround_front",
            });
        } else if let Some(file_name) = bust_fallback {
            uploads.push(StandeeSource {
                combatant_id: hero_id.clone(),
                file_name,
                mode: "portrait_bust",
            });
        }

        let portrait_url = portrait_file
            .as_deref()
            .and_then(|portrait_name| signed_portrait_thumbnail_url(app, portrait_name));
        if portrait_url.is_some()
            || class_id.is_some()
            || species_id.is_some()
            || anim_style.is_some()
            || loadout.is_some()
        {
            visuals.insert(
                hero_id.clone(),
                CombatantVisualPayload {
                    portrait_url,
                    standee_url: None,
                    visual_condition: None,
                    model_url: None,
                    class_id,
                    species_id,
                    anim_style,
                    loadout,
                },
            );
        }
    }

    for (combatant_id, display_name, statblock_id) in npc_combatants {
        let (portrait_media, visual_condition) = atlas
            .map(|a| find_npc_portrait_and_condition(a, display_name))
            .unwrap_or((None, None));
        let portrait_file = first_existing_media(&media_dir, &[portrait_media.as_deref()]);
        let portrait_url = portrait_file
            .as_deref()
            .and_then(|name| signed_media_url(app, name));
        if let Some(file_name) = portrait_file {
            uploads.push(StandeeSource {
                combatant_id: combatant_id.clone(),
                file_name,
                mode: "portrait_bust",
            });
        }
        let (anim_style, species_id) = derive_srd_archetype_visual(statblock_id);
        if portrait_url.is_some()
            || visual_condition.is_some()
            || anim_style.is_some()
            || species_id.is_some()
        {
            visuals.insert(
                combatant_id.clone(),
                CombatantVisualPayload {
                    portrait_url,
                    standee_url: None,
                    visual_condition,
                    model_url: None,
                    class_id: None,
                    species_id: species_id.map(ToOwned::to_owned),
                    anim_style: anim_style.map(ToOwned::to_owned),
                    loadout: None,
                },
            );
        }
    }

    (visuals, uploads, model_uploads)
}

async fn upload_binary_visual_asset(
    battle_url: &str,
    upload_path: &str,
    raw_bytes: &[u8],
    content_type: &str,
    grant_header: Option<(&str, &str)>,
    response_field: &str,
    fallback_url: String,
) -> Option<String> {
    let (status, body) = http_exchange_raw(
        battle_url,
        "POST",
        upload_path,
        Some((raw_bytes, content_type)),
        grant_header,
    )
    .await
    .ok()?;
    if !(200..300).contains(&status) {
        return None;
    }
    let resolved_url = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|val| {
            val.get(response_field)
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or(fallback_url);
    Some(resolved_url)
}

pub(super) async fn upload_models_to_battle_host(
    app: &AppState,
    battle_url: &str,
    level: &str,
    uploads: &[ModelUploadSource],
    visuals: &mut BTreeMap<String, CombatantVisualPayload>,
) {
    if uploads.is_empty() {
        return;
    }
    let host_grant = host_grant_header(app, level);
    let grant_header = host_grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    for source in uploads {
        let Ok(raw_bytes) = tokio::fs::read(&source.path).await else {
            continue;
        };
        if raw_bytes.len() < 12
            || raw_bytes.len() > MAX_MODEL_GLB_UPLOAD_BYTES
            || raw_bytes.get(0..4) != Some(b"glTF".as_slice())
        {
            continue;
        }
        let upload_path = format!("/battle/model/{level}/{}", source.combatant_id);
        let fallback_url = format!("/battle/model/{level}/{}.glb", source.combatant_id);
        if let Some(model_url) = upload_binary_visual_asset(
            battle_url,
            &upload_path,
            &raw_bytes,
            "model/gltf-binary",
            grant_header,
            "model_url",
            fallback_url,
        )
        .await
        {
            visuals
                .entry(source.combatant_id.clone())
                .or_default()
                .model_url = Some(model_url);
        }
    }
}

pub(super) async fn upload_standees_to_battle_host(
    app: &AppState,
    battle_url: &str,
    level: &str,
    uploads: &[StandeeSource],
    visuals: &mut BTreeMap<String, CombatantVisualPayload>,
) {
    if uploads.is_empty() {
        return;
    }
    let media_dir = crate::media_library::media_directory(app.playground().files());
    let host_grant = host_grant_header(app, level);
    let grant_header = host_grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    for source in uploads {
        let path_on_disk = media_dir.join(&source.file_name);
        let Ok(raw_bytes) = tokio::fs::read(&path_on_disk).await else {
            continue;
        };
        if raw_bytes.is_empty() || raw_bytes.len() > MAX_STANDEE_UPLOAD_BYTES {
            continue;
        }
        let upload_path = format!(
            "/battle/standee/{level}/{}?mode={}",
            source.combatant_id, source.mode
        );
        let fallback_url = format!("/battle/standee/{level}/{}.png", source.combatant_id);
        if let Some(standee_url) = upload_binary_visual_asset(
            battle_url,
            &upload_path,
            &raw_bytes,
            "application/octet-stream",
            grant_header,
            "standee_url",
            fallback_url,
        )
        .await
        {
            visuals
                .entry(source.combatant_id.clone())
                .or_default()
                .standee_url = Some(standee_url);
        }
    }
}
