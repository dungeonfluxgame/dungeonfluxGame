//! Narrative spellcasting and healing executors: spell casts, phone-cast healing rolls,
//! Lay on Hands, Second Wind, and Potions of Healing.

use df_rules::hero::{HeroVitals, SECOND_WIND, VitalsChange};
use df_rules::roll::{DiceExpression, DieSize, ModifierLabel};

use super::snapshot::{load_hero_sheet, plan_spell_healing, srd_healing_spell_roll};
use super::vitals_ops::{
    load_vitals_or_refuse, record_outcome_line, refresh_live_vitals, refused_outcome,
    resolve_hero_seat, resolve_seat_and_vitals, resolve_seat_hero, saturating_u16,
};
use super::{LAY_ON_HANDS, NarrativeMagicOutcome};
use crate::creation::cast::cast_spell_from;
use crate::creation::rules::sheet_id;
use crate::creation::vitals::apply_vitals;
use crate::persona::check::CheckRoutes;
use crate::state::AppState;
use crate::world::inventory::{InventoryChange, ItemUse, change_own};

const HEALING_POTION_IDS: [&str; 2] = ["healing-potion", "potion-of-healing"];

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

pub(super) async fn execute_cast_spell(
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

pub(super) async fn execute_lay_on_hands(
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

pub(super) async fn execute_second_wind(app: &AppState, seat: u64) -> NarrativeMagicOutcome {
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

pub(super) async fn execute_healing_potion(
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
