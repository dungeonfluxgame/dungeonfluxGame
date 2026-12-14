//! What a seat's phone is shown of its build: the machine's state and picks, every group the build
//! asks for (with its "because" and each option's design-only note), the problems, and the sheet as
//! the phone draws it (`df_playground::pages`).
//!
//! It maps; it decides nothing. The sheet's numbers are `df_rules::hero`'s, read from the typed
//! sheet the rules derive for the seat's picks.

use df_playground::pages::creation::{
    BackstorySpark, BuildGroup, BuildHero, BuildOption, BuildState, CreationView, PointBuyMeta,
};
use df_playground::pages::wire::{
    HeroSheetView, SheetAbility, SheetAttackLine, SheetFeature, SheetMark, SheetSkill, SheetSlots,
    SheetSpell, SheetSpellcasting, SheetUses,
};
use df_rules::hero::{
    HeroBackground, HeroClass, HeroSheet, HeroVitals, OfferStatus, POINT_BUY_BUDGET, POINT_COSTS,
    SpellSource, Spellcasting, because, build_groups, hero_offers, option_detail, option_id,
};
use df_rules::roll::{Ability, Skill};
use df_table::creation::{Derivation, SeatCreation, SeatCreationState};

use super::rules::HeroRules;

fn state_of(state: SeatCreationState) -> BuildState {
    match state {
        SeatCreationState::Drafting => BuildState::Drafting,
        SeatCreationState::Reviewing => BuildState::Reviewing,
        SeatCreationState::Ready => BuildState::Ready,
    }
}

/// The words of a key: `animal_handling` reads "Animal Handling".
fn titled(key: &str) -> String {
    key.split('_')
        .map(|word| {
            let mut characters = word.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The sheet as the phone shows it.
pub fn sheet_view(sheet: &HeroSheet) -> HeroSheetView {
    let abilities = Ability::ALL
        .iter()
        .map(|ability| {
            let short = df_rules::hero::short_key(*ability);
            SheetAbility {
                key: short.to_owned(),
                roll_key: ability.key().to_owned(),
                name: titled(ability.key()),
                score: sheet.ability_scores.get(*ability),
                modifier: sheet.ability_modifiers.get(*ability),
                save: sheet.saving_throws.get(*ability),
                save_proficient: sheet.saving_throw_proficiencies.contains(&short),
            }
        })
        .collect();
    let skills = Skill::ALL
        .iter()
        .map(|skill| SheetSkill {
            key: skill.key().to_owned(),
            name: titled(skill.key()),
            ability: titled(skill.ability().key()),
            bonus: sheet.skills.get(skill.key()).copied().unwrap_or_default(),
            source: sheet.skill_proficiencies.get(skill.key()).cloned(),
            expertise: sheet.expertise.contains(&skill.key()),
            disadvantage: (*skill == Skill::Stealth)
                .then(|| sheet.stealth_disadvantage.clone())
                .flatten(),
        })
        .collect();
    let named = |entries: &std::collections::BTreeMap<String, String>| {
        entries
            .iter()
            .map(|(name, text)| SheetFeature {
                name: titled(name),
                text: text.clone(),
                status: sheet
                    .feature_status
                    .get(name)
                    .map(|status| status.key().to_owned()),
            })
            .collect::<Vec<_>>()
    };
    let mut features = named(&sheet.class_features);
    features.extend(named(&sheet.species_traits));
    for (name, trained) in [
        ("Weapon training", &sheet.weapon_proficiencies),
        ("Armor training", &sheet.armor_training),
    ] {
        features.push(SheetFeature {
            name: name.to_owned(),
            text: trained.join(", "),
            status: None,
        });
    }
    HeroSheetView {
        species: sheet.species.clone(),
        class: sheet.class.clone(),
        background: sheet.background.clone(),
        alignment: sheet.alignment.clone(),
        level: sheet.level,
        hit_points: sheet.hit_points.maximum,
        armor_class: sheet.armor_class.value,
        armor_note: sheet.armor_class.note.clone(),
        speed_feet: sheet.speed_feet,
        size: sheet.size.map(titled),
        initiative: sheet.initiative_modifier.value,
        passive_perception: sheet.passive_perception,
        proficiency_bonus: sheet.proficiency_bonus,
        abilities,
        skills,
        attacks: sheet
            .attacks
            .iter()
            .map(|attack| SheetAttackLine {
                name: attack.name.clone(),
                bonus: attack.attack_bonus,
                damage: attack.damage.clone(),
                damage_type: attack.damage_type.to_owned(),
            })
            .collect(),
        features,
        feats: sheet.origin_feats.clone(),
        languages: sheet.languages.clone(),
        tools: sheet.tool_proficiencies.clone(),
        equipment: sheet.equipment.clone(),
        coins_gp: sheet.coins_gp,
        current_hp: None,
        temp_hp: 0,
        hit_dice: None,
        uses: Vec::new(),
        spellcasting: sheet.spellcasting.as_ref().map(spellcasting_view),
        backstory: Default::default(),
        base_backstory: Default::default(),
        revision: 0,
        account_id: None,
        pack: Default::default(),
        marks: sheet
            .not_in_play
            .iter()
            .map(|mark| SheetMark {
                subject: mark.subject.clone(),
                note: mark.note.clone(),
            })
            .collect(),
    }
}

/// The spellcasting as the phone shows it: every slot whole (`with_vitals` gives what is left).
fn spellcasting_view(casting: &Spellcasting) -> SheetSpellcasting {
    let ability = Ability::ALL
        .iter()
        .find(|ability| df_rules::hero::short_key(**ability) == casting.ability)
        .map_or_else(
            || casting.ability.to_owned(),
            |ability| titled(ability.key()),
        );
    SheetSpellcasting {
        ability,
        save_dc: casting.save_dc,
        attack_bonus: casting.attack_bonus,
        prepared_max: casting.prepared_max,
        // The host advertises casting readiness; individual casts are still gated at runtime by
        // `SeatDesk::cast_consumer_ready(seat)` before any slot is spent.
        casting_available: super::cast::cast_consumer_ready(),
        spells: casting
            .spells
            .iter()
            .map(|spell| SheetSpell {
                id: spell.id.to_owned(),
                source: spell.source.key().to_owned(),
                grant: spell.grant_id(),
                name: spell.name.to_owned(),
                level: spell.level,
                school: titled(spell.school),
                // A Ritual needs a grant that may be cast as one: prepared and not an at-will
                // Invocation spell, or a spell of the Wizard's spellbook.
                ritual: spell.ritual
                    && ((spell.prepared && !spell.slotless)
                        || (spell.source == SpellSource::Class && !spell.prepared)),
                concentration: spell.concentration,
                prepared: spell.prepared,
                // Only the class's own picks count against the prepared limit: a feat's or an
                // Invocation's spell is prepared by its source.
                counted: spell.source == SpellSource::Class
                    && spell.level > 0
                    && spell.prepared
                    && !spell.always,
                granted_by: (spell.source != SpellSource::Class)
                    .then(|| titled(spell.source.key())),
                ability: (spell.source != SpellSource::Class).then(|| {
                    Ability::ALL
                        .iter()
                        .find(|ability| df_rules::hero::short_key(**ability) == spell.ability)
                        .map_or_else(|| spell.ability.to_owned(), |ability| titled(ability.key()))
                }),
                restriction: spell.restriction.map(str::to_owned),
                casting_time: spell.casting_time.to_owned(),
                range: spell.range.to_owned(),
                duration: spell.duration.to_owned(),
                summary: spell.summary.to_owned(),
            })
            .collect(),
        slots: casting
            .slots
            .iter()
            .map(|slots| SheetSlots {
                level: slots.level,
                left: slots.count,
                maximum: slots.count,
            })
            .collect(),
    }
}

/// The sheet with the hero's live vitals: current and temporary Hit Points, Hit Point Dice,
/// feature uses and spell slots left.
pub fn with_vitals(mut view: HeroSheetView, vitals: Option<&HeroVitals>) -> HeroSheetView {
    let Some(vitals) = vitals else {
        return view;
    };
    view.current_hp = Some(vitals.current_hp);
    view.temp_hp = vitals.temp_hp;
    view.hit_dice = Some(format!(
        "{} of {} {}",
        vitals.hit_dice_left,
        vitals.hit_dice_max,
        vitals.hit_die.key()
    ));
    view.uses = vitals
        .features
        .iter()
        .map(|uses| SheetUses {
            name: titled(&uses.feature),
            left: uses.left,
            maximum: uses.maximum,
        })
        .collect();
    if let Some(casting) = view.spellcasting.as_mut() {
        casting.slots = vitals
            .spell_slots
            .iter()
            .map(|slots| SheetSlots {
                level: slots.level,
                left: slots.left,
                maximum: slots.maximum,
            })
            .collect();
    }
    view
}

/// The design-only note of each species, class and background on offer, by option id.
fn design_notes() -> Vec<(String, String)> {
    let offers = hero_offers();
    offers
        .species
        .into_iter()
        .chain(offers.classes)
        .chain(offers.backgrounds)
        .filter_map(|offer| match offer.status {
            OfferStatus::Playable => None,
            OfferStatus::DesignOnly { note, .. } => Some((offer.id, note)),
        })
        .collect()
}

/// Evocative, original SRD 5.2.1 backstory description explaining who a background represents
/// and what it means for a hero's past.
fn background_description(background: HeroBackground) -> &'static str {
    match background {
        HeroBackground::Acolyte => {
            "Devoted to a temple or sacred order, shaped by daily rites, quiet study, and \
             faithful service — a past rooted in sanctuary, vows, and spiritual duty."
        }
        HeroBackground::Criminal => {
            "Hardened by life on the wrong side of the law, surviving on streetwise grit, quick \
             hands, and underworld contacts — a past of daring jobs and close escapes."
        }
        HeroBackground::Sage => {
            "Spent years among dusty archives, forgotten manuscripts, and arcane research — a \
             past driven by curiosity, scholarly mentorship, and unanswered mysteries."
        }
        HeroBackground::Soldier => {
            "Forged by military drills, watch duty, and battlefield camaraderie — a past of \
             discipline, sworn banners, and hard-earned tactical instincts."
        }
        _ => "Shaped by an earlier trade and way of life before setting out to adventure.",
    }
}

fn background_of(id: &str) -> Option<HeroBackground> {
    HeroBackground::from_key(&id.replace('-', "_"))
}

/// Live-derived SRD 5.2.1 mechanical summary of what choosing `background` grants and updates
/// (Origin Feat, Ability Score options, Skills, Tool proficiency, and Starting Gear / Gold).
fn background_impact(background: HeroBackground) -> Option<String> {
    let srd = background.srd()?;
    let feat = match srd.feat_list {
        Some(list) => format!("{} ({list})", srd.feat.title()),
        None => srd.feat.title().to_owned(),
    };
    let abilities = srd
        .abilities
        .iter()
        .map(|ability| titled(ability.key()))
        .collect::<Vec<_>>()
        .join(", ");
    let skills = srd
        .skills
        .iter()
        .map(|skill| titled(skill.key()))
        .collect::<Vec<_>>()
        .join(", ");
    let probe =
        std::collections::BTreeMap::from([("background".to_owned(), option_id(background.key()))]);
    let probe_groups = build_groups(&probe);
    let tool = if probe_groups.iter().any(|group| group.id == "gaming-set") {
        "Gaming Set (your choice)"
    } else {
        match background {
            HeroBackground::Acolyte | HeroBackground::Sage => "Calligrapher's Supplies",
            HeroBackground::Criminal => "Thieves' Tools",
            _ => "Background tool proficiency",
        }
    };
    let gold_choice = probe_groups
        .iter()
        .find(|group| group.id == "background-equipment")
        .and_then(|group| group.options.iter().find(|opt| opt.id == "b"))
        .map(|opt| opt.label.strip_prefix("B: ").unwrap_or(&opt.label))
        .unwrap_or("50 GP");
    let gear = format!("{} (or {gold_choice})", srd.kit.summary());
    Some(
        [
            format!("Origin Feat: {feat}"),
            format!("Abilities: {abilities}"),
            format!("Skills: {skills}"),
            format!("Tool: {tool}"),
            format!("Starting Gear: {gear}"),
        ]
        .join("\n"),
    )
}

/// Enriched one-line description for a build option: delegates to `df_rules::hero::option_detail`,
/// and adds SRD 5.2.1 backstory/mechanical descriptions for backgrounds, origin feats, and
/// fighting styles so players understand what every choice means before picking it.
fn enriched_detail(group_id: &str, option_id: &str) -> Option<String> {
    if let Some(detail) = option_detail(group_id, option_id) {
        return Some(detail);
    }
    match group_id {
        "background" => {
            background_of(option_id).map(|background| background_description(background).to_owned())
        }
        "versatile" => Some(
            match option_id {
                "alert" => {
                    "Add your Proficiency Bonus to Initiative and swap Initiative with a willing \
                     ally at the start of combat."
                }
                "magic-initiate" => {
                    "Learn two cantrips and one level 1 spell from the Cleric, Druid, or Wizard \
                     list; cast the level 1 spell once per Long Rest without a slot."
                }
                "savage-attacker" => {
                    "Once per turn when you hit with a weapon, roll its damage dice twice and use \
                     either roll."
                }
                "skilled" => "Gain proficiency in any combination of three skills or tools.",
                _ => return None,
            }
            .to_owned(),
        ),
        "fighting-style" => Some(
            match option_id {
                "archery" => "+2 bonus to attack rolls you make with Ranged weapons.",
                "defense" => {
                    "+1 bonus to Armor Class while you are wearing Light, Medium, or Heavy armor."
                }
                "great-weapon-fighting" => {
                    "Treat a 1 or 2 on a damage die as a 3 when attacking with a Two-Handed or \
                     Versatile melee weapon held in two hands."
                }
                "two-weapon-fighting" => {
                    "Add your ability modifier to the damage of the extra Light weapon attack."
                }
                _ => return None,
            }
            .to_owned(),
        ),
        _ => None,
    }
}

/// Structured mechanical impact lines for an option, when the choice bundles several grants.
fn enriched_impact(group_id: &str, option_id: &str) -> Option<String> {
    if group_id != "background" {
        return None;
    }
    let background = background_of(option_id)?;
    background_impact(background)
}

/// Structured summary tags for a background option (feat, skills, tool) so the phone renders
/// option badges without parsing prose strings.
fn enriched_tags(group_id: &str, option_id: &str) -> Vec<String> {
    if group_id != "background" {
        return Vec::new();
    }
    let Some(background) = background_of(option_id) else {
        return Vec::new();
    };
    let Some(srd) = background.srd() else {
        return Vec::new();
    };
    let feat = match srd.feat_list {
        Some(list) => format!("Feat: {} ({list})", srd.feat.title()),
        None => format!("Feat: {}", srd.feat.title()),
    };
    let mut tags = vec![feat];
    for skill in srd.skills {
        tags.push(titled(skill.key()));
    }
    let tool = match background {
        HeroBackground::Acolyte | HeroBackground::Sage => "Calligrapher's Supplies",
        HeroBackground::Criminal => "Thieves' Tools",
        HeroBackground::Soldier => "Gaming Set",
        _ => "Tool",
    };
    tags.push(tool.to_owned());
    tags
}

/// Primary ability keys (SRD 5.2.1 `suggested_array`, scores >= 14) ordered highest first.
fn class_key_abilities(class_id: Option<&str>) -> Vec<String> {
    let Some(class) = class_id.and_then(|id| HeroClass::from_key(&id.replace('-', "_"))) else {
        return Vec::new();
    };
    let mut ranked: Vec<(u8, &'static str)> = Ability::ALL
        .iter()
        .zip(class.suggested_array())
        .filter(|(_, score)| *score >= 14)
        .map(|(ability, score)| (score, ability.key()))
        .collect();
    ranked.sort_by_key(|&(score, _)| std::cmp::Reverse(score));
    ranked.into_iter().map(|(_, key)| key.to_owned()).collect()
}

/// Live SRD 5.2.1 point-buy metadata derived directly from `df_rules::hero::POINT_COSTS`.
fn point_buy_meta(picks: &std::collections::BTreeMap<String, String>) -> Option<PointBuyMeta> {
    if picks.get("ability-method").map(String::as_str) != Some("point-buy") {
        return None;
    }
    let cost_of = |score: u8| -> u8 {
        POINT_COSTS
            .iter()
            .find_map(|(known, cost)| (*known == score).then_some(*cost))
            .unwrap_or(0)
    };
    let spent: u8 = Ability::ALL
        .iter()
        .filter_map(|ability| picks.get(ability.key()))
        .filter_map(|raw| raw.parse::<u8>().ok())
        .map(cost_of)
        .sum();
    Some(PointBuyMeta {
        budget: POINT_BUY_BUDGET,
        spent,
        remaining: i16::from(POINT_BUY_BUDGET) - i16::from(spent),
        costs: POINT_COSTS.to_vec(),
    })
}

/// Original SRD-safe 1-tap backstory inspiration sparks tailored by background (zero WotC Product
/// Identity, strictly table-safe).
fn backstory_sparks(background_id: Option<&str>) -> Vec<BackstorySpark> {
    let spark = |label: &str, prompt: &str| BackstorySpark {
        label: label.to_owned(),
        prompt: prompt.to_owned(),
    };
    let mut sparks = Vec::with_capacity(5);
    if let Some(background) = background_id.and_then(background_of) {
        match background {
            HeroBackground::Criminal => sparks.push(spark(
                "Rigged heist",
                "slipped out of a dockside syndicate with a stolen ledger and a sharp wit",
            )),
            HeroBackground::Acolyte => sparks.push(spark(
                "Fading relic",
                "left a quiet hillside shrine to return a cracked silver reliquary",
            )),
            HeroBackground::Sage => sparks.push(spark(
                "Missing volume",
                "chasing the torn final chapter of a star-chart locked out of the archive",
            )),
            HeroBackground::Soldier => sparks.push(spark(
                "Broken banner",
                "last survivor of a frontier watch company keeping a vow to fallen comrades",
            )),
            _ => {}
        }
    }
    sparks.extend([
        spark(
            "Sworn debt",
            "owes a steep favor to a harbor captain who once pulled them from the tide",
        ),
        spark(
            "Hidden heirloom",
            "carries a brass compass engraved with a town no living map names",
        ),
        spark(
            "Missing mentor",
            "searching for the old teacher who vanished overnight leaving only a cipher",
        ),
        spark(
            "Quiet vow",
            "adventures to buy out a younger sibling's indenture before winter arrives",
        ),
    ]);
    sparks
}

/// The seat's build as its phone is shown it; an empty draft for a seat not in creation yet.
pub fn creation_view(creation: Option<&SeatCreation>) -> CreationView {
    let Some(creation) = creation else {
        return CreationView::default();
    };
    let notes = design_notes();
    let picks = creation.draft.picks().clone();
    let groups = build_groups(&picks)
        .into_iter()
        .map(|group| BuildGroup {
            because: because(&group.id).map(str::to_owned),
            options: group
                .options
                .into_iter()
                .map(|option| BuildOption {
                    not_in_play: notes
                        .iter()
                        .find(|(id, _)| {
                            *id == option.id
                                && matches!(group.id.as_str(), "species" | "class" | "background")
                        })
                        .map(|(_, note)| note.clone()),
                    detail: enriched_detail(&group.id, &option.id),
                    impact: enriched_impact(&group.id, &option.id),
                    tags: enriched_tags(&group.id, &option.id),
                    id: option.id,
                    label: option.label,
                })
                .collect(),
            id: group.id,
            label: group.label,
            slots: group.slots,
        })
        .collect();
    let issues = match &creation.derivation {
        Some(Derivation::Incomplete { issues }) => {
            issues.iter().map(|issue| issue.sentence.clone()).collect()
        }
        _ => Vec::new(),
    };
    let sheet = creation
        .hero
        .as_ref()
        .and_then(|hero| HeroRules::sheet(hero, &creation.draft).ok())
        .map(|sheet| sheet_view(&sheet));
    let class_id = picks
        .get("class")
        .map(String::as_str)
        .or_else(|| creation.hero.as_ref().map(|hero| hero.class.as_str()));
    let key_abilities = class_key_abilities(class_id);
    let point_buy = point_buy_meta(&picks);
    let backstory_sparks = backstory_sparks(picks.get("background").map(String::as_str));
    CreationView {
        state: state_of(creation.state),
        hero: creation.hero.as_ref().map(|hero| BuildHero {
            name: hero.name.clone(),
            species: hero.species.clone(),
            class: hero.class.clone(),
            portrait: hero.portrait.clone(),
        }),
        picks,
        groups,
        issues,
        sheet,
        backstory: Default::default(),
        base_backstory: Default::default(),
        revision: 0,
        account_id: None,
        pack: Default::default(),
        key_abilities,
        point_buy,
        backstory_sparks,
    }
}
