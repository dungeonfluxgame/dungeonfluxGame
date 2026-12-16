//! Narrative spellcasting, class healing features, potions, damage, and rests (`ALPHA-158`).
//!
//! Owns two surfaces ready for the Storyteller turn loop:
//! 1. Live hero magic & vitals snapshots ([`collect_hero_magic_snapshot`],
//!    [`collect_hero_magic_facts`]) derived from `creation.json` and `hero-states.json` so the
//!    Storyteller always sees real HP, spell slots, cantrips, prepared spells, and class pools.
//! 2. Closed-schema mechanical execution ([`NarrativeMagicAction`],
//!    [`narrative_magic_action_schema`], [`execute_narrative_magic_action`],
//!    [`resolve_phone_cast_healing`]) that validates and spends slots through
//!    [`super::cast::cast_spell_from`], rolls real SRD 5.2.1 healing dice through
//!    [`crate::persona::check::CheckRoutes::resolve_narrative_healing_roll`], mutates vitals only
//!    through [`super::vitals::apply_vitals`], and pushes live party/phone refreshes.
//!
//! Never does: keyword or word-list matching on player prose, fabricate success when rules
//! refuse, or bypass `df-rules` validation. Every execution emits one `NARRATIVE magic_applied`
//! or `NARRATIVE magic_refused` audit line free of freeform player prose.

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use df_rules::hero::{HeroSheet, HeroVitals, SECOND_WIND, VitalsChange};
use df_rules::roll::{
    Ability, DiceExpression, DiceRequest, DieRole, DieSize, ModifierLabel, RollRequest,
};
use df_table::creation::CreationTable;
use df_table::identity::SeatId;

use super::cast::cast_spell_from;
use super::rules::{HeroRules, sheet_id};
use super::store;
use super::vitals::{apply_vitals, hero_vitals, hero_vitals_from};
use crate::persona::check::CheckRoutes;
use crate::state::AppState;
use crate::world::inventory::{InventoryChange, ItemUse, change_own};

/// Canonical SRD 5.2.1 feature key for Paladin's Lay on Hands (SRD 5.2.1 p. 61).
pub const LAY_ON_HANDS: &str = "lay_on_hands";

const SPELL_CURE_WOUNDS: &str = "cure-wounds";
const SPELL_HEALING_WORD: &str = "healing-word";
const HEALING_POTION_IDS: [&str; 2] = ["healing-potion", "potion-of-healing"];

/// Remaining and maximum spell slots of one spell level for a hero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroSpellSlotSnapshot {
    pub level: u8,
    pub left: u8,
    pub maximum: u8,
}

/// Remaining and maximum uses (or HP pool points) of one limited class feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroFeatureSnapshot {
    pub feature: String,
    pub left: u16,
    pub maximum: u16,
}

/// One prepared level 1+ spell carried by a hero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroPreparedSpellSnapshot {
    pub id: String,
    pub name: String,
    pub level: u8,
    pub ritual: bool,
    pub concentration: bool,
}

/// Compact live magic & vitals snapshot of one built hero for Storyteller turn facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeroMagicSnapshot {
    pub current_hp: u32,
    pub max_hp: u32,
    pub temp_hp: u32,
    pub hit_dice_left: u8,
    pub hit_dice_max: u8,
    pub spell_slots: Vec<HeroSpellSlotSnapshot>,
    pub features: Vec<HeroFeatureSnapshot>,
    pub spellcasting_ability: Option<String>,
    pub spellcasting_mod: Option<i8>,
    pub spell_save_dc: Option<u8>,
    pub spell_attack_bonus: Option<i8>,
    pub cantrips: Vec<String>,
    pub prepared_spells: Vec<HeroPreparedSpellSnapshot>,
}

/// Closed-schema mechanical action the Storyteller may emit to resolve spellcasting, healing,
/// damage, or rests in narrative play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NarrativeMagicAction {
    CastSpell {
        caster_seat: u64,
        #[serde(default)]
        target_seat: Option<u64>,
        spell_id: String,
        slot_level: u8,
        #[serde(default)]
        as_ritual: bool,
        #[serde(default)]
        healing_dice: Option<String>,
    },
    UseLayOnHands {
        caster_seat: u64,
        target_seat: u64,
        amount: u16,
    },
    UseSecondWind {
        seat: u64,
    },
    UseHealingPotion {
        actor_seat: u64,
        target_seat: u64,
    },
    ApplyDamage {
        target_seat: u64,
        amount: u16,
        reason: String,
    },
    ShortRest {
        seats: Vec<u64>,
    },
    LongRest {
        seats: Vec<u64>,
    },
}

impl NarrativeMagicAction {
    /// Stable closed snake_case key naming this action kind for audit lines.
    #[must_use]
    pub fn kind_key(&self) -> &'static str {
        match self {
            Self::CastSpell { .. } => "cast_spell",
            Self::UseLayOnHands { .. } => "use_lay_on_hands",
            Self::UseSecondWind { .. } => "use_second_wind",
            Self::UseHealingPotion { .. } => "use_healing_potion",
            Self::ApplyDamage { .. } => "apply_damage",
            Self::ShortRest { .. } => "short_rest",
            Self::LongRest { .. } => "long_rest",
        }
    }
}

/// Structured result of executing a [`NarrativeMagicAction`] or phone-cast healing roll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NarrativeMagicOutcome {
    pub applied: bool,
    pub summary: String,
    pub caster_seat: Option<u64>,
    pub target_seat: Option<u64>,
    pub hp_before: Option<u16>,
    pub hp_after: Option<u16>,
    pub max_hp: Option<u16>,
    pub slot_spent: Option<u8>,
    pub healed_amount: Option<u16>,
    pub roll_total: Option<i32>,
    pub refused_reason: Option<String>,
}

/// Strict JSON Schema for [`NarrativeMagicAction`] compatible with structured-output models.
#[must_use]
pub fn narrative_magic_action_schema() -> Value {
    let seat_int = json!({ "type": "integer", "minimum": 1 });
    let nullable_seat = json!({ "anyOf": [{ "type": "null" }, seat_int] });
    json!({
        "anyOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "kind", "caster_seat", "target_seat", "spell_id",
                    "slot_level", "as_ritual", "healing_dice"
                ],
                "properties": {
                    "kind": { "type": "string", "enum": ["cast_spell"] },
                    "caster_seat": seat_int,
                    "target_seat": nullable_seat,
                    "spell_id": { "type": "string", "minLength": 1 },
                    "slot_level": { "type": "integer", "minimum": 0, "maximum": 9 },
                    "as_ritual": { "type": "boolean" },
                    "healing_dice": {
                        "anyOf": [{ "type": "null" }, { "type": "string", "minLength": 2 }]
                    }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "caster_seat", "target_seat", "amount"],
                "properties": {
                    "kind": { "type": "string", "enum": ["use_lay_on_hands"] },
                    "caster_seat": seat_int,
                    "target_seat": seat_int,
                    "amount": { "type": "integer", "minimum": 1 }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "seat"],
                "properties": {
                    "kind": { "type": "string", "enum": ["use_second_wind"] },
                    "seat": seat_int
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "actor_seat", "target_seat"],
                "properties": {
                    "kind": { "type": "string", "enum": ["use_healing_potion"] },
                    "actor_seat": seat_int,
                    "target_seat": seat_int
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "target_seat", "amount", "reason"],
                "properties": {
                    "kind": { "type": "string", "enum": ["apply_damage"] },
                    "target_seat": seat_int,
                    "amount": { "type": "integer", "minimum": 1 },
                    "reason": { "type": "string", "minLength": 1 }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "seats"],
                "properties": {
                    "kind": { "type": "string", "enum": ["short_rest"] },
                    "seats": { "type": "array", "minItems": 1, "items": seat_int }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "seats"],
                "properties": {
                    "kind": { "type": "string", "enum": ["long_rest"] },
                    "seats": { "type": "array", "minItems": 1, "items": seat_int }
                }
            }
        ]
    })
}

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

/// Executes one validated [`NarrativeMagicAction`] against live host vitals, spell slots,
/// inventory, and the TV dice roller, emitting an audit line and refreshing live party views.
pub async fn execute_narrative_magic_action(
    app: &AppState,
    action: &NarrativeMagicAction,
) -> NarrativeMagicOutcome {
    let outcome = match action {
        NarrativeMagicAction::CastSpell {
            caster_seat,
            target_seat,
            spell_id,
            slot_level,
            as_ritual,
            healing_dice,
        } => {
            execute_cast_spell(
                app,
                *caster_seat,
                *target_seat,
                spell_id,
                *slot_level,
                *as_ritual,
                healing_dice.as_deref(),
            )
            .await
        }
        NarrativeMagicAction::UseLayOnHands {
            caster_seat,
            target_seat,
            amount,
        } => execute_lay_on_hands(app, *caster_seat, *target_seat, *amount).await,
        NarrativeMagicAction::UseSecondWind { seat } => execute_second_wind(app, *seat).await,
        NarrativeMagicAction::UseHealingPotion {
            actor_seat,
            target_seat,
        } => execute_healing_potion(app, *actor_seat, *target_seat).await,
        NarrativeMagicAction::ApplyDamage {
            target_seat,
            amount,
            reason,
        } => execute_apply_damage(app, *target_seat, *amount, reason).await,
        NarrativeMagicAction::ShortRest { seats } => execute_rest(app, seats, false).await,
        NarrativeMagicAction::LongRest { seats } => execute_rest(app, seats, true).await,
    };
    record_outcome_line(app, action.kind_key(), &outcome);
    if outcome.applied {
        refresh_live_vitals(app).await;
    }
    outcome
}

/// Rolls SRD 5.2.1 healing dice and heals `target_hero` after a Phone Sheet `Cast` action whose
/// spell slot was already spent by `seat::routes` (never spends a second slot).
///
/// Returns `None` when `spell_id` is not an SRD 5.2.1 direct-healing spell (`cure-wounds`,
/// `healing-word`).
pub async fn resolve_phone_cast_healing(
    app: &AppState,
    caster_seat: u64,
    caster_hero: u64,
    target_hero: u64,
    spell_id: &str,
    slot_level: u8,
) -> Option<NarrativeMagicOutcome> {
    let sheet = load_hero_sheet(app, caster_hero).await?;
    let (spell_title, expression, modifier_label) =
        srd_healing_spell_roll(&sheet, spell_id, slot_level)?;
    let target_seat = if target_hero == caster_hero {
        Some(caster_seat)
    } else {
        resolve_hero_seat(app, target_hero).await
    };
    let before = match load_vitals_or_refuse(
        app,
        target_hero,
        Some(caster_seat),
        target_seat,
        "unknown_target_hero",
    )
    .await
    {
        Ok(vitals) => vitals,
        Err(outcome) => {
            record_outcome_line(app, "phone_cast_healing", &outcome);
            return Some(outcome);
        }
    };
    let title = format!("{spell_title} (Healing)");
    let outcome = match roll_and_heal(
        app,
        HealingRollArgs {
            caster_seat,
            target_seat,
            target_hero,
            title: &title,
            expression,
            modifier_label,
        },
        &before,
    )
    .await
    {
        Ok((after, roll_total, restored)) => NarrativeMagicOutcome {
            applied: true,
            summary: format!(
                "{spell_title} rolled {roll_total} ({expression}); HP {}->{}/{} \
                 (+{restored} restored).",
                before.current_hp, after.current_hp, after.max_hp
            ),
            caster_seat: Some(caster_seat),
            target_seat,
            hp_before: Some(saturating_u16(before.current_hp)),
            hp_after: Some(saturating_u16(after.current_hp)),
            max_hp: Some(saturating_u16(after.max_hp)),
            slot_spent: None,
            healed_amount: Some(saturating_u16(restored)),
            roll_total: Some(roll_total),
            refused_reason: None,
        },
        Err(outcome) => outcome,
    };
    record_outcome_line(app, "phone_cast_healing", &outcome);
    if outcome.applied {
        refresh_live_vitals(app).await;
    }
    Some(outcome)
}

struct HealingRollArgs<'a> {
    caster_seat: u64,
    target_seat: Option<u64>,
    target_hero: u64,
    title: &'a str,
    expression: DiceExpression,
    modifier_label: ModifierLabel,
}

async fn roll_and_heal(
    app: &AppState,
    args: HealingRollArgs<'_>,
    before: &HeroVitals,
) -> Result<(HeroVitals, i32, u32), NarrativeMagicOutcome> {
    let view = CheckRoutes::resolve_narrative_healing_roll(
        app,
        args.caster_seat,
        args.title,
        args.expression,
        args.modifier_label,
    )
    .await
    .map_err(|error| {
        refused_outcome(
            Some(args.caster_seat),
            args.target_seat,
            "roll_failed",
            format!("Could not roll {} dice: {error}", args.title),
        )
    })?;
    let heal_points = u32::try_from(view.total.max(1)).unwrap_or(1);
    let after = apply_vitals(
        app,
        args.target_hero,
        VitalsChange::Heal {
            amount: heal_points,
        },
    )
    .await
    .map_err(|error| {
        refused_outcome(
            Some(args.caster_seat),
            args.target_seat,
            error.key(),
            format!("Could not apply {} healing: {error}", args.title),
        )
    })?;
    let restored = after.current_hp.saturating_sub(before.current_hp);
    Ok((after, view.total, restored))
}

async fn execute_cast_spell(
    app: &AppState,
    caster_seat: u64,
    target_seat: Option<u64>,
    spell_id: &str,
    slot_level: u8,
    as_ritual: bool,
    healing_dice: Option<&str>,
) -> NarrativeMagicOutcome {
    let Some(caster_hero) = resolve_seat_hero(app, caster_seat).await else {
        return refused_outcome(
            Some(caster_seat),
            target_seat,
            "unknown_hero",
            format!("Seat {caster_seat} has no built hero."),
        );
    };
    let Some(caster_sheet) = load_hero_sheet(app, caster_hero).await else {
        return refused_outcome(
            Some(caster_seat),
            target_seat,
            "unknown_hero",
            format!("Hero {caster_hero} has no derived sheet."),
        );
    };
    let healing_plan = match plan_spell_healing(&caster_sheet, spell_id, slot_level, healing_dice) {
        Ok(plan) => plan,
        Err(reason) => {
            return refused_outcome(
                Some(caster_seat),
                target_seat,
                reason,
                format!("Invalid healing dice expression for spell '{spell_id}'."),
            );
        }
    };

    // Validate healing target existence BEFORE spending any spell slot.
    let target_pair = if healing_plan.is_some() {
        let eff_seat = target_seat.unwrap_or(caster_seat);
        match resolve_seat_and_vitals(app, eff_seat, Some(caster_seat), "unknown_target_hero").await
        {
            Ok((target_hero, before)) => Some((eff_seat, target_hero, before)),
            Err(outcome) => return outcome,
        }
    } else {
        None
    };

    let cast_outcome =
        match cast_spell_from(app, caster_hero, spell_id, slot_level, as_ritual, None).await {
            Ok(outcome) => outcome,
            Err(error) => {
                return refused_outcome(
                    Some(caster_seat),
                    target_seat,
                    error.key(),
                    format!("Cannot cast '{spell_id}': {error}"),
                );
            }
        };

    let Some((expression, modifier_label)) = healing_plan else {
        let slot_label = if cast_outcome.slots_left == 1 {
            "spell slot"
        } else {
            "spell slots"
        };
        return NarrativeMagicOutcome {
            applied: true,
            summary: format!(
                "Cast {} (level {}{}); {} {slot_label} remaining.",
                cast_outcome.name,
                cast_outcome.level,
                if cast_outcome.ritual { ", ritual" } else { "" },
                cast_outcome.slots_left
            ),
            caster_seat: Some(caster_seat),
            target_seat,
            hp_before: None,
            hp_after: None,
            max_hp: None,
            slot_spent: cast_outcome.slot_spent,
            healed_amount: None,
            roll_total: None,
            refused_reason: None,
        };
    };

    let Some((eff_seat, target_hero, before)) = target_pair else {
        return refused_outcome(
            Some(caster_seat),
            target_seat,
            "unknown_target_hero",
            "Missing target hero for healing spell.".to_owned(),
        );
    };
    let title = format!("{} (Healing)", cast_outcome.name);
    let (after, roll_total, restored) = match roll_and_heal(
        app,
        HealingRollArgs {
            caster_seat,
            target_seat: Some(eff_seat),
            target_hero,
            title: &title,
            expression,
            modifier_label,
        },
        &before,
    )
    .await
    {
        Ok(result) => result,
        Err(outcome) => return outcome,
    };
    let slot_label = if cast_outcome.slots_left == 1 {
        "slot"
    } else {
        "slots"
    };
    NarrativeMagicOutcome {
        applied: true,
        summary: format!(
            "Cast {} (level {}); rolled {roll_total} ({expression}), seat {eff_seat} HP \
             {}->{}/{} (+{restored} restored, {} {slot_label} left).",
            cast_outcome.name,
            cast_outcome.level,
            before.current_hp,
            after.current_hp,
            after.max_hp,
            cast_outcome.slots_left
        ),
        caster_seat: Some(caster_seat),
        target_seat: Some(eff_seat),
        hp_before: Some(saturating_u16(before.current_hp)),
        hp_after: Some(saturating_u16(after.current_hp)),
        max_hp: Some(saturating_u16(after.max_hp)),
        slot_spent: cast_outcome.slot_spent,
        healed_amount: Some(saturating_u16(restored)),
        roll_total: Some(roll_total),
        refused_reason: None,
    }
}

async fn execute_lay_on_hands(
    app: &AppState,
    caster_seat: u64,
    target_seat: u64,
    amount: u16,
) -> NarrativeMagicOutcome {
    if amount == 0 {
        return refused_outcome(
            Some(caster_seat),
            Some(target_seat),
            "zero_amount",
            "Lay on Hands requires spending at least 1 point.".to_owned(),
        );
    }
    let (caster_hero, caster_vitals) =
        match resolve_seat_and_vitals(app, caster_seat, Some(caster_seat), "unknown_hero").await {
            Ok(pair) => pair,
            Err(mut outcome) => {
                outcome.target_seat = Some(target_seat);
                return outcome;
            }
        };
    if caster_vitals.is_incapacitated() {
        return refused_outcome(
            Some(caster_seat),
            Some(target_seat),
            "incapacitated",
            "An incapacitated hero cannot use Lay on Hands.".to_owned(),
        );
    }
    let Some(pool) = caster_vitals
        .features
        .iter()
        .find(|entry| entry.feature == LAY_ON_HANDS)
    else {
        return refused_outcome(
            Some(caster_seat),
            Some(target_seat),
            "unknown_feature",
            "This hero does not have Lay on Hands.".to_owned(),
        );
    };
    if u16::from(pool.left) < amount {
        return refused_outcome(
            Some(caster_seat),
            Some(target_seat),
            "insufficient_lay_on_hands",
            format!(
                "Lay on Hands has only {}/{} points left; cannot spend {amount}.",
                pool.left, pool.maximum
            ),
        );
    }
    let (target_hero, target_before) =
        match resolve_seat_and_vitals(app, target_seat, Some(caster_seat), "unknown_target_hero")
            .await
        {
            Ok(pair) => pair,
            Err(outcome) => return outcome,
        };

    // Spend `amount` points through the single vitals owner (`HeroVitals::apply` deducts 1/call).
    let mut spent: u16 = 0;
    let mut pool_left = pool.left;
    for _ in 0..amount {
        let change = VitalsChange::UseFeature {
            feature: LAY_ON_HANDS.to_owned(),
        };
        match apply_vitals(app, caster_hero, change).await {
            Ok(updated) => {
                spent = spent.saturating_add(1);
                pool_left = updated
                    .features
                    .iter()
                    .find(|entry| entry.feature == LAY_ON_HANDS)
                    .map_or(0, |entry| entry.left);
            }
            Err(error) if spent == 0 => {
                return refused_outcome(
                    Some(caster_seat),
                    Some(target_seat),
                    error.key(),
                    format!("Could not spend Lay on Hands: {error}"),
                );
            }
            Err(_) => break,
        }
    }

    let heal = VitalsChange::Heal {
        amount: u32::from(spent),
    };
    let after = match apply_vitals(app, target_hero, heal).await {
        Ok(after) => after,
        Err(error) => {
            return refused_outcome(
                Some(caster_seat),
                Some(target_seat),
                error.key(),
                format!("Could not apply Lay on Hands healing: {error}"),
            );
        }
    };
    let restored = after.current_hp.saturating_sub(target_before.current_hp);
    NarrativeMagicOutcome {
        applied: true,
        summary: format!(
            "Lay on Hands spent {spent} points ({pool_left}/{} left); seat {target_seat} HP \
             {}->{}/{} (+{restored} restored).",
            pool.maximum, target_before.current_hp, after.current_hp, after.max_hp
        ),
        caster_seat: Some(caster_seat),
        target_seat: Some(target_seat),
        hp_before: Some(saturating_u16(target_before.current_hp)),
        hp_after: Some(saturating_u16(after.current_hp)),
        max_hp: Some(saturating_u16(after.max_hp)),
        slot_spent: None,
        healed_amount: Some(saturating_u16(restored)),
        roll_total: None,
        refused_reason: None,
    }
}

async fn execute_second_wind(app: &AppState, seat: u64) -> NarrativeMagicOutcome {
    let (hero_id, before) =
        match resolve_seat_and_vitals(app, seat, Some(seat), "unknown_hero").await {
            Ok(pair) => pair,
            Err(outcome) => return outcome,
        };
    let Some(sheet) = load_hero_sheet(app, hero_id).await else {
        return refused_outcome(
            Some(seat),
            Some(seat),
            "unknown_hero",
            format!("Hero {hero_id} has no derived sheet."),
        );
    };
    if before.is_incapacitated() {
        return refused_outcome(
            Some(seat),
            Some(seat),
            "incapacitated",
            "An incapacitated hero cannot use Second Wind.".to_owned(),
        );
    }
    let use_change = VitalsChange::UseFeature {
        feature: SECOND_WIND.to_owned(),
    };
    let spent = match apply_vitals(app, hero_id, use_change).await {
        Ok(updated) => updated,
        Err(error) => {
            return refused_outcome(
                Some(seat),
                Some(seat),
                error.key(),
                format!("Cannot use Second Wind: {error}"),
            );
        }
    };
    let uses_left = spent
        .features
        .iter()
        .find(|entry| entry.feature == SECOND_WIND)
        .map_or(0, |entry| entry.left);
    // SRD 5.2.1 p. 47: Second Wind restores 1d10 + Fighter level Hit Points.
    let expression = DiceExpression {
        count: 1,
        die: DieSize::D10,
        modifier: i16::from(sheet.level),
    };
    let (after, roll_total, restored) = match roll_and_heal(
        app,
        HealingRollArgs {
            caster_seat: seat,
            target_seat: Some(seat),
            target_hero: hero_id,
            title: "Second Wind (Healing)",
            expression,
            modifier_label: ModifierLabel::ClassLevel,
        },
        &before,
    )
    .await
    {
        Ok(result) => result,
        Err(outcome) => return outcome,
    };
    NarrativeMagicOutcome {
        applied: true,
        summary: format!(
            "Second Wind rolled {roll_total} ({expression}); seat {seat} HP {}->{}/{} \
             (+{restored} restored, {uses_left} uses left).",
            before.current_hp, after.current_hp, after.max_hp
        ),
        caster_seat: Some(seat),
        target_seat: Some(seat),
        hp_before: Some(saturating_u16(before.current_hp)),
        hp_after: Some(saturating_u16(after.current_hp)),
        max_hp: Some(saturating_u16(after.max_hp)),
        slot_spent: None,
        healed_amount: Some(saturating_u16(restored)),
        roll_total: Some(roll_total),
        refused_reason: None,
    }
}

async fn execute_healing_potion(
    app: &AppState,
    actor_seat: u64,
    target_seat: u64,
) -> NarrativeMagicOutcome {
    let (actor_hero, actor_vitals) =
        match resolve_seat_and_vitals(app, actor_seat, Some(actor_seat), "unknown_hero").await {
            Ok(pair) => pair,
            Err(mut outcome) => {
                outcome.target_seat = Some(target_seat);
                return outcome;
            }
        };
    if actor_vitals.is_incapacitated() {
        return refused_outcome(
            Some(actor_seat),
            Some(target_seat),
            "incapacitated",
            "An incapacitated hero cannot administer a Potion of Healing.".to_owned(),
        );
    }
    let (target_hero, before) =
        match resolve_seat_and_vitals(app, target_seat, Some(actor_seat), "unknown_target_hero")
            .await
        {
            Ok(pair) => pair,
            Err(outcome) => return outcome,
        };
    if let Err(outcome) = consume_healing_potion(app, actor_hero, actor_seat, target_seat) {
        return outcome;
    }

    // SRD 5.2.1 Potion of Healing: restores 2d4 + 2 Hit Points.
    let expression = DiceExpression {
        count: 2,
        die: DieSize::D4,
        modifier: 2,
    };
    let (after, roll_total, restored) = match roll_and_heal(
        app,
        HealingRollArgs {
            caster_seat: actor_seat,
            target_seat: Some(target_seat),
            target_hero,
            title: "Potion of Healing",
            expression,
            modifier_label: ModifierLabel::Flat,
        },
        &before,
    )
    .await
    {
        Ok(result) => result,
        Err(outcome) => return outcome,
    };
    NarrativeMagicOutcome {
        applied: true,
        summary: format!(
            "Potion of Healing rolled {roll_total} ({expression}); seat {target_seat} HP \
             {}->{}/{} (+{restored} restored).",
            before.current_hp, after.current_hp, after.max_hp
        ),
        caster_seat: Some(actor_seat),
        target_seat: Some(target_seat),
        hp_before: Some(saturating_u16(before.current_hp)),
        hp_after: Some(saturating_u16(after.current_hp)),
        max_hp: Some(saturating_u16(after.max_hp)),
        slot_spent: None,
        healed_amount: Some(saturating_u16(restored)),
        roll_total: Some(roll_total),
        refused_reason: None,
    }
}

fn consume_healing_potion(
    app: &AppState,
    actor_hero: u64,
    actor_seat: u64,
    target_seat: u64,
) -> Result<(), NarrativeMagicOutcome> {
    let owner = sheet_id(actor_hero);
    let bag_entry = {
        let snapshot = app.world_book().snapshot();
        snapshot.inventories.get(&owner).map(|inventory| {
            inventory
                .items
                .iter()
                .find(|item| HEALING_POTION_IDS.contains(&item.id.as_str()) && item.count > 0)
                .map(|item| (item.id.clone(), item.usage))
        })
    };
    match bag_entry {
        Some(Some((item_id, usage))) => {
            let why = "drank Potion of Healing".to_owned();
            let change = match usage {
                ItemUse::Consumed => InventoryChange::Consume {
                    item: item_id,
                    count: 1,
                    why,
                },
                ItemUse::Kept => InventoryChange::Remove {
                    item: item_id,
                    count: 1,
                    why,
                },
            };
            change_own(app, &owner, change, (None, None)).map_err(|_| {
                refused_outcome(
                    Some(actor_seat),
                    Some(target_seat),
                    "no_healing_potion",
                    "Could not consume a Potion of Healing from the hero's pack.".to_owned(),
                )
            })?;
            Ok(())
        }
        Some(None) => Err(refused_outcome(
            Some(actor_seat),
            Some(target_seat),
            "no_healing_potion",
            "Hero has no Potion of Healing in their inventory.".to_owned(),
        )),
        None => Ok(()),
    }
}

async fn execute_apply_damage(
    app: &AppState,
    target_seat: u64,
    amount: u16,
    reason: &str,
) -> NarrativeMagicOutcome {
    if amount == 0 {
        return refused_outcome(
            None,
            Some(target_seat),
            "zero_amount",
            "Damage amount must be at least 1.".to_owned(),
        );
    }
    let (target_hero, before) =
        match resolve_seat_and_vitals(app, target_seat, None, "unknown_target_hero").await {
            Ok(pair) => pair,
            Err(outcome) => return outcome,
        };
    let change = VitalsChange::Damage {
        amount: u32::from(amount),
    };
    let after = match apply_vitals(app, target_hero, change).await {
        Ok(after) => after,
        Err(error) => {
            return refused_outcome(
                None,
                Some(target_seat),
                error.key(),
                format!("Could not apply damage: {error}"),
            );
        }
    };
    let cause = reason.trim();
    let suffix = if cause.is_empty() {
        String::new()
    } else {
        format!(" ({cause})")
    };
    NarrativeMagicOutcome {
        applied: true,
        summary: format!(
            "Seat {target_seat} took {amount} damage{suffix}; HP {}->{}/{}.",
            before.current_hp, after.current_hp, after.max_hp
        ),
        caster_seat: None,
        target_seat: Some(target_seat),
        hp_before: Some(saturating_u16(before.current_hp)),
        hp_after: Some(saturating_u16(after.current_hp)),
        max_hp: Some(saturating_u16(after.max_hp)),
        slot_spent: None,
        healed_amount: None,
        roll_total: None,
        refused_reason: None,
    }
}

async fn execute_rest(app: &AppState, seats: &[u64], long_rest: bool) -> NarrativeMagicOutcome {
    let mut seen = BTreeSet::new();
    let unique_seats: Vec<u64> = seats
        .iter()
        .copied()
        .filter(|seat| seen.insert(*seat))
        .collect();
    if unique_seats.is_empty() {
        return refused_outcome(
            None,
            None,
            "no_seats",
            "Rest action listed no seats.".to_owned(),
        );
    }

    let label = if long_rest { "Long Rest" } else { "Short Rest" };
    let mut notes = Vec::new();
    let mut first_error: Option<(&'static str, String)> = None;
    let mut single_vitals: Option<(u64, HeroVitals, HeroVitals)> = None;
    let mut applied_count: usize = 0;

    for &seat in &unique_seats {
        let Some(hero_id) = resolve_seat_hero(app, seat).await else {
            first_error.get_or_insert(("unknown_hero", format!("Seat {seat} has no built hero.")));
            notes.push(format!("seat {seat}: skipped (no hero)"));
            continue;
        };
        let before = match hero_vitals(app, hero_id).await {
            Ok(Some(vitals)) => vitals,
            Ok(None) => {
                first_error.get_or_insert((
                    "unknown_hero",
                    format!("Hero {hero_id} has no live vitals."),
                ));
                notes.push(format!("seat {seat}: skipped (no vitals)"));
                continue;
            }
            Err(error) => {
                first_error.get_or_insert((error.key(), error.to_string()));
                notes.push(format!("seat {seat}: refused ({})", error.key()));
                continue;
            }
        };
        let change = if long_rest {
            VitalsChange::LongRest
        } else {
            VitalsChange::ShortRest
        };
        match apply_vitals(app, hero_id, change).await {
            Ok(after) => {
                applied_count += 1;
                notes.push(format_rest_seat_note(seat, &before, &after));
                if unique_seats.len() == 1 {
                    single_vitals = Some((seat, before, after));
                }
            }
            Err(error) => {
                first_error.get_or_insert((error.key(), error.to_string()));
                notes.push(format!("seat {seat}: refused ({})", error.key()));
            }
        }
    }

    if applied_count == 0 {
        let (reason, detail) =
            first_error.unwrap_or(("rest_refused", format!("{label} could not be applied.")));
        return refused_outcome(None, unique_seats.first().copied(), reason, detail);
    }

    let (target_seat, hp_before, hp_after, max_hp) = match single_vitals {
        Some((seat, before, after)) => (
            Some(seat),
            Some(saturating_u16(before.current_hp)),
            Some(saturating_u16(after.current_hp)),
            Some(saturating_u16(after.max_hp)),
        ),
        None => (None, None, None, None),
    };
    NarrativeMagicOutcome {
        applied: true,
        summary: format!("{label} completed: {}.", notes.join("; ")),
        caster_seat: None,
        target_seat,
        hp_before,
        hp_after,
        max_hp,
        slot_spent: None,
        healed_amount: None,
        roll_total: None,
        refused_reason: None,
    }
}

fn format_rest_seat_note(seat: u64, before: &HeroVitals, after: &HeroVitals) -> String {
    let slots_left: u8 = after.spell_slots.iter().map(|slot| slot.left).sum();
    let slots_max: u8 = after.spell_slots.iter().map(|slot| slot.maximum).sum();
    if slots_max > 0 {
        format!(
            "seat {seat}: HP {}->{}/{}, slots {slots_left}/{slots_max}",
            before.current_hp, after.current_hp, after.max_hp
        )
    } else {
        format!(
            "seat {seat}: HP {}->{}/{}",
            before.current_hp, after.current_hp, after.max_hp
        )
    }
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

fn srd_healing_spell_roll(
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

fn plan_spell_healing(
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

async fn resolve_seat_and_vitals(
    app: &AppState,
    seat: u64,
    caster_seat: Option<u64>,
    missing_reason: &'static str,
) -> Result<(u64, HeroVitals), NarrativeMagicOutcome> {
    let Some(hero_id) = resolve_seat_hero(app, seat).await else {
        return Err(refused_outcome(
            caster_seat,
            Some(seat),
            missing_reason,
            format!("Seat {seat} has no built hero."),
        ));
    };
    let vitals =
        load_vitals_or_refuse(app, hero_id, caster_seat, Some(seat), missing_reason).await?;
    Ok((hero_id, vitals))
}

async fn load_vitals_or_refuse(
    app: &AppState,
    hero_id: u64,
    caster_seat: Option<u64>,
    target_seat: Option<u64>,
    missing_reason: &'static str,
) -> Result<HeroVitals, NarrativeMagicOutcome> {
    match hero_vitals(app, hero_id).await {
        Ok(Some(vitals)) => Ok(vitals),
        Ok(None) => Err(refused_outcome(
            caster_seat,
            target_seat,
            missing_reason,
            format!("Hero {hero_id} has no live vitals."),
        )),
        Err(error) => Err(refused_outcome(
            caster_seat,
            target_seat,
            error.key(),
            format!("Could not read hero vitals: {error}"),
        )),
    }
}

fn derive_sheet_from_table(table: &CreationTable, hero_id: u64) -> Option<HeroSheet> {
    let build = table.build_of(hero_id)?;
    HeroRules::sheet(build.hero.as_ref()?, &build.draft).ok()
}

async fn load_hero_sheet(app: &AppState, hero_id: u64) -> Option<HeroSheet> {
    let table = store::load(app).await.ok()??;
    derive_sheet_from_table(&table, hero_id)
}

async fn resolve_seat_hero(app: &AppState, seat: u64) -> Option<u64> {
    if let Ok(mut open) = app.seats().open().await
        && let Some(hero_id) = open.books().record_at(seat).and_then(|record| record.hero)
    {
        return Some(hero_id);
    }
    let table = store::load(app).await.ok()??;
    table
        .seat(SeatId::new(seat))
        .and_then(|creation| creation.hero.as_ref())
        .map(|hero| hero.hero)
}

async fn resolve_hero_seat(app: &AppState, hero_id: u64) -> Option<u64> {
    if let Ok(mut open) = app.seats().open().await
        && let Some(record) = open
            .books()
            .records()
            .iter()
            .find(|record| record.hero == Some(hero_id))
    {
        return Some(record.seat);
    }
    let table = store::load(app).await.ok()??;
    table.public_seats().into_iter().find_map(|public| {
        let creation = table.seat(public.seat)?;
        creation
            .hero
            .as_ref()
            .filter(|hero| hero.hero == hero_id)
            .map(|_| public.seat.get())
    })
}

fn refused_outcome(
    caster_seat: Option<u64>,
    target_seat: Option<u64>,
    reason: &str,
    summary: String,
) -> NarrativeMagicOutcome {
    NarrativeMagicOutcome {
        applied: false,
        summary,
        caster_seat,
        target_seat,
        hp_before: None,
        hp_after: None,
        max_hp: None,
        slot_spent: None,
        healed_amount: None,
        roll_total: None,
        refused_reason: Some(reason.to_owned()),
    }
}

fn saturating_u16(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn format_opt<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |inner| inner.to_string())
}

fn record_outcome_line(app: &AppState, kind: &str, outcome: &NarrativeMagicOutcome) {
    let caster = format_opt(outcome.caster_seat);
    let target = format_opt(outcome.target_seat);
    if outcome.applied {
        let slot = format_opt(outcome.slot_spent);
        let healed = format_opt(outcome.healed_amount);
        let roll = format_opt(outcome.roll_total);
        let hp = match (outcome.hp_before, outcome.hp_after, outcome.max_hp) {
            (Some(before), Some(after), Some(max)) => format!("{before}->{after}/{max}"),
            _ => "-".to_owned(),
        };
        app.record_line(format!(
            "NARRATIVE magic_applied kind={kind} caster_seat={caster} target_seat={target} \
             slot_spent={slot} healed={healed} roll_total={roll} hp={hp}"
        ));
    } else {
        let reason = outcome.refused_reason.as_deref().unwrap_or("refused");
        app.record_line(format!(
            "NARRATIVE magic_refused kind={kind} caster_seat={caster} target_seat={target} \
             reason={reason}"
        ));
    }
}

async fn refresh_live_vitals(app: &AppState) {
    if !app.refresh_party_heroes().await {
        app.announce_change();
    }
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
