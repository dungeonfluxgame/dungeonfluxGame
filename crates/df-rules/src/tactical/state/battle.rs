use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::local_journey::{ChallengeRating, HeroSpecies};
use crate::tactical::{BattleMap, Cell, Cover, Lighting, RuleError, SpeciesReaction, Weapon};

use super::{Combatant, CreatureKind, HelpEffect, PendingMove, Side};

/// The reaction a battle waits on before it accepts an ordinary action
/// (`Battle::pending_reaction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingReaction {
    /// An opportunity or movement reactor from `reaction_offers`.
    Opportunity { reactor: u32 },
    /// A Giant Ancestry reaction that only `resolve_species` can clear.
    Species { hero: u32, kind: SpeciesReaction },
}

/// A detached pure battle; only resolve returns a successor. No durable authority is implied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battle {
    pub(crate) map: BattleMap,
    pub(crate) actors: Vec<Combatant>,
    pub(crate) order: Vec<u32>,
    pub(crate) initiatives: BTreeMap<u32, i32>,
    pub(crate) active: usize,
    pub(crate) round: u32,
    pub(crate) pending: Option<PendingMove>,
    pub(crate) species_damage: Vec<crate::tactical::species::SpeciesDamage>,
    pub(crate) helped_attacks: Vec<HelpEffect>,
    pub(crate) needs_death_save: bool,
}

/// XP one defeated creature is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatureExperience {
    pub combatant: u32,
    pub challenge_rating: ChallengeRating,
    pub experience_points: u32,
}

/// XP an encounter awards, per creature and in total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncounterExperience {
    pub creatures: Vec<CreatureExperience>,
    pub total_xp: u32,
}

impl Battle {
    /// Carry admitted canonical resources into a fresh encounter without restoring them.
    /// Source profiles retain maximum HP and starting equipment; this only spends resources.
    pub fn with_hero_resources(
        mut self,
        id: u32,
        hit_points: u16,
        arrows: u16,
        second_wind: u8,
    ) -> Result<Self, RuleError> {
        let actor = self.actor_mut(id)?;
        if actor.spec.kind != CreatureKind::Hero
            || hit_points == 0
            || hit_points > actor.health.maximum
            || arrows > actor.spec.arrows
            || second_wind > actor.spec.second_wind_uses
        {
            return Err(RuleError::InvalidCombatant);
        }
        actor.health.hit_points = hit_points;
        actor.spec.arrows = arrows;
        actor.spec.second_wind_uses = second_wind;
        Ok(self)
    }

    /// Carry a Fighter's once-per-rest Action Surge across encounters.
    pub fn with_hero_species_uses(mut self, id: u32, remaining: u8) -> Result<Self, RuleError> {
        let actor = self.actor_mut(id)?;
        if !matches!(
            actor.spec.species,
            Some(HeroSpecies::Dragonborn | HeroSpecies::Goliath)
        ) {
            return Err(RuleError::InvalidBuild);
        }
        let maximum = actor
            .spec
            .fighter_level()
            .ok_or(RuleError::InvalidBuild)?
            .proficiency_bonus();
        actor.species_uses_spent = maximum
            .checked_sub(remaining)
            .ok_or(RuleError::InvalidCombatant)?;
        Ok(self)
    }

    pub fn with_hero_action_surge(mut self, id: u32, available: bool) -> Result<Self, RuleError> {
        let actor = self.actor_mut(id)?;
        if actor
            .spec
            .fighter_level()
            .is_none_or(|progression| progression.level() < 2)
        {
            return Err(RuleError::InvalidBuild);
        }
        actor.action_surge_spent = !available;
        Ok(self)
    }

    /// Carry remaining Healer's Kit uses and Orc Relentless Endurance into a new encounter.
    pub fn with_hero_feature_resources(
        mut self,
        id: u32,
        healers_kit_uses: u8,
        relentless_endurance_available: bool,
    ) -> Result<Self, RuleError> {
        let actor = self.actor_mut(id)?;
        let can_use_relentless_endurance = actor
            .spec
            .species
            .is_some_and(|species| species.combat_traits().relentless_endurance);
        if actor.spec.kind != CreatureKind::Hero
            || healers_kit_uses > 10
            || (relentless_endurance_available && !can_use_relentless_endurance)
        {
            return Err(RuleError::InvalidCombatant);
        }
        actor.spec.healers_kit_uses = healers_kit_uses;
        actor.spec.relentless_endurance_available = relentless_endurance_available;
        Ok(self)
    }

    /// Carry the admitted canonical inventory into a fresh hero encounter.
    pub fn with_hero_weapons(
        mut self,
        id: u32,
        quantities: &[(Weapon, u16)],
    ) -> Result<Self, RuleError> {
        let actor = self.actor_mut(id)?;
        if actor.spec.kind != CreatureKind::Hero
            || quantities.len() != actor.weapon_counts.len()
            || quantities
                .iter()
                .map(|(weapon, _)| *weapon)
                .collect::<BTreeSet<_>>()
                .len()
                != quantities.len()
            || quantities.iter().any(|(weapon, count)| {
                actor
                    .weapon_counts
                    .get(weapon)
                    .is_none_or(|maximum| count > maximum)
            })
        {
            return Err(RuleError::InvalidCombatant);
        }
        actor.weapon_counts = quantities.iter().copied().collect();
        actor.held.retain(|weapon| {
            actor
                .weapon_counts
                .get(weapon)
                .is_some_and(|count| *count > 0)
        });
        Ok(self)
    }

    pub fn map(&self) -> &BattleMap {
        &self.map
    }

    pub fn combatants(&self) -> &[Combatant] {
        &self.actors
    }

    pub fn actor(&self, id: u32) -> Result<&Combatant, RuleError> {
        self.actors
            .iter()
            .find(|a| a.id() == id)
            .ok_or(RuleError::UnknownActor)
    }

    pub fn active_actor(&self) -> Option<u32> {
        self.order.get(self.active).copied()
    }

    /// SRD 5.2.1 p. 13: the GM rolls once for an entire group of identical creatures.
    pub fn initiative_policy(&self) -> &'static str {
        "identical-monster-groups"
    }

    pub(crate) fn overlaps(&self, actor: &Combatant, origin: Cell, other: &Combatant) -> bool {
        let actor_span = actor.spec.space_width_cells() - 1;
        let other_span = other.spec.space_width_cells() - 1;
        let other_origin = other.cell();
        origin.0 <= other_origin.0.saturating_add(other_span)
            && other_origin.0 <= origin.0.saturating_add(actor_span)
            && origin.1 <= other_origin.1.saturating_add(other_span)
            && other_origin.1 <= origin.1.saturating_add(actor_span)
    }

    pub fn initiative_order(&self) -> &[u32] {
        &self.order
    }

    /// Whether `actor_id` can perform the Alert feat's Initiative Swap (SRD 5.2.1 p. 83/87) with
    /// willing ally `ally_id`: immediately after rolling initiative (round 1, before turns
    /// advance), both combatants on the same side, distinct, and neither Incapacitated.
    pub fn can_swap_initiative(&self, actor_id: u32, ally_id: u32) -> bool {
        if actor_id == ally_id || self.round != 1 || self.active != 0 {
            return false;
        }
        let (Ok(actor), Ok(ally)) = (self.actor(actor_id), self.actor(ally_id)) else {
            return false;
        };
        actor.side() == ally.side()
            && !actor.health.incapacitated()
            && !ally.health.incapacitated()
    }

    /// Swaps the initiative order positions (and committed initiative totals, if recorded) of
    /// `actor_id` and willing ally `ally_id` under the Alert feat (SRD 5.2.1 p. 83/87).
    pub fn swap_initiative(&mut self, actor_id: u32, ally_id: u32) -> Result<(), RuleError> {
        if !self.can_swap_initiative(actor_id, ally_id) {
            return Err(RuleError::InvalidTarget);
        }
        let pos_a = self
            .order
            .iter()
            .position(|&id| id == actor_id)
            .ok_or(RuleError::UnknownActor)?;
        let pos_b = self
            .order
            .iter()
            .position(|&id| id == ally_id)
            .ok_or(RuleError::UnknownActor)?;
        self.order.swap(pos_a, pos_b);
        if let (Some(init_a), Some(init_b)) = (
            self.initiatives.get(&actor_id).copied(),
            self.initiatives.get(&ally_id).copied(),
        ) {
            self.initiatives.insert(actor_id, init_b);
            self.initiatives.insert(ally_id, init_a);
        }
        Ok(())
    }

    /// The kept Initiative d20 face and the modifier added to it, whose sum ordered the turns
    /// (SRD 5.2.1 p. 13); none when this snapshot revision carries no committed totals.
    pub fn initiative_roll(&self, id: u32) -> Result<Option<(u32, i32)>, RuleError> {
        let modifier = self.actor(id)?.spec.initiative_modifier();
        self.initiatives
            .get(&id)
            .map(|total| {
                u32::try_from(total - modifier)
                    .map(|face| (face, modifier))
                    .map_err(|_| RuleError::InvalidDraw)
            })
            .transpose()
    }

    pub fn round(&self) -> u32 {
        self.round
    }

    /// Opportunity and movement reactors waiting in order. Giant Ancestry reactions are not listed
    /// here; read `pending_reaction` to decide whether the battle waits.
    pub fn reaction_offers(&self) -> &[u32] {
        self.pending.as_ref().map_or(&[], |p| p.eligible.as_slice())
    }

    /// What the battle waits on before it accepts an ordinary action. A species reaction (SRD 5.2.1
    /// pp. 85-86) comes first, then the first `reaction_offers` entry.
    pub fn pending_reaction(&self) -> Option<PendingReaction> {
        if let Some((hero, kind)) = self.species_reaction_offer() {
            return Some(PendingReaction::Species { hero, kind });
        }
        self.reaction_offers()
            .first()
            .map(|&reactor| PendingReaction::Opportunity { reactor })
    }

    pub fn needs_death_save(&self) -> bool {
        self.needs_death_save
    }

    /// The side still standing once every opponent is out of the fight.
    pub fn winner(&self) -> Option<Side> {
        let heroes = self
            .actors
            .iter()
            .any(|a| a.side() == Side::Heroes && !a.health.incapacitated());
        let enemies = self.actors.iter().any(|a| {
            a.side() == Side::Enemies
                && (!a.health.incapacitated()
                    || (a.spec.kind == CreatureKind::Troll
                        && !a.health.dead
                        && !a.health.knocked_out))
        });
        match (heroes, enemies) {
            (true, false) => Some(Side::Heroes),
            (false, true) => Some(Side::Enemies),
            _ => None,
        }
    }

    /// Award source-derived monster XP only after the heroes have won the encounter.
    /// SRD 5.2.1 p. 256: XP is awarded "for defeating the monster in combat or otherwise
    /// neutralizing it."
    pub fn experience_award(&self) -> Result<Option<EncounterExperience>, RuleError> {
        if self.winner() != Some(Side::Heroes) {
            return Ok(None);
        }
        let mut creatures = Vec::new();
        let mut total_xp = 0_u32;
        for actor in self
            .actors
            .iter()
            .filter(|actor| actor.side() == Side::Enemies && actor.health.incapacitated())
        {
            let id = actor
                .spec
                .kind
                .srd_id()
                .ok_or(RuleError::UnsupportedCreature)?;
            let creature = crate::SRD_521_CREATURES
                .iter()
                .find(|creature| creature.id == id)
                .ok_or(RuleError::UnsupportedCreature)?;
            let experience_points = creature
                .experience_points()
                .ok_or(RuleError::UnpricedExperience)?;
            total_xp = total_xp
                .checked_add(experience_points)
                .ok_or(RuleError::Capacity)?;
            creatures.push(CreatureExperience {
                combatant: actor.id(),
                challenge_rating: creature.challenge_rating,
                experience_points,
            });
        }
        Ok(Some(EncounterExperience {
            creatures,
            total_xp,
        }))
    }

    pub fn finished(&self) -> bool {
        ![Side::Heroes, Side::Enemies].iter().all(|side| {
            self.actors.iter().any(|a| {
                a.side() == *side
                    && (!a.health.incapacitated()
                        || (a.spec.kind == CreatureKind::Troll
                            && !a.health.dead
                            && !a.health.knocked_out))
            })
        })
    }

    pub(crate) fn actor_mut(&mut self, id: u32) -> Result<&mut Combatant, RuleError> {
        self.actors
            .iter_mut()
            .find(|a| a.id() == id)
            .ok_or(RuleError::UnknownActor)
    }

    pub(crate) fn can_see(&self, from: Cell, to: Cell) -> bool {
        self.map
            .cover_between(from, to, &[])
            .is_ok_and(|cover| cover != Cover::Total)
    }

    pub(crate) fn can_see_actor(&self, observer: &Combatant, target: &Combatant) -> bool {
        if self.map.lighting() == Lighting::Darkness
            && !observer
                .spec
                .darkvision_ft()
                .is_some_and(|range| target.distance_to(observer) <= u32::from(range))
        {
            return false;
        }
        observer.spec.space_cells_iter(observer.cell()).any(|from| {
            target
                .spec
                .space_cells_iter(target.cell())
                .any(|to| self.can_see(from, to))
        })
    }
}
