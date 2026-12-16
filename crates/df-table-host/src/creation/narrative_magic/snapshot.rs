//! Live hero magic snapshots, derived sheet loading, and SRD 5.2.1 spell healing/duration helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use df_rules::hero::{HeroSheet, HeroVitals};
use df_rules::roll::{
    Ability, DiceExpression, DiceRequest, DieRole, DieSize, ModifierLabel, RollRequest,
};
use df_table::creation::CreationTable;

use super::{
    HeroFeatureSnapshot, HeroMagicSnapshot, HeroPreparedSpellSnapshot, HeroSpellSlotSnapshot,
};
use crate::creation::rules::HeroRules;
use crate::creation::store;
use crate::creation::vitals::hero_vitals_from;
use crate::state::AppState;

const SPELL_CURE_WOUNDS: &str = "cure-wounds";
const SPELL_HEALING_WORD: &str = "healing-word";

/// Reads the live magic and vitals snapshot for one built hero; returns `None` if no legal build
/// or storage snapshot is available.
pub async fn collect_hero_magic_snapshot(
    app: &AppState,
    hero_id: u64,
) -> Option<HeroMagicSnapshot> {
    let (table, heroes) = store::load_both(app).await.ok()?;
    let table = table.as_ref()?;
    let vitals = hero_vitals_from(&heroes, Some(table), hero_id)?;
    let sheet = derive_sheet_from_table(table, hero_id)?;
    Some(build_hero_magic_snapshot(&sheet, &vitals))
}

/// Batched read of live magic and vitals snapshots for all `hero_ids`, reading `creation.json`
/// and `hero-states.json` at most once.
pub async fn collect_hero_magic_facts(
    app: &AppState,
    hero_ids: &[u64],
) -> BTreeMap<u64, HeroMagicSnapshot> {
    let mut snapshots = BTreeMap::new();
    if hero_ids.is_empty() {
        return snapshots;
    }
    let Ok((Some(table), heroes)) = store::load_both(app).await else {
        return snapshots;
    };
    for &hero_id in hero_ids {
        if let (Some(vitals), Some(sheet)) = (
            hero_vitals_from(&heroes, Some(&table), hero_id),
            derive_sheet_from_table(&table, hero_id),
        ) {
            snapshots.insert(hero_id, build_hero_magic_snapshot(&sheet, &vitals));
        }
    }
    snapshots
}

fn build_hero_magic_snapshot(sheet: &HeroSheet, vitals: &HeroVitals) -> HeroMagicSnapshot {
    let spell_slots = vitals
        .spell_slots
        .iter()
        .map(|slot| HeroSpellSlotSnapshot {
            level: slot.level,
            left: slot.left,
            maximum: slot.maximum,
        })
        .collect();
    let features = vitals
        .features
        .iter()
        .map(|entry| HeroFeatureSnapshot {
            feature: entry.feature.clone(),
            left: u16::from(entry.left),
            maximum: u16::from(entry.maximum),
        })
        .collect();
    let (ability_name, ability_mod, save_dc, attack_bonus, cantrips, prepared_spells) =
        match sheet.spellcasting.as_ref() {
            Some(casting) => {
                let ability = ability_from_short_key(casting.ability);
                let ability_name = Some(
                    ability.map_or_else(|| casting.ability.to_owned(), |ab| ab.key().to_owned()),
                );
                let ability_mod = ability.map(|ab| sheet.ability_modifiers.get(ab));
                let save_dc = u8::try_from(casting.save_dc).ok();
                let attack_bonus = i8::try_from(casting.attack_bonus).ok();
                let mut seen_cantrips = BTreeSet::new();
                let mut cantrips = Vec::new();
                let mut seen_prepared = BTreeSet::new();
                let mut prepared = Vec::new();
                for spell in &casting.spells {
                    if spell.level == 0 {
                        if seen_cantrips.insert(spell.id) {
                            cantrips.push(format!("{} ({})", spell.id, spell.name));
                        }
                    } else if spell.prepared && seen_prepared.insert(spell.id) {
                        prepared.push(HeroPreparedSpellSnapshot {
                            id: spell.id.to_owned(),
                            name: spell.name.to_owned(),
                            level: spell.level,
                            ritual: spell.ritual,
                            concentration: spell.concentration,
                        });
                    }
                }
                (
                    ability_name,
                    ability_mod,
                    save_dc,
                    attack_bonus,
                    cantrips,
                    prepared,
                )
            }
            None => (None, None, None, None, Vec::new(), Vec::new()),
        };

    HeroMagicSnapshot {
        current_hp: vitals.current_hp,
        max_hp: vitals.max_hp,
        temp_hp: vitals.temp_hp,
        hit_dice_left: vitals.hit_dice_left,
        hit_dice_max: vitals.hit_dice_max,
        spell_slots,
        features,
        spellcasting_ability: ability_name,
        spellcasting_mod: ability_mod,
        spell_save_dc: save_dc,
        spell_attack_bonus: attack_bonus,
        cantrips,
        prepared_spells,
    }
}

fn ability_from_short_key(short: &str) -> Option<Ability> {
    match short {
        "str" => Some(Ability::Strength),
        "dex" => Some(Ability::Dexterity),
        "con" => Some(Ability::Constitution),
        "int" => Some(Ability::Intelligence),
        "wis" => Some(Ability::Wisdom),
        "cha" => Some(Ability::Charisma),
        _ => Ability::from_key(short),
    }
}

fn spellcasting_ability_for(sheet: &HeroSheet, spell_id: &str) -> Option<(Ability, i8)> {
    let casting = sheet.spellcasting.as_ref()?;
    let short = casting
        .known(spell_id)
        .map(|spell| spell.ability)
        .unwrap_or(casting.ability);
    let ability = ability_from_short_key(short)?;
    Some((ability, sheet.ability_modifiers.get(ability)))
}

pub(super) fn srd_healing_spell_roll(
    sheet: &HeroSheet,
    spell_id: &str,
    slot_level: u8,
) -> Option<(&'static str, DiceExpression, ModifierLabel)> {
    // SRD 5.2.1 spell slot levels span 1..=9.
    let effective_level = slot_level.clamp(1, 9);
    let (title, die, base_dice_per_level) = match spell_id {
        // SRD 5.2.1 p. 121: Cure Wounds heals 2d8 + spellcasting mod, +2d8 per slot above 1st.
        SPELL_CURE_WOUNDS => ("Cure Wounds", DieSize::D8, 2_u8),
        // SRD 5.2.1 p. 139: Healing Word heals 2d4 + spellcasting mod, +2d4 per slot above 1st.
        SPELL_HEALING_WORD => ("Healing Word", DieSize::D4, 2_u8),
        _ => return None,
    };
    let (modifier, label) = match spellcasting_ability_for(sheet, spell_id) {
        Some((ability, ability_mod)) => (i16::from(ability_mod), ModifierLabel::ability(ability)),
        None => (0, ModifierLabel::Flat),
    };
    let count = base_dice_per_level.saturating_mul(effective_level);
    Some((
        title,
        DiceExpression {
            count,
            die,
            modifier,
        },
        label,
    ))
}

pub(super) fn plan_spell_healing(
    sheet: &HeroSheet,
    spell_id: &str,
    slot_level: u8,
    healing_dice: Option<&str>,
) -> Result<Option<(DiceExpression, ModifierLabel)>, &'static str> {
    if let Some((_, expression, label)) = srd_healing_spell_roll(sheet, spell_id, slot_level) {
        return Ok(Some((expression, label)));
    }
    let Some(raw) = healing_dice.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let expression = DiceExpression::from_str(raw).map_err(|_| "invalid_healing_dice")?;
    let probe = RollRequest::Dice(DiceRequest {
        role: DieRole::Healing,
        expression,
        modifier_label: ModifierLabel::Flat,
        critical: false,
        heroic_inspiration: None,
    });
    probe.draw_plan().map_err(|_| "invalid_healing_dice")?;
    Ok(Some((expression, ModifierLabel::Flat)))
}

fn derive_sheet_from_table(table: &CreationTable, hero_id: u64) -> Option<HeroSheet> {
    let build = table.build_of(hero_id)?;
    HeroRules::sheet(build.hero.as_ref()?, &build.draft).ok()
}

pub(super) async fn load_hero_sheet(app: &AppState, hero_id: u64) -> Option<HeroSheet> {
    let table = store::load(app).await.ok()??;
    derive_sheet_from_table(&table, hero_id)
}

/// Parses an SRD 5.2.1 spell duration string (for example `"1 hour"`, `"Concentration, up to 10
/// minutes"`, `"8 hours"`, `"24 hours"`, or `"1 day"`) into whole in-game minutes (`V-STATE02`).
///
/// Returns `None` for instantaneous, single-round, or indefinite durations (`"Instantaneous"`,
/// `"1 round"`, `"Until dispelled"`).
#[must_use]
pub fn parse_spell_duration_minutes(duration: &str) -> Option<u32> {
    let tokens: Vec<String> = duration
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    for pair in tokens.windows(2) {
        let Ok(amount) = pair[0].parse::<u32>() else {
            continue;
        };
        if amount == 0 {
            continue;
        }
        let unit_minutes = match pair[1].as_str() {
            "minute" | "minutes" | "min" | "mins" => Some(1_u32),
            "hour" | "hours" | "hr" | "hrs" => Some(60_u32),
            "day" | "days" => Some(1_440_u32),
            _ => None,
        };
        if let Some(multiplier) = unit_minutes {
            return Some(amount.saturating_mul(multiplier));
        }
    }
    None
}

/// Looks up an SRD 5.2.1 spell by catalog id or display name and returns `(canonical_name,
/// duration_minutes)` when the spell has a finite timed duration measured in minutes, hours, or
/// days (`V-STATE02`, e.g. `Disguise Self` -> `("Disguise Self", 60)`).
#[must_use]
pub fn timed_spell_duration_minutes(spell_id_or_name: &str) -> Option<(String, u32)> {
    let trimmed = spell_id_or_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed
        .to_ascii_lowercase()
        .replace([' ', '_'], "-");
    let facts = df_rules::spells::spell(trimmed)
        .or_else(|| df_rules::spells::spell(&normalized))
        .or_else(|| {
            df_rules::spells::catalog()
                .iter()
                .find(|entry| entry.name.eq_ignore_ascii_case(trimmed))
        })?;
    let minutes = parse_spell_duration_minutes(facts.duration)?;
    Some((facts.name.to_owned(), minutes))
}
