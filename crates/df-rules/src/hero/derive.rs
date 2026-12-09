//! Checking a hero build and reading it into typed choices, the step before its sheet is derived.
//!
//! Owns `derive_hero`, the one entry: every problem of the picks (a missing or unoffered pick, a
//! pick the build does not ask for, and the rules between picks: the standard array used once,
//! the point-buy budget, two different increases, no skill or language twice, no non-repeatable
//! feat twice), or the sheet. The groups the build asks for come from `choices::build_groups`, so
//! what is offered and what is accepted cannot drift apart. Never does: read a number from the
//! player other than a base ability score, or guess a pick. Fails with the full list of
//! `BuildProblem`s, in the order a creator meets the groups.
use std::collections::BTreeMap;

use super::catalog::{
    BackgroundTool, ClassOrder, ClassTools, CoreSpecies, HeroBackground, HeroClass, Invocation,
    SPELLBOOK_SPELLS, SrdBackground, Tool, Weapon,
};
use super::choices::{
    ABILITY_INCREASE, ABILITY_METHOD, ALIGNMENT, BACKGROUND_EQUIPMENT, BACKGROUND_MAGIC_INITIATE,
    CANTRIPS, CLASS_EQUIPMENT, CLASS_SKILLS, EXPERTISE, FIGHTING_STYLE, FightingStyle, GAMING_SET,
    INCREASE_ONE, INCREASE_TWO, INSTRUMENTS, KIT_CHOICES, LANGUAGES, MONK_TOOL, MagicInitiate,
    ONE_EACH, POINT_BUY, POINT_BUY_BUDGET, POINT_COSTS, PREPARED, Picks, ROGUE_LANGUAGE, SKILLED,
    SPECIES_SKILL_GROUPS, SPECIES_SPELLCASTING, SPELLBOOK, STANDARD_ARRAY, STANDARD_SCORES,
    TOME_CANTRIPS, TOME_RITUALS, VERSATILE, VERSATILE_MAGIC_INITIATE, VERSATILE_SPELL_LIST,
    WEAPON_MASTERY, ability_of, build_groups, cantrip_count, feat_of, from_option_id, skill_of,
    tool_of, weapon_of,
};
use super::numbers::sheet_of;
use super::sheet::{HeroSheet, StartingKit};
use crate::creation_build::BuildProblem;
use crate::local_journey::{
    JourneyRuleError, MAXIMUM_CHARACTER_NAME_CHARACTERS, OriginFeat, valid_character_name,
};
use crate::roll::{Ability, Skill};
use crate::species::SpeciesOptions;
use crate::spells::{SpellFacts, spell};

/// How the background raises the ability scores (SRD p. 21).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Increase {
    /// No increase: the background's source is not admitted.
    None,
    TwoAndOne {
        two: Ability,
        one: Ability,
    },
    OneEach([Ability; 3]),
}

/// A skill proficiency and where it comes from, in the words of the sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GrantedSkill {
    pub(super) skill: Skill,
    pub(super) source: String,
}

/// The spells one Magic Initiate feat gives (SRD p. 87).
#[derive(Debug, Clone)]
pub(super) struct OriginSpells {
    /// Where the feat comes from: `background` or `Human Versatile`.
    pub(super) source: &'static str,
    pub(super) cantrips: Vec<&'static SpellFacts>,
    pub(super) spell: &'static SpellFacts,
    pub(super) ability: Ability,
}

/// A checked build as typed values.
#[derive(Debug, Clone)]
pub(super) struct Build {
    pub(super) species: CoreSpecies,
    /// The SRD species' options; `None` for a species with no admitted source.
    pub(super) species_options: Option<SpeciesOptions>,
    pub(super) class: HeroClass,
    pub(super) background: HeroBackground,
    pub(super) srd_background: Option<SrdBackground>,
    pub(super) base_scores: [u8; 6],
    pub(super) method: &'static str,
    pub(super) increase: Increase,
    /// Every skill proficiency, background first, in the order granted.
    pub(super) skills: Vec<GrantedSkill>,
    pub(super) versatile: Option<OriginFeat>,
    pub(super) versatile_list: Option<String>,
    pub(super) languages: [String; 2],
    pub(super) alignment: String,
    pub(super) class_kit: usize,
    /// The background's equipment choice; `None` when the background has no admitted source.
    pub(super) background_kit: Option<usize>,
    pub(super) style: Option<FightingStyle>,
    pub(super) gaming_set: Option<String>,
    pub(super) class_tools: Vec<Tool>,
    /// The tools the Skilled feat trains (any mix of skills and tools, SRD p. 88).
    pub(super) skilled_tools: Vec<Tool>,
    /// The Rogue's Expertise skills; empty for another class.
    pub(super) expertise: Vec<Skill>,
    /// The Weapon Mastery weapons of a class that masters weapons at level 1; empty for another.
    pub(super) masteries: Vec<Weapon>,
    /// The Rogue's language beside Thieves' Cant.
    pub(super) rogue_language: Option<String>,
    /// A caster's cantrips and level 1 spells prepared (a Wizard's from its spellbook); empty for a
    /// class that casts no spells at level 1.
    pub(super) cantrips: Vec<&'static SpellFacts>,
    /// The Wizard's spellbook; empty for another class.
    pub(super) spellbook: Vec<&'static SpellFacts>,
    pub(super) prepared: Vec<&'static SpellFacts>,
    /// The spells of each Magic Initiate feat the build has.
    pub(super) magic_initiates: Vec<OriginSpells>,
    /// The ability the species' lineage spells cast with (Elf, Gnome, Tiefling).
    pub(super) species_ability: Option<Ability>,
    /// The Cleric's Divine Order or the Druid's Primal Order.
    pub(super) order: Option<ClassOrder>,
    /// The Warlock's first Eldritch Invocation.
    pub(super) invocation: Option<Invocation>,
    /// A Pact of the Tome Book of Shadows' cantrips and Ritual spells; empty without the pact.
    pub(super) tome_cantrips: Vec<&'static SpellFacts>,
    pub(super) tome_rituals: Vec<&'static SpellFacts>,
}

/// The starting equipment of the build of `picks`, or every problem of the picks.
pub fn starting_kit(picks: &BTreeMap<String, String>) -> Result<StartingKit, Vec<BuildProblem>> {
    let problems = check_picks(CHECK_NAME, picks);
    if !problems.is_empty() {
        return Err(problems);
    }
    read_build(picks)
        .map(|build| super::numbers::starting_kit(&build))
        .ok_or_else(|| {
            vec![problem(
                JourneyRuleError::InvalidChoice,
                None,
                None,
                "The build could not be read, though every pick is offered.".to_owned(),
            )]
        })
}

/// The name a build's equipment is checked under: the picks are judged, not the name.
const CHECK_NAME: &str = "Hero";

/// The sheet of hero `id` named `name` built from `picks`, or every problem of the picks.
pub fn derive_hero(
    id: &str,
    name: &str,
    picks: &BTreeMap<String, String>,
) -> Result<HeroSheet, Vec<BuildProblem>> {
    let problems = check_picks(name, picks);
    if !problems.is_empty() {
        return Err(problems);
    }
    let Some(build) = read_build(picks) else {
        return Err(vec![problem(
            JourneyRuleError::InvalidChoice,
            None,
            None,
            "The build could not be read, though every pick is offered.".to_owned(),
        )]);
    };
    Ok(sheet_of(id, name, &build))
}

fn problem(
    error: JourneyRuleError,
    group: Option<&str>,
    option_id: Option<&str>,
    sentence: String,
) -> BuildProblem {
    BuildProblem {
        error,
        group: group.map(str::to_owned),
        option_id: option_id.map(str::to_owned),
        sentence,
    }
}

/// Every problem of `picks`, in the order a creator meets the groups.
fn check_picks(name: &str, picks: &BTreeMap<String, String>) -> Vec<BuildProblem> {
    let mut problems = Vec::new();
    if !valid_character_name(name) {
        problems.push(problem(
            JourneyRuleError::InvalidName,
            None,
            None,
            format!(
                "The hero name must be 1 to {MAXIMUM_CHARACTER_NAME_CHARACTERS} characters: \
                    letters, joined by single spaces, apostrophes, hyphens, periods or \
                    underscores, starting with a letter and ending with a letter or period."
            ),
        ));
    }
    let groups = build_groups(picks);
    for (slot, value) in picks {
        let asked = groups
            .iter()
            .any(|group| group.slots.iter().any(|asked| asked == slot));
        if !asked {
            problems.push(problem(
                JourneyRuleError::InvalidChoice,
                Some(slot),
                Some(value),
                format!("\"{slot}\" is not a choice this build asks for."),
            ));
        }
    }
    for group in &groups {
        for slot in &group.slots {
            match picks.get(slot) {
                None => problems.push(problem(
                    JourneyRuleError::MissingChoice,
                    Some(slot),
                    None,
                    format!("Nothing is picked for {} ({slot}).", group.label),
                )),
                Some(value) if !group.options.iter().any(|option| &option.id == value) => problems
                    .push(problem(
                        JourneyRuleError::InvalidChoice,
                        Some(slot),
                        Some(value),
                        format!("\"{value}\" is not an option for {}.", group.label),
                    )),
                Some(_) => {}
            }
        }
    }
    let picks = Picks { map: picks };
    check_scores(&picks, &mut problems);
    check_increases(&picks, &mut problems);
    check_skills(&picks, &mut problems);
    check_distinct(&picks, &LANGUAGES, "language", &mut problems);
    check_distinct(&picks, &INSTRUMENTS, "instrument", &mut problems);
    check_skilled_tools(&picks, &mut problems);
    check_distinct(&picks, &EXPERTISE, "Expertise skill", &mut problems);
    check_distinct(
        &picks,
        &WEAPON_MASTERY,
        "Weapon Mastery weapon",
        &mut problems,
    );
    check_distinct(&picks, &CANTRIPS, "cantrip", &mut problems);
    check_distinct(
        &picks,
        &TOME_CANTRIPS,
        "Book of Shadows cantrip",
        &mut problems,
    );
    check_distinct(
        &picks,
        &TOME_RITUALS,
        "Book of Shadows ritual",
        &mut problems,
    );
    check_tome_apart(&picks, &mut problems);
    check_distinct(
        &picks,
        &BACKGROUND_MAGIC_INITIATE.cantrips,
        "Magic Initiate cantrip",
        &mut problems,
    );
    check_distinct(
        &picks,
        &VERSATILE_MAGIC_INITIATE.cantrips,
        "Magic Initiate cantrip",
        &mut problems,
    );
    check_distinct(&picks, &SPELLBOOK, "spellbook spell", &mut problems);
    check_distinct(&picks, &PREPARED, "prepared spell", &mut problems);
    check_distinct(
        &picks,
        &[LANGUAGES[0], LANGUAGES[1], ROGUE_LANGUAGE],
        "language",
        &mut problems,
    );
    check_feats(&picks, &mut problems);
    problems
}

/// A Book of Shadows holds spells the Warlock does not already have prepared (SRD p. 73): none of
/// its cantrips is one the Warlock knows, none of its rituals one prepared.
fn check_tome_apart(picks: &Picks<'_>, problems: &mut Vec<BuildProblem>) {
    // Spells a Magic Initiate feat gives are the Warlock's own too.
    let initiate_cantrips = [
        BACKGROUND_MAGIC_INITIATE.cantrips,
        VERSATILE_MAGIC_INITIATE.cantrips,
    ]
    .concat();
    let granted = super::choices::species_granted_spells(picks);
    let own_cantrips = [&CANTRIPS[..], &initiate_cantrips[..]].concat();
    let initiate_spells = [
        BACKGROUND_MAGIC_INITIATE.spell,
        VERSATILE_MAGIC_INITIATE.spell,
    ];
    let own_prepared = [&PREPARED[..], &initiate_spells[..]].concat();
    for (tome, own) in [
        (&TOME_CANTRIPS[..], &own_cantrips[..]),
        (&TOME_RITUALS[..], &own_prepared[..]),
    ] {
        for slot in tome {
            let Some(value) = picks.get(slot) else {
                continue;
            };
            let species_has = granted
                .iter()
                .any(|id| super::choices::option_id(id) == value);
            if species_has || own.iter().any(|other| picks.get(other) == Some(value)) {
                problems.push(problem(
                    JourneyRuleError::InvalidChoice,
                    Some(slot),
                    Some(value),
                    format!(
                        "\"{value}\" is already one of your own spells; the Book of Shadows holds \
                            others (SRD p. 73)."
                    ),
                ));
            }
        }
    }
}

/// The base score picked for each ability, when all six are picked and are numbers.
fn base_scores(picks: &Picks<'_>) -> Option<[u8; 6]> {
    let mut scores = [0_u8; 6];
    for ability in Ability::ALL {
        scores[ability.index()] = picks.get(ability.key())?.parse().ok()?;
    }
    Some(scores)
}

fn point_cost(score: u8) -> Option<u8> {
    POINT_COSTS
        .iter()
        .find(|(costed, _)| *costed == score)
        .map(|(_, cost)| *cost)
}

fn check_scores(picks: &Picks<'_>, problems: &mut Vec<BuildProblem>) {
    let Some(scores) = base_scores(picks) else {
        return;
    };
    match picks.get(ABILITY_METHOD) {
        Some(STANDARD_ARRAY) => {
            let mut sorted = scores;
            sorted.sort_unstable();
            let mut standard = STANDARD_SCORES;
            standard.sort_unstable();
            if sorted != standard {
                problems.push(problem(
                    JourneyRuleError::InvalidChoice,
                    Some(ABILITY_METHOD),
                    Some(STANDARD_ARRAY),
                    "The standard array gives each of 15, 14, 13, 12, 10 and 8 to exactly one \
                        ability (SRD p. 21)."
                        .to_owned(),
                ));
            }
        }
        Some(POINT_BUY) => {
            let Some(spent) = scores
                .iter()
                .map(|score| point_cost(*score).map(u16::from))
                .sum::<Option<u16>>()
            else {
                return;
            };
            if spent > u16::from(POINT_BUY_BUDGET) {
                problems.push(problem(
                    JourneyRuleError::InvalidChoice,
                    Some(ABILITY_METHOD),
                    Some(POINT_BUY),
                    format!(
                        "These scores cost {spent} points; point buy has {POINT_BUY_BUDGET} to \
                            spend (SRD p. 21)."
                    ),
                ));
            }
        }
        _ => {}
    }
}

fn check_increases(picks: &Picks<'_>, problems: &mut Vec<BuildProblem>) {
    if let (Some(two), Some(one)) = (picks.get(INCREASE_TWO), picks.get(INCREASE_ONE))
        && two == one
    {
        problems.push(problem(
            JourneyRuleError::InvalidChoice,
            Some(INCREASE_ONE),
            Some(one),
            "The +1 goes to a different ability than the +2 (SRD p. 83).".to_owned(),
        ));
    }
}

/// The species' skill slot and the trait that grants it.
fn species_skill_source(slot: &str) -> &'static str {
    if slot == SPECIES_SKILL_GROUPS[0] {
        "Elf Keen Senses"
    } else {
        "Human Skillful"
    }
}

/// Every skill proficiency the picks grant, in order (background, class, species, Skilled), each
/// with its slot; a skill that does not read is left out (its pick has its own problem).
pub(super) fn granted_skills(picks: &Picks<'_>) -> Vec<(Option<&'static str>, GrantedSkill)> {
    let mut granted = Vec::new();
    if let Some(background) = picks.background()
        && let Some(srd) = background.srd()
    {
        for skill in srd.skills {
            let source = format!("{} background", background.title());
            granted.push((None, GrantedSkill { skill, source }));
        }
    }
    let class_title = picks.class().map_or("Class", HeroClass::title);
    let mut chosen: Vec<(&'static str, String)> = CLASS_SKILLS
        .iter()
        .map(|slot| (*slot, format!("{class_title} class choice")))
        .collect();
    chosen.extend(
        SPECIES_SKILL_GROUPS
            .iter()
            .map(|slot| (*slot, species_skill_source(slot).to_owned())),
    );
    chosen.extend(
        SKILLED
            .iter()
            .map(|slot| (*slot, "Skilled feat".to_owned())),
    );
    for (slot, source) in chosen {
        if let Some(skill) = picks.get(slot).and_then(skill_of) {
            granted.push((Some(slot), GrantedSkill { skill, source }));
        }
    }
    granted
}

fn check_skills(picks: &Picks<'_>, problems: &mut Vec<BuildProblem>) {
    let granted = granted_skills(picks);
    for (index, (slot, later)) in granted.iter().enumerate() {
        let Some(slot) = slot else {
            continue;
        };
        if let Some((_, earlier)) = granted[..index]
            .iter()
            .find(|(_, earlier)| earlier.skill == later.skill)
        {
            problems.push(problem(
                JourneyRuleError::InvalidChoice,
                Some(slot),
                picks.get(slot),
                format!(
                    "{} is already a proficiency from the {}; pick a different skill.",
                    later.skill.key(),
                    earlier.source
                ),
            ));
        }
    }
}

fn check_distinct(
    picks: &Picks<'_>,
    slots: &[&'static str],
    noun: &str,
    problems: &mut Vec<BuildProblem>,
) {
    for (index, slot) in slots.iter().enumerate() {
        let Some(value) = picks.get(slot) else {
            continue;
        };
        if slots[..index]
            .iter()
            .any(|earlier| picks.get(earlier) == Some(value))
        {
            problems.push(problem(
                JourneyRuleError::InvalidChoice,
                Some(slot),
                Some(value),
                format!("The {noun} \"{value}\" is picked twice; pick a different one."),
            ));
        }
    }
}

/// The ids of the tools the build already has proficiency with from its class and background (the
/// Rogue's Thieves' Tools, a Bard's instruments, a Monk's tool, a background's tool or gaming set).
pub(super) fn tools_held(picks: &Picks<'_>) -> Vec<String> {
    let mut held = Vec::new();
    if let Some(class) = picks.class() {
        match class.tools() {
            ClassTools::Fixed(tool) => held.push(super::choices::option_id(tool.key())),
            ClassTools::ThreeInstruments => {
                held.extend(
                    INSTRUMENTS
                        .iter()
                        .filter_map(|slot| picks.get(slot))
                        .map(str::to_owned),
                );
            }
            ClassTools::ArtisanOrInstrument => {
                held.extend(picks.get(MONK_TOOL).map(str::to_owned));
            }
            ClassTools::None => {}
        }
    }
    match picks
        .background()
        .and_then(HeroBackground::srd)
        .map(|srd| srd.tool)
    {
        Some(BackgroundTool::Fixed(tool)) => held.push(super::choices::option_id(tool.key())),
        Some(BackgroundTool::GamingSet) => {
            held.extend(picks.get(GAMING_SET).map(|set| match set {
                "dice" => "dice-set".to_owned(),
                "playing-cards" => "playing-card-set".to_owned(),
                other => format!("{other}-set"),
            }));
        }
        None => {}
    }
    held
}

/// Skilled's tool picks are three different proficiencies the hero does not already have: a tool
/// chosen twice, or one the class or background already trains, is one proficiency and a wasted
/// pick (SRD p. 87). A skill chosen twice is `check_skills`'.
fn check_skilled_tools(picks: &Picks<'_>, problems: &mut Vec<BuildProblem>) {
    let held = tools_held(picks);
    for (index, slot) in SKILLED.iter().enumerate() {
        let Some(value) = picks.get(slot) else {
            continue;
        };
        if super::choices::tool_of(value).is_none() {
            continue;
        }
        let twice = SKILLED[..index]
            .iter()
            .any(|earlier| picks.get(earlier) == Some(value));
        let already = held.iter().any(|tool| tool == value);
        if twice || already {
            let why = if twice {
                "is picked twice"
            } else {
                "is already a proficiency from your class or background"
            };
            problems.push(problem(
                JourneyRuleError::InvalidChoice,
                Some(slot),
                Some(value),
                format!("The tool \"{value}\" {why}; pick a different one."),
            ));
        }
    }
}

/// A feat is taken twice only when it is repeatable (SRD p. 87): Skilled, and Magic Initiate with
/// a different spell list each time.
fn check_feats(picks: &Picks<'_>, problems: &mut Vec<BuildProblem>) {
    let Some(versatile) = picks.get(VERSATILE).and_then(feat_of) else {
        return;
    };
    let Some(background) = picks.background().and_then(HeroBackground::srd) else {
        return;
    };
    if versatile != background.feat {
        return;
    }
    match versatile {
        OriginFeat::Skilled => {}
        OriginFeat::MagicInitiate => {
            let list = picks.get(VERSATILE_SPELL_LIST);
            if list.is_some()
                && list.map(str::to_owned) == background.feat_list.map(str::to_lowercase)
            {
                problems.push(problem(
                    JourneyRuleError::InvalidChoice,
                    Some(VERSATILE_SPELL_LIST),
                    list,
                    "Magic Initiate taken twice needs a different spell list each time (SRD p. 87)."
                        .to_owned(),
                ));
            }
        }
        OriginFeat::Alert | OriginFeat::SavageAttacker => problems.push(problem(
            JourneyRuleError::InvalidChoice,
            Some(VERSATILE),
            picks.get(VERSATILE),
            format!(
                "{} is already the background's feat and is not repeatable (SRD p. 87).",
                versatile.title()
            ),
        )),
    }
}

/// The checked picks as typed values; `None` only if a pick that passed the checks does not read.
fn read_build(map: &BTreeMap<String, String>) -> Option<Build> {
    let picks = Picks { map };
    let species = picks.species()?;
    let class = picks.class()?;
    let background = picks.background()?;
    let srd_background = background.srd();
    let species_options = match species.srd() {
        Some(srd) => Some(SpeciesOptions::from_group_picks(srd, |slot| picks.get(slot)).ok()?),
        None => None,
    };
    let method = match picks.get(ABILITY_METHOD)? {
        STANDARD_ARRAY => STANDARD_ARRAY,
        _ => POINT_BUY,
    };
    let increase = match srd_background {
        None => Increase::None,
        Some(srd) if picks.get(ABILITY_INCREASE)? == ONE_EACH => Increase::OneEach(srd.abilities),
        Some(_) => Increase::TwoAndOne {
            two: ability_of(picks.get(INCREASE_TWO)?)?,
            one: ability_of(picks.get(INCREASE_ONE)?)?,
        },
    };
    let kit_index = |slot: &str| {
        KIT_CHOICES
            .iter()
            .position(|id| Some(*id) == picks.get(slot))
    };
    let class_tools = match class.tools() {
        ClassTools::None => Vec::new(),
        ClassTools::Fixed(tool) => vec![tool],
        ClassTools::ThreeInstruments => INSTRUMENTS
            .iter()
            .map(|slot| picks.get(slot).and_then(tool_of))
            .collect::<Option<Vec<_>>>()?,
        ClassTools::ArtisanOrInstrument => vec![tool_of(picks.get(MONK_TOOL)?)?],
    };
    let rogue = class == HeroClass::Rogue;
    let casting = class.casting();
    let order = picks.order();
    let invocation = picks.invocation();
    let tome = invocation == Some(Invocation::PactOfTheTome);
    let cantrip_slots = &CANTRIPS[..cantrip_count(class, order)];
    let prepared_slots = &PREPARED[..casting.map_or(0, |casting| usize::from(casting.prepared))];
    let spellbook = casting.is_some_and(|casting| casting.spellbook);
    let spells = |asked: bool, slots: &[&str]| read_slots(&picks, asked, slots, spell);
    let mut magic_initiates = Vec::new();
    for which in [&BACKGROUND_MAGIC_INITIATE, &VERSATILE_MAGIC_INITIATE] {
        if let Some(initiate) = read_magic_initiate(&picks, which) {
            magic_initiates.push(initiate?);
        }
    }
    Some(Build {
        species,
        species_options,
        class,
        background,
        srd_background,
        base_scores: base_scores(&picks)?,
        method,
        increase,
        skills: granted_skills(&picks)
            .into_iter()
            .map(|(_, granted)| granted)
            .collect(),
        versatile: picks.get(VERSATILE).and_then(feat_of),
        versatile_list: picks.get(VERSATILE_SPELL_LIST).map(str::to_owned),
        languages: [
            picks.get(LANGUAGES[0])?.to_owned(),
            picks.get(LANGUAGES[1])?.to_owned(),
        ],
        alignment: picks.get(ALIGNMENT)?.to_owned(),
        class_kit: class
            .kits()
            .iter()
            .position(|kit| Some(kit.id) == picks.get(CLASS_EQUIPMENT))?,
        background_kit: match srd_background {
            Some(_) => Some(kit_index(BACKGROUND_EQUIPMENT)?),
            None => None,
        },
        style: match picks.get(FIGHTING_STYLE) {
            Some(id) => Some(from_option_id(FightingStyle::ALL, FightingStyle::key, id)?),
            None => None,
        },
        gaming_set: match srd_background.map(|srd| srd.tool) {
            Some(BackgroundTool::GamingSet) => Some(picks.get(GAMING_SET)?.to_owned()),
            _ => None,
        },
        class_tools,
        skilled_tools: SKILLED
            .iter()
            .filter_map(|slot| picks.get(slot).and_then(super::choices::tool_of))
            .collect(),
        expertise: read_slots(&picks, rogue, &EXPERTISE, skill_of)?,
        masteries: read_slots(
            &picks,
            class.mastery_count() > 0,
            &WEAPON_MASTERY[..class.mastery_count()],
            weapon_of,
        )?,
        rogue_language: match rogue {
            true => Some(picks.get(ROGUE_LANGUAGE)?.to_owned()),
            false => None,
        },
        cantrips: spells(casting.is_some(), cantrip_slots)?,
        spellbook: spells(spellbook, &SPELLBOOK[..SPELLBOOK_SPELLS])?,
        prepared: spells(casting.is_some(), prepared_slots)?,
        magic_initiates,
        species_ability: picks.get(SPECIES_SPELLCASTING).and_then(ability_of),
        order,
        invocation,
        tome_cantrips: spells(tome, &TOME_CANTRIPS)?,
        tome_rituals: spells(tome, &TOME_RITUALS)?,
    })
}

/// The spells of the Magic Initiate feat `which` the build has: none when it has no such feat, and
/// `Some(None)` when a pick it asks for does not read.
fn read_magic_initiate(picks: &Picks<'_>, which: &MagicInitiate) -> Option<Option<OriginSpells>> {
    picks.magic_initiate_list(which)?;
    let read = || {
        Some(OriginSpells {
            source: which.source,
            cantrips: which
                .cantrips
                .iter()
                .map(|slot| picks.get(slot).and_then(spell))
                .collect::<Option<Vec<_>>>()?,
            spell: spell(picks.get(which.spell)?)?,
            ability: ability_of(picks.get(which.ability)?)?,
        })
    };
    Some(read())
}

/// The values picked in `slots`, each read by `read`, when `asked`; empty when not asked; `None`
/// when a slot asked for is missing or does not read.
fn read_slots<T>(
    picks: &Picks<'_>,
    asked: bool,
    slots: &[&str],
    read: impl Fn(&str) -> Option<T>,
) -> Option<Vec<T>> {
    if !asked {
        return Some(Vec::new());
    }
    slots
        .iter()
        .map(|slot| picks.get(slot).and_then(&read))
        .collect()
}
