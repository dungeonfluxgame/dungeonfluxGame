use crate::tactical::{Battle, Combatant, CombatantSpec, CreatureKind, DamageType, RuleError};

use super::draws::Draws;

/// The damage types a creature resists, is immune to or is vulnerable to (SRD 5.2.1 p. 17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageDefenses<'a> {
    pub resistances: &'a [DamageType],
    pub immunities: &'a [DamageType],
    pub vulnerabilities: &'a [DamageType],
}

impl CombatantSpec {
    /// The source damage defenses attacks against this combatant apply.
    pub fn damage_defenses(&self) -> DamageDefenses<'static> {
        source_damage_defenses(self)
    }
}

pub(super) fn source_damage_defenses(spec: &CombatantSpec) -> DamageDefenses<'static> {
    // SRD Species pp.84?86: the validated ancestry selects resistance; Dwarf uses its trait flag.
    if let Some(resistance) = spec
        .species
        .and_then(|species| spec.species_options.resistance(species))
    {
        let resistances: &'static [DamageType] = match resistance {
            DamageType::Acid => &[DamageType::Acid],
            DamageType::Cold => &[DamageType::Cold],
            DamageType::Fire => &[DamageType::Fire],
            DamageType::Lightning => &[DamageType::Lightning],
            DamageType::Poison => &[DamageType::Poison],
            DamageType::Necrotic => &[DamageType::Necrotic],
            _ => &[],
        };
        return DamageDefenses {
            resistances,
            immunities: &[],
            vulnerabilities: &[],
        };
    }
    // SRD 5.2.1 pp. 325, 343: Skeletons are vulnerable to Bludgeoning;
    // Skeletons and Zombies are immune to Poison. No admitted target resists
    // or is immune to the Ritual Sickle's Slashing or Necrotic damage.
    match spec.kind {
        CreatureKind::Skeleton => DamageDefenses {
            resistances: &[],
            immunities: &[DamageType::Poison],
            vulnerabilities: &[DamageType::Bludgeoning],
        },
        CreatureKind::Wight => DamageDefenses {
            resistances: &[DamageType::Necrotic],
            immunities: &[DamageType::Poison],
            vulnerabilities: &[],
        },
        CreatureKind::Zombie => DamageDefenses {
            resistances: &[],
            immunities: &[DamageType::Poison],
            vulnerabilities: &[],
        },
        _ => DamageDefenses {
            resistances: &[],
            immunities: &[],
            vulnerabilities: &[],
        },
    }
}

/// SRD p.333: only actual Acid or Fire damage suppresses Troll regeneration.
pub(in crate::tactical) fn mark_regeneration_inhibition(
    battle: &mut Battle,
    target: u32,
    kind: DamageType,
    amount: u16,
) -> Result<(), RuleError> {
    let actor = battle.actor_mut(target)?;
    if actor.spec.kind == CreatureKind::Troll
        && amount > 0
        && matches!(kind, DamageType::Acid | DamageType::Fire)
    {
        actor.regeneration_inhibited = true;
    }
    Ok(())
}

pub(in crate::tactical) fn defended_damage(
    spec: &CombatantSpec,
    kind: DamageType,
    amount: u16,
) -> u16 {
    apply_typed_defenses([(kind, amount), (kind, 0)], source_damage_defenses(spec))[0]
}

pub(super) fn apply_typed_defenses(
    parts: [(DamageType, u16); 2],
    defenses: DamageDefenses<'_>,
) -> [u16; 2] {
    parts.map(|(kind, amount)| {
        if defenses.immunities.contains(&kind) {
            0
        } else {
            let amount = if defenses.vulnerabilities.contains(&kind) {
                amount * 2
            } else {
                amount
            };
            if defenses.resistances.contains(&kind) {
                amount / 2
            } else {
                amount
            }
        }
    })
}

pub(in crate::tactical) fn apply_damage(
    battle: &mut Battle,
    target: u32,
    damage: u16,
    critical: bool,
    knockout: bool,
    draws: &mut Draws<'_>,
) -> Result<(), RuleError> {
    if damage == 0 {
        return Ok(());
    }
    let actor = battle.actor_mut(target)?;
    let hp = actor.health.hit_points;
    if hp > 0 && damage < hp {
        actor.health.hit_points -= damage;
        return Ok(());
    }
    if hp > 0 && knockout {
        actor.health.hit_points = 1;
        actor.health.knocked_out = true;
        actor.health.unconscious = true;
        actor.health.prone = true;
        drop_held(actor)?;
        return Ok(());
    }
    // SRD 5.2.1 p. 86: "When you are reduced to 0 Hit Points but not killed outright, you can drop
    // to 1 Hit Point instead."
    if hp > 0
        && actor.spec.kind == CreatureKind::Hero
        && actor.spec.relentless_endurance_available
        && damage - hp < actor.health.maximum
    {
        actor.health.hit_points = 1;
        actor.spec.relentless_endurance_available = false;
        return Ok(());
    }
    if hp > 0 && actor.spec.kind == CreatureKind::Zombie && !critical {
        let die = draws.take(20)?;
        if die + 3 >= 5 + u32::from(damage) {
            actor.health.hit_points = 1;
            return Ok(());
        }
    }
    actor.health.hit_points = 0;
    actor.health.unconscious = true;
    actor.health.prone = true;
    drop_held(actor)?;
    if actor.spec.kind == CreatureKind::Troll {
        return Ok(());
    }
    if actor.spec.kind != CreatureKind::Hero
        || (hp > 0 && damage - hp >= actor.health.maximum)
        || (hp == 0 && damage >= actor.health.maximum)
    {
        actor.health.dead = true;
    } else if hp == 0 {
        actor.health.stable = false;
        actor.health.death_failures = actor
            .health
            .death_failures
            .saturating_add(if critical { 2 } else { 1 })
            .min(3);
        if actor.health.death_failures >= 3 {
            actor.health.dead = true;
        }
    }
    Ok(())
}

fn drop_held(actor: &mut Combatant) -> Result<(), RuleError> {
    for weapon in actor.held.drain(..) {
        let quantity = actor
            .weapon_counts
            .get_mut(&weapon)
            .ok_or(RuleError::WeaponMissing)?;
        *quantity = quantity.checked_sub(1).ok_or(RuleError::WeaponMissing)?;
        actor.dropped.push((weapon, actor.spec.cell));
    }
    Ok(())
}
