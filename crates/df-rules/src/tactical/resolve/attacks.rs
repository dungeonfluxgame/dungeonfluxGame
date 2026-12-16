use crate::tactical::map::target_height_dm;
use crate::tactical::species;
use crate::tactical::state::Effect;
use crate::tactical::{
    Battle, Cell, Combatant, Cover, CreatureKind, DamageType, Lighting, Mastery, RuleError, Size,
    Weapon,
};

use super::damage::{apply_typed_defenses, mark_regeneration_inhibition, source_damage_defenses};
use super::draws::{Draws, take_d20};
use super::types::{AttackReason, AttackSpend, AttackSummary, AttackUse, D20Reroll, D20Test};

pub(super) struct AttackOptions {
    pub(super) spend: AttackSpend,
    pub(super) use_ancestry: bool,
}

pub(super) fn legal_targets(
    battle: &Battle,
    actor: u32,
    weapon: AttackUse,
) -> Result<Vec<u32>, RuleError> {
    battle.actor(actor)?;
    Ok(battle
        .actors
        .iter()
        .filter(|target| admit_attack(battle, actor, target.id(), weapon).is_ok())
        .map(|target| target.id())
        .collect())
}

pub(super) fn attack_from(
    battle: &Battle,
    actor: u32,
    origin: Cell,
    target: u32,
    weapon: AttackUse,
) -> Result<(), RuleError> {
    let combatant = battle.actor(actor)?;
    if combatant
        .spec
        .space_cells_iter(origin)
        .any(|cell| !battle.map.contains(cell))
    {
        return Err(RuleError::OutOfBounds);
    }
    if combatant
        .spec
        .space_cells_iter(origin)
        .any(|cell| battle.map.is_blocked(cell))
    {
        return Err(RuleError::Blocked);
    }
    if battle.actors.iter().any(|other| {
        other.id() != actor && battle.overlaps(combatant, origin, other) && !other.health.dead
    }) {
        return Err(RuleError::Occupied);
    }
    let mut projected = battle.clone();
    projected.actor_mut(actor)?.spec.cell = origin;
    admit_attack(&projected, actor, target, weapon)
}

pub(super) fn attack_reasons(
    battle: &Battle,
    actor: u32,
    target: u32,
    usage: AttackUse,
) -> Result<(Vec<AttackReason>, Vec<AttackReason>), RuleError> {
    admit_attack(battle, actor, target, usage)?;
    let (advantage, disadvantage, _, _) = modifiers(battle, actor, target, usage)?;
    Ok((advantage, disadvantage))
}

pub(super) fn attack_cover(battle: &Battle, actor: u32, target: u32) -> Result<Cover, RuleError> {
    let attacker = battle.actor(actor)?;
    let target = battle.actor(target)?;
    let creatures = cover_cells_excluding(battle, target, Some(attacker.id()), Some(target.id()));
    let mut cover = Cover::Total;
    for from in attacker.spec.space_cells_iter(attacker.cell()) {
        for to in target.spec.space_cells_iter(target.cell()) {
            cover = cover.min(battle.map.cover_between_for_size(
                from,
                to,
                &creatures,
                target.spec.size,
            )?);
        }
    }
    Ok(cover)
}

pub(super) fn cover_cells_excluding(
    battle: &Battle,
    target: &Combatant,
    exclude_a: Option<u32>,
    exclude_b: Option<u32>,
) -> Vec<Cell> {
    let min_height_x2 = u32::from(target_height_dm(target.spec.size));
    battle
        .actors
        .iter()
        .filter(|creature| {
            // SRD 5.2.1 p. 15: a creature offers Half Cover only when it covers
            // at least half the target. A prone body lies below this grid's
            // representative Small and Medium target heights.
            Some(creature.id()) != exclude_a
                && Some(creature.id()) != exclude_b
                && !creature.health.dead
                && !creature.health.prone
                && u32::from(target_height_dm(creature.spec.size)) * 2 >= min_height_x2
        })
        .flat_map(|actor| actor.spec.space_cells_iter(actor.cell()))
        .collect()
}

pub(super) fn has_clear_melee_step(battle: &Battle, a: &Combatant, b: &Combatant) -> bool {
    a.spec.space_cells_iter(a.cell()).any(|from| {
        b.spec
            .space_cells_iter(b.cell())
            .any(|to| battle.map.step_clear(from, to))
    })
}

pub(super) fn admit_attack(
    battle: &Battle,
    id: u32,
    target: u32,
    usage: AttackUse,
) -> Result<(), RuleError> {
    let actor = battle.actor(id)?;
    let target = battle.actor(target)?;
    if actor.health.incapacitated() {
        return Err(RuleError::Incapacitated);
    }
    if actor.id() == target.id() || actor.side() == target.side() || target.health.dead {
        return Err(RuleError::InvalidTarget);
    }
    if usage.weapon != Weapon::UnarmedStrike && actor.weapon_count(usage.weapon) == 0 {
        return Err(RuleError::WeaponMissing);
    }
    // SRD 5.2.1 p. 290 lists "Shield, Shortbow" in Goblin Warrior Gear and
    // "Shortbow. Ranged Attack Roll: +4, range 80/320 ft." as an Action.
    let listed_creature_attack = actor.spec.kind != CreatureKind::Hero
        && usage.weapon.two_handed()
        && actor.spec.weapons.contains(&usage.weapon);
    if (usage.hands == 0 && !(usage.weapon == Weapon::UnarmedStrike || usage.weapon.natural()))
        || usage.hands > 2
        || (actor.shield_equipped && usage.hands > 1 && !listed_creature_attack)
        || (usage.weapon.two_handed() && usage.hands != 2)
        || (usage.hands == 2 && !usage.weapon.two_handed() && usage.weapon != Weapon::Spear)
    {
        return Err(RuleError::InvalidHands);
    }
    if usage.use_mastery && !actor.spec.masteries.contains(&usage.weapon) {
        return Err(RuleError::InvalidWeapon);
    }
    if usage.finesse_dexterity && !usage.weapon.finesse() {
        return Err(RuleError::InvalidWeapon);
    }
    if usage.knockout && usage.ranged {
        return Err(RuleError::InvalidTarget);
    }
    if usage.savage_attacker
        && (usage.weapon == Weapon::UnarmedStrike
            || !actor.spec.savage_attacker
            || actor.savage_used)
    {
        return Err(RuleError::InvalidExtraAttack);
    }
    if usage.ranged {
        let (_, long) = usage.weapon.range().ok_or(RuleError::InvalidWeapon)?;
        if actor.distance_to(target) > u32::from(long) {
            return Err(RuleError::OutOfRange);
        }
        if usage.weapon.ammunition()
            && (if usage.weapon == Weapon::LightCrossbow {
                actor.spec.bolts
            } else {
                actor.spec.arrows
            }) == 0
        {
            return Err(RuleError::AmmunitionMissing);
        }
    } else if usage.weapon.ranged_weapon() {
        return Err(RuleError::InvalidWeapon);
    } else if actor.distance_to(target) > actor.spec.melee_reach_ft(usage.weapon) {
        return Err(RuleError::OutOfRange);
    }
    let cover = battle.attack_cover(id, target.id())?;
    if !usage.ranged
        && actor.distance_to(target) <= 5
        && !has_clear_melee_step(battle, actor, target)
        && cover != Cover::Total
    {
        return Err(RuleError::Blocked);
    }
    if cover == Cover::Total {
        return Err(RuleError::TotalCover);
    }
    Ok(())
}

pub(in crate::tactical) fn spend_attack(
    battle: &mut Battle,
    id: u32,
    weapon: Weapon,
    spend: AttackSpend,
) -> Result<(), RuleError> {
    let actor = battle.actor_mut(id)?;
    match spend {
        AttackSpend::Action => {
            actor.spend_action()?;
            actor.extra_attacks += if actor.spec.kind == CreatureKind::Hero {
                u8::from(
                    actor
                        .spec
                        .fighter_level()
                        .is_some_and(|progression| progression.level() >= 5),
                )
            } else if actor.spec.weapons.contains(&weapon) {
                actor.spec.multiattack_count() - 1
            } else {
                0
            };
            if weapon.light() {
                actor.light_first = Some(weapon);
            }
        }
        AttackSpend::Multiattack => {
            if actor.extra_attacks == 0
                || !(actor
                    .spec
                    .fighter_level()
                    .is_some_and(|progression| progression.level() >= 5)
                    || (actor.spec.multiattack_count() > 1 && actor.spec.weapons.contains(&weapon)))
            {
                return Err(RuleError::InvalidExtraAttack);
            }
            actor.extra_attacks -= 1;
        }
        AttackSpend::LightBonus | AttackSpend::Nick => {
            if actor.spec.kind != CreatureKind::Hero
                || actor.light_used
                || !weapon.light()
                || actor.light_first.is_none_or(|first| first == weapon)
            {
                return Err(RuleError::InvalidExtraAttack);
            }
            if spend == AttackSpend::Nick {
                if weapon.mastery() != Some(Mastery::Nick)
                    || !actor.spec.masteries.contains(&weapon)
                {
                    return Err(RuleError::InvalidExtraAttack);
                }
            } else {
                if actor.budget.bonus_action_used {
                    return Err(RuleError::BonusActionSpent);
                }
                actor.budget.bonus_action_used = true;
            }
            actor.light_used = true;
        }
    }
    Ok(())
}

/// Validate Nick mastery opt-in, attack legality, action spend, and resolve the attack.
pub(super) fn resolve_attack_action(
    battle: &mut Battle,
    actor: u32,
    target: u32,
    weapon: AttackUse,
    options: AttackOptions,
    draws: &mut Draws<'_>,
    rerolls: &mut Vec<D20Reroll>,
) -> Result<AttackSummary, RuleError> {
    if options.spend == AttackSpend::Nick && !weapon.use_mastery {
        return Err(RuleError::InvalidExtraAttack);
    }
    admit_attack(battle, actor, target, weapon)?;
    spend_attack(battle, actor, weapon.weapon, options.spend)?;
    attack(battle, actor, target, weapon, options, draws, rerolls)
}

/// Monster stat-block `(attack_bonus, damage_bonus)` pair (SRD 5.2.1).
const fn creature_attack_and_damage_bonus(kind: CreatureKind) -> (i16, i16) {
    match kind {
        CreatureKind::Goblin
        | CreatureKind::Kobold
        | CreatureKind::Wolf
        | CreatureKind::Scout
        | CreatureKind::Wight => (4, 2),
        CreatureKind::Skeleton | CreatureKind::GiantRat | CreatureKind::GiantWeasel => (5, 3),
        CreatureKind::Ogre => (6, 4),
        CreatureKind::Troll => (7, 4),
        CreatureKind::Owlbear => (7, 5),
        CreatureKind::HillGiant => (8, 5),
        _ => (3, 1),
    }
}

fn weapon_damage_dice(kind: CreatureKind, usage: AttackUse) -> (usize, u32) {
    let (mut count, mut sides) = usage
        .weapon
        .dice(kind == CreatureKind::Hero && usage.hands == 2 && !usage.ranged);
    if usage.weapon == Weapon::Bite
        && matches!(kind, CreatureKind::GiantRat | CreatureKind::GiantWeasel)
    {
        count = 1;
        sides = 4;
    }
    if (kind == CreatureKind::Owlbear && usage.weapon == Weapon::Rend)
        || (kind == CreatureKind::Ogre && usage.weapon == Weapon::Javelin)
    {
        count = 2;
        sides = if kind == CreatureKind::Owlbear { 8 } else { 6 };
    }
    (count, sides)
}

fn modifiers(
    battle: &Battle,
    id: u32,
    target: u32,
    usage: AttackUse,
) -> Result<(Vec<AttackReason>, Vec<AttackReason>, i16, i16), RuleError> {
    let actor = battle.actor(id)?;
    let target = battle.actor(target)?;
    let mut advantage = Vec::new();
    let mut disadvantage = Vec::new();
    // Vision and Light, SRD 5.2.1 p16: darkness and observer-specific
    // darkvision determine whether an attack is seen; the attack remains legal.
    if !battle.can_see_actor(actor, target) {
        disadvantage.push(AttackReason::UnseenTarget);
    }
    if !battle.can_see_actor(target, actor) {
        advantage.push(AttackReason::UnseenAttacker);
    }
    let ability = if (usage.ranged && usage.weapon.ranged_weapon()) || usage.finesse_dexterity {
        1
    } else {
        0
    };
    let damage_modifier =
        crate::local_journey::ability_modifier(actor.spec.abilities[ability]) as i16;
    let attack_modifier = if actor.spec.kind == CreatureKind::Hero {
        actor
            .spec
            .hero_attack_modifiers(usage.weapon, usage.ranged, usage.finesse_dexterity)?
            .0
    } else if usage.weapon == Weapon::UnarmedStrike {
        damage_modifier
            + 2
            + crate::roll::archery_bonus(actor.spec.archery, usage.weapon.ranged_weapon())
    } else {
        creature_attack_and_damage_bonus(actor.spec.kind).0
    };
    if actor.health.prone {
        disadvantage.push(AttackReason::ProneAttacker);
    }
    if target.health.prone {
        if actor.distance_to(target) <= 5 {
            advantage.push(AttackReason::ProneTarget);
        } else {
            disadvantage.push(AttackReason::ProneTarget);
        }
    }
    if target.health.unconscious {
        advantage.push(AttackReason::UnconsciousTarget);
    }
    if target.budget.dodging
        && target.speed_ft() != 0
        && !target.health.incapacitated()
        && battle.can_see_actor(target, actor)
    {
        disadvantage.push(AttackReason::Dodge);
    }
    if !actor.sap.is_empty() {
        disadvantage.push(AttackReason::Sap);
    }
    if usage.weapon.heavy()
        && actor.spec.abilities[if usage.weapon.ranged_weapon() { 1 } else { 0 }] < 13
    {
        disadvantage.push(AttackReason::Heavy);
    }
    if usage.ranged {
        if usage
            .weapon
            .range()
            .is_some_and(|(normal, _)| actor.distance_to(target) > u32::from(normal))
        {
            disadvantage.push(AttackReason::LongRange);
        }
        if battle.actors.iter().any(|other| {
            other.side() != actor.side()
                && !other.health.incapacitated()
                && other.distance_to(actor) <= 5
                && battle.can_see_actor(other, actor)
        }) {
            disadvantage.push(AttackReason::HostileNearby);
        }
    }
    if matches!(
        actor.spec.kind,
        CreatureKind::Wolf | CreatureKind::Kobold | CreatureKind::GiantRat
    ) && battle.actors.iter().any(|ally| {
        ally.id() != id
            && ally.side() == actor.side()
            && !ally.health.incapacitated()
            && ally.distance_to(target) <= 5
    }) {
        advantage.push(AttackReason::PackTactics);
    }
    if matches!(actor.spec.kind, CreatureKind::Kobold | CreatureKind::Wight)
        && battle.map.lighting() == Lighting::Sunlight
    {
        disadvantage.push(AttackReason::SunlightSensitivity);
    }
    if actor.vex.iter().any(|(marked, _)| *marked == target.id()) {
        advantage.push(AttackReason::Vex);
    }
    if battle
        .helped_attacks
        .iter()
        .any(|effect| effect.ally == id && effect.target == target.id())
    {
        advantage.push(AttackReason::Help);
    }
    Ok((advantage, disadvantage, attack_modifier, damage_modifier))
}

pub(super) fn attack(
    battle: &mut Battle,
    id: u32,
    target: u32,
    usage: AttackUse,
    options: AttackOptions,
    draws: &mut Draws<'_>,
    rerolls: &mut Vec<D20Reroll>,
) -> Result<AttackSummary, RuleError> {
    let AttackOptions {
        spend,
        use_ancestry,
    } = options;
    let (advantage, disadvantage, modifier, ability_modifier) =
        modifiers(battle, id, target, usage)?;
    let roll_mode = match (advantage.is_empty(), disadvantage.is_empty()) {
        (false, true) => 1,
        (true, false) => -1,
        _ => 0,
    };
    let actor_spec = battle.actor(id)?.spec();
    let mut faces = vec![take_d20(actor_spec, id, D20Test::Attack, draws, rerolls)?];
    let first = faces[0];
    let selected = if roll_mode == 0 {
        first
    } else {
        let second = take_d20(actor_spec, id, D20Test::Attack, draws, rerolls)?;
        faces.push(second);
        if roll_mode > 0 {
            first.max(second)
        } else {
            first.min(second)
        }
    };
    battle
        .helped_attacks
        .retain(|effect| !(effect.ally == id && effect.target == target));
    let cover = battle.attack_cover(id, target)?;
    let armor_class = battle.actor(target)?.spec.armor_class + cover.bonus() as u16;
    let critical_roll = selected
        >= if battle
            .actor(id)?
            .spec
            .fighter_level()
            .is_some_and(|progression| progression.champion())
        {
            19
        } else {
            20
        };
    let hit = selected != 1 && (critical_roll || selected as i16 + modifier >= armor_class as i16);
    let critical = hit
        && (critical_roll
            || (battle.actor(target)?.health.unconscious
                && battle.actor(id)?.distance_to(battle.actor(target)?) <= 5));
    let kind = battle.actor(id)?.spec.kind;
    let mastery = if usage.use_mastery && battle.actor(id)?.spec.masteries.contains(&usage.weapon) {
        usage.weapon.mastery()
    } else {
        None
    };
    let thrown_landing = if usage.ranged && usage.weapon.thrown() {
        Some(battle.actor(target)?.cell())
    } else {
        None
    };
    let graze = !hit && mastery == Some(Mastery::Graze);
    let multiplier = if critical { 2 } else { 1 };
    let (count, sides) = weapon_damage_dice(kind, usage);
    // Monster weapons use their stat block modifier, including finesse-like sickle attacks.
    let damage_modifier = if kind == CreatureKind::Hero || usage.weapon == Weapon::UnarmedStrike {
        ability_modifier
    } else {
        creature_attack_and_damage_bonus(kind).1
    };
    let damage_modifier = if matches!(spend, AttackSpend::LightBonus | AttackSpend::Nick) {
        damage_modifier.min(0)
    } else {
        damage_modifier
    };
    let mut damage = if graze {
        ability_modifier.max(0) as u16
    } else {
        0
    };
    let mut necrotic_damage = 0;
    let mut damage_faces = Vec::new();
    let mut damage_sides = Vec::new();
    if hit {
        let mut weapon_damage = u16::from(usage.weapon == Weapon::UnarmedStrike)
            + draws.roll_recorded(
                count * multiplier,
                sides,
                &mut damage_faces,
                &mut damage_sides,
            )?;
        if usage.savage_attacker {
            let second = draws.roll_recorded(
                count * multiplier,
                sides,
                &mut damage_faces,
                &mut damage_sides,
            )?;
            weapon_damage = weapon_damage.max(second);
        }
        damage = (weapon_damage as i16 + damage_modifier).max(0) as u16;
        if kind == CreatureKind::Goblin
            && roll_mode > 0
            && matches!(usage.weapon, Weapon::Scimitar | Weapon::Shortbow)
        {
            damage += draws.roll_recorded(multiplier, 4, &mut damage_faces, &mut damage_sides)?;
        }
        // SRD 5.2.1 pp. 16-17, 278: preserve the Ritual Sickle's Slashing
        // and Necrotic amounts separately through target defenses.
        if kind == CreatureKind::Cultist && usage.weapon == Weapon::Sickle {
            necrotic_damage = 1;
        }
        if kind == CreatureKind::Wight
            && matches!(usage.weapon, Weapon::NecroticSword | Weapon::NecroticBow)
        {
            necrotic_damage +=
                draws.roll_recorded(multiplier, 8, &mut damage_faces, &mut damage_sides)?;
        }
    }
    let (damage_before_defenses, necrotic_before_defenses) = (damage, necrotic_damage);
    [damage, necrotic_damage] = apply_typed_defenses(
        [
            (usage.weapon.damage_type(), damage),
            (DamageType::Necrotic, necrotic_damage),
        ],
        source_damage_defenses(battle.actor(target)?.spec()),
    );
    update_attacker_after_attack(battle, id, target, usage, hit, thrown_landing)?;
    let effect = Effect {
        origin: id,
        expires_turn: battle
            .actor(id)?
            .turn_count
            .checked_add(1)
            .ok_or(RuleError::Capacity)?,
    };
    if hit {
        apply_hit_effects(
            battle,
            id,
            target,
            usage,
            mastery,
            effect,
            damage + necrotic_damage,
        )?;
    }
    let (ancestry_damage, ancestry_damage_type) =
        if use_ancestry && hit && damage + necrotic_damage > 0 {
            species::attack_boon(battle, id, target, critical, draws)?
        } else {
            (0, None)
        };
    if let Some(damage_type) = ancestry_damage_type {
        mark_regeneration_inhibition(battle, target, damage_type, ancestry_damage)?;
    }
    species::queue_damage(
        battle,
        id,
        target,
        damage + necrotic_damage + ancestry_damage,
        critical,
        usage.knockout,
    )?;
    species::flush_damage(battle, draws)?;
    if critical
        && battle
            .actor(id)?
            .spec
            .fighter_level()
            .is_some_and(|progression| progression.champion())
    {
        let actor = battle.actor_mut(id)?;
        actor.feature_movement_ft = actor.speed_ft() / 2;
    }
    let target_actor = battle.actor(target)?;
    Ok(AttackSummary {
        actor: id,
        target,
        weapon: usage.weapon,
        ranged: usage.ranged,
        distance_ft: battle.actor(id)?.distance_to(target_actor),
        cover,
        armor_class,
        modifier,
        advantage,
        disadvantage,
        roll_mode,
        faces,
        selected,
        hit,
        critical,
        damage_faces,
        damage_sides,
        damage_modifier,
        damage_before_defenses,
        necrotic_before_defenses,
        damage,
        damage_type: usage.weapon.damage_type(),
        necrotic_damage,
        ancestry_damage,
        ancestry_damage_type,
        graze,
        knocked_out: target_actor.health.knocked_out,
        killed: target_actor.health.dead,
        mastery,
    })
}

fn update_attacker_after_attack(
    battle: &mut Battle,
    id: u32,
    target: u32,
    usage: AttackUse,
    hit: bool,
    thrown_landing: Option<Cell>,
) -> Result<(), RuleError> {
    let actor = battle.actor_mut(id)?;
    if !(usage.weapon == Weapon::UnarmedStrike || usage.weapon.natural()) && usage.hands == 2 {
        actor.held = vec![usage.weapon];
    } else if !(usage.weapon == Weapon::UnarmedStrike || usage.weapon.natural()) {
        actor.held.retain(|weapon| !weapon.two_handed());
        if !actor.held.contains(&usage.weapon) {
            actor.held.push(usage.weapon);
        }
        if actor.held.len() > 2 {
            actor.held.remove(0);
        }
    }
    actor.sap.clear();
    // Vex applies to the next attack against its marked creature, not the next arbitrary target.
    actor.vex.retain(|(marked, _)| *marked != target);
    if hit && usage.savage_attacker {
        actor.savage_used = true;
    }
    if usage.ranged && usage.weapon.ammunition() {
        if usage.weapon == Weapon::LightCrossbow {
            actor.spec.bolts -= 1;
            actor.bolts_used += 1;
        } else {
            actor.spec.arrows -= 1;
            actor.ammunition_used += 1;
        }
    } else if usage.ranged && usage.weapon.thrown() {
        let quantity = actor
            .weapon_counts
            .get_mut(&usage.weapon)
            .ok_or(RuleError::WeaponMissing)?;
        *quantity -= 1;
        actor.dropped.push((
            usage.weapon,
            thrown_landing.ok_or(RuleError::WeaponMissing)?,
        ));
        if *quantity == 0 {
            actor.held.retain(|held| *held != usage.weapon);
        }
    }
    Ok(())
}

fn apply_hit_effects(
    battle: &mut Battle,
    id: u32,
    target: u32,
    usage: AttackUse,
    mastery: Option<Mastery>,
    effect: Effect,
    dealt_damage: u16,
) -> Result<(), RuleError> {
    let kind = battle.actor(id)?.spec.kind;
    if dealt_damage > 0 {
        match mastery {
            Some(Mastery::Slow) => {
                // SRD 5.2.1 p. 90: Slow can "reduce its Speed by 10 feet until the start of your
                // next turn"; p. 91 lists Slow as the Javelin's mastery.
                let target = battle.actor_mut(target)?;
                if !target.slow.contains(&effect) {
                    target.slow.push(effect);
                }
            }
            Some(Mastery::Vex) => {
                let actor = battle.actor_mut(id)?;
                actor.vex.retain(|(marked, _)| *marked != target);
                actor.vex.push((target, effect.expires_turn));
            }
            _ => {}
        }
    }
    if mastery == Some(Mastery::Sap) {
        let target = battle.actor_mut(target)?;
        if !target.sap.contains(&effect) {
            target.sap.push(effect);
        }
    }
    if kind == CreatureKind::HillGiant
        && usage.weapon == Weapon::TreeClub
        && battle.actor(target)?.spec.size != Size::Huge
    {
        battle.actor_mut(target)?.health.prone = true;
    }
    if usage.weapon == Weapon::Bite
        && matches!(kind, CreatureKind::Wolf | CreatureKind::Mastiff)
        && matches!(battle.actor(target)?.spec.size, Size::Small | Size::Medium)
    {
        battle.actor_mut(target)?.health.prone = true;
    }
    Ok(())
}
