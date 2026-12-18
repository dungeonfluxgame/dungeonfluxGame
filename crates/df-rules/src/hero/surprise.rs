//! "Surprise me" and "random unless chosen": a full legal build from the player's picks.
//!
//! Owns `surprise_build` (a fresh build) and `fill_build` (the player's picks kept, the rest
//! filled). `surprise_build` keeps the player's species, class and background when they are
//! offered ones, places the standard array where the rules suggest for the class (SRD p. 21),
//! gives the background's +2 and +1 to its two highest abilities, takes the first equipment
//! choice of the class and the background, and picks every other choice from the options the
//! build offers, never one another pick already grants. Every offer is playable: a species, class
//! or background the SRD does not print is not offered, so never kept or rolled.
//! `fill_build` never fills a slot the player cleared. Never does: draw a die or read entropy
//! itself (the caller's `pick` chooses an index), or propose a pick `derive_hero` would refuse.
use std::collections::{BTreeMap, BTreeSet};

use super::catalog::{HeroBackground, HeroClass};
use super::choices::{
    ABILITY_INCREASE, ABILITY_METHOD, ALIGNMENT, BACKGROUND, BACKGROUND_EQUIPMENT, CLASS,
    CLASS_EQUIPMENT, CLASS_SKILLS, EXPERTISE, INCREASE_ONE, INCREASE_TWO, LANGUAGES, PREPARED,
    ROGUE_LANGUAGE, SKILLED, SPECIES, SPECIES_SKILL_GROUPS, STANDARD_ARRAY, TWO_AND_ONE, VERSATILE,
    VERSATILE_SPELL_LIST, build_groups, feat_of, hero_offers, option_id, skill_of,
};
use super::derive::derive_hero;
use crate::creation_build::BuildProblem;
use crate::local_journey::OriginFeat;
use crate::roll::Ability;

/// Chooses an index below the count it is given; an index out of range wraps.
pub type Pick<'a> = &'a mut dyn FnMut(usize) -> usize;

fn choose<'v, T>(options: &'v [T], pick: &mut dyn FnMut(usize) -> usize) -> Option<&'v T> {
    if options.is_empty() {
        return None;
    }
    options.get(pick(options.len()) % options.len())
}

/// Thematic, ability-synergistic SRD 5.2.1 background default for each class so new builds never
/// land on a mismatched background (such as Soldier / Savage Attacker for a Bard).
fn recommended_background(class: HeroClass) -> &'static str {
    match class {
        HeroClass::Barbarian | HeroClass::Fighter | HeroClass::Paladin => "soldier",
        HeroClass::Bard | HeroClass::Cleric | HeroClass::Sorcerer | HeroClass::Warlock => "acolyte",
        HeroClass::Druid | HeroClass::Wizard => "sage",
        HeroClass::Monk | HeroClass::Ranger | HeroClass::Rogue => "criminal",
    }
}

/// Thematic heroic/neutral SRD 5.2.1 alignment default for each class; never defaults a player to
/// an evil alignment automatically (players may still choose any of the nine SRD alignments).
fn recommended_alignment(class: HeroClass) -> &'static str {
    match class {
        HeroClass::Barbarian | HeroClass::Bard | HeroClass::Sorcerer => "chaotic-good",
        HeroClass::Cleric | HeroClass::Fighter | HeroClass::Paladin => "lawful-good",
        HeroClass::Druid | HeroClass::Ranger | HeroClass::Wizard => "neutral-good",
        HeroClass::Monk => "lawful-neutral",
        HeroClass::Rogue | HeroClass::Warlock => "chaotic-neutral",
    }
}

/// Thematic Human Versatile Origin feat default for each class: casters and skirmishers prefer
/// Alert (or Skilled if Alert is already granted by background), while martials prefer Savage
/// Attacker (or Alert if already granted).
fn recommended_versatile_feat(
    class: HeroClass,
    background_feat: Option<OriginFeat>,
) -> &'static str {
    match class {
        HeroClass::Barbarian | HeroClass::Fighter | HeroClass::Paladin => {
            if background_feat == Some(OriginFeat::SavageAttacker) {
                "alert"
            } else {
                "savage-attacker"
            }
        }
        HeroClass::Bard
        | HeroClass::Cleric
        | HeroClass::Druid
        | HeroClass::Monk
        | HeroClass::Ranger
        | HeroClass::Rogue
        | HeroClass::Sorcerer
        | HeroClass::Warlock
        | HeroClass::Wizard => {
            if background_feat == Some(OriginFeat::Alert) {
                "skilled"
            } else {
                "alert"
            }
        }
    }
}

fn class_of(built: &BTreeMap<String, String>) -> Option<HeroClass> {
    built
        .get(CLASS)
        .and_then(|id| super::choices::from_option_id(HeroClass::ALL, HeroClass::key, id))
}

/// A full build for the species and class of `picks` (chosen at random when missing or not
/// offered), keeping an offered background. Every other pick of `picks` is replaced.
pub fn surprise_build(
    picks: &BTreeMap<String, String>,
    pick: Pick<'_>,
) -> BTreeMap<String, String> {
    let offers = hero_offers();
    let ids = |offers: &[super::choices::HeroOffer]| -> Vec<String> {
        offers.iter().map(|offer| offer.id.clone()).collect()
    };
    let kept = |slot: &str, ids: Vec<String>, pick: &mut dyn FnMut(usize) -> usize| match picks
        .get(slot)
    {
        Some(id) if ids.contains(id) => Some(id.clone()),
        _ => choose(&ids, pick).cloned(),
    };
    let mut built = BTreeMap::new();
    if let Some(species) = kept(SPECIES, ids(&offers.species), pick) {
        built.insert(SPECIES.to_owned(), species);
    }
    if let Some(class) = kept(CLASS, ids(&offers.classes), pick) {
        built.insert(CLASS.to_owned(), class);
    }
    let bg_ids = ids(&offers.backgrounds);
    let background = match picks.get(BACKGROUND) {
        Some(id) if bg_ids.contains(id) => Some(id.clone()),
        _ => class_of(&built)
            .map(|class| recommended_background(class).to_owned())
            .filter(|id| bg_ids.contains(id))
            .or_else(|| choose(&bg_ids, pick).cloned()),
    };
    if let Some(background) = background {
        built.insert(BACKGROUND.to_owned(), background);
    }
    complete(&mut built, &BTreeSet::new(), pick);
    built
}

/// "Random unless chosen": the picks of `picks` the build still asks for and offers are kept, and
/// every other slot but those in `cleared` (the slots the player took back, left empty) is filled
/// as `surprise_build` fills it. A pick of the player's that the rules refuse beside the player's
/// other picks (a skill granted twice, scores over the point-buy budget) is never replaced: the
/// refusal comes back as the `BuildProblem` the rules named, with its typed `error`, and nothing
/// is filled. A pick the fill itself proposed that conflicts gives way and is filled again; a
/// build that still does not stand is proposed afresh (`surprise_build`), its cleared slots left
/// out.
pub fn fill_build(
    picks: &BTreeMap<String, String>,
    cleared: &BTreeSet<String>,
    pick: Pick<'_>,
) -> Result<BTreeMap<String, String>, BuildProblem> {
    let mut built = offered_picks(picks);
    built.retain(|slot, _| !cleared.contains(slot));
    let player: BTreeSet<String> = built.keys().cloned().collect();
    if let Err(problems) = derive_hero(CHECK_ID, CHECK_NAME, &built)
        && let Some(refused) = problems.into_iter().find(|problem| {
            problem.option_id.is_some()
                && problem
                    .group
                    .as_ref()
                    .is_some_and(|slot| built.contains_key(slot))
        })
    {
        return Err(refused);
    }
    let mut unsettled = None;
    for _ in 0..FILL_ATTEMPTS {
        complete(&mut built, cleared, pick);
        let problems = match derive_hero(CHECK_ID, CHECK_NAME, &built) {
            Ok(_) => return Ok(built),
            Err(problems) => problems,
        };
        let problems: Vec<BuildProblem> = problems
            .into_iter()
            .filter(|problem| !left_empty(problem, cleared))
            .collect();
        if problems.is_empty() {
            return Ok(built);
        }
        for problem in problems {
            let Some(slot) = problem.group.clone() else {
                continue;
            };
            match slot.as_str() {
                SPECIES | CLASS | BACKGROUND => {}
                ABILITY_METHOD => {
                    for ability in Ability::ALL {
                        if !player.contains(ability.key()) {
                            built.remove(ability.key());
                        }
                    }
                }
                // Only what the fill itself proposed gives way: a slot the player picked stays,
                // and the rest of its group is filled again.
                _ if player.contains(&slot) => {
                    for other in group_slots(&built, &slot) {
                        if !player.contains(&other) {
                            built.remove(&other);
                        }
                    }
                    unsettled = Some(problem);
                }
                _ => {
                    built.remove(&slot);
                }
            }
        }
        built = offered_picks(&built);
        built.retain(|slot, _| player.contains(slot) || !cleared.contains(slot));
    }
    // The player's own picks beyond the three that start a build are never rerolled.
    let only_the_start = player
        .iter()
        .all(|slot| matches!(slot.as_str(), SPECIES | CLASS | BACKGROUND));
    match unsettled {
        Some(problem) if !only_the_start => Err(problem),
        _ => {
            let mut fresh = surprise_build(picks, pick);
            fresh.retain(|slot, _| !cleared.contains(slot));
            Ok(fresh)
        }
    }
}

/// The slots of the group `slot` belongs to, under `built`.
fn group_slots(built: &BTreeMap<String, String>, slot: &str) -> Vec<String> {
    build_groups(built)
        .into_iter()
        .find(|group| group.slots.iter().any(|asked| asked == slot))
        .map(|group| group.slots)
        .unwrap_or_default()
}

/// The refusal of choosing `option` for `slot` of a build with `picks`, or none when the build asks
/// for the slot and offers the option. A choice the build does not ask for, or an option the slot
/// does not offer (an id the rules do not know), is refused as it came and never replaced by a
/// fill. Only a choice a player has just made is judged here: a pick an earlier pick made stale (a
/// changed background's) is the fill's to drop.
pub fn check_choice(
    picks: &BTreeMap<String, String>,
    slot: &str,
    option: &str,
) -> Result<(), BuildProblem> {
    let invalid = |sentence: String| BuildProblem {
        error: crate::local_journey::JourneyRuleError::InvalidChoice,
        group: Some(slot.to_owned()),
        option_id: Some(option.to_owned()),
        sentence,
    };
    let groups = build_groups(picks);
    let Some(group) = groups
        .iter()
        .find(|group| group.slots.iter().any(|asked| asked == slot))
    else {
        return Err(invalid(format!(
            "\"{slot}\" is not a choice this build asks for."
        )));
    };
    if group.options.iter().any(|offered| offered.id == option) {
        Ok(())
    } else {
        Err(invalid(format!(
            "\"{option}\" is not an option for {}.",
            group.label
        )))
    }
}

/// The refusal of taking back `slot` of a build with `picks`: the build must ask for the slot, as
/// it must for a pick (`check_choice`), so a cleared set never leaves the build's vocabulary.
pub fn check_slot(picks: &BTreeMap<String, String>, slot: &str) -> Result<(), BuildProblem> {
    if build_groups(picks)
        .iter()
        .any(|group| group.slots.iter().any(|asked| asked == slot))
    {
        return Ok(());
    }
    Err(BuildProblem {
        error: crate::local_journey::JourneyRuleError::InvalidChoice,
        group: Some(slot.to_owned()),
        option_id: None,
        sentence: format!("\"{slot}\" is not a choice this build asks for."),
    })
}

/// Whether `problem` is only a slot the player cleared standing empty.
fn left_empty(problem: &BuildProblem, cleared: &BTreeSet<String>) -> bool {
    problem.error == crate::local_journey::JourneyRuleError::MissingChoice
        && problem
            .group
            .as_ref()
            .is_some_and(|slot| cleared.contains(slot))
}

/// How many times `fill_build` lets a refused pick give way before proposing afresh: each round
/// frees every slot the rules named, so two rounds settle any build the offers allow.
const FILL_ATTEMPTS: usize = 4;
/// The id and name a build is checked under: the picks are judged, not the name.
const CHECK_ID: &str = "hero";
const CHECK_NAME: &str = "Hero";

/// The picks the build asks for, each with an option it offers, read group by group as the
/// owners above them settle.
fn offered_picks(picks: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut kept = BTreeMap::new();
    loop {
        let before = kept.len();
        for group in build_groups(&kept) {
            for slot in &group.slots {
                if let Some(value) = picks.get(slot)
                    && group.options.iter().any(|option| &option.id == value)
                {
                    kept.insert(slot.clone(), value.clone());
                }
            }
        }
        if kept.len() == before {
            return kept;
        }
    }
}

/// Fills every empty slot but the `cleared` ones: the method, the scores and the increases
/// first, then each group.
fn complete(
    built: &mut BTreeMap<String, String>,
    cleared: &BTreeSet<String>,
    pick: &mut dyn FnMut(usize) -> usize,
) {
    let class = class_of(built);
    if let Some(class) = class {
        if !cleared.contains(BACKGROUND) {
            built
                .entry(BACKGROUND.to_owned())
                .or_insert_with(|| recommended_background(class).to_owned());
        }
        if !cleared.contains(ALIGNMENT) {
            built
                .entry(ALIGNMENT.to_owned())
                .or_insert_with(|| recommended_alignment(class).to_owned());
        }
    }
    // A quick build takes the class's first kit, by the id its file gives it.
    let first_kit = class
        .and_then(|class| class.kits().first().map(|kit| kit.id))
        .unwrap_or("a");
    for (slot, default) in [
        (ABILITY_METHOD, STANDARD_ARRAY),
        (CLASS_EQUIPMENT, first_kit),
    ] {
        if !cleared.contains(slot) {
            built
                .entry(slot.to_owned())
                .or_insert_with(|| default.to_owned());
        }
    }
    fill_scores(built, cleared);
    fill_groups(built, cleared, pick);
}

/// When a score is missing, the class's suggested standard array (27 points, so it also stands
/// under point buy); when the background's increase is missing, +2 and +1 on its two highest
/// abilities (earlier abilities first on a tie); its equipment choice A.
fn fill_scores(built: &mut BTreeMap<String, String>, cleared: &BTreeSet<String>) {
    let mut proposed = built.clone();
    propose_scores(&mut proposed);
    for (slot, value) in proposed {
        if !built.contains_key(&slot) && !cleared.contains(&slot) {
            built.insert(slot, value);
        }
    }
}

/// `fill_scores` on a copy: every score, increase and kit choice it would set, without regard to
/// the slots the player cleared.
fn propose_scores(built: &mut BTreeMap<String, String>) {
    let class = built
        .get(CLASS)
        .and_then(|id| super::choices::from_option_id(HeroClass::ALL, HeroClass::key, id));
    let Some(class) = class else {
        return;
    };
    if Ability::ALL
        .iter()
        .any(|ability| !built.contains_key(ability.key()))
    {
        let scores = class.suggested_array();
        for ability in Ability::ALL {
            built.insert(
                ability.key().to_owned(),
                scores[ability.index()].to_string(),
            );
        }
    }
    let background = built.get(BACKGROUND).and_then(|id| {
        super::choices::from_option_id(HeroBackground::ALL, HeroBackground::key, id)
    });
    let Some(srd) = background.and_then(HeroBackground::srd) else {
        return;
    };
    let score_of = |ability: Ability| {
        built
            .get(ability.key())
            .and_then(|score| score.parse::<u8>().ok())
            .unwrap_or_default()
    };
    let mut ranked = srd.abilities;
    ranked.sort_by_key(|ability| std::cmp::Reverse(score_of(*ability)));
    built
        .entry(BACKGROUND_EQUIPMENT.to_owned())
        .or_insert_with(|| "a".to_owned());
    built
        .entry(ABILITY_INCREASE.to_owned())
        .or_insert_with(|| TWO_AND_ONE.to_owned());
    if built.get(ABILITY_INCREASE).map(String::as_str) != Some(TWO_AND_ONE) {
        return;
    }
    let two = built
        .entry(INCREASE_TWO.to_owned())
        .or_insert_with(|| option_id(ranked[0].key()))
        .clone();
    if !built.contains_key(INCREASE_ONE)
        && let Some(one) = ranked
            .iter()
            .map(|ability| option_id(ability.key()))
            .find(|id| *id != two)
    {
        built.insert(INCREASE_ONE.to_owned(), one);
    }
}

/// Every slot still empty, from the options the build offers, until no group asks for more. A
/// skill already granted, a value picked in the same group, a feat the background already gives
/// and that background's Magic Initiate list are passed over. A slot in `cleared` is left empty.
fn fill_groups(
    built: &mut BTreeMap<String, String>,
    cleared: &BTreeSet<String>,
    pick: &mut dyn FnMut(usize) -> usize,
) {
    loop {
        let groups = build_groups(built);
        let empty = groups.iter().flat_map(|group| {
            group
                .slots
                .iter()
                .filter(|slot| !built.contains_key(*slot) && !cleared.contains(*slot))
                .map(move |slot| (group, slot.clone()))
        });
        let Some((group, slot)) = empty.min_by_key(|(_, slot)| fill_rank(slot)) else {
            return;
        };
        let taken_skills = taken_skills(built);
        let background = built.get(BACKGROUND).and_then(|id| {
            super::choices::from_option_id(HeroBackground::ALL, HeroBackground::key, id)
        });
        let background_feat = background.and_then(HeroBackground::srd);
        let allowed: Vec<String> = group
            .options
            .iter()
            .map(|option| option.id.clone())
            .filter(|id| {
                let in_group = distinct_from(&group.slots, &slot)
                    .iter()
                    .any(|other| built.get(other) == Some(id));
                let skill_taken = skill_of(id).is_some_and(|skill| taken_skills.contains(&skill))
                    && is_skill_slot(&slot);
                let feat_repeated = slot == VERSATILE
                    && feat_of(id).is_some_and(|feat| {
                        feat != OriginFeat::Skilled
                            && background_feat.is_some_and(|srd| srd.feat == feat)
                    });
                let list_repeated = slot == VERSATILE_SPELL_LIST
                    && background_feat
                        .and_then(|srd| srd.feat_list)
                        .is_some_and(|list| list.to_lowercase() == *id);
                !in_group && !skill_taken && !feat_repeated && !list_repeated
            })
            .collect();
        let value = if slot == VERSATILE
            && let Some(class) = class_of(built)
            && let preferred =
                recommended_versatile_feat(class, background_feat.map(|srd| srd.feat))
            && let Some(found) = allowed.iter().find(|id| id.as_str() == preferred)
        {
            found
        } else {
            let Some(chosen) = choose(&allowed, pick) else {
                return;
            };
            chosen
        };
        built.insert(slot, value.clone());
    }
}

/// The slots whose picks `slot` must differ from: the other slots of its group, and every
/// language slot for a language (the Rogue's language is one more than the two).
fn distinct_from(group: &[String], slot: &str) -> Vec<String> {
    let languages = [LANGUAGES[0], LANGUAGES[1], ROGUE_LANGUAGE];
    if languages.contains(&slot) {
        return languages.iter().map(|other| (*other).to_owned()).collect();
    }
    group.to_vec()
}

/// The order empty slots are filled in: the skill picks with the fewest options first (Keen
/// Senses offers three skills, a class a handful), so a pick made earlier never leaves a later
/// one without an option; then the rest in the order the groups come; last the picks whose
/// options are other picks (Expertise from the skills, prepared spells from the spellbook).
fn fill_rank(slot: &str) -> u8 {
    if slot == SPECIES_SKILL_GROUPS[0] {
        0
    } else if CLASS_SKILLS.contains(&slot) {
        1
    } else if EXPERTISE.contains(&slot) || PREPARED.contains(&slot) || SKILLED.contains(&slot) {
        // Skilled's tools exclude what the class and background already train, so they are
        // picked after the class's own tools.
        3
    } else {
        2
    }
}

fn is_skill_slot(slot: &str) -> bool {
    CLASS_SKILLS.contains(&slot) || SKILLED.contains(&slot) || SPECIES_SKILL_GROUPS.contains(&slot)
}

/// Every skill the build grants so far: the background's and every skill pick.
fn taken_skills(built: &BTreeMap<String, String>) -> Vec<crate::roll::Skill> {
    let mut taken: Vec<_> = built
        .get(BACKGROUND)
        .and_then(|id| super::choices::from_option_id(HeroBackground::ALL, HeroBackground::key, id))
        .and_then(HeroBackground::srd)
        .map(|srd| srd.skills.to_vec())
        .unwrap_or_default();
    taken.extend(
        built
            .iter()
            .filter(|(slot, _)| is_skill_slot(slot))
            .filter_map(|(_, id)| skill_of(id)),
    );
    taken
}
