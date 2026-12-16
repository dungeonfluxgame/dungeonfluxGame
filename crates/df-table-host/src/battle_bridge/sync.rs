//! Bidirectional tabletop-to-battle hero state synchronization (HP, temporary HP, spell/Pact
//! slots, ammunition, Exhaustion, Concentration, and costly Material components).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use df_battle_script::{HeroBattleState, MAX_EXHAUSTION_LEVEL};
use df_rules::hero::{HeroVitals, VitalsChange};
use df_rules::srd_equipment_prices::equipment;

use crate::world::inventory::{BagView, InventoryItem};

/// Tabletop hero state synchronized into a battle on start and written back on completion
/// (HP, temporary HP, spell/Pact slots, ammunition, Exhaustion level, active Concentration, and
/// optional costly Material components).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabletopHeroSync {
    pub hero_id: String,
    pub vitals: HeroVitals,
    pub ammunition: BTreeMap<String, u32>,
    pub material_components: Option<BTreeMap<String, u32>>,
}

/// Converts tabletop hero vitals and inventory into the battle ECS [`HeroBattleState`] payload.
#[must_use]
pub fn hero_state_from_tabletop(sync: &TabletopHeroSync) -> HeroBattleState {
    let mut spell_slots = BTreeMap::new();
    for slot in &sync.vitals.spell_slots {
        spell_slots.insert(slot.level, slot.left);
    }
    let pact_slots_left = if sync.vitals.pact_magic {
        sync.vitals.spell_slots.first().map(|slot| slot.left)
    } else {
        None
    };
    HeroBattleState {
        hero_id: sync.hero_id.clone(),
        hp: i32::try_from(sync.vitals.current_hp).unwrap_or(i32::MAX),
        max_hp: i32::try_from(sync.vitals.max_hp).unwrap_or(i32::MAX),
        temp_hp: i32::try_from(sync.vitals.temp_hp).unwrap_or(i32::MAX),
        spell_slots,
        pact_slots_left,
        ammunition: sync.ammunition.clone(),
        exhaustion: sync.vitals.exhaustion.min(MAX_EXHAUSTION_LEVEL),
        concentration: sync.vitals.concentrating_on.clone(),
        material_components: sync.material_components.clone(),
    }
}

/// Applies post-battle [`HeroBattleState`] back onto a tabletop [`TabletopHeroSync`] record,
/// preserving tabletop vitals invariants (HP bounded by `max_hp`, spell slots bounded by
/// `maximum`, Exhaustion clamped `0..=6`, and updated ammunition, Concentration, and materials).
#[must_use]
pub fn apply_battle_state_to_tabletop(
    before: &TabletopHeroSync,
    after: &HeroBattleState,
) -> TabletopHeroSync {
    let mut vitals = before.vitals.clone();
    let max_hp = i32::try_from(vitals.max_hp).unwrap_or(i32::MAX);
    vitals.current_hp = u32::try_from(after.hp.clamp(0, max_hp)).unwrap_or(0);
    vitals.temp_hp = u32::try_from(after.temp_hp.max(0)).unwrap_or(0);
    for slot in &mut vitals.spell_slots {
        if vitals.pact_magic
            && let Some(pact_left) = after.pact_slots_left
        {
            slot.left = pact_left.min(slot.maximum);
        } else if let Some(&left) = after.spell_slots.get(&slot.level) {
            slot.left = left.min(slot.maximum);
        }
    }
    vitals.exhaustion = after.exhaustion.min(MAX_EXHAUSTION_LEVEL);
    vitals.concentrating_on.clone_from(&after.concentration);

    let mut ammunition = before.ammunition.clone();
    for (kind, &count) in &after.ammunition {
        ammunition.insert(kind.clone(), count);
    }
    let material_components = if after.material_components.is_some() {
        after.material_components.clone()
    } else {
        before.material_components.clone()
    };

    TabletopHeroSync {
        hero_id: before.hero_id.clone(),
        vitals,
        ammunition,
        material_components,
    }
}

/// Ammunition and costly Material components extracted from a hero's tabletop [`BagView`] along
/// with the underlying inventory item ids so post-battle expenditure can be consumed back from
/// `world::inventory`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BagSyncResources {
    pub ammunition: BTreeMap<String, u32>,
    pub ammo_items: BTreeMap<String, Vec<(String, u64)>>,
    pub material_components: BTreeMap<String, u32>,
    pub material_items: BTreeMap<String, Vec<(String, u64, u32)>>,
}

const COSTLY_MATERIAL_KEYS: [&str; 31] = [
    "agate",
    "black_onyx",
    "black_pearl",
    "container",
    "diamond",
    "diamond_and_opal_dust",
    "diamond_dust",
    "diamonds",
    "focus",
    "gem_dust",
    "gem_encrusted_bowl",
    "gilded_object",
    "gold_dust",
    "holy_water_or_silver",
    "incense",
    "incense_and_herbs",
    "incense_and_ivory",
    "ivory_statuette",
    "jacinth",
    "jade_circlet",
    "jade_dust",
    "jewel",
    "ointment",
    "pearl",
    "platinum_rings",
    "powdered_ruby",
    "rare_chalks",
    "rare_oils",
    "reliquary",
    "ruby_dust",
    "sapphire",
];

fn ammo_kind_for_item(item_id: &str) -> Option<&'static str> {
    match item_id {
        "arrow" | "arrows" => Some("arrow"),
        "bolt" | "bolts" | "crossbow-bolt" | "crossbow-bolts" | "crossbow_bolt"
        | "crossbow_bolts" => Some("bolt"),
        "bullet" | "bullets" | "sling-bullet" | "sling-bullets" | "sling_bullet"
        | "sling_bullets" | "firearm-bullet" | "firearm-bullets" | "firearm_bullet"
        | "firearm_bullets" => Some("bullet"),
        "needle" | "needles" | "blowgun-needle" | "blowgun-needles" | "blowgun_needle"
        | "blowgun_needles" => Some("needle"),
        _ => None,
    }
}

fn material_key_for_item(item_id: &str) -> Option<&'static str> {
    let normalized = item_id.to_ascii_lowercase().replace('-', "_");
    for key in COSTLY_MATERIAL_KEYS {
        if normalized == key
            || normalized.starts_with(&format!("{key}_"))
            || normalized.ends_with(&format!("_{key}"))
        {
            return Some(key);
        }
    }
    if normalized == "tuning_fork" || normalized == "vellum_depiction" {
        return Some(if normalized == "tuning_fork" {
            "tuning_fork"
        } else {
            "vellum_depiction"
        });
    }
    None
}

fn unit_gp_for_material(item_id: &str, items: &[InventoryItem]) -> u32 {
    if let Some(found) = items.iter().find(|it| it.id == item_id)
        && let Some(cp) = found.price_cp
        && cp >= 100
    {
        return u32::try_from(cp / 100).unwrap_or(u32::MAX);
    }
    if let Some(entry) = equipment(item_id)
        && let Some(price) = entry.price_for(1)
        && price.copper() >= 100
    {
        return u32::try_from(price.copper() / 100).unwrap_or(u32::MAX);
    }
    // Support explicit GP suffixes on custom material items (e.g. "diamonds-300gp",
    // "diamond-50gp").
    let lower = item_id.to_ascii_lowercase();
    for segment in lower.split(['-', '_']) {
        if let Some(num) = segment.strip_suffix("gp")
            && let Ok(gp) = num.parse::<u32>()
            && gp > 0
        {
            return gp;
        }
    }
    1
}

/// Extracts battle-ready ammunition counts and costly Material component GP pools from a hero's
/// tabletop [`BagView`] (combining loose and stowed lines per item id).
#[must_use]
pub fn extract_bag_resources(bag: &BagView, items: &[InventoryItem]) -> BagSyncResources {
    let mut totals_by_item: BTreeMap<String, u64> = BTreeMap::new();
    for line in &bag.lines {
        if line.count == 0 {
            continue;
        }
        *totals_by_item.entry(line.item.clone()).or_default() += line.count;
    }

    let mut out = BagSyncResources::default();
    for (item_id, count) in totals_by_item {
        if let Some(kind) = ammo_kind_for_item(&item_id) {
            let entry = out.ammunition.entry(kind.to_owned()).or_default();
            *entry = entry.saturating_add(u32::try_from(count).unwrap_or(u32::MAX));
            out.ammo_items
                .entry(kind.to_owned())
                .or_default()
                .push((item_id, count));
            continue;
        }
        if let Some(mat_key) = material_key_for_item(&item_id) {
            let unit_gp = unit_gp_for_material(&item_id, items);
            let total_gp =
                u32::try_from(count.saturating_mul(u64::from(unit_gp))).unwrap_or(u32::MAX);
            let entry = out
                .material_components
                .entry(mat_key.to_owned())
                .or_default();
            *entry = entry.saturating_add(total_gp);
            out.material_items
                .entry(mat_key.to_owned())
                .or_default()
                .push((item_id, count, unit_gp));
        }
    }
    out
}

/// Computes the ordered [`VitalsChange`] list required to move `before` tabletop [`HeroVitals`]
/// to match post-battle [`HeroBattleState`] (HP, Temporary HP, spell/Pact slots, Exhaustion, and
/// active Concentration) through `creation::apply_vitals`.
#[must_use]
pub fn vitals_changes_from_battle(
    before: &HeroVitals,
    after: &HeroBattleState,
) -> Vec<VitalsChange> {
    let mut changes = Vec::new();
    let max_hp_i32 = i32::try_from(before.max_hp).unwrap_or(i32::MAX);
    let after_hp = u32::try_from(after.hp.clamp(0, max_hp_i32)).unwrap_or(0);
    let after_temp = u32::try_from(after.temp_hp.max(0)).unwrap_or(0);

    // 1. HP and Temporary HP (Damage drains temp_hp first, then current_hp).
    if after_hp < before.current_hp {
        let dmg = before.temp_hp.saturating_add(before.current_hp - after_hp);
        if dmg > 0 {
            changes.push(VitalsChange::Damage { amount: dmg });
        }
        if after_temp > 0 {
            changes.push(VitalsChange::GainTemporary { amount: after_temp });
        }
    } else {
        if after_hp > before.current_hp {
            changes.push(VitalsChange::Heal {
                amount: after_hp - before.current_hp,
            });
        }
        if after_temp < before.temp_hp {
            changes.push(VitalsChange::Damage {
                amount: before.temp_hp - after_temp,
            });
        } else if after_temp > before.temp_hp {
            changes.push(VitalsChange::GainTemporary { amount: after_temp });
        }
    }

    // 2. Spell slots and Pact Magic slots expended during battle.
    for slot in &before.spell_slots {
        let after_left = if before.pact_magic {
            after.pact_slots_left.unwrap_or(slot.left).min(slot.maximum)
        } else {
            after
                .spell_slots
                .get(&slot.level)
                .copied()
                .unwrap_or(slot.left)
                .min(slot.maximum)
        };
        if after_left < slot.left {
            for _ in 0..(slot.left - after_left) {
                changes.push(VitalsChange::SpendSpellSlot { level: slot.level });
            }
        }
    }

    // 3. Exhaustion level delta (SRD 5.2.1 p. 181).
    let after_exhaustion = after.exhaustion.min(MAX_EXHAUSTION_LEVEL);
    if after_exhaustion > before.exhaustion {
        changes.push(VitalsChange::AddExhaustion {
            levels: after_exhaustion - before.exhaustion,
        });
    } else if after_exhaustion < before.exhaustion {
        changes.push(VitalsChange::ReduceExhaustion {
            levels: before.exhaustion - after_exhaustion,
        });
    }

    // 4. Concentration delta (SRD 5.2.1 p. 105).
    let after_conc = if after_hp == 0 {
        None
    } else {
        after.concentration.clone()
    };
    if after_conc != before.concentrating_on {
        match after_conc {
            Some(spell) => changes.push(VitalsChange::StartConcentration { spell }),
            None => changes.push(VitalsChange::DropConcentration),
        }
    }

    changes
}

/// Computes `(inventory_item_id, consumed_count)` deltas for ammunition fired and costly Material
/// components consumed during combat.
#[must_use]
pub fn inventory_consumptions_from_battle(
    before: &BagSyncResources,
    after: &HeroBattleState,
) -> Vec<(String, u64)> {
    let mut consumed = Vec::new();
    for (kind, &before_count) in &before.ammunition {
        let after_count = after.ammunition.get(kind).copied().unwrap_or(before_count);
        let mut spent = u64::from(before_count.saturating_sub(after_count));
        if spent == 0 {
            continue;
        }
        if let Some(items) = before.ammo_items.get(kind) {
            for (item_id, avail) in items {
                if spent == 0 {
                    break;
                }
                let take = spent.min(*avail);
                if take > 0 {
                    consumed.push((item_id.clone(), take));
                    spent -= take;
                }
            }
        }
    }

    if let Some(after_materials) = &after.material_components {
        for (mat_key, &before_gp) in &before.material_components {
            let after_gp = after_materials.get(mat_key).copied().unwrap_or(0);
            let mut spent_gp = u64::from(before_gp.saturating_sub(after_gp));
            if spent_gp == 0 {
                continue;
            }
            if let Some(items) = before.material_items.get(mat_key) {
                for (item_id, avail, unit_gp) in items {
                    if spent_gp == 0 {
                        break;
                    }
                    let unit = u64::from((*unit_gp).max(1));
                    let units_needed = spent_gp.div_ceil(unit);
                    let take = units_needed.min(*avail);
                    if take > 0 {
                        consumed.push((item_id.clone(), take));
                        spent_gp = spent_gp.saturating_sub(take.saturating_mul(unit));
                    }
                }
            }
        }
    }

    consumed
}
