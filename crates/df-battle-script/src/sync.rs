//! Bidirectional hero state synchronization between tabletop vitals/inventory and a running
//! battle ECS world (HP, temporary HP, spell slots, Pact Magic slots, ammunition, SRD 5.2.1
//! Exhaustion level, active Concentration, and costly Material components).

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use countersplat_ecs::World;

use crate::snapshot::BattleSnapshot;

/// Maximum SRD 5.2.1 Exhaustion level; reaching 6 kills the creature (SRD 5.2.1 p. 181).
pub const MAX_EXHAUSTION_LEVEL: u8 = 6;

/// Tabletop-to-battle and battle-to-tabletop state snapshot for one hero combatant.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HeroBattleState {
    /// Combatant id in the battle ECS (`Combatant.id`, e.g. `"hero-1"`, `"cleric"`).
    pub hero_id: String,
    /// Current Hit Points (`0..=max_hp`).
    pub hp: i32,
    /// Maximum Hit Points.
    pub max_hp: i32,
    /// Current Temporary Hit Points.
    pub temp_hp: i32,
    /// Remaining spell slots indexed by 1-based spell level (`1..=9`).
    pub spell_slots: BTreeMap<u8, u8>,
    /// Remaining Warlock Pact Magic slots, when applicable.
    pub pact_slots_left: Option<u8>,
    /// Remaining ammunition counts keyed by kind (e.g. `"arrow"`, `"bolt"`).
    pub ammunition: BTreeMap<String, u32>,
    /// SRD 5.2.1 Exhaustion level (`0..=6`).
    pub exhaustion: u8,
    /// Active spell id the hero is concentrating on, if any.
    pub concentration: Option<String>,
    /// Optional tracked costly material components keyed by component/spell id -> GP value.
    pub material_components: Option<BTreeMap<String, u32>>,
}

impl HeroBattleState {
    /// Applies SRD 5.2.1 Short Rest recovery (p. 187) to a hero state carried between gauntlet
    /// waves:
    /// - A living hero (`hp > 0` and `exhaustion < 6`) recovers 25% of `max_hp` (at least 1 HP,
    ///   capped at `max_hp`), representing Hit Point Dice spent on a Short Rest without granting a
    ///   free Long Rest.
    /// - Warlock Pact Magic slots recharge (`pact_slots_left = None`, SRD p. 71), whereas regular
    ///   spell slots remain at their post-wave remaining counts (SRD p. 104).
    /// - Active Concentration ends over the 1-hour rest; Exhaustion, ammunition, and material
    ///   components persist unchanged (SRD pp. 181, 187).
    pub fn apply_short_rest(&mut self) {
        if self.exhaustion < MAX_EXHAUSTION_LEVEL && self.hp > 0 && self.max_hp > 0 {
            let heal = (self.max_hp / 4).max(1);
            self.hp = self.hp.saturating_add(heal).min(self.max_hp);
        }
        self.pact_slots_left = None;
        self.concentration = None;
    }
}

/// Extracts live [`HeroBattleState`] records for every non-token hero combatant in `snapshot`.
#[must_use]
pub fn extract_hero_states(snapshot: &BattleSnapshot) -> Vec<HeroBattleState> {
    let mut out = Vec::new();
    for combatant in &snapshot.combatants {
        let Some(info) = combatant.components.get("Combatant") else {
            continue;
        };
        let is_hero = info.get("side").and_then(Value::as_str) == Some("heroes");
        let is_token = info.get("token").and_then(Value::as_bool) == Some(true);
        let is_summon = info.get("summoner").is_some_and(|v| !v.is_null());
        if !is_hero || is_token || is_summon {
            continue;
        }
        let hero_id = info
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(&combatant.entity)
            .to_owned();

        let health = combatant.components.get("Health");
        let hp = health
            .and_then(|v| v.get("hp"))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);
        let max_hp = health
            .and_then(|v| v.get("max"))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(hp);
        let temp_hp = health
            .and_then(|v| v.get("temp"))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);

        let resources = combatant.components.get("Resources");
        let spell_slots = extract_spell_slots(resources);
        let pact_slots_left = resources
            .and_then(|v| v.get("uses"))
            .and_then(|v| v.get("pact_magic"))
            .and_then(|v| v.get("left"))
            .and_then(Value::as_u64)
            .and_then(|v| u8::try_from(v).ok());
        let ammunition = extract_u32_map(resources.and_then(|v| v.get("ammunition")));
        let material_components = resources
            .and_then(|v| v.get("material_components"))
            .and_then(Value::as_object)
            .map(extract_u32_map_from_object);

        let conditions = combatant.components.get("Conditions");
        let exhaustion = conditions
            .and_then(|v| v.get("exhaustion"))
            .and_then(|v| v.get("level"))
            .and_then(Value::as_u64)
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(0)
            .min(MAX_EXHAUSTION_LEVEL);
        let concentration = extract_concentration(conditions);

        out.push(HeroBattleState {
            hero_id,
            hp,
            max_hp,
            temp_hp,
            spell_slots,
            pact_slots_left,
            ammunition,
            exhaustion,
            concentration,
            material_components,
        });
    }
    out
}

/// Applies tabletop [`HeroBattleState`] records directly onto matching hero entities in `world`.
///
/// Returns the number of matched hero entities updated.
pub(crate) fn apply_hero_states_to_world(
    world: &mut World,
    states: &[HeroBattleState],
) -> Result<usize, String> {
    if states.is_empty() {
        return Ok(0);
    }
    let by_id: HashMap<&str, &HeroBattleState> = states
        .iter()
        .map(|state| (state.hero_id.as_str(), state))
        .collect();

    let entities = world.entities();
    let mut updated = 0usize;
    for entity in entities {
        let Some(info) = world.get_dynamic(entity, "Combatant") else {
            continue;
        };
        let is_hero = info.get("side").and_then(Value::as_str) == Some("heroes");
        let is_token = info.get("token").and_then(Value::as_bool) == Some(true);
        let is_summon = info.get("summoner").is_some_and(|v| !v.is_null());
        if !is_hero || is_token || is_summon {
            continue;
        }
        let Some(hero_id) = info.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(&hero_state) = by_id.get(hero_id) else {
            continue;
        };
        let hero_id = hero_id.to_owned();

        // 1. Health (HP, max, temp HP)
        let mut health = world
            .get_dynamic(entity, "Health")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let existing_max = health
            .get("max")
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);
        let effective_max = if hero_state.max_hp > 0 {
            hero_state.max_hp
        } else {
            existing_max.max(hero_state.hp)
        };
        let clamped_hp = hero_state.hp.clamp(0, effective_max.max(0));
        health.insert("hp".to_owned(), json!(clamped_hp));
        health.insert("max".to_owned(), json!(effective_max.max(0)));
        health.insert("temp".to_owned(), json!(hero_state.temp_hp.max(0)));
        world.set_dynamic(entity, "Health", Value::Object(health))?;

        // 2. Resources (spell slots, Pact Magic slots, ammunition, costly material components)
        let mut resources = world
            .get_dynamic(entity, "Resources")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if !hero_state.spell_slots.is_empty() || resources.contains_key("slots") {
            let mut slots = existing_slots_vec(resources.get("slots"));
            let highest = hero_state.spell_slots.keys().copied().max().unwrap_or(0) as usize;
            if slots.len() < highest {
                slots.resize(highest, 0);
            }
            for (&level, &count) in &hero_state.spell_slots {
                if level >= 1 {
                    slots[(level - 1) as usize] = count;
                }
            }
            resources.insert(
                "slots".to_owned(),
                Value::Array(slots.into_iter().map(|n| json!(n)).collect()),
            );
        }
        if let Some(pact_left) = hero_state.pact_slots_left {
            let uses = resources
                .entry("uses".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(uses_obj) = uses.as_object_mut() {
                let pact = uses_obj
                    .entry("pact_magic".to_owned())
                    .or_insert_with(|| json!({ "left": pact_left, "max": pact_left }));
                if let Some(pact_obj) = pact.as_object_mut() {
                    pact_obj.insert("left".to_owned(), json!(pact_left));
                }
            }
        }
        if !hero_state.ammunition.is_empty() || resources.contains_key("ammunition") {
            let mut ammo_map = Map::new();
            for (kind, &count) in &hero_state.ammunition {
                ammo_map.insert(kind.clone(), json!(count));
            }
            resources.insert("ammunition".to_owned(), Value::Object(ammo_map));
        }
        if let Some(materials) = &hero_state.material_components {
            let mut mat_map = Map::new();
            for (item, &gp) in materials {
                mat_map.insert(item.clone(), json!(gp));
            }
            resources.insert("material_components".to_owned(), Value::Object(mat_map));
        }
        world.set_dynamic(entity, "Resources", Value::Object(resources))?;

        // 3. Conditions (Exhaustion level 0..=6, active Concentration, 0-HP unconscious/death)
        let mut conditions = world
            .get_dynamic(entity, "Conditions")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let exhaustion = hero_state.exhaustion.min(MAX_EXHAUSTION_LEVEL);
        if exhaustion > 0 {
            conditions.insert(
                "exhaustion".to_owned(),
                json!({
                    "level": exhaustion,
                    "instances": [{ "source": "tabletop", "levels": exhaustion }],
                }),
            );
            if exhaustion >= MAX_EXHAUSTION_LEVEL {
                conditions.insert(
                    "dead".to_owned(),
                    json!({
                        "source": "exhaustion",
                        "instances": [{ "source": "exhaustion" }],
                    }),
                );
            }
        } else {
            conditions.remove("exhaustion");
        }
        if let Some(spell_id) = &hero_state.concentration {
            conditions.insert(
                "concentrating".to_owned(),
                json!({
                    "source": hero_id,
                    "instances": [{
                        "source": hero_id,
                        "spell": spell_id,
                        "concentration": hero_id,
                    }],
                }),
            );
        } else {
            conditions.remove("concentrating");
        }
        if clamped_hp <= 0 && !conditions.contains_key("dead") {
            conditions.insert(
                "unconscious".to_owned(),
                json!({
                    "source": "tabletop",
                    "instances": [{ "source": "tabletop" }],
                }),
            );
        }
        world.set_dynamic(entity, "Conditions", Value::Object(conditions))?;

        updated += 1;
    }

    Ok(updated)
}

fn extract_spell_slots(resources: Option<&Value>) -> BTreeMap<u8, u8> {
    let mut slots = BTreeMap::new();
    let Some(raw) = resources.and_then(|v| v.get("slots")) else {
        return slots;
    };
    match raw {
        Value::Array(items) => {
            for (idx, val) in items.iter().enumerate() {
                if let (Ok(level), Some(count)) = (
                    u8::try_from(idx + 1),
                    val.as_u64().and_then(|n| u8::try_from(n).ok()),
                ) {
                    slots.insert(level, count);
                }
            }
        }
        Value::Object(map) => {
            for (k, val) in map {
                if let (Ok(level), Some(count)) = (
                    k.parse::<u8>(),
                    val.as_u64().and_then(|n| u8::try_from(n).ok()),
                ) && level >= 1
                {
                    slots.insert(level, count);
                }
            }
        }
        _ => {}
    }
    slots
}

fn existing_slots_vec(raw: Option<&Value>) -> Vec<u8> {
    match raw {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()).unwrap_or(0))
            .collect(),
        Some(Value::Object(map)) => {
            let mut out = Vec::new();
            for (k, v) in map {
                if let (Ok(level), Some(count)) = (
                    k.parse::<usize>(),
                    v.as_u64().and_then(|n| u8::try_from(n).ok()),
                ) && level >= 1
                {
                    if out.len() < level {
                        out.resize(level, 0);
                    }
                    out[level - 1] = count;
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn extract_u32_map(raw: Option<&Value>) -> BTreeMap<String, u32> {
    raw.and_then(Value::as_object)
        .map(extract_u32_map_from_object)
        .unwrap_or_default()
}

fn extract_u32_map_from_object(map: &Map<String, Value>) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    for (key, value) in map {
        if let Some(count) = value.as_u64().and_then(|n| u32::try_from(n).ok()) {
            out.insert(key.clone(), count);
        }
    }
    out
}

fn extract_concentration(conditions: Option<&Value>) -> Option<String> {
    let entry = conditions?.get("concentrating")?;
    if let Some(spell) = entry
        .get("instances")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|inst| inst.get("spell"))
        .and_then(Value::as_str)
    {
        return Some(spell.to_owned());
    }
    entry
        .get("spell")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    use crate::{BattleConfig, BattleRuntime, FlatGrid};

    use super::{HeroBattleState, extract_hero_states};

    fn battle_assets_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("battle")
    }

    #[test]
    fn hero_battle_state_round_trips_all_five_srd_fields_through_runtime() {
        let runtime = BattleRuntime::new(BattleConfig {
            assets_root: battle_assets_root(),
            seed: 42,
            grid: Arc::new(FlatGrid::new(20, 14)),
            level_id: "sync-test".to_owned(),
            scene_id: "sync-test".to_owned(),
            preset: None,
            party: Vec::new(),
        })
        .expect("battle runtime starts");

        let before_sync = runtime
            .extract_hero_states()
            .expect("extract initial heroes");
        assert!(!before_sync.is_empty(), "preset must spawn hero combatants");

        let target_hero = before_sync[0].hero_id.clone();
        let target_max = before_sync[0].max_hp.max(20);
        let mut slots = BTreeMap::new();
        slots.insert(1, 2);
        slots.insert(2, 1);
        let mut ammo = BTreeMap::new();
        ammo.insert("arrow".to_owned(), 14);
        let mut materials = BTreeMap::new();
        materials.insert("diamonds".to_owned(), 300);

        let injected = HeroBattleState {
            hero_id: target_hero.clone(),
            hp: (target_max - 5).max(1),
            max_hp: target_max,
            temp_hp: 7,
            spell_slots: slots.clone(),
            pact_slots_left: None,
            ammunition: ammo.clone(),
            exhaustion: 2,
            concentration: Some("bless".to_owned()),
            material_components: Some(materials.clone()),
        };

        let count = runtime
            .sync_hero_states(std::slice::from_ref(&injected))
            .expect("sync hero states into battle ECS");
        assert_eq!(count, 1, "exactly one hero entity should match");

        let after_sync = runtime
            .extract_hero_states()
            .expect("extract synced heroes");
        let synced = after_sync
            .iter()
            .find(|h| h.hero_id == target_hero)
            .expect("synced hero present in snapshot");

        assert_eq!(synced.hp, injected.hp);
        assert_eq!(synced.max_hp, injected.max_hp);
        assert_eq!(synced.temp_hp, 7);
        assert_eq!(synced.spell_slots.get(&1), Some(&2));
        assert_eq!(synced.spell_slots.get(&2), Some(&1));
        assert_eq!(synced.ammunition, ammo);
        assert_eq!(synced.exhaustion, 2);
        assert_eq!(synced.concentration.as_deref(), Some("bless"));
        assert_eq!(synced.material_components, Some(materials));

        // Verify extraction from an explicit BattleSnapshot matches direct runtime extraction.
        let snap = runtime.snapshot().expect("snapshot");
        let from_snap = extract_hero_states(&snap);
        assert_eq!(from_snap, after_sync);
    }

    #[test]
    fn short_rest_recovers_partial_hp_and_pact_slots_without_granting_long_rest() {
        let mut slots = BTreeMap::new();
        slots.insert(1, 1);
        slots.insert(2, 0);
        let mut ammo = BTreeMap::new();
        ammo.insert("arrow".to_owned(), 7);
        let mut materials = BTreeMap::new();
        materials.insert("diamonds".to_owned(), 300);

        let mut state = HeroBattleState {
            hero_id: "hero-1".to_owned(),
            hp: 20,
            max_hp: 100,
            temp_hp: 5,
            spell_slots: slots.clone(),
            pact_slots_left: Some(0),
            ammunition: ammo.clone(),
            exhaustion: 2,
            concentration: Some("bless".to_owned()),
            material_components: Some(materials.clone()),
        };

        state.apply_short_rest();

        assert_eq!(
            state.hp, 45,
            "Short Rest recovers 25% max HP (not full Long Rest)"
        );
        assert_eq!(
            state.spell_slots, slots,
            "regular spell slots stay expended on Short Rest"
        );
        assert_eq!(
            state.pact_slots_left, None,
            "Pact Magic slots recharge on Short Rest"
        );
        assert_eq!(
            state.ammunition, ammo,
            "ammunition persists across Short Rest"
        );
        assert_eq!(state.exhaustion, 2, "Exhaustion persists across Short Rest");
        assert_eq!(
            state.concentration, None,
            "Concentration ends during a 1-hour Short Rest"
        );
        assert_eq!(state.material_components, Some(materials));
    }
}
