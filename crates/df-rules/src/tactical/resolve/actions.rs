use crate::tactical::state::{HelpEffect, MAXIMUM_HELP_EFFECTS};
use crate::tactical::{Battle, Combatant, CreatureKind, RuleError, Weapon};

use super::draws::Draws;
use super::types::{Action, HelpSummary};

fn reset_short_rest_features(combatant: &mut Combatant) {
    combatant.action_surge_spent = false;
    combatant.additional_actions = 0;
    combatant.additional_dash = false;
    combatant.extra_attacks = 0;
    combatant.feature_movement_ft = 0;
}

pub(super) fn long_rest(
    battle: &mut Battle,
    actor: u32,
    elapsed_seconds: u32,
) -> Result<(), RuleError> {
    if elapsed_seconds < 28_800 || !battle.finished() {
        return Err(RuleError::RecoveryUnavailable);
    }
    let combatant = battle.actor_mut(actor)?;
    if combatant.health.dead || combatant.health.hit_points == 0 {
        return Err(RuleError::RecoveryUnavailable);
    }
    let progression = combatant
        .spec
        .fighter_level()
        .ok_or(RuleError::InvalidCombatant)?;
    combatant.health.hit_points = combatant.health.maximum;
    // SRD pp.84?86: species uses and Orc endurance recover only on a Long Rest.
    combatant.species_uses_spent = 0;
    combatant.spec.relentless_endurance_available = combatant
        .spec
        .species
        .is_some_and(|species| species.combat_traits().relentless_endurance);
    combatant.spec.second_wind_uses = progression.second_wind_maximum();
    reset_short_rest_features(combatant);
    Ok(())
}

pub(super) fn short_rest(
    battle: &mut Battle,
    actor: u32,
    elapsed_seconds: u32,
) -> Result<(), RuleError> {
    if elapsed_seconds < 3600 {
        return Err(RuleError::RecoveryUnavailable);
    }
    let combatant = battle.actor_mut(actor)?;
    if combatant.health.dead || combatant.health.hit_points == 0 {
        return Err(RuleError::RecoveryUnavailable);
    }
    if combatant.spec.kind == CreatureKind::Hero {
        combatant.spec.second_wind_uses = combatant.spec.second_wind_uses.saturating_add(1).min(
            combatant
                .spec
                .fighter_level()
                .ok_or(RuleError::InvalidCombatant)?
                .second_wind_maximum(),
        );
        reset_short_rest_features(combatant);
    }
    Ok(())
}

pub(super) fn recover_ammunition(
    battle: &mut Battle,
    actor: u32,
    elapsed_seconds: u32,
) -> Result<(), RuleError> {
    if !battle.finished() || elapsed_seconds < 60 {
        return Err(RuleError::RecoveryUnavailable);
    }
    let combatant = battle.actor_mut(actor)?;
    if combatant.health.incapacitated() {
        return Err(RuleError::Incapacitated);
    }
    if combatant.recovered {
        return Err(RuleError::RecoveryUnavailable);
    }
    combatant.spec.arrows += combatant.ammunition_used / 2;
    combatant.spec.bolts += combatant.bolts_used / 2;
    combatant.recovered = true;
    Ok(())
}

pub(super) fn action_surge(battle: &mut Battle, actor: u32) -> Result<(), RuleError> {
    let combatant = battle.actor_mut(actor)?;
    if !combatant.action_surge_available() {
        return Err(RuleError::RecoveryUnavailable);
    }
    combatant.action_surge_spent = true;
    combatant.additional_actions = 1;
    Ok(())
}

pub(super) fn stand(battle: &mut Battle, actor: u32) -> Result<(), RuleError> {
    let combatant = battle.actor_mut(actor)?;
    let cost = combatant.speed_ft() / 2;
    if !combatant.health.prone || combatant.speed_ft() == 0 {
        return Err(RuleError::InvalidPath);
    }
    if cost > combatant.movement_remaining_ft() {
        return Err(RuleError::MovementSpent);
    }
    combatant.budget.movement_spent_ft += cost;
    combatant.health.prone = false;
    Ok(())
}

pub(super) fn drop_prone(battle: &mut Battle, actor: u32) -> Result<(), RuleError> {
    let combatant = battle.actor_mut(actor)?;
    if combatant.speed_ft() == 0 {
        return Err(RuleError::MovementSpent);
    }
    combatant.health.prone = true;
    Ok(())
}

pub(super) fn standard_combat_action(
    battle: &mut Battle,
    actor: u32,
    action: &Action,
) -> Result<(), RuleError> {
    let combatant = battle.actor_mut(actor)?;
    if *action == Action::DoffShield && !combatant.shield_equipped {
        return Err(RuleError::InvalidHands);
    }
    combatant.spend_action()?;
    match action {
        Action::Dash => {
            if combatant.budget.dash {
                combatant.additional_dash = true;
            }
            combatant.budget.dash = true;
        }
        Action::Disengage => combatant.budget.disengaged = true,
        Action::Dodge => combatant.budget.dodging = true,
        Action::DoffShield => {
            combatant.shield_equipped = false;
            combatant.spec.armor_class -= 2;
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn nimble_disengage(battle: &mut Battle, actor: u32) -> Result<(), RuleError> {
    let combatant = battle.actor_mut(actor)?;
    if combatant.spec.kind != CreatureKind::Goblin {
        return Err(RuleError::InvalidCombatant);
    }
    if combatant.budget.bonus_action_used {
        return Err(RuleError::BonusActionSpent);
    }
    combatant.budget.bonus_action_used = true;
    combatant.budget.disengaged = true;
    Ok(())
}

pub(super) fn second_wind(
    battle: &mut Battle,
    actor: u32,
    draws: &mut Draws<'_>,
) -> Result<(), RuleError> {
    let combatant = battle.actor_mut(actor)?;
    if combatant.spec.kind != CreatureKind::Hero || combatant.spec.second_wind_uses == 0 {
        return Err(RuleError::InvalidCombatant);
    }
    if combatant.budget.bonus_action_used {
        return Err(RuleError::BonusActionSpent);
    }
    let die = draws.take(10)?;
    let progression = combatant
        .spec
        .fighter_level()
        .ok_or(RuleError::InvalidBuild)?;
    let baseline = crate::local_journey::SecondWindRules::srd_521();
    let rules = crate::local_journey::SecondWindRules::new(
        progression.second_wind_maximum(),
        baseline.die_sides(),
        progression.level(),
        baseline.recharge_per_short_rest(),
    )
    .map_err(|_| RuleError::InvalidCombatant)?;
    let (hp, uses) = crate::local_journey::heal_second_wind(
        &rules,
        die,
        u32::from(combatant.health.hit_points),
        u32::from(combatant.health.maximum),
        u32::from(combatant.spec.second_wind_uses),
    )
    .map_err(|_| RuleError::InvalidCombatant)?;
    combatant.health.hit_points = hp as u16;
    combatant.spec.second_wind_uses = uses as u8;
    combatant.budget.bonus_action_used = true;
    if combatant
        .spec
        .fighter_level()
        .is_some_and(|progression| progression.level() >= 5)
    {
        combatant.feature_movement_ft = combatant.speed_ft() / 2;
    }
    Ok(())
}

pub(super) fn pick_up_weapon(
    battle: &mut Battle,
    actor: u32,
    weapon: &Weapon,
) -> Result<(), RuleError> {
    let combatant = battle.actor_mut(actor)?;
    let index = combatant
        .dropped
        .iter()
        .position(|(item, cell)| item == weapon && *cell == combatant.cell())
        .ok_or(RuleError::WeaponMissing)?;
    if combatant.budget.object_interaction_used {
        combatant.spend_action()?;
    }
    combatant.budget.object_interaction_used = true;
    if !combatant.held.contains(weapon)
        && (combatant.held.len() == 2 || (weapon.two_handed() && combatant.shield_equipped))
    {
        return Err(RuleError::InvalidHands);
    }
    combatant.dropped.remove(index);
    let quantity = combatant
        .weapon_counts
        .get_mut(weapon)
        .ok_or(RuleError::WeaponMissing)?;
    *quantity = quantity.checked_add(1).ok_or(RuleError::Capacity)?;
    if weapon.two_handed() {
        combatant.held.clear();
    }
    if !combatant.held.contains(weapon) {
        combatant.held.push(*weapon);
    }
    Ok(())
}

pub(super) fn help_attack(
    battle: &mut Battle,
    helper: u32,
    ally: u32,
    target: u32,
) -> Result<HelpSummary, RuleError> {
    let helper_actor = battle.actor(helper)?;
    let ally_actor = battle.actor(ally)?;
    let target_actor = battle.actor(target)?;
    if helper == ally
        || helper_actor.side() != ally_actor.side()
        || helper_actor.side() == target_actor.side()
        || ally_actor.health().incapacitated()
        || target_actor.health().incapacitated()
    {
        return Err(RuleError::InvalidTarget);
    }
    // SRD 5.2.1 p. 182: "The creature you aid has Advantage on the next attack roll it makes
    // against a creature within 5 feet of you."
    if helper_actor.distance_to(target_actor) > 5 {
        return Err(RuleError::OutOfRange);
    }
    if helper_actor.budget().action_used && helper_actor.additional_actions == 0 {
        return Err(RuleError::ActionSpent);
    }
    if battle.helped_attacks.len() >= MAXIMUM_HELP_EFFECTS {
        return Err(RuleError::Capacity);
    }
    let helper_turn_count = helper_actor.turn_count;
    battle.actor_mut(helper)?.spend_action()?;
    battle.helped_attacks.push(HelpEffect {
        helper,
        helper_turn_count,
        ally,
        target,
    });
    Ok(HelpSummary {
        helper,
        ally,
        target,
    })
}
