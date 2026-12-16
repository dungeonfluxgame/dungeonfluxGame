use crate::tactical::state::PendingMove;
use crate::tactical::{Battle, Cell, Cover, RuleError, Weapon};

use super::attacks::{AttackOptions, admit_attack, attack, has_clear_melee_step};
use super::draws::Draws;
use super::types::{AttackSpend, AttackUse, MoveSummary, ResolutionParts};

pub(super) struct OpportunityChoice {
    pub(super) attack: Option<AttackUse>,
    pub(super) use_ancestry: bool,
}

pub(super) fn start_move(
    battle: &mut Battle,
    actor: u32,
    path: &[Cell],
) -> Result<Option<MoveSummary>, RuleError> {
    battle.validate_path(actor, path)?;
    battle.pending = Some(PendingMove {
        actor,
        path: path.to_vec(),
        next: 0,
        eligible: vec![],
    });
    let from = battle.actor(actor)?.cell();
    let mut steps = Vec::new();
    continue_move(battle, false, &mut steps)?;
    move_summary(battle, actor, from, steps)
}

pub(super) fn resume_pending_move_if_ready(
    battle: &mut Battle,
    moves: &mut Vec<MoveSummary>,
) -> Result<(), RuleError> {
    if battle.species_reaction_offer().is_none()
        && battle
            .pending
            .as_ref()
            .is_some_and(|pending| pending.eligible.is_empty())
    {
        let mover = battle
            .pending
            .as_ref()
            .ok_or(RuleError::NoPendingReaction)?
            .actor;
        let from = battle.actor(mover)?.cell();
        let mut steps = Vec::new();
        continue_move(battle, true, &mut steps)?;
        moves.extend(move_summary(battle, mover, from, steps)?);
    }
    Ok(())
}

pub(super) fn react(
    battle: &mut Battle,
    reactor: u32,
    choice: OpportunityChoice,
    draws: &mut Draws<'_>,
    parts: &mut ResolutionParts,
) -> Result<(), RuleError> {
    let OpportunityChoice {
        attack: usage,
        use_ancestry,
    } = choice;
    let pending = battle
        .pending
        .as_ref()
        .ok_or(RuleError::NoPendingReaction)?;
    if pending.eligible.first().copied() != Some(reactor) {
        return Err(RuleError::InvalidReaction);
    }
    let mover = pending.actor;
    if let Some(usage) = usage {
        if usage.ranged {
            return Err(RuleError::InvalidReaction);
        }
        if usage.weapon != Weapon::UnarmedStrike
            && !battle.actor(reactor)?.held.contains(&usage.weapon)
            && !usage.weapon.natural()
        {
            return Err(RuleError::InvalidWeapon);
        }
        admit_attack(battle, reactor, mover, usage)?;
        if battle.actor(reactor)?.budget.reaction_used {
            return Err(RuleError::ReactionSpent);
        }
        battle.actor_mut(reactor)?.budget.reaction_used = true;
        parts.attacks.push(attack(
            battle,
            reactor,
            mover,
            usage,
            AttackOptions {
                spend: AttackSpend::Action,
                use_ancestry,
            },
            draws,
            &mut parts.rerolls,
        )?);
    }
    if battle.actor(mover)?.health.incapacitated() || battle.finished() {
        battle.pending = None;
        return Ok(());
    }
    let pending = battle
        .pending
        .as_mut()
        .ok_or(RuleError::NoPendingReaction)?;
    pending.eligible.remove(0);
    resume_pending_move_if_ready(battle, &mut parts.moves)
}

fn continue_move(
    battle: &mut Battle,
    approved_step: bool,
    steps: &mut Vec<(Cell, u16)>,
) -> Result<(), RuleError> {
    let Some(mut movement) = battle.pending.take() else {
        return Ok(());
    };
    let mut skip_trigger = approved_step;
    while let Some(&to) = movement.path.get(movement.next) {
        let actor = battle.actor(movement.actor)?;
        if actor.health.incapacitated() || battle.finished() {
            return Ok(());
        }
        let cost = battle.step_cost(actor, actor.cell(), to)?;
        if !skip_trigger && !actor.budget.disengaged && actor.feature_movement_ft < cost {
            for &id in &battle.order {
                let other = battle.actor(id)?;
                if other.side() != actor.side()
                    && !other.health.incapacitated()
                    && !other.budget.reaction_used
                    && other.distance_to(actor) <= other.spec.melee_reach_ft(other.spec.weapons[0])
                    && actor.spec.distance_from(to, &other.spec, other.cell())
                        > other.spec.melee_reach_ft(other.spec.weapons[0])
                    && battle.attack_cover(other.id(), actor.id())? != Cover::Total
                    && (other.distance_to(actor) > 5 || has_clear_melee_step(battle, other, actor))
                    && battle.can_see_actor(other, actor)
                {
                    movement.eligible.push(id);
                }
            }
            if !movement.eligible.is_empty() {
                battle.pending = Some(movement);
                return Ok(());
            }
        }
        if cost > actor.movement_remaining_ft() {
            return Ok(());
        } // a legal Slow hit can shorten remaining movement
        let actor = battle.actor_mut(movement.actor)?;
        let free = cost.min(actor.feature_movement_ft);
        actor.feature_movement_ft -= free;
        actor.budget.movement_spent_ft += cost - free;
        actor.spec.cell = to;
        steps.push((to, cost));
        movement.next += 1;
        skip_trigger = false;
    }
    Ok(())
}

fn move_summary(
    battle: &Battle,
    actor: u32,
    from: Cell,
    steps: Vec<(Cell, u16)>,
) -> Result<Option<MoveSummary>, RuleError> {
    if steps.is_empty() {
        return Ok(None);
    }
    Ok(Some(MoveSummary {
        actor,
        from,
        cost_ft: steps.iter().map(|(_, cost)| *cost).sum(),
        path: steps.into_iter().map(|(cell, _)| cell).collect(),
        remaining_ft: battle.actor(actor)?.movement_remaining_ft(),
    }))
}
