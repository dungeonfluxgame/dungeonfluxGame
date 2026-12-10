//! Integration bridge between the Lua tactical combat engine (`df-battle-script`) and Narrative
//! Engine v2 (`df-narrative` + `persona::story`).
//!
//! Translates live Lua `FeedEvent`s into typed [`CombatFeedEvent`]s, drives [`CombatEventDigest`]
//! to detect tactical combos and mid-fight foreshadowed surprises, updates [`Story::steering`], and
//! provides the playable 5-wave Level 20 brutal combat gauntlet (*The Crucible of the Ashen
//! Crown*).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use df_battle_script::{
    BattleConfig, BattleError, BattleRuntime, FeedEvent, FlatGrid, HeroBattleState,
    MAX_EXHAUSTION_LEVEL, extract_hero_states,
};
use df_content::persona::backfill::{Latitude, NarrativeGuidance};
use df_narrative::{
    CharacterBackstory, CharacterBond, CombatEventDigest, CombatFeedEvent, CombatMomentKind,
    CombatNarrativeBeat, EncounterKind, GauntletSummary, GauntletWave, PlotSteeringState,
    StoryEncounter, StoryGenre, StorySurprise, SurpriseKind,
};
use df_rules::hero::{HeroVitals, VitalsChange};
use df_rules::srd_equipment_prices::equipment;

pub use crate::persona::story::Story;
use crate::persona::story::{StoryBeat, StoryCharacter, StoryScene, check_story_coherence};
use crate::world::inventory::{BagView, InventoryItem};

/// Maximum ticks per wave before guarding against a runaway battle.
const MAX_TICKS_PER_WAVE: usize = 2_500;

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

/// Result of running one wave with bidirectional tabletop-battle hero state synchronization.
#[derive(Debug, Clone)]
pub struct SyncedWaveResult {
    pub wave: WaveRunResult,
    pub hero_states_after: Vec<HeroBattleState>,
    pub party_after: Vec<TabletopHeroSync>,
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

/// Result of running one wave of a combat gauntlet through `df-battle-script`.
#[derive(Debug, Clone)]
pub struct WaveRunResult {
    pub wave_index: usize,
    pub title: String,
    pub preset_id: String,
    pub winner: String,
    pub reason: String,
    pub rounds: u32,
    pub ticks: usize,
    pub surviving_heroes: usize,
    pub beats: Vec<CombatNarrativeBeat>,
}

/// Complete report of a multi-wave combat gauntlet integrated with Narrative Engine v2.
#[derive(Debug, Clone)]
pub struct GauntletRunReport {
    pub story: Story,
    pub summary: GauntletSummary,
    pub waves: Vec<WaveRunResult>,
    pub chronicle: Vec<String>,
}

/// Translates one raw Lua [`FeedEvent`] emitted by `df-battle-script` into a typed
/// [`CombatFeedEvent`] consumed by [`CombatEventDigest`].
pub fn translate_feed_event(event: &FeedEvent, round: u32) -> CombatFeedEvent {
    let payload = &event.payload;
    let str_field = |key: &str| payload.get(key).and_then(Value::as_str).map(str::to_owned);
    let int_field = |key: &str| payload.get(key).and_then(Value::as_i64).unwrap_or(0) as i32;
    let bool_field = |key: &str| payload.get(key).and_then(Value::as_bool).unwrap_or(false);

    match event.name.as_str() {
        "damage" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "damage".to_owned(),
            actor: str_field("attacker").or_else(|| str_field("source")),
            target: str_field("who").or_else(|| str_field("target")),
            ability: str_field("feature")
                .or_else(|| str_field("spell"))
                .or_else(|| str_field("attack"))
                .or_else(|| str_field("action"))
                .or_else(|| str_field("source")),
            damage: int_field("total").max(int_field("amount")),
            critical: bool_field("critical"),
            ..Default::default()
        },
        "condition_added" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "condition".to_owned(),
            actor: str_field("source").or_else(|| str_field("attacker")),
            target: str_field("who").or_else(|| str_field("target")),
            ability: str_field("source").or_else(|| str_field("feature")),
            condition: str_field("condition"),
            ..Default::default()
        },
        "condition_removed" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "condition_removed".to_owned(),
            actor: None,
            target: str_field("who").or_else(|| str_field("target")),
            condition: str_field("condition"),
            ..Default::default()
        },
        "healed" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "heal".to_owned(),
            actor: str_field("source").or_else(|| str_field("healer")),
            target: str_field("who").or_else(|| str_field("target")),
            ability: str_field("source").or_else(|| str_field("spell")),
            healed: int_field("amount").max(int_field("healed")),
            ..Default::default()
        },
        "dropped" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "down".to_owned(),
            actor: str_field("attacker"),
            target: str_field("who"),
            ..Default::default()
        },
        "died" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "death".to_owned(),
            actor: str_field("attacker"),
            target: str_field("who"),
            reason: str_field("reason"),
            ..Default::default()
        },
        "attack_roll" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "attack".to_owned(),
            actor: str_field("attacker").or_else(|| str_field("who")),
            target: str_field("target"),
            ability: str_field("attack").or_else(|| str_field("weapon")),
            critical: bool_field("critical"),
            ..Default::default()
        },
        "battle_end" => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: "battle_end".to_owned(),
            winner: str_field("winner"),
            reason: str_field("reason"),
            ..Default::default()
        },
        other => CombatFeedEvent {
            seq: event.seq,
            round,
            kind: other.to_owned(),
            actor: str_field("who").or_else(|| str_field("attacker")),
            target: str_field("target"),
            ability: str_field("spell")
                .or_else(|| str_field("feature"))
                .or_else(|| str_field("action"))
                .or_else(|| Some(other.to_owned())),
            damage: int_field("total").max(int_field("amount")),
            healed: int_field("healed"),
            critical: bool_field("critical"),
            ..Default::default()
        },
    }
}

/// Builds the full Narrative Engine v2 story and 5 escalating brutal high-level waves for
/// *The Crucible of the Ashen Crown* (Level 20 Champions vs CR 5–21 villains).
pub fn ashen_crown_gauntlet() -> (Story, Vec<GauntletWave>) {
    let scene = |id: &str, place: &str, dressing: &[&str], danger: &str, music: &str| StoryScene {
        id: id.to_owned(),
        place: place.to_owned(),
        dressing: dressing.iter().map(|s| (*s).to_owned()).collect(),
        danger: danger.to_owned(),
        music: music.to_owned(),
    };
    let beat = |id: &str, sc: &str, happens: &str, turns_on: &str| StoryBeat {
        id: id.to_owned(),
        scene: sc.to_owned(),
        happens: happens.to_owned(),
        turns_on: turns_on.to_owned(),
        leads: String::new(),
        moves: Vec::new(),
        exhibits: Vec::new(),
    };
    let hero_char = |id: &str,
                     name: &str,
                     role: &str,
                     history: &str,
                     interests: &[&str],
                     values: &[&str],
                     sore_spots: &[&str]| StoryCharacter {
        id: id.to_owned(),
        name: name.to_owned(),
        new: false,
        part: "player".to_owned(),
        role: role.to_owned(),
        look: String::new(),
        guidance: NarrativeGuidance {
            arc: Some("The Crucible of the Ashen Crown".to_owned()),
            phase: Some("gauntlet".to_owned()),
            beat: Some("hold the line".to_owned()),
            hooks: vec!["Shatter the Ashen Crown before the sovereign rises.".to_owned()],
            threads: vec!["ashen_crown".to_owned()],
            must_establish: vec![format!("{name} is a Level 20 champion of the vanguard.")],
            must_avoid: Vec::new(),
            tone: Some("heroic, fierce, tactical".to_owned()),
            latitude: Latitude::Guided,
            note: None,
        },
        backstory: CharacterBackstory {
            history: history.to_owned(),
            interests: interests.iter().map(|s| (*s).to_owned()).collect(),
            values: values.iter().map(|s| (*s).to_owned()).collect(),
            sore_spots: sore_spots.iter().map(|s| (*s).to_owned()).collect(),
        },
        secrets: Vec::new(),
    };
    let boss_char = |id: &str, name: &str, part: &str, role: &str, history: &str| StoryCharacter {
        id: id.to_owned(),
        name: name.to_owned(),
        new: true,
        part: part.to_owned(),
        role: role.to_owned(),
        look: String::new(),
        guidance: NarrativeGuidance {
            arc: Some("The Crucible of the Ashen Crown".to_owned()),
            phase: Some("gauntlet".to_owned()),
            beat: Some("break the vanguard".to_owned()),
            hooks: vec!["Defend the Ashen Crown at any cost.".to_owned()],
            threads: vec!["ashen_crown".to_owned()],
            must_establish: vec![format!("{name} serves the Ashen Sovereign.")],
            must_avoid: Vec::new(),
            tone: Some("menacing, calculating, ruthless".to_owned()),
            latitude: Latitude::Guided,
            note: None,
        },
        backstory: CharacterBackstory {
            history: history.to_owned(),
            interests: vec!["tactical domination".to_owned()],
            values: vec!["the Ashen Sovereign's dominion".to_owned()],
            sore_spots: vec!["underestimating mortal steel".to_owned()],
        },
        secrets: Vec::new(),
    };

    let story = Story {
        genre: StoryGenre::Quest,
        title: "The Crucible of the Ashen Crown".to_owned(),
        hook: "Five sealed wards of the Ashen Cathedral stand between four Level 20 champions \
               and the demon sovereign Ignis-Vorn."
            .to_owned(),
        truth:
            "Ignis-Vorn lured the realm's four greatest champions into the cathedral to harvest \
                their souls in five escalating trials."
                .to_owned(),
        culprit: "ignis_vorn".to_owned(),
        motive: "Breaking four Level 20 heroes fuels the Ashen Crown's final ascension.".to_owned(),
        closing_questions: vec![
            "whether the four champions broke the Ashen Crown or fell in the crucible".to_owned(),
            "which tactical combos turned the tide against the cathedral's bosses".to_owned(),
            "what price the vanguard paid to silence Ignis-Vorn and Vorathax".to_owned(),
        ],
        scenes: vec![
            scene(
                "velvet_nave",
                "The Velvet Nave",
                &[
                    "shattered stained glass",
                    "crimson hanging banners",
                    "rafter walkways",
                ],
                "Poisoned crossbow volleys and barbed devils closing from the flanks.",
                "Tense low strings with sharp percussion strikes.",
            ),
            scene(
                "blood_choir",
                "The Blood Choir",
                &[
                    "obsidian organ pipes",
                    "overflowing silver chalices",
                    "crypt grates",
                ],
                "Lord Cassian's vampiric ambush and necrotic drain.",
                "Haunting pipe organ building into frantic cello ostinato.",
            ),
            scene(
                "storm_cloister",
                "The Storm Cloister",
                &[
                    "acid-pitted pillars",
                    "crackling lightning rods",
                    "flooded flagstones",
                ],
                "Acid breath, lightning lines, and howling whirlwinds.",
                "Thunderous brass swells over pounding war drums.",
            ),
            scene(
                "arcane_sanctum",
                "The Arcane Sanctum",
                &[
                    "anti-magic ward circles",
                    "frozen reliquaries",
                    "floating mirrors",
                ],
                "Rakshasa spell immunity paired with draconic frost and vampiric steel.",
                "Crystalline chimes clashing with dark brass dissonance.",
            ),
            scene(
                "ashen_throne",
                "The Ashen Throne",
                &[
                    "molten brazier pits",
                    "cracked obsidian dais",
                    "the floating Ashen Crown",
                ],
                "Ignis-Vorn's fire aura and Vorathax's ancient acid breath.",
                "Apocalyptic full choir, roaring brass, and relentless anvil strikes.",
            ),
        ],
        characters: vec![
            hero_char(
                "ser_veyra",
                "Ser Veyra",
                "Level 20 Oath of Devotion Paladin",
                "Sworn shield of the Dawn Citadel who broke the Siege of Redspire.",
                &["forging sun-blessed blades", "tactical cavalry drills"],
                &["never abandoning a fallen comrade", "radiant justice"],
                &["the oathbreaker brother she could not save"],
            ),
            hero_char(
                "master_kuro",
                "Master Kuro",
                "Level 20 Way of the Open Hand Monk",
                "Grandmaster of the Silent Peak who shatters spells with bare palms.",
                &["calligraphy", "tea ceremonies before battle"],
                &["precision over brute force", "discipline under fire"],
                &["impatience with boastful mages"],
            ),
            hero_char(
                "archmage_orion",
                "Archmage Orion",
                "Level 20 Evocation Wizard",
                "High Evoker of the Starspire who bends fireballs around his own allies.",
                &["celestial cartography", "collecting rare spell inks"],
                &["mastery of the weave", "out-thinking arcane rivals"],
                &["creatures immune to his finest spells"],
            ),
            hero_char(
                "high_priestess_lyra",
                "High Priestess Lyra",
                "Level 20 Life Domain Cleric",
                "Keeper of the Silver Flame who has pulled legends back from death's door.",
                &["ancient hymns", "herbal medicine"],
                &["preserving life at any cost", "unwavering hope"],
                &["watching allies charge out of healing range"],
            ),
            boss_char(
                "lord_cassian",
                "Lord Cassian",
                "rival",
                "CR 13 Vampire Commander of the Blood Choir",
                "Former paladin captain turned vampire who still remembers Veyra's drills.",
            ),
            boss_char(
                "maledrix",
                "Maledrix the Mire",
                "antagonist",
                "CR 14 Adult Black Dragon",
                "Tyrant of the sunken fens bound to guard the Storm Cloister.",
            ),
            boss_char(
                "vizier_malakor",
                "Vizier Malakor",
                "schemer",
                "CR 13 Rakshasa Arch-Inquisitor",
                "Fiendish spymaster who engineered Orion's banishment from the Starspire.",
            ),
            boss_char(
                "ignis_vorn",
                "Ignis-Vorn",
                "antagonist",
                "CR 19 Balor Sovereign of the Ashen Crown",
                "Abyssal warlord forging the Ashen Crown from the souls of fallen champions.",
            ),
        ],
        bonds: vec![
            CharacterBond {
                from: "ser_veyra".to_owned(),
                to: "master_kuro".to_owned(),
                kind: "battle_partner".to_owned(),
                history: "Perfected the Stun-into-Smite execution combo across a dozen campaigns."
                    .to_owned(),
                public: true,
            },
            CharacterBond {
                from: "archmage_orion".to_owned(),
                to: "high_priestess_lyra".to_owned(),
                kind: "trusted_ally".to_owned(),
                history: "Orion sculpts his evocations around Lyra's Spirit Guardians vanguard."
                    .to_owned(),
                public: true,
            },
            CharacterBond {
                from: "lord_cassian".to_owned(),
                to: "ser_veyra".to_owned(),
                kind: "fallen_mentor".to_owned(),
                history: "Trained Veyra in swordcraft before falling to the Ashen Crown's curse."
                    .to_owned(),
                public: false,
            },
            CharacterBond {
                from: "vizier_malakor".to_owned(),
                to: "archmage_orion".to_owned(),
                kind: "arch_rival".to_owned(),
                history: "Mocks Orion's evocations behind his Greater Magic Resistance.".to_owned(),
                public: true,
            },
        ],
        evidence: Vec::new(),
        beats: vec![
            beat(
                "w1_beat",
                "velvet_nave",
                "Assassins and barbed devils spring from the rafters.",
                "Surviving the poisoned opening volley without burning every high slot.",
            ),
            beat(
                "w2_beat",
                "blood_choir",
                "Lord Cassian descends with his crimson killers.",
                "Breaking Cassian's grapple-bite loop with radiant smites and Spirit Guardians.",
            ),
            beat(
                "w3_beat",
                "storm_cloister",
                "Maledrix, Stormcoil, and a gale wraith unleash elemental fury.",
                "Spreading out against acid and lightning lines while locking down the dragon.",
            ),
            beat(
                "w4_beat",
                "arcane_sanctum",
                "Vizier Malakor laughs off magic alongside Frostmaw and Lady Vespera.",
                "Pivoting martial combos onto the Rakshasa while casters control the flank.",
            ),
            beat(
                "w5_beat",
                "ashen_throne",
                "Ignis-Vorn and Vorathax rise before the floating Ashen Crown.",
                "Executing every combo and clutch rescue to survive two apex legends at once.",
            ),
        ],
        encounters: vec![
            StoryEncounter {
                id: "gauntlet_w1_ambush".to_owned(),
                where_id: "velvet_nave".to_owned(),
                kind: EncounterKind::Ambush,
                setup: "Crossbow bolts and barbed flames rain from the velvet galleries."
                    .to_owned(),
                stakes: "Conserving spells and HP for the deeper wards.".to_owned(),
                trigger: "The vanguard crosses the nave threshold.".to_owned(),
                escalation: "Barbed devils pin the casters while assassins flank.".to_owned(),
                resolution_paths: vec![
                    "Sculpted AoE and Stunning Strike lockdown".to_owned(),
                    "Focus-fire the assassins before they poison the healers".to_owned(),
                ],
                participants: vec!["ser_veyra".to_owned(), "master_kuro".to_owned()],
                battle_preset: Some("gauntlet_w1_ambush".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w2_vampire".to_owned(),
                where_id: "blood_choir".to_owned(),
                kind: EncounterKind::Rival,
                setup: "Lord Cassian rises from the choir loft, fangs bared.".to_owned(),
                stakes: "Preventing necrotic max-HP drain before the dragon wards.".to_owned(),
                trigger: "The obsidian organ strikes a funeral chord.".to_owned(),
                escalation: "Cassian grapples a caster and drains their life force.".to_owned(),
                resolution_paths: vec!["Radiant Execution Smite and Spirit Guardians".to_owned()],
                participants: vec!["lord_cassian".to_owned(), "ser_veyra".to_owned()],
                battle_preset: Some("gauntlet_w2_vampire".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w3_dragons".to_owned(),
                where_id: "storm_cloister".to_owned(),
                kind: EncounterKind::Hazard,
                setup: "Acid and lightning tear across the rain-slick cloister.".to_owned(),
                stakes: "Surviving back-to-back breath weapons.".to_owned(),
                trigger: "Maledrix drops from the bell tower with a roar.".to_owned(),
                escalation: "Behir swallows a frontline hero while the dragon recharges."
                    .to_owned(),
                resolution_paths: vec!["Stunning Strike + focus-fire burst on Maledrix".to_owned()],
                participants: vec!["maledrix".to_owned(), "archmage_orion".to_owned()],
                battle_preset: Some("gauntlet_w3_dragons".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w4_sanctum".to_owned(),
                where_id: "arcane_sanctum".to_owned(),
                kind: EncounterKind::Complication,
                setup: "Vizier Malakor shrugs off Orion's opening bolt with a cruel smile."
                    .to_owned(),
                stakes: "Adapting tactics against Greater Magic Resistance.".to_owned(),
                trigger: "The ward circles flare violet.".to_owned(),
                escalation: "Frostmaw freezes the floor while Malakor curses the healer."
                    .to_owned(),
                resolution_paths: vec![
                    "Paladin and Monk blitz Malakor while casters handle Frostmaw".to_owned(),
                ],
                participants: vec!["vizier_malakor".to_owned(), "archmage_orion".to_owned()],
                battle_preset: Some("gauntlet_w4_sanctum".to_owned()),
            },
            StoryEncounter {
                id: "gauntlet_w5_finale".to_owned(),
                where_id: "ashen_throne".to_owned(),
                kind: EncounterKind::Ambush,
                setup: "Ignis-Vorn cracks his flame whip beside the ancient wyrm Vorathax."
                    .to_owned(),
                stakes: "The fate of the realm and the survival of all four champions.".to_owned(),
                trigger: "The Ashen Crown ignites above the obsidian dais.".to_owned(),
                escalation: "Flame Whip pulls the healer into Fire Aura and acid breath."
                    .to_owned(),
                resolution_paths: vec![
                    "Full synergy: Stun, Execution Smite, Sculpted Evocation, Clutch Rescues"
                        .to_owned(),
                ],
                participants: vec![
                    "ignis_vorn".to_owned(),
                    "ser_veyra".to_owned(),
                    "high_priestess_lyra".to_owned(),
                ],
                battle_preset: Some("gauntlet_w5_finale".to_owned()),
            },
        ],
        surprises: vec![
            StorySurprise {
                id: "cassian_oath_echo".to_owned(),
                kind: SurpriseKind::Twist,
                setup_scene: "velvet_nave".to_owned(),
                foreshadowing: "The assassins' daggers bear the broken dawn crest of Veyra's old \
                                order."
                    .to_owned(),
                reveal_scene: "blood_choir".to_owned(),
                trigger_condition: "Round 2 of the Blood Choir battle.".to_owned(),
                truth_shift: "Lord Cassian is Veyra's own fallen mentor, bound to test her blade."
                    .to_owned(),
                affected_characters: vec!["lord_cassian".to_owned(), "ser_veyra".to_owned()],
            },
            StorySurprise {
                id: "malakor_ward_trap".to_owned(),
                kind: SurpriseKind::Reversal,
                setup_scene: "storm_cloister".to_owned(),
                foreshadowing: "Violet arcane filaments siphon stray lightning toward the inner \
                                sanctum."
                    .to_owned(),
                reveal_scene: "arcane_sanctum".to_owned(),
                trigger_condition: "Round 2 of the Arcane Sanctum battle.".to_owned(),
                truth_shift: "Malakor's ward drains direct spellfire, forcing pure steel and \
                              blessed fists to break him."
                    .to_owned(),
                affected_characters: vec!["vizier_malakor".to_owned(), "archmage_orion".to_owned()],
            },
            StorySurprise {
                id: "crown_soul_forge".to_owned(),
                kind: SurpriseKind::Betrayal,
                setup_scene: "arcane_sanctum".to_owned(),
                foreshadowing: "Four empty sockets glow inside the floating Ashen Crown."
                    .to_owned(),
                reveal_scene: "ashen_throne".to_owned(),
                trigger_condition: "Round 2 of the Ashen Throne finale.".to_owned(),
                truth_shift: "Every fallen boss fed power to Ignis-Vorn's crown — only shattering \
                              both apex beasts breaks the ritual."
                    .to_owned(),
                affected_characters: vec![
                    "ignis_vorn".to_owned(),
                    "high_priestess_lyra".to_owned(),
                ],
            },
        ],
        ways: Vec::new(),
        items: Vec::new(),
        narration: Vec::new(),
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Default::default(),
        phase: None,
        company: Default::default(),
        steering: PlotSteeringState::default(),
        world_experience: Default::default(),
    };

    let waves = vec![
        GauntletWave {
            wave_index: 0,
            scene_id: "velvet_nave".to_owned(),
            preset_id: "gauntlet_w1_ambush".to_owned(),
            title: "Wave 1: The Velvet Ambush".to_owned(),
            opening_beat: "The cathedral doors slam shut behind the four Level 20 champions as \
                           poisoned steel glints in the rafters."
                .to_owned(),
            boss_name: "Velvet Blade".to_owned(),
            boss_taunt: "The Ashen Sovereign wants your spell slots dry before the real feast!"
                .to_owned(),
            mid_fight_twist_round: None,
            mid_fight_surprise_id: None,
            victory_beat: "The ambushers fall; Veyra spots her old order's broken crest on their \
                           blades."
                .to_owned(),
            defeat_beat: "Poison and hellfire claim the vanguard at the very first threshold."
                .to_owned(),
            short_rest_after: false,
        },
        GauntletWave {
            wave_index: 1,
            scene_id: "blood_choir".to_owned(),
            preset_id: "gauntlet_w2_vampire".to_owned(),
            title: "Wave 2: The Blood Choir".to_owned(),
            opening_beat:
                "An obsidian organ roars as Lord Cassian sweeps down from the choir loft."
                    .to_owned(),
            boss_name: "Lord Cassian".to_owned(),
            boss_taunt: "Show me if you still remember the stance I taught you, Veyra!".to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("cassian_oath_echo".to_owned()),
            victory_beat: "Cassian turns to ash with a quiet nod of release; the cloister doors \
                           unseal."
                .to_owned(),
            defeat_beat: "The Blood Choir claims four legendary souls for the Sovereign."
                .to_owned(),
            short_rest_after: true,
        },
        GauntletWave {
            wave_index: 2,
            scene_id: "storm_cloister".to_owned(),
            preset_id: "gauntlet_w3_dragons".to_owned(),
            title: "Wave 3: The Storm & The Mire".to_owned(),
            opening_beat: "Acid rain hisses across the cloister as Maledrix and Stormcoil coil to \
                           strike."
                .to_owned(),
            boss_name: "Maledrix the Mire".to_owned(),
            boss_taunt: "Melt in the mire, little mortals — let the lightning pick your bones!"
                .to_owned(),
            mid_fight_twist_round: None,
            mid_fight_surprise_id: None,
            victory_beat: "The dragon crashes through the flagstones; violet arcane threads pulse \
                           from the sanctum ahead."
                .to_owned(),
            defeat_beat: "Acid and lightning reduce the champions to smoking ruin.".to_owned(),
            short_rest_after: true,
        },
        GauntletWave {
            wave_index: 3,
            scene_id: "arcane_sanctum".to_owned(),
            preset_id: "gauntlet_w4_sanctum".to_owned(),
            title: "Wave 4: The Arcane Sanctum".to_owned(),
            opening_beat: "Frost coats the rune-carved floor as Vizier Malakor applauds Orion's \
                           arrival."
                .to_owned(),
            boss_name: "Vizier Malakor".to_owned(),
            boss_taunt: "Cast your finest evocations, Archmage — watch them shatter on my fur!"
                .to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("malakor_ward_trap".to_owned()),
            victory_beat: "Malakor's illusions dissolve in radiant steel; the final obsidian gate \
                           yawns wide."
                .to_owned(),
            defeat_beat: "Rakshasa cunning and draconic frost break the vanguard.".to_owned(),
            short_rest_after: true,
        },
        GauntletWave {
            wave_index: 4,
            scene_id: "ashen_throne".to_owned(),
            preset_id: "gauntlet_w5_finale".to_owned(),
            title: "Wave 5: The Ashen Crown Finale".to_owned(),
            opening_beat: "Ignis-Vorn ignites his flame whip beside the ancient black dragon \
                           Vorathax beneath the floating Ashen Crown."
                .to_owned(),
            boss_name: "Ignis-Vorn".to_owned(),
            boss_taunt: "Four legends enter my crucible — four crowns of ash shall remain!"
                .to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("crown_soul_forge".to_owned()),
            victory_beat: "Ignis-Vorn detonates in dying flame as Vorathax collapses — the Ashen \
                           Crown shatters in radiant silence!"
                .to_owned(),
            defeat_beat: "The Ashen Crown flares blinding crimson as the vanguard falls at the \
                          throne."
                .to_owned(),
            short_rest_after: false,
        },
    ];

    (story, waves)
}

/// Runs a single [`GauntletWave`] through the real Lua combat engine (`df-battle-script`),
/// translating every live `FeedEvent` into [`CombatNarrativeBeat`]s and updating `story.steering`.
pub fn run_gauntlet_wave(
    assets_root: &Path,
    seed: u64,
    wave: &GauntletWave,
    story: &mut Story,
) -> Result<WaveRunResult, BattleError> {
    run_gauntlet_wave_synced(assets_root, seed, wave, story, &[]).map(|synced| synced.wave)
}

/// Runs a single [`GauntletWave`] with bidirectional tabletop-battle hero state sync: injects
/// `party_before` into the battle ECS before tick 1 and extracts post-battle HP, temporary HP,
/// spell/Pact slots, ammunition, Exhaustion, active Concentration, and costly materials on exit.
pub fn run_gauntlet_wave_synced(
    assets_root: &Path,
    seed: u64,
    wave: &GauntletWave,
    story: &mut Story,
    party_before: &[TabletopHeroSync],
) -> Result<SyncedWaveResult, BattleError> {
    // Plant any foreshadowed surprises anchored to this wave's scene before combat starts.
    let foreshadow_ids: Vec<String> =
        df_narrative::foreshadow_surprises_at(&story.surprises, &story.steering, &wave.scene_id)
            .into_iter()
            .map(|s| s.id.clone())
            .collect();
    for id in foreshadow_ids {
        story.steering.mark_surprise_foreshadowed(&id);
    }
    story.steering.mark_encounter_triggered(&wave.preset_id);
    df_observe::record_audit_line(
        "BATTLE_BRIDGE",
        format!(
            "BATTLE_BRIDGE wave_started wave={} preset={} scene={}",
            wave.wave_index + 1,
            wave.preset_id,
            wave.scene_id,
        ),
    );

    let config = BattleConfig {
        assets_root: assets_root.to_path_buf(),
        seed,
        grid: Arc::new(FlatGrid::new(18, 16)),
        level_id: format!("gauntlet_wave_{}", wave.wave_index + 1),
        scene_id: wave.scene_id.clone(),
        preset: Some(wave.preset_id.clone()),
        party: Vec::new(),
    };
    let runtime = BattleRuntime::new(config)?;
    if !party_before.is_empty() {
        let initial_states: Vec<HeroBattleState> =
            party_before.iter().map(hero_state_from_tabletop).collect();
        let _ = runtime.sync_hero_states(&initial_states)?;
    }
    let mut digest = CombatEventDigest::new(wave.wave_index);
    let mut beats = vec![CombatNarrativeBeat {
        wave_index: wave.wave_index,
        round: 1,
        kind: CombatMomentKind::WaveOpening,
        actor: Some(wave.boss_name.clone()),
        target: None,
        combo_name: None,
        headline: format!("{} — {}", wave.title, wave.opening_beat),
        tactical_note: format!("{}: \"{}\"", wave.boss_name, wave.boss_taunt),
        tension_delta: 10,
    }];
    story.steering.bump_tension(10);

    let mut last_seq = 0u64;
    let mut ticks = 0usize;
    let mut current_round = 1u32;
    let mut winner = String::from("none");

    while ticks < MAX_TICKS_PER_WAVE {
        runtime.tick()?;
        ticks += 1;
        let snap = runtime.snapshot()?;
        if let Some(turn) = &snap.turn
            && let Some(r) = turn.get("round").and_then(Value::as_u64)
        {
            current_round = r as u32;
        }
        for event in &snap.feed {
            if event.seq <= last_seq {
                continue;
            }
            last_seq = event.seq;
            let typed = translate_feed_event(event, current_round);
            let emitted = digest.ingest(&typed, wave, &story.surprises, &mut story.steering);
            beats.extend(emitted);
        }
        if let Some(state) = &snap.state
            && state.get("phase").and_then(Value::as_str) == Some("ended")
        {
            winner = state
                .get("winner")
                .and_then(Value::as_str)
                .unwrap_or("none")
                .to_owned();
            let reason = state
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("ended")
                .to_owned();
            // Emit synthetic battle_end beat if Lua logged battle_end via host.log rather than
            // host.event so narrative steering always closes the wave cleanly.
            if !beats.iter().any(|b| {
                matches!(
                    b.kind,
                    CombatMomentKind::WaveCleared | CombatMomentKind::Tpk
                )
            }) {
                let end_event = CombatFeedEvent {
                    seq: last_seq + 1,
                    round: current_round,
                    kind: "battle_end".to_owned(),
                    winner: Some(winner.clone()),
                    reason: Some(reason.clone()),
                    ..Default::default()
                };
                beats.extend(digest.ingest(
                    &end_event,
                    wave,
                    &story.surprises,
                    &mut story.steering,
                ));
            }
            let surviving_heroes = snap
                .combatants
                .iter()
                .filter(|c| {
                    let info = c.components.get("Combatant");
                    let is_hero =
                        info.and_then(|v| v.get("side")).and_then(Value::as_str) == Some("heroes");
                    let is_token =
                        info.and_then(|v| v.get("token")).and_then(Value::as_bool) == Some(true);
                    let hp = c
                        .components
                        .get("Health")
                        .and_then(|v| v.get("hp"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    is_hero && !is_token && hp > 0
                })
                .count();
            df_observe::record_audit_line(
                "BATTLE_BRIDGE",
                format!(
                    "BATTLE_BRIDGE wave_ended wave={} preset={} winner={} reason={} rounds={} \
                     ticks={} survivors={}",
                    wave.wave_index + 1,
                    wave.preset_id,
                    winner,
                    reason,
                    current_round,
                    ticks,
                    surviving_heroes,
                ),
            );
            let hero_states_after = extract_hero_states(&snap);
            let party_after = merge_synced_party(party_before, &hero_states_after);
            return Ok(SyncedWaveResult {
                wave: WaveRunResult {
                    wave_index: wave.wave_index,
                    title: wave.title.clone(),
                    preset_id: wave.preset_id.clone(),
                    winner,
                    reason,
                    rounds: current_round,
                    ticks,
                    surviving_heroes,
                    beats,
                },
                hero_states_after,
                party_after,
            });
        }
    }

    let final_snap = runtime.snapshot()?;
    let hero_states_after = extract_hero_states(&final_snap);
    let party_after = merge_synced_party(party_before, &hero_states_after);
    df_observe::record_audit_line(
        "BATTLE_BRIDGE",
        format!(
            "BATTLE_BRIDGE wave_ended wave={} preset={} winner={} reason=tick_cap rounds={} \
             ticks={} survivors=0",
            wave.wave_index + 1,
            wave.preset_id,
            winner,
            current_round,
            ticks,
        ),
    );
    Ok(SyncedWaveResult {
        wave: WaveRunResult {
            wave_index: wave.wave_index,
            title: wave.title.clone(),
            preset_id: wave.preset_id.clone(),
            winner,
            reason: "tick_cap".to_owned(),
            rounds: current_round,
            ticks,
            surviving_heroes: 0,
            beats,
        },
        hero_states_after,
        party_after,
    })
}

fn merge_synced_party(
    party_before: &[TabletopHeroSync],
    states_after: &[HeroBattleState],
) -> Vec<TabletopHeroSync> {
    party_before
        .iter()
        .map(|before| {
            states_after
                .iter()
                .find(|after| after.hero_id == before.hero_id)
                .map_or_else(
                    || before.clone(),
                    |after| apply_battle_state_to_tabletop(before, after),
                )
        })
        .collect()
}

/// Runs the entire 5-wave *Crucible of the Ashen Crown* gauntlet, validating the Narrative Engine
/// v2 story coherence first, driving every wave through `df-battle-script`, and building a full
/// tactical + narrative chronicle.
pub fn run_ashen_crown_gauntlet(
    assets_root: &Path,
    base_seed: u64,
) -> Result<GauntletRunReport, String> {
    let (mut story, waves) = ashen_crown_gauntlet();
    check_story_coherence(&story).map_err(|e| format!("story coherence failed: {e}"))?;
    df_observe::record_audit_line(
        "BATTLE_BRIDGE",
        format!(
            "BATTLE_BRIDGE gauntlet_started waves={} seed={base_seed}",
            waves.len()
        ),
    );

    let mut summary = GauntletSummary::default();
    let mut wave_results = Vec::new();
    let mut chronicle = Vec::new();
    let mut all_cleared = true;

    chronicle.push(format!("=== {} ===", story.title));
    chronicle.push(story.hook.clone());

    for wave in &waves {
        let seed = base_seed.wrapping_add((wave.wave_index as u64 + 1) * 97);
        let result = run_gauntlet_wave(assets_root, seed, wave, &mut story)
            .map_err(|e| format!("wave {} failed: {e}", wave.wave_index + 1))?;
        let cleared = result.winner == "heroes";
        summary.record_wave(result.rounds, cleared, &result.beats, &story.steering);
        chronicle.push(format!(
            "\n--- {} (preset={}, rounds={}, ticks={}, winner={}, survivors={}/4) ---",
            result.title,
            result.preset_id,
            result.rounds,
            result.ticks,
            result.winner,
            result.surviving_heroes
        ));
        for beat in &result.beats {
            chronicle.push(format!("  [R{}] {}", beat.round, beat.headline));
        }
        wave_results.push(result);
        if !cleared {
            all_cleared = false;
            break;
        }
    }
    summary.survived_all = all_cleared;
    df_observe::record_audit_line(
        "BATTLE_BRIDGE",
        format!(
            "BATTLE_BRIDGE gauntlet_ended waves_attempted={} survived_all={} total_rounds={} \
             kills={}",
            summary.waves_attempted, summary.survived_all, summary.total_rounds, summary.kills,
        ),
    );

    Ok(GauntletRunReport {
        story,
        summary,
        waves: wave_results,
        chronicle,
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn battle_assets_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("battle")
    }

    #[test]
    fn ashen_crown_gauntlet_story_passes_v2_coherence() {
        let (story, waves) = ashen_crown_gauntlet();
        assert_eq!(waves.len(), 5);
        assert_eq!(story.genre, StoryGenre::Quest);
        assert_eq!(story.encounters.len(), 5);
        assert_eq!(story.surprises.len(), 3);
        assert_eq!(story.bonds.len(), 4);
        check_story_coherence(&story).expect("gauntlet story must pass v2 coherence");
    }

    #[test]
    fn runs_full_brutal_5_wave_level_20_gauntlet_with_narrative_integration() {
        let report = run_ashen_crown_gauntlet(&battle_assets_root(), 20261208)
            .expect("gauntlet run completes without Lua or coherence errors");

        assert!(
            report.summary.waves_attempted >= 1,
            "at least wave 1 must run"
        );
        assert!(
            report.summary.total_rounds >= 3,
            "gauntlet should span multiple tactical rounds, got {}",
            report.summary.total_rounds
        );
        assert!(
            report.summary.kills > 0,
            "combatants should fall in a brutal gauntlet"
        );
        assert!(
            report.story.steering.tension > 0,
            "narrative steering tension must rise during combat"
        );
        assert!(
            !report.story.steering.triggered_encounters.is_empty(),
            "gauntlet waves must mark encounters triggered in Story::steering"
        );
        assert!(
            !report.chronicle.is_empty(),
            "gauntlet must record a narrative chronicle"
        );
    }

    #[test]
    fn bell_before_dusk_climax_battle_runs_cleanly_as_tech_demo() {
        let story_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("playground")
            .join("stories")
            .join("the-bell-before-dusk.json");
        let raw = std::fs::read_to_string(&story_path).expect("read the-bell-before-dusk.json");
        let mut story: Story = serde_json::from_str(&raw).expect("parse the-bell-before-dusk.json");
        let enc = story
            .encounters
            .iter()
            .find(|e| e.id == "enc_gate_dusk_tide")
            .expect("climax encounter enc_gate_dusk_tide must exist");
        assert_eq!(enc.where_id, "gate");
        let preset = enc
            .battle_preset
            .clone()
            .expect("climax encounter must declare battle_preset");
        assert_eq!(preset, "bell_before_dusk_gate");

        let wave = GauntletWave {
            wave_index: 0,
            scene_id: "gate".to_owned(),
            preset_id: preset.clone(),
            title: "The Dusk Tide at the River Gate".to_owned(),
            opening_beat: "The river turns early as the moon-bell stays silent.".to_owned(),
            boss_name: "River-Tide Warden".to_owned(),
            boss_taunt: "The dusk tide claims the river gate!".to_owned(),
            mid_fight_twist_round: Some(2),
            mid_fight_surprise_id: Some("surp_dusk_surge".to_owned()),
            victory_beat: "The river gate holds and the moon-bell answers.".to_owned(),
            defeat_beat: "The dusk tide breaches the river gate.".to_owned(),
            short_rest_after: false,
        };
        let result = run_gauntlet_wave(&battle_assets_root(), 20261208, &wave, &mut story)
            .expect("bell_before_dusk_gate battle runs cleanly");
        assert!(result.rounds >= 1, "battle should last at least 1 round");
        assert!(
            story.steering.triggered_encounters.contains(&preset),
            "battle must mark bell_before_dusk_gate triggered in Story::steering"
        );
    }

    #[test]
    fn bidirectional_tabletop_battle_hero_sync_preserves_all_srd_resources() {
        use df_rules::hero::SpellSlots;
        use df_rules::roll::DieSize;

        let mut ammo = BTreeMap::new();
        ammo.insert("arrow".to_owned(), 18);
        let mut materials = BTreeMap::new();
        materials.insert("diamonds".to_owned(), 300);

        let before = TabletopHeroSync {
            hero_id: "hero-1".to_owned(),
            vitals: HeroVitals {
                max_hp: 45,
                current_hp: 32,
                temp_hp: 6,
                hit_die: DieSize::D8,
                hit_dice_max: 5,
                hit_dice_left: 5,
                constitution: 2,
                features: Vec::new(),
                spell_slots: vec![
                    SpellSlots {
                        level: 1,
                        left: 3,
                        maximum: 4,
                    },
                    SpellSlots {
                        level: 2,
                        left: 2,
                        maximum: 3,
                    },
                ],
                recovery_levels: 0,
                pact_magic: false,
                concentrating_on: Some("bless".to_owned()),
                exhaustion: 1,
                conditions: Vec::new(),
                last_long_rest_game_secs: None,
            },
            ammunition: ammo,
            material_components: Some(materials),
        };

        let into_battle = hero_state_from_tabletop(&before);
        assert_eq!(into_battle.hp, 32);
        assert_eq!(into_battle.max_hp, 45);
        assert_eq!(into_battle.temp_hp, 6);
        assert_eq!(into_battle.spell_slots.get(&1), Some(&3));
        assert_eq!(into_battle.spell_slots.get(&2), Some(&2));
        assert_eq!(into_battle.ammunition.get("arrow"), Some(&18));
        assert_eq!(into_battle.exhaustion, 1);
        assert_eq!(into_battle.concentration.as_deref(), Some("bless"));

        // Simulate combat expenditure: took damage, spent a level-1 slot, fired 5 arrows, gained
        // 1 Exhaustion level, broke Concentration, and consumed Revivify's 300gp diamonds.
        let mut post_battle = into_battle;
        post_battle.hp = 19;
        post_battle.temp_hp = 0;
        post_battle.spell_slots.insert(1, 2);
        post_battle.ammunition.insert("arrow".to_owned(), 13);
        post_battle.exhaustion = 2;
        post_battle.concentration = None;
        post_battle.material_components = Some(BTreeMap::new());

        let after = apply_battle_state_to_tabletop(&before, &post_battle);
        assert_eq!(after.vitals.current_hp, 19);
        assert_eq!(after.vitals.temp_hp, 0);
        assert_eq!(after.vitals.spell_slots[0].left, 2);
        assert_eq!(after.vitals.spell_slots[1].left, 2);
        assert_eq!(after.ammunition.get("arrow"), Some(&13));
        assert_eq!(after.vitals.exhaustion, 2);
        assert_eq!(after.vitals.concentrating_on, None);
        assert_eq!(after.material_components, Some(BTreeMap::new()));
    }

    #[test]
    fn synced_wave_runner_extracts_live_post_battle_hero_states() {
        let (mut story, waves) = ashen_crown_gauntlet();
        let synced =
            run_gauntlet_wave_synced(&battle_assets_root(), 20261208, &waves[0], &mut story, &[])
                .expect("synced wave runs cleanly");
        assert!(
            !synced.hero_states_after.is_empty(),
            "synced wave must extract post-battle hero states"
        );
        assert!(
            synced.hero_states_after.iter().all(|h| h.max_hp > 0),
            "every extracted hero must report max_hp > 0"
        );
    }

    #[test]
    fn vitals_changes_and_bag_deltas_round_trip_hp_slots_ammo_exhaustion_and_materials() {
        use crate::world::inventory::{BagLine, BagView, InventoryItem, ItemUse};
        use df_rules::hero::SpellSlots;
        use df_rules::roll::DieSize;

        let before = HeroVitals {
            max_hp: 40,
            current_hp: 30,
            temp_hp: 5,
            hit_die: DieSize::D8,
            hit_dice_max: 5,
            hit_dice_left: 5,
            constitution: 2,
            features: Vec::new(),
            spell_slots: vec![
                SpellSlots {
                    level: 1,
                    left: 3,
                    maximum: 4,
                },
                SpellSlots {
                    level: 2,
                    left: 2,
                    maximum: 2,
                },
            ],
            recovery_levels: 0,
            pact_magic: false,
            concentrating_on: Some("bless".to_owned()),
            exhaustion: 1,
            conditions: Vec::new(),
            last_long_rest_game_secs: None,
        };

        let mut after_slots = BTreeMap::new();
        after_slots.insert(1, 1);
        after_slots.insert(2, 1);
        let mut after_ammo = BTreeMap::new();
        after_ammo.insert("arrow".to_owned(), 14);
        let after_state = HeroBattleState {
            hero_id: "hero-3".to_owned(),
            hp: 18,
            max_hp: 40,
            temp_hp: 4,
            spell_slots: after_slots,
            pact_slots_left: None,
            ammunition: after_ammo,
            exhaustion: 2,
            concentration: None,
            material_components: Some(BTreeMap::new()),
        };

        let changes = vitals_changes_from_battle(&before, &after_state);
        let applied = changes
            .iter()
            .try_fold(before.clone(), |v, c| v.apply(c))
            .expect("all vitals changes apply cleanly");
        assert_eq!(applied.current_hp, 18);
        assert_eq!(applied.temp_hp, 4);
        assert_eq!(applied.spell_slots[0].left, 1);
        assert_eq!(applied.spell_slots[1].left, 1);
        assert_eq!(applied.exhaustion, 2);
        assert_eq!(applied.concentrating_on, None);

        // Bag extraction combines stowed + loose arrows and extracts priced diamonds (300 gp).
        let bag = BagView {
            owner: "hero-3".to_owned(),
            lines: vec![
                BagLine {
                    item: "arrows".to_owned(),
                    name: "Arrows".to_owned(),
                    count: 15,
                    unit_weight: None,
                    weight: None,
                    container: Some("quiver".to_owned()),
                },
                BagLine {
                    item: "arrows".to_owned(),
                    name: "Arrows".to_owned(),
                    count: 5,
                    unit_weight: None,
                    weight: None,
                    container: None,
                },
                BagLine {
                    item: "diamonds-300gp".to_owned(),
                    name: "Diamonds (300 gp)".to_owned(),
                    count: 1,
                    unit_weight: None,
                    weight: None,
                    container: None,
                },
            ],
            containers: Vec::new(),
            coins: Vec::new(),
            coins_cp: 0,
            weight: df_rules::srd_equipment_prices::Weight::ZERO,
            unweighed: Vec::new(),
            capacity: None,
        };
        let inv_items = vec![InventoryItem {
            id: "diamonds-300gp".to_owned(),
            name: "Diamonds (300 gp)".to_owned(),
            look: "300 gp diamonds".to_owned(),
            usage: ItemUse::Consumed,
            count: 1,
            price_cp: Some(30_000),
            coin: None,
        }];
        let bag_res = extract_bag_resources(&bag, &inv_items);
        assert_eq!(bag_res.ammunition.get("arrow"), Some(&20));
        assert_eq!(bag_res.material_components.get("diamonds"), Some(&300));

        let consumptions = inventory_consumptions_from_battle(&bag_res, &after_state);
        assert!(
            consumptions.contains(&("arrows".to_owned(), 6)),
            "expected 6 arrows consumed, got {consumptions:?}"
        );
        assert!(
            consumptions.contains(&("diamonds-300gp".to_owned(), 1)),
            "expected 1x 300gp diamond pack consumed, got {consumptions:?}"
        );
    }
}
