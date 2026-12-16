use crate::tactical::state::Effect;
use crate::tactical::{Battle, Budget, CreatureKind, RuleError};

pub(super) fn end_turn(battle: &mut Battle, id: u32) -> Result<(), RuleError> {
    finish_turn(battle, id)?;
    battle.active += 1;
    if battle.active == battle.order.len() {
        battle.active = 0;
        battle.round = battle.round.checked_add(1).ok_or(RuleError::Capacity)?;
    }
    let next = battle.active_actor().ok_or(RuleError::UnknownActor)?;
    begin_turn(battle, next)
}

pub(in crate::tactical) fn finish_turn(battle: &mut Battle, id: u32) -> Result<(), RuleError> {
    let actor = battle.actor_mut(id)?;
    actor.vex.retain(|(_, expiry)| actor.turn_count < *expiry);
    actor.extra_attacks = 0;
    actor.additional_actions = 0;
    actor.feature_movement_ft = 0;
    // Reset once-per-turn Savage Attacker for every actor, including reactions on others' turns.
    for actor in &mut battle.actors {
        actor.savage_used = false;
    }
    Ok(())
}

pub(in crate::tactical) fn begin_turn(battle: &mut Battle, next: u32) -> Result<(), RuleError> {
    let actor = battle.actor_mut(next)?;
    actor.turn_count = actor.turn_count.checked_add(1).ok_or(RuleError::Capacity)?;
    let turn = actor.turn_count;
    // SRD 5.2.1 p.333 Regeneration: Acid/Fire inhibits exactly the next turn's
    // regeneration. A Troll dies only when it starts at 0 HP and cannot regenerate.
    if actor.spec.kind == CreatureKind::Troll && !actor.health.dead {
        if actor.regeneration_inhibited {
            if actor.health.hit_points == 0 {
                actor.health.dead = true;
            }
        } else {
            actor.health.hit_points = actor
                .health
                .hit_points
                .saturating_add(15)
                .min(actor.health.maximum);
            actor.health.unconscious = false;
            actor.health.knocked_out = false;
        }
        actor.regeneration_inhibited = false;
    }
    actor.budget = Budget {
        action_used: false,
        bonus_action_used: false,
        reaction_used: false,
        object_interaction_used: false,
        movement_spent_ft: 0,
        dash: false,
        disengaged: false,
        dodging: false,
    };
    actor.light_first = None;
    actor.light_used = false;
    actor.extra_attacks = 0;
    actor.additional_actions = 0;
    actor.feature_movement_ft = 0;
    actor.additional_dash = false;
    battle
        .helped_attacks
        .retain(|effect| effect.helper != next || effect.helper_turn_count >= turn);
    for actor in &mut battle.actors {
        retain_active_effects(&mut actor.slow, next, turn);
        retain_active_effects(&mut actor.frost_chill, next, turn);
        retain_active_effects(&mut actor.sap, next, turn);
    }
    let actor = battle.actor(next)?;
    battle.needs_death_save =
        actor.health.hit_points == 0 && !actor.health.dead && !actor.health.stable;
    Ok(())
}

fn retain_active_effects(effects: &mut Vec<Effect>, origin: u32, turn: u32) {
    effects.retain(|effect| effect.origin != origin || effect.expires_turn > turn);
}
