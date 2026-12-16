use crate::tactical::{Battle, Cell, CreatureKind, RuleError};

use super::attacks::cover_cells_excluding;
use super::draws::{Draws, take_d20};
use super::types::{
    D20Reroll, D20Test, DeathSaveResult, DeathSaveSummary, RecoverySummary, StabilizationOutcome,
    StabilizationSummary,
};

pub(super) fn dexterity_save_adjustments(
    battle: &Battle,
    actor: u32,
    origin: Cell,
) -> Result<(i16, bool, bool), RuleError> {
    let combatant = battle.actor(actor)?;
    let creatures = cover_cells_excluding(battle, combatant, None, None);
    let cover = battle.map.cover_between_for_size(
        origin,
        combatant.cell(),
        &creatures,
        combatant.spec.size,
    )?;
    Ok((
        cover.bonus(),
        combatant.budget.dodging && combatant.speed_ft() != 0 && !combatant.health.incapacitated(),
        combatant.health.unconscious,
    ))
}

pub(super) fn stable_recovery(
    battle: &mut Battle,
    actor: u32,
    draws: &mut Draws<'_>,
) -> Result<RecoverySummary, RuleError> {
    let combatant = battle.actor_mut(actor)?;
    if combatant.spec.kind != CreatureKind::Hero
        || combatant.health.hit_points != 0
        || combatant.health.dead
        || !combatant.health.stable
    {
        return Err(RuleError::RecoveryUnavailable);
    }
    let hours = draws.take(4)?;
    combatant.health.hit_points = 1;
    combatant.health.stable = false;
    combatant.health.unconscious = false;
    combatant.health.death_successes = 0;
    combatant.health.death_failures = 0;
    Ok(RecoverySummary { actor, hours })
}

pub(super) fn death_save(
    battle: &mut Battle,
    id: u32,
    draws: &mut Draws<'_>,
    rerolls: &mut Vec<D20Reroll>,
) -> Result<DeathSaveSummary, RuleError> {
    let spec = battle.actor(id)?.spec();
    let health = battle.actor(id)?.health();
    if health.hit_points != 0 || health.dead || health.stable || spec.kind != CreatureKind::Hero {
        return Err(RuleError::InvalidTarget);
    }
    let die = take_d20(spec, id, D20Test::DeathSave, draws, rerolls)?;
    let actor = battle.actor_mut(id)?;
    let mut result = if die == 20 {
        actor.health.hit_points = 1;
        actor.health.unconscious = false;
        actor.health.death_failures = 0;
        actor.health.death_successes = 0;
        DeathSaveResult::Revived
    } else if die < 10 {
        actor.health.death_failures = actor
            .health
            .death_failures
            .saturating_add(if die == 1 { 2 } else { 1 })
            .min(3);
        actor.health.dead = actor.health.death_failures >= 3;
        if actor.health.dead {
            DeathSaveResult::Died
        } else if die == 1 {
            DeathSaveResult::CriticalFailure
        } else {
            DeathSaveResult::Failure
        }
    } else {
        actor.health.death_successes += 1;
        DeathSaveResult::Success
    };
    let (successes, failures) = (actor.health.death_successes, actor.health.death_failures);
    if result == DeathSaveResult::Success && actor.health.death_successes == 3 {
        actor.health.stable = true;
        actor.health.death_successes = 0;
        actor.health.death_failures = 0;
        result = DeathSaveResult::Stabilised;
    }
    Ok(DeathSaveSummary {
        actor: id,
        die,
        successes,
        failures,
        result,
    })
}

fn validate_stabilization_target(
    battle: &Battle,
    helper: u32,
    target: u32,
) -> Result<(), RuleError> {
    let helper_actor = battle.actor(helper)?;
    let target_actor = battle.actor(target)?;
    if target_actor.health().hit_points != 0
        || target_actor.health().dead
        || target_actor.health().stable
        || !target_actor.health().unconscious
    {
        return Err(RuleError::InvalidTarget);
    }
    // The session's disclosed adjudication keeps stabilization actions within 5 feet.
    if helper_actor.distance_to(target_actor) > 5 {
        return Err(RuleError::OutOfRange);
    }
    if helper_actor.budget().action_used && helper_actor.additional_actions == 0 {
        return Err(RuleError::ActionSpent);
    }
    Ok(())
}

pub(super) fn stabilize_with_medicine(
    battle: &mut Battle,
    helper: u32,
    target: u32,
    draws: &mut Draws<'_>,
    rerolls: &mut Vec<D20Reroll>,
) -> Result<StabilizationSummary, RuleError> {
    // SRD 5.2.1 p. 18: "You can take the Help action to try to stabilize a creature
    // with 0 Hit Points, which requires a successful DC 10 Wisdom (Medicine) check."
    validate_stabilization_target(battle, helper, target)?;
    let helper_spec = battle.actor(helper)?.spec();
    let wisdom = helper_spec.abilities[4];
    let modifier = crate::local_journey::ability_modifier(wisdom) as i16;
    let die = take_d20(helper_spec, helper, D20Test::AbilityCheck, draws, rerolls)?;
    let total = die as i16 + modifier;
    let success = total >= 10;
    battle.actor_mut(helper)?.spend_action()?;
    if success {
        battle.actor_mut(target)?.health.stable = true;
    }
    Ok(StabilizationSummary {
        helper,
        target,
        outcome: StabilizationOutcome::Medicine {
            die,
            modifier,
            total,
            success,
        },
    })
}

pub(super) fn stabilize_with_healers_kit(
    battle: &mut Battle,
    helper: u32,
    target: u32,
) -> Result<StabilizationSummary, RuleError> {
    // SRD 5.2.1 p. 97: "As a Utilize action, you can expend one of its uses to
    // stabilize an Unconscious creature that has 0 Hit Points without needing to
    // make a Wisdom (Medicine) check."
    validate_stabilization_target(battle, helper, target)?;
    let uses_remaining = battle
        .actor(helper)?
        .spec
        .healers_kit_uses
        .checked_sub(1)
        .ok_or(RuleError::HealersKitMissing)?;
    battle.actor_mut(helper)?.spend_action()?;
    battle.actor_mut(helper)?.spec.healers_kit_uses = uses_remaining;
    battle.actor_mut(target)?.health.stable = true;
    Ok(StabilizationSummary {
        helper,
        target,
        outcome: StabilizationOutcome::HealersKit { uses_remaining },
    })
}
