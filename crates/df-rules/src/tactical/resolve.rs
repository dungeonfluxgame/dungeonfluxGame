//! Pure SRD 5.2.1 tactical action resolution facade.
//!
//! Submodule layout under `resolve/`:
//! - `types`: public action, binding, and summary contracts.
//! - `draws`: bound dice record consumption and Halfling Luck d20 rerolls.
//! - `attacks`: attack admission (`fn admit_attack`), cover/advantage `roll_mode`, critical hits
//!   (`let critical`), attack rolls, and weapon mastery effects.
//! - `damage`: typed resistances/immunities/vulnerabilities (`Skeleton`, `Zombie`, species traits),
//!   damage application (`Zombie` Undead Fortitude, Orc Relentless Endurance), and Troll
//!   regeneration inhibition.
//! - `saves`: death saving throws (`fn death_save`), stable recovery, Dexterity save adjustments,
//!   and Medicine/Healer's Kit stabilization.
//! - `movement`: square-by-square movement, Opportunity Attack windows, and reaction resolution.
//! - `actions`: rest, recovery, Second Wind, Action Surge, Help, gear, and standard combat actions.
//! - `turns`: round progression, turn start/end lifecycle, Troll regeneration, and effect expiry.

mod actions;
mod attacks;
mod damage;
mod draws;
mod movement;
mod saves;
mod turns;
mod types;

#[cfg(test)]
mod tests;

use df_model::checkpoint::ActualDraw;

use super::{Battle, Cell, Cover, RuleError, species};
use attacks::AttackOptions;
use movement::OpportunityChoice;
use types::ResolutionParts;

pub use damage::DamageDefenses;
pub use types::{
    Action, AttackReason, AttackSpend, AttackSummary, AttackUse, D20Reroll, D20Test,
    DeathSaveResult, DeathSaveSummary, DrawBinding, HelpPurpose, HelpSummary, MoveSummary,
    RecoverySummary, Resolution, SpeciesAction, StabilizationOutcome, StabilizationSummary,
};

pub(in crate::tactical) use attacks::spend_attack;
pub(in crate::tactical) use damage::{apply_damage, defended_damage, mark_regeneration_inhibition};
pub(crate) use draws::{Draws, take_d20};
pub(in crate::tactical) use turns::{begin_turn, finish_turn};

/// Resolve a species action using the same draw binding, action economy and detached battle.
pub fn resolve_species(
    battle: &Battle,
    actor: u32,
    action: &SpeciesAction,
    binding: DrawBinding<'_>,
    records: &[ActualDraw],
) -> Result<Resolution, RuleError> {
    let mut next = battle.clone();
    let mut draws = Draws::new(binding, records)?;
    let mut parts = ResolutionParts::default();
    if let SpeciesAction::Reaction { use_trait } = action {
        species::react_damage(&mut next, actor, *use_trait, &mut draws)?;
        if let Some(pending) = &next.pending
            && (next.actor(pending.actor)?.health.incapacitated() || next.finished())
        {
            next.pending = None;
        }
        movement::resume_pending_move_if_ready(&mut next, &mut parts.moves)?;
    } else if let SpeciesAction::AncestryOpportunity { attack } = action {
        if next.species_reaction_offer().is_some() {
            return Err(RuleError::PendingReaction);
        }
        species::validate_boon(&next, actor)?;
        movement::react(
            &mut next,
            actor,
            OpportunityChoice {
                attack: Some(*attack),
                use_ancestry: true,
            },
            &mut draws,
            &mut parts,
        )?;
    } else {
        if next.pending.is_some() || next.species_reaction_offer().is_some() {
            return Err(RuleError::PendingReaction);
        }
        if next.finished() {
            return Err(RuleError::Finished);
        }
        if next.active_actor() != Some(actor) {
            return Err(RuleError::NotYourTurn);
        }
        if next.actor(actor)?.health.incapacitated() {
            return Err(RuleError::Incapacitated);
        }
        if next.needs_death_save {
            return Err(RuleError::NeedDeathSave);
        }
        match action {
            SpeciesAction::BreathWeapon {
                shape,
                direction,
                spend,
            } => {
                parts.saving_throws.extend(species::breath(
                    &mut next,
                    actor,
                    *shape,
                    *direction,
                    *spend,
                    &mut draws,
                    &mut parts.rerolls,
                )?);
            }
            SpeciesAction::AncestryAttack {
                target,
                weapon,
                spend,
            } => {
                species::validate_boon(&next, actor)?;
                parts.attacks.push(attacks::resolve_attack_action(
                    &mut next,
                    actor,
                    *target,
                    *weapon,
                    AttackOptions {
                        spend: *spend,
                        use_ancestry: true,
                    },
                    &mut draws,
                    &mut parts.rerolls,
                )?);
            }
            SpeciesAction::Reaction { .. } | SpeciesAction::AncestryOpportunity { .. } => {
                return Err(RuleError::InvalidReaction);
            }
        }
    }
    parts.finish(next, draws)
}

/// Resolve one currently legal input. Moves pause at optional Opportunity Attack windows,
/// before the provoking square is left. No RNG, I/O, timer or mutation of input occurs.
pub fn resolve(
    battle: &Battle,
    actor: u32,
    action: &Action,
    binding: DrawBinding<'_>,
    records: &[ActualDraw],
) -> Result<Resolution, RuleError> {
    let mut draws = Draws::new(binding, records)?;
    let mut next = battle.clone();
    let mut parts = ResolutionParts::default();
    if next.species_reaction_offer().is_some() {
        return Err(RuleError::PendingReaction);
    } else if let Action::Opportunity { attack } = action {
        movement::react(
            &mut next,
            actor,
            OpportunityChoice {
                attack: *attack,
                use_ancestry: false,
            },
            &mut draws,
            &mut parts,
        )?;
    } else {
        if next.pending.is_some() {
            return Err(RuleError::PendingReaction);
        }
        match action {
            Action::LongRest { elapsed_seconds } => {
                actions::long_rest(&mut next, actor, *elapsed_seconds)?;
            }
            Action::ShortRest { elapsed_seconds } => {
                actions::short_rest(&mut next, actor, *elapsed_seconds)?;
            }
            Action::RecoverAmmunition { elapsed_seconds } => {
                actions::recover_ammunition(&mut next, actor, *elapsed_seconds)?;
            }
            Action::StableRecovery => {
                parts
                    .recoveries
                    .push(saves::stable_recovery(&mut next, actor, &mut draws)?);
            }
            Action::DeathSave => {
                if next.active_actor() != Some(actor) || !next.needs_death_save {
                    return Err(RuleError::NotYourTurn);
                }
                parts.death_saves.push(saves::death_save(
                    &mut next,
                    actor,
                    &mut draws,
                    &mut parts.rerolls,
                )?);
                next.needs_death_save = false;
            }
            _ => {
                if next.finished() && *action != Action::EndTurn {
                    return Err(RuleError::Finished);
                }
                if next.active_actor() != Some(actor) {
                    return Err(RuleError::NotYourTurn);
                }
                if next.needs_death_save {
                    return Err(RuleError::NeedDeathSave);
                }
                if next.actor(actor)?.health.incapacitated() && *action != Action::EndTurn {
                    return Err(RuleError::Incapacitated);
                }
                if !matches!(action, Action::Move(_)) {
                    next.actor_mut(actor)?.feature_movement_ft = 0;
                }
                match action {
                    Action::ActionSurge => actions::action_surge(&mut next, actor)?,
                    Action::Move(path) => {
                        parts
                            .moves
                            .extend(movement::start_move(&mut next, actor, path)?);
                    }
                    Action::Stand => actions::stand(&mut next, actor)?,
                    Action::DropProne => actions::drop_prone(&mut next, actor)?,
                    Action::Help { purpose } => match purpose {
                        HelpPurpose::Attack { ally, target } => {
                            parts
                                .helps
                                .push(actions::help_attack(&mut next, actor, *ally, *target)?);
                        }
                        HelpPurpose::Stabilize { target } => {
                            parts.stabilizations.push(saves::stabilize_with_medicine(
                                &mut next,
                                actor,
                                *target,
                                &mut draws,
                                &mut parts.rerolls,
                            )?);
                        }
                    },
                    Action::UtilizeHealersKit { target } => {
                        parts.stabilizations.push(saves::stabilize_with_healers_kit(
                            &mut next, actor, *target,
                        )?);
                    }
                    Action::Dash | Action::Disengage | Action::Dodge | Action::DoffShield => {
                        actions::standard_combat_action(&mut next, actor, action)?;
                    }
                    Action::NimbleDisengage => actions::nimble_disengage(&mut next, actor)?,
                    Action::Attack {
                        target,
                        weapon,
                        spend,
                    } => {
                        parts.attacks.push(attacks::resolve_attack_action(
                            &mut next,
                            actor,
                            *target,
                            *weapon,
                            AttackOptions {
                                spend: *spend,
                                use_ancestry: false,
                            },
                            &mut draws,
                            &mut parts.rerolls,
                        )?);
                    }
                    Action::SecondWind => actions::second_wind(&mut next, actor, &mut draws)?,
                    Action::EndTurn => turns::end_turn(&mut next, actor)?,
                    Action::PickUpWeapon(weapon) => {
                        actions::pick_up_weapon(&mut next, actor, weapon)?;
                    }
                    Action::Opportunity { .. }
                    | Action::DeathSave
                    | Action::ShortRest { .. }
                    | Action::LongRest { .. }
                    | Action::StableRecovery
                    | Action::RecoverAmmunition { .. } => return Err(RuleError::InvalidReaction),
                }
            }
        }
    }
    parts.finish(next, draws)
}

/// Read-only authoritative range/cover/weapon legality, before any budget or draw spends.
impl Battle {
    pub fn legal_targets(&self, actor: u32, weapon: AttackUse) -> Result<Vec<u32>, RuleError> {
        attacks::legal_targets(self, actor, weapon)
    }

    /// Check exact weapon/target legality at a proposed free map cell. This does not admit
    /// the path, turn or resource spend; callers separately validate the route and action.
    /// A detached position change reuses the same source attack owner, including cover,
    /// occupancy, hands, range and ammunition, without duplicating rules in tactical policy.
    pub fn attack_from(
        &self,
        actor: u32,
        origin: Cell,
        target: u32,
        weapon: AttackUse,
    ) -> Result<(), RuleError> {
        attacks::attack_from(self, actor, origin, target, weapon)
    }

    /// Range, cover and advantage reasons for an admitted attack, without spending or drawing.
    pub fn attack_reasons(
        &self,
        actor: u32,
        target: u32,
        usage: AttackUse,
    ) -> Result<(Vec<AttackReason>, Vec<AttackReason>), RuleError> {
        attacks::attack_reasons(self, actor, target, usage)
    }

    pub fn attack_cover(&self, actor: u32, target: u32) -> Result<Cover, RuleError> {
        attacks::attack_cover(self, actor, target)
    }

    /// Dodge saving throw advantage and cover bonus for future save handlers; Unconscious
    /// automatically fails Dexterity saves. This function does not invent an actual save.
    pub fn dexterity_save_adjustments(
        &self,
        actor: u32,
        origin: Cell,
    ) -> Result<(i16, bool, bool), RuleError> {
        saves::dexterity_save_adjustments(self, actor, origin)
    }
}
