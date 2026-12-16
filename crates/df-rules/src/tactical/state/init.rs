use std::collections::BTreeSet;

use crate::local_journey::SpeciesSize;
use crate::tactical::{
    BattleMap, D20Test, DrawBinding, Lighting, Resolution, RuleError, Weapon, resolve,
};

use super::{
    Battle, Budget, Combatant, CombatantSpec, CreatureKind, Health, MAXIMUM_COMBATANTS, Side, Size,
};

/// Begin from validated actor data and supplied Initiative faces. Identical monster groups
/// share one supplied face; ties retain caller order (party agreement / explicit GM choice).
pub(in crate::tactical) fn begin_faces(
    map: BattleMap,
    specs: Vec<CombatantSpec>,
    initiative: &[u32],
) -> Result<Battle, RuleError> {
    if specs.len() < 2 || specs.len() > MAXIMUM_COMBATANTS || specs.len() != initiative.len() {
        return Err(RuleError::Capacity);
    }
    let mut ids = BTreeSet::new();
    let mut cells = BTreeSet::new();
    for spec in &specs {
        if spec.id == 0 || !ids.insert(spec.id) {
            return Err(RuleError::DuplicateId);
        }
        if spec.kind == CreatureKind::Hero && matches!(spec.size, Size::Large | Size::Huge) {
            return Err(RuleError::UnsupportedSize);
        }
        if spec.hit_points == 0
            || spec.hit_points > 1000
            || !(1..=100).contains(&spec.armor_class)
            || spec.speed_ft > 120
            || !spec.speed_ft.is_multiple_of(5)
            || spec.abilities.iter().any(|value| !(1..=30).contains(value))
            || spec.weapons.is_empty()
            || spec.weapons.len() > 12
            || spec.masteries.len() > 4
            || (spec.shield && spec.armor_class < 3)
            || spec.second_wind_uses > 3
            || spec.healers_kit_uses > 10
            || spec.arrows > 1000
            || spec.bolts > 1000
            || spec
                .weapons
                .iter()
                .enumerate()
                .any(|(i, weapon)| spec.weapons[..i].contains(weapon))
            || spec.masteries.iter().enumerate().any(|(i, weapon)| {
                (spec.kind != CreatureKind::Hero && !spec.weapons.contains(weapon))
                    || weapon.mastery().is_none()
                    || spec.masteries[..i].contains(weapon)
            })
        {
            return Err(RuleError::InvalidCombatant);
        }
        validate_source_profile(spec)?;
        if spec
            .space_cells(spec.cell)
            .into_iter()
            .any(|cell| map.is_blocked(cell) || !cells.insert(cell))
        {
            return Err(RuleError::Spawn);
        }
    }
    if ![Side::Heroes, Side::Enemies]
        .iter()
        .all(|side| specs.iter().any(|spec| spec.side == *side))
    {
        return Err(RuleError::InvalidCombatant);
    }
    for (index, &die) in initiative.iter().enumerate() {
        if !(1..=20).contains(&die) {
            return Err(RuleError::InvalidDraw);
        }
        for (earlier, spec) in specs.iter().take(index).enumerate() {
            if spec.kind != CreatureKind::Hero
                && spec.kind == specs[index].kind
                && die != initiative[earlier]
            {
                return Err(RuleError::InvalidDraw);
            }
        }
    }
    // SRD 5.2.1 p. 13 leaves Initiative ties to the DM. The deterministic
    // input order breaks ties here (tactical.initiative-ties-input-order).
    let mut order: Vec<usize> = (0..specs.len()).collect();
    order.sort_by_key(|&i| {
        (
            std::cmp::Reverse(initiative[i] as i32 + specs[i].initiative_modifier()),
            i,
        )
    });
    let order = order.into_iter().map(|index| specs[index].id).collect();
    let initiatives = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| {
            (
                spec.id,
                initiative[index] as i32 + spec.initiative_modifier(),
            )
        })
        .collect();
    let actors = specs
        .into_iter()
        .map(|spec| Combatant {
            health: Health {
                hit_points: spec.hit_points,
                maximum: spec.hit_points,
                prone: false,
                unconscious: false,
                knocked_out: false,
                dead: false,
                stable: false,
                death_successes: 0,
                death_failures: 0,
            },
            budget: Budget {
                action_used: false,
                bonus_action_used: false,
                reaction_used: false,
                object_interaction_used: false,
                movement_spent_ft: 0,
                dash: false,
                disengaged: false,
                dodging: false,
            },
            held: if spec.weapons[0].natural() {
                vec![]
            } else {
                vec![spec.weapons[0]]
            },
            shield_equipped: spec.shield,
            weapon_counts: spec
                .weapons
                .iter()
                .map(|weapon| {
                    (
                        *weapon,
                        if spec.kind == CreatureKind::Ogre && *weapon == Weapon::Javelin {
                            3
                        } else if *weapon == Weapon::Javelin {
                            8
                        } else if spec.kind == CreatureKind::Kobold && *weapon == Weapon::Dagger {
                            3
                        } else {
                            1
                        },
                    )
                })
                .collect(),
            spec,
            turn_count: 0,
            slow: vec![],
            frost_chill: vec![],
            species_uses_spent: 0,
            regeneration_inhibited: false,
            sap: vec![],
            vex: vec![],
            light_first: None,
            light_used: false,
            savage_used: false,
            extra_attacks: 0,
            action_surge_spent: false,
            additional_actions: 0,
            feature_movement_ft: 0,
            additional_dash: false,
            ammunition_used: 0,
            bolts_used: 0,
            recovered: false,
            dropped: vec![],
        })
        .collect();
    let mut battle = Battle {
        map,
        actors,
        order,
        initiatives,
        active: 0,
        round: 1,
        pending: None,
        species_damage: vec![],
        helped_attacks: Vec::new(),
        needs_death_save: false,
    };
    if let Some(id) = battle.active_actor() {
        battle.actor_mut(id)?.turn_count = 1;
    }
    Ok(battle)
}

/// Begin with existing ActualDraw records. Every identical monster kind shares one d20
/// record; hero draws remain individual. Draws follow first occurrence of each group in
/// specs. Tie order is an explicit player agreement/GM choice supplied by specs order.
pub fn begin(
    map: BattleMap,
    specs: Vec<CombatantSpec>,
    binding: DrawBinding<'_>,
    records: &[df_model::checkpoint::ActualDraw],
) -> Result<Resolution, RuleError> {
    if specs.len() < 2 || specs.len() > MAXIMUM_COMBATANTS {
        return Err(RuleError::Capacity);
    }
    let mut draws = resolve::Draws::new(binding, records)?;
    let mut initiatives = Vec::with_capacity(specs.len());
    let mut rerolls = Vec::new();
    for (index, actor) in specs.iter().enumerate() {
        if actor.kind != CreatureKind::Hero
            && let Some(earlier) = specs
                .iter()
                .take(index)
                .position(|other| other.kind == actor.kind)
        {
            initiatives.push(initiatives[earlier]);
            continue;
        }
        let mut face = resolve::take_d20(
            actor,
            actor.id,
            D20Test::Initiative,
            &mut draws,
            &mut rerolls,
        )?;
        // SRD 5.2.1 p302: a Kobold in sunlight has Disadvantage on ability checks, and
        // Initiative is a Dexterity check. The group makes one roll, with Disadvantage.
        if matches!(actor.kind, CreatureKind::Kobold | CreatureKind::Wight)
            && map.lighting() == Lighting::Sunlight
        {
            face = face.min(resolve::take_d20(
                actor,
                actor.id,
                D20Test::Initiative,
                &mut draws,
                &mut rerolls,
            )?);
        }
        if actor
            .fighter_level()
            .is_some_and(|progression| progression.champion())
        {
            face = face.max(resolve::take_d20(
                actor,
                actor.id,
                D20Test::Initiative,
                &mut draws,
                &mut rerolls,
            )?);
        }
        initiatives.push(face);
    }
    let battle = begin_faces(map, specs, &initiatives)?;
    Ok(Resolution {
        battle,
        draws: draws.finish()?,
        attacks: vec![],
        moves: vec![],
        death_saves: vec![],
        recoveries: vec![],
        helps: vec![],
        stabilizations: vec![],
        rerolls,
        saving_throws: vec![],
    })
}

pub(in crate::tactical) fn validate_source_profile(spec: &CombatantSpec) -> Result<(), RuleError> {
    if spec.kind == CreatureKind::Hero {
        let species = spec.species.ok_or(RuleError::InvalidBuild)?;
        let species_traits = spec.species_options.combat_traits(species);
        let expected_size = match species_traits.size {
            SpeciesSize::Small => Size::Small,
            SpeciesSize::Medium => Size::Medium,
        };
        let progression = spec.fighter_level().ok_or(RuleError::InvalidBuild)?;
        let mut base_abilities = spec.abilities;
        let mut base_masteries = spec.masteries.clone();
        if progression.level() >= 4 {
            let ability = if spec.archery { 1 } else { 0 };
            base_abilities[ability] = base_abilities[ability]
                .checked_sub(2)
                .ok_or(RuleError::InvalidBuild)?;
            if base_masteries.pop()
                != Some(if spec.archery {
                    Weapon::Javelin
                } else {
                    Weapon::Spear
                })
            {
                return Err(RuleError::InvalidBuild);
            }
        }
        let expected_hit_points = spec.maximum_hit_points(progression.level(), species);
        let standard_melee = matches!(
            base_abilities,
            [17, 13, 15, 10, 12, 8] | [17, 14, 14, 8, 10, 12]
        ) && spec.armor_class == 17
            && !spec.archery
            && spec.weapons
                == [
                    Weapon::Greatsword,
                    Weapon::Flail,
                    Weapon::Javelin,
                    Weapon::Spear,
                    Weapon::Shortbow,
                ]
            && base_masteries == [Weapon::Greatsword, Weapon::Flail, Weapon::Javelin];
        let standard_archer = base_abilities == [13, 17, 15, 10, 12, 8]
            && spec.armor_class == if progression.level() >= 4 { 16 } else { 15 }
            && spec.archery
            && spec.weapons == [Weapon::Longbow, Weapon::Scimitar, Weapon::Shortsword]
            && base_masteries == spec.weapons;
        if spec.side != Side::Heroes
            || !spec.species_options.valid_for(species)
            || spec.size != expected_size
            || (!standard_melee && !standard_archer)
            || u32::from(spec.hit_points) != expected_hit_points
            || spec.speed_ft != species_traits.speed_ft
            || !spec.savage_attacker
            || spec.second_wind_uses != progression.second_wind_maximum()
            || spec.healers_kit_uses > 10
            || (spec.relentless_endurance_available && !species_traits.relentless_endurance)
            || spec.shield
            || spec.bolts != 0
            || spec.arrows != 20
        {
            return Err(RuleError::InvalidBuild);
        }
    } else {
        if spec.species_options != Default::default()
            || spec.species.is_some()
            || spec.healers_kit_uses != 0
            || spec.relentless_endurance_available
        {
            return Err(RuleError::InvalidBuild);
        }
        let source_id = match spec.kind {
            CreatureKind::Bandit => "bandit",
            CreatureKind::Cultist => "cultist",
            CreatureKind::Guard => "guard",
            CreatureKind::Goblin => "goblin-warrior",
            CreatureKind::Kobold => "kobold-warrior",
            CreatureKind::Skeleton => "skeleton",
            CreatureKind::Zombie => "zombie",
            CreatureKind::Wolf => "wolf",
            CreatureKind::GiantRat => "giant-rat",
            CreatureKind::GiantWeasel => "giant-weasel",
            CreatureKind::Mastiff => "mastiff",
            CreatureKind::Scout => "scout",
            CreatureKind::Commoner => "commoner",
            CreatureKind::Ogre => "ogre",
            CreatureKind::Owlbear => "owlbear",
            CreatureKind::Wight => "wight",
            CreatureKind::HillGiant => "hill-giant",
            CreatureKind::Troll => "troll",
            CreatureKind::Hero => return Err(RuleError::InvalidBuild),
        };
        let mut expected = CombatantSpec::creature(spec.id, source_id, spec.cell, spec.arrows)?;
        expected.bolts = spec.bolts;
        if *spec != expected {
            return Err(RuleError::InvalidCombatant);
        }
    }
    Ok(())
}
