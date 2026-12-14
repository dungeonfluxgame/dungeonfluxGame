//! The hero build screens and the Hero and Roll pages: what each shows and what each tap sends.
use std::collections::BTreeMap;

use super::build::{
    AbilityBarMode, BackstoryCue, BuildInput, BuildPart, BuildTap, BuildUi, CreatorBlock,
    CreatorDrawer, SkillRowState, build_panels,
};
use super::creation::{
    BackstorySpark, BuildGroup, BuildHero, BuildOption, BuildState, CreationView, PointBuyMeta,
};
use super::sheet::{hero_page, roll_page};
use super::wire::{HeroSheetView, SeatPages, SheetAbility, SheetMark, SheetSkill};
use crate::phone_kit::page::Block;

fn option(id: &str, label: &str) -> BuildOption {
    BuildOption {
        id: id.to_owned(),
        label: label.to_owned(),
        not_in_play: None,
        detail: None,
        impact: None,
        tags: Vec::new(),
    }
}

fn group(id: &str, slots: &[&str], options: Vec<BuildOption>) -> BuildGroup {
    BuildGroup {
        id: id.to_owned(),
        label: id.to_owned(),
        because: Some("Because.".to_owned()),
        slots: slots.iter().map(|slot| (*slot).to_owned()).collect(),
        options,
    }
}

fn sheet() -> HeroSheetView {
    HeroSheetView {
        species: "Human".to_owned(),
        class: "Fighter".to_owned(),
        background: "Soldier".to_owned(),
        alignment: "Lawful Good".to_owned(),
        level: 1,
        hit_points: 12,
        armor_class: 17,
        armor_note: "Chain Mail 16, Defense +1.".to_owned(),
        speed_feet: Some(30),
        size: Some("Medium".to_owned()),
        initiative: 4,
        passive_perception: 12,
        proficiency_bonus: 2,
        abilities: vec![SheetAbility {
            key: "str".to_owned(),
            roll_key: "strength".to_owned(),
            name: "Strength".to_owned(),
            score: 17,
            modifier: 3,
            save: 5,
            save_proficient: true,
        }],
        skills: vec![
            SheetSkill {
                key: "athletics".to_owned(),
                name: "Athletics".to_owned(),
                ability: "Strength".to_owned(),
                bonus: 5,
                source: Some("Soldier background".to_owned()),
                disadvantage: None,
                expertise: false,
            },
            SheetSkill {
                key: "arcana".to_owned(),
                name: "Arcana".to_owned(),
                ability: "Intelligence".to_owned(),
                bonus: -1,
                source: None,
                disadvantage: None,
                expertise: false,
            },
        ],
        attacks: Vec::new(),
        features: Vec::new(),
        feats: vec!["Alert (Human Versatile)".to_owned()],
        languages: vec!["Common".to_owned()],
        tools: Vec::new(),
        equipment: vec!["Chain Mail".to_owned()],
        coins_gp: 18,
        current_hp: Some(9),
        temp_hp: 0,
        hit_dice: Some("1 of 1 d10".to_owned()),
        uses: Vec::new(),
        spellcasting: None,
        backstory: Default::default(),
        base_backstory: Default::default(),
        revision: 0,
        account_id: None,
        pack: Default::default(),
        marks: vec![SheetMark {
            subject: "Weapon Mastery".to_owned(),
            note: "Fighter: Weapon Mastery is not in play yet.".to_owned(),
        }],
    }
}

fn view() -> CreationView {
    CreationView {
        state: BuildState::Reviewing,
        hero: Some(BuildHero {
            name: "Mara".to_owned(),
            species: "human".to_owned(),
            class: "fighter".to_owned(),
            portrait: None,
        }),
        picks: BTreeMap::from([
            ("background".to_owned(), "soldier".to_owned()),
            ("ability-method".to_owned(), "standard-array".to_owned()),
            ("strength".to_owned(), "15".to_owned()),
            ("dexterity".to_owned(), "14".to_owned()),
            ("class-skill-1".to_owned(), "survival".to_owned()),
        ]),
        groups: vec![
            BuildGroup {
                options: vec![
                    option("soldier", "Soldier"),
                    BuildOption {
                        not_in_play: Some("Not printed in the SRD.".to_owned()),
                        ..option("farmer", "Farmer")
                    },
                ],
                ..group("background", &["background"], Vec::new())
            },
            group(
                "ability-scores",
                &["strength", "dexterity"],
                vec![option("15", "15"), option("14", "14")],
            ),
            group(
                "class-skills",
                &["class-skill-1", "class-skill-2"],
                vec![option("survival", "Survival"), option("history", "History")],
            ),
        ],
        issues: Vec::new(),
        sheet: Some(sheet()),
        backstory: Default::default(),
        base_backstory: Default::default(),
        revision: 0,
        account_id: None,
        pack: Default::default(),
        key_abilities: vec!["strength".to_owned(), "dexterity".to_owned()],
        point_buy: None,
        backstory_sparks: vec![
            BackstorySpark {
                label: "Broken banner".to_owned(),
                prompt: "last survivor of a frontier watch company".to_owned(),
            },
            BackstorySpark {
                label: "Sworn debt".to_owned(),
                prompt: "owes a steep favor to a harbor captain".to_owned(),
            },
        ],
    }
}

fn panels_of(view: &CreationView, ui: &BuildUi) -> Vec<Block> {
    build_panels(&BuildInput {
        view: Some(view),
        ui,
        scene: None,
    })
    .blocks
}

#[test]
fn a_build_tap_reads_back_from_its_action() {
    for tap in [
        BuildTap::Open(None),
        BuildTap::Open(Some(BuildPart::Skills)),
        BuildTap::SelectAbility("charisma".to_owned()),
        BuildTap::BackstorySpark(2),
        BuildTap::BackstoryCue(BackstoryCue::Goal),
        BuildTap::ToggleDrawer(CreatorDrawer::SaveAndShare),
        BuildTap::Surprise,
        BuildTap::Submit,
        BuildTap::EditLook,
        BuildTap::SwitchHero,
        BuildTap::Pick {
            set: vec![
                ("strength".to_owned(), "14".to_owned()),
                ("dexterity".to_owned(), "15".to_owned()),
            ],
            clear: vec!["class-skill-2".to_owned()],
        },
    ] {
        assert_eq!(BuildTap::from_action(&tap.action()), Some(tap));
    }
    assert_eq!(BuildTap::from_action("pages:bag"), None);
    assert_eq!(BuildTap::from_action("build:open-cooking"), None);
}

#[test]
fn the_review_sheet_shows_the_numbers_each_part_to_change_the_marks_and_ready() {
    let blocks = panels_of(&view(), &BuildUi::default());
    assert!(blocks.iter().any(|block| matches!(
        block,
        Block::Creator(CreatorBlock::VitalsBar { items })
            if items.iter().any(|cell| cell.label == "AC" && cell.value == "17")
    )));
    let items: Vec<_> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::Creator(CreatorBlock::ReviewList { items }) => Some(items.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let background = &items[0];
    assert_eq!(background.title, "Background");
    assert_eq!(background.summary.as_deref(), Some("Soldier"));
    assert_eq!(
        background.action,
        BuildTap::Open(Some(BuildPart::Background)).action()
    );
    assert!(items.iter().any(|item| {
        item.title == "Skills and tools"
            && item
                .badge
                .as_ref()
                .is_some_and(|mark| mark.text.contains("to choose"))
    }));
    assert!(blocks.iter().any(|block| matches!(
        block,
        Block::Creator(CreatorBlock::Banner { text, .. })
            if text.starts_with("Not in play yet: Fighter")
    )));
    let panels = build_panels(&BuildInput {
        scene: None,
        view: Some(&view()),
        ui: &BuildUi::default(),
    });
    assert_eq!(panels.buttons[0].action, Some(BuildTap::Submit.action()));
    assert!(panels.buttons[0].enabled);
}

#[test]
fn first_load_problem_shows_notice_instead_of_endless_loading() {
    let ui = BuildUi {
        problem: Some("The catalog changed.".to_owned()),
        ..BuildUi::default()
    };
    let panels = build_panels(&BuildInput {
        scene: None,
        view: None,
        ui: &ui,
    });
    assert!(panels.loading.is_none());
    assert!(panels.blocks.iter().any(|block| matches!(
        block,
        Block::Creator(CreatorBlock::Banner { text, .. }) if text == "The catalog changed."
    )));
}

#[test]
fn a_design_only_background_is_offered_with_its_mark_and_the_chosen_one_is_lit() {
    let ui = BuildUi {
        part: Some(BuildPart::Background),
        ..BuildUi::default()
    };
    let blocks = panels_of(&view(), &ui);
    let cards = blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::OptionCards { cards }) => Some(cards.clone()),
            _ => None,
        })
        .expect("backgrounds are option cards");
    assert!(cards[0].selected);
    assert!(cards[1].badge.is_some());
    assert_eq!(
        cards[1].action,
        Some(
            BuildTap::Pick {
                set: vec![("background".to_owned(), "farmer".to_owned())],
                clear: Vec::new(),
            }
            .action()
        )
    );
}

#[test]
fn a_standard_array_score_taken_from_another_ability_swaps_the_two() {
    let ui = BuildUi {
        part: Some(BuildPart::Abilities),
        focused_ability: Some("strength".to_owned()),
        ..BuildUi::default()
    };
    let blocks = panels_of(&view(), &ui);
    let pool = blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::AbilityBar {
                mode: AbilityBarMode::StandardArray { pool, .. },
                ..
            }) => Some(pool.clone()),
            _ => None,
        })
        .expect("standard array pool");
    assert_eq!(pool[0].sub.as_deref(), Some("STR"));
    assert_eq!(pool[1].sub.as_deref(), Some("DEX"));
    assert_eq!(
        pool[1].action,
        Some(
            BuildTap::Pick {
                set: vec![
                    ("strength".to_owned(), "14".to_owned()),
                    ("dexterity".to_owned(), "15".to_owned()),
                ],
                clear: Vec::new(),
            }
            .action()
        )
    );
    // P0-1 regression check: Strength row resolves SheetAbility by roll_key and shows score + mod.
    let rows = blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::AbilityMatrix { rows }) => Some(rows.clone()),
            _ => None,
        })
        .expect("ability matrix");
    assert!(
        rows[0].formula.contains("17 (+3)"),
        "expected host score+mod in formula, got {}",
        rows[0].formula
    );
    assert!(rows[0].key_for_class);
}

#[test]
fn a_skill_chip_fills_the_first_empty_slot_and_a_chosen_one_is_taken_back() {
    let ui = BuildUi {
        part: Some(BuildPart::Skills),
        ..BuildUi::default()
    };
    let blocks = panels_of(&view(), &ui);
    let skills = blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::SkillList { rows }) => Some(rows.clone()),
            _ => None,
        })
        .expect("skill rows");
    assert_eq!(skills[0].state, SkillRowState::Picked);
    assert_eq!(
        skills[0].action,
        Some(
            BuildTap::Pick {
                set: Vec::new(),
                clear: vec!["class-skill-1".to_owned()],
            }
            .action()
        )
    );
    assert_eq!(skills[1].state, SkillRowState::Available);
    assert_eq!(
        skills[1].action,
        Some(
            BuildTap::Pick {
                set: vec![("class-skill-2".to_owned(), "history".to_owned())],
                clear: Vec::new(),
            }
            .action()
        )
    );
}

#[test]
fn the_build_waits_for_the_host_before_it_shows_anything() {
    let panels = build_panels(&BuildInput {
        view: None,
        ui: &BuildUi::default(),
        scene: Some("room.png"),
    });
    assert!(panels.loading.is_some());
    assert_eq!(panels.scene.as_deref(), Some("room.png"));
}

#[test]
fn the_hero_and_roll_pages_draw_the_sheet_and_say_so_without_one() {
    let pages = SeatPages {
        sheet: Some(sheet()),
        ..SeatPages::default()
    };
    let hero = hero_page(&pages, "Mara", None);
    assert!(hero.blocks.iter().any(|block| matches!(
        block,
        Block::Stats { stats }
            if stats.iter().any(|stat| stat.label == "Hit points" && stat.value == "9 / 12")
    )));
    assert!(hero.blocks.iter().any(|block| matches!(
        block,
        Block::Notice { text, .. } if text.contains("Weapon Mastery")
    )));
    let roll = roll_page(&pages, None, None);
    let first = roll
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Rows { rows } => rows.first().cloned(),
            _ => None,
        })
        .expect("the checks are lines");
    assert_eq!(
        (first.label.as_str(), first.value.as_deref()),
        ("Athletics", Some("+5"))
    );
    assert!(
        hero_page(&SeatPages::default(), "Mara", None)
            .empty
            .is_some()
    );
}

#[test]
fn a_roll_tap_names_its_check_and_reads_back() {
    use crate::seat::wire::SeatCheck;
    for check in [
        SeatCheck::Skill {
            skill: "animal_handling".to_owned(),
        },
        SeatCheck::Save {
            ability: "str".to_owned(),
        },
        SeatCheck::Ability {
            ability: "dex".to_owned(),
        },
    ] {
        assert_eq!(
            super::sheet::roll_of(&super::sheet::roll_action(&check)),
            Some(check)
        );
    }
    assert_eq!(super::sheet::roll_of("roll:skill:"), None);
    assert_eq!(super::sheet::roll_of("build:open"), None);
}

#[test]
fn every_check_on_the_roll_page_is_tappable_and_the_answer_shows_above_them() {
    use super::sheet::{RollShown, roll_action};
    use crate::fixture::RollOutcome;
    use crate::seat::wire::{SeatCheck, SeatRolled};
    let pages = SeatPages {
        sheet: Some(sheet()),
        ..SeatPages::default()
    };
    let shown = RollShown::Rolled {
        check: "Athletics check".to_owned(),
        rolled: SeatRolled::Rolled {
            roll: 12,
            modifier: 5,
            total: 17,
            dc: Some(15),
            outcome: Some(RollOutcome::Success),
        },
    };
    let panels = roll_page(&pages, Some(&shown), None);
    assert!(panels.blocks.iter().any(|block| matches!(
        block,
        Block::Stats { stats }
            if stats[0].sub.as_deref() == Some("12 + 5 = 17 against 15")
    )));
    assert!(panels.blocks.iter().any(|block| matches!(
        block,
        Block::Notice { text, .. } if text == "Success"
    )));
    let rows: Vec<_> = panels
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Rows { rows } => Some(rows.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(rows.iter().all(|row| row.action.is_some()));
    assert_eq!(
        rows[0].action,
        Some(roll_action(&SeatCheck::Skill {
            skill: "athletics".to_owned()
        }))
    );
    assert!(rows.iter().any(|row| row.action
        == Some(roll_action(&SeatCheck::Save {
            ability: "str".to_owned()
        }))));
    let told = RollShown::Rolled {
        check: "Arcana check".to_owned(),
        rolled: SeatRolled::NotCalled {
            reason: "nothing_to_learn".to_owned(),
        },
    };
    assert!(
        roll_page(&pages, Some(&told), None)
            .blocks
            .iter()
            .any(|block| matches!(
                block,
                Block::Notice { text, .. } if text.contains("nothing to learn")
            ))
    );
}

/// Every line of the Roll page, in order.
fn roll_rows(panels: &crate::phone_kit::PhonePanels) -> Vec<crate::phone_kit::page::Row> {
    panels
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Rows { rows } => Some(rows.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn the_called_roll_leads_the_roll_page_and_marks_its_check_with_the_act_pages_roll() {
    use crate::fixture::{RollMode, RollTarget};
    use crate::seat::screen::SeatTap;
    use crate::seat::wire::PendingRoll;
    let pages = SeatPages {
        sheet: Some(sheet()),
        ..SeatPages::default()
    };
    let called = |kind: &str, ability: Option<&str>, skill: Option<&str>| PendingRoll {
        roll_id: "roll-7".to_owned(),
        title: "Athletics, Strength".to_owned(),
        kind: kind.to_owned(),
        ability: ability.map(str::to_owned),
        skill: skill.map(str::to_owned),
        mode: RollMode::Disadvantage,
        target: Some(RollTarget {
            label: "DC".to_owned(),
            value: 15,
        }),
    };
    let marked = |rows: &[crate::phone_kit::page::Row]| {
        rows.iter()
            .filter(|row| row.mark.as_ref().is_some_and(|mark| mark.text == "Called"))
            .map(|row| (row.label.clone(), row.action.clone()))
            .collect::<Vec<_>>()
    };
    let roll = Some(SeatTap::Roll.action());

    let skill = called("ability_check", Some("strength"), Some("athletics"));
    let rows = roll_rows(&roll_page(&pages, None, Some(&skill)));
    assert_eq!(
        (
            rows[0].label.as_str(),
            rows[0].value.as_deref(),
            rows[0].because.as_deref()
        ),
        ("Athletics, Strength", Some("DC 15"), Some("Disadvantage"))
    );
    assert_eq!(
        marked(&rows),
        [("Athletics, Strength".to_owned(), roll.clone())]
    );
    assert!(
        rows.iter()
            .any(|row| row.label == "Athletics" && row.action == roll),
        "matching Athletics skill row triggers the called roll without duplicating 'Called'"
    );

    let save = called("saving_throw", Some("strength"), None);
    let rows = roll_rows(&roll_page(&pages, None, Some(&save)));
    assert_eq!(
        marked(&rows).len(),
        1,
        "only the called hero row carries the Called badge"
    );
    assert!(
        rows.iter()
            .filter(|row| row.label == "Strength")
            .any(|row| row.action == roll && row.value.as_deref() == Some("+5"))
    );

    // An attack is no check of the sheet's: only the call's own line is marked.
    let attack = called("melee_attack", None, None);
    assert_eq!(
        marked(&roll_rows(&roll_page(&pages, None, Some(&attack)))).len(),
        1
    );
    assert!(marked(&roll_rows(&roll_page(&pages, None, None))).is_empty());
}

#[test]
fn a_skill_the_worn_armour_hampers_shows_its_disadvantage() {
    let mut hampered = sheet();
    hampered.skills[0].disadvantage = Some("Chain Mail".to_owned());
    let pages = SeatPages {
        sheet: Some(hampered),
        ..SeatPages::default()
    };
    let rows = roll_rows(&roll_page(&pages, None, None));
    let athletics = rows
        .iter()
        .find(|row| row.label == "Athletics")
        .expect("the skill's line");
    assert_eq!(
        (
            athletics.mark.as_ref().map(|mark| mark.text.as_str()),
            athletics.because.as_deref()
        ),
        (
            Some("Disadvantage"),
            Some("STR · Disadvantage (Chain Mail)")
        )
    );
}

#[test]
fn the_hero_page_lists_spells_with_cast_slots_left_and_marks_expertise() {
    use super::screens::PageTap;
    use super::wire::{SheetSlots, SheetSpell, SheetSpellcasting};
    let spell = |id: &str, level: u8, ritual: bool, prepared: bool| SheetSpell {
        id: id.to_owned(),
        source: "class".to_owned(),
        grant: "class~int~-".to_owned(),
        name: id.to_owned(),
        level,
        school: "Divination".to_owned(),
        ritual,
        concentration: false,
        prepared,
        counted: level > 0 && prepared,
        granted_by: None,
        ability: None,
        restriction: None,
        casting_time: "Action".to_owned(),
        range: "Self".to_owned(),
        duration: "Instantaneous".to_owned(),
        summary: String::new(),
    };
    let mut sheet = sheet();
    sheet.skills[0].expertise = true;
    sheet.spellcasting = Some(SheetSpellcasting {
        ability: "Intelligence".to_owned(),
        save_dc: 13,
        attack_bonus: 5,
        prepared_max: 4,
        casting_available: true,
        spells: vec![
            spell("detect_magic", 1, true, false),
            spell("light", 0, false, true),
            spell("sleep", 1, false, false),
        ],
        slots: vec![SheetSlots {
            level: 1,
            left: 0,
            maximum: 2,
        }],
    });
    let pages = SeatPages {
        sheet: Some(sheet),
        ..SeatPages::default()
    };
    let hero = hero_page(&pages, "Mara", Some("No slot of that level is left."));
    let rows: Vec<_> = hero
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Rows { rows } => Some(rows.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let row = |label: &str| {
        rows.iter()
            .find(|row| row.label == label)
            .unwrap_or_else(|| panic!("{label} is listed"))
    };
    assert_eq!(
        row("Athletics")
            .mark
            .as_ref()
            .map(|mark| mark.text.as_str()),
        Some("Expertise")
    );
    // A cantrip is cast at level 0; an unprepared ritual is cast only as a ritual, from its own
    // line.
    assert_eq!(row("light").value.as_deref(), Some("Cantrip"));
    assert_eq!(
        row("light").action,
        Some(
            PageTap::Cast {
                spell: "light".to_owned(),
                level: 0,
                ritual: false,
                source: "class~int~-".to_owned(),
            }
            .action()
        )
    );
    assert_eq!(
        row("detect_magic")
            .mark
            .as_ref()
            .map(|mark| mark.text.as_str()),
        Some("Ritual")
    );
    assert!(row("detect_magic").action.is_none());
    assert_eq!(
        row("detect_magic as a ritual").action,
        Some(
            PageTap::Cast {
                spell: "detect_magic".to_owned(),
                level: 1,
                ritual: true,
                source: "class~int~-".to_owned(),
            }
            .action()
        )
    );
    assert!(row("sleep").action.is_none());
    let slots = hero.blocks.iter().find_map(|block| match block {
        Block::Stats { stats } => stats.iter().find(|stat| stat.label == "Level 1 slots"),
        _ => None,
    });
    let slots = slots.expect("the slots are shown");
    assert_eq!(slots.value, "0 / 2");
    assert!(slots.spent);
    assert!(hero.blocks.iter().any(|block| matches!(
        block,
        Block::Notice { text, .. } if text == "No slot of that level is left."
    )));
    for ritual in [false, true] {
        let tap = PageTap::Cast {
            spell: "magic_missile".to_owned(),
            level: 1,
            ritual,
            source: "class".to_owned(),
        };
        assert_eq!(PageTap::from_action(&tap.action()), Some(tap));
    }
}

#[test]
fn class_picks_open_as_their_own_part_and_a_spellbook_reads_one_spell_to_a_line() {
    let spell = |id: &str, detail: &str| BuildOption {
        detail: Some(detail.to_owned()),
        ..option(id, id)
    };
    let mut view = view();
    view.groups.push(group(
        "spellbook",
        &["spellbook-1", "spellbook-2"],
        vec![
            spell("alarm", "Level 1 · Abjuration · ritual · A ward."),
            spell("sleep", "Level 1 · Enchantment · Creatures fall asleep."),
        ],
    ));
    view.picks
        .insert("spellbook-1".to_owned(), "sleep".to_owned());
    view.groups.push(group(
        "prepared-spells",
        &["prepared-1"],
        vec![spell("alarm", "A ward."), spell("sleep", "Sleep.")],
    ));
    view.picks
        .insert("prepared-1".to_owned(), "sleep".to_owned());
    let review = panels_of(&view, &BuildUi::default());
    // A prepared spell is a spellbook spell: each list under its own label, never one list that
    // names it twice (F58).
    let class_line = review
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::ReviewList { items }) => items
                .iter()
                .find(|item| item.title == "Class features")
                .and_then(|item| item.summary.clone()),
            _ => None,
        })
        .expect("the class line");
    assert_eq!(class_line, "spellbook: sleep · prepared-spells: sleep");
    let part = panels_of(
        &view,
        &BuildUi {
            part: Some(BuildPart::Class),
            ..BuildUi::default()
        },
    );
    let rows = part
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::SkillList { rows }) => Some(rows),
            _ => None,
        })
        .expect("the spellbook is a list");
    assert_eq!(
        rows[0].detail.as_deref(),
        Some("Level 1 · Abjuration · ritual · A ward.")
    );
    // The free slot takes the new pick; the chosen one is taken back.
    assert_eq!(
        rows[0].action,
        Some(
            BuildTap::Pick {
                set: vec![("spellbook-2".to_owned(), "alarm".to_owned())],
                clear: Vec::new(),
            }
            .action()
        )
    );
    assert_eq!(rows[1].state, SkillRowState::Picked);
    assert_eq!(
        rows[1].action,
        Some(
            BuildTap::Pick {
                set: Vec::new(),
                clear: vec!["spellbook-1".to_owned()],
            }
            .action()
        )
    );
}

#[test]
fn a_full_multi_pick_group_never_replaces_a_pick_and_says_how_many_are_chosen() {
    let cantrip = |id: &str| BuildOption {
        detail: Some(format!("Cantrip · {id}")),
        ..option(id, id)
    };
    let mut view = view();
    view.groups.push(group(
        "cantrips",
        &["cantrip-1", "cantrip-2", "cantrip-3"],
        vec![
            cantrip("light"),
            cantrip("mage-hand"),
            cantrip("prestidigitation"),
            cantrip("ray-of-frost"),
        ],
    ));
    let ui = BuildUi {
        part: Some(BuildPart::Class),
        ..BuildUi::default()
    };
    let head_badge = |blocks: &[Block]| {
        blocks
            .iter()
            .find_map(|block| match block {
                Block::Creator(CreatorBlock::SectionHead {
                    title,
                    badge: Some(mark),
                    ..
                }) if title == "cantrips" => Some(mark.text.clone()),
                _ => None,
            })
            .expect("the group has a counter badge")
    };
    let rows = |blocks: &[Block]| {
        blocks
            .iter()
            .find_map(|block| match block {
                Block::Creator(CreatorBlock::SkillList { rows }) => Some(rows.clone()),
                _ => None,
            })
            .expect("the cantrips are a list")
    };
    // Two of three chosen, the middle slot empty: a pick fills that slot, not the last.
    view.picks
        .insert("cantrip-1".to_owned(), "mage-hand".to_owned());
    view.picks
        .insert("cantrip-3".to_owned(), "prestidigitation".to_owned());
    let blocks = panels_of(&view, &ui);
    assert_eq!(head_badge(&blocks), "2 of 3 chosen");
    assert_eq!(
        rows(&blocks)[0].action,
        Some(
            BuildTap::Pick {
                set: vec![("cantrip-2".to_owned(), "light".to_owned())],
                clear: Vec::new(),
            }
            .action()
        )
    );
    // Full: no pick replaces another; a chosen one is taken back from exactly its slot.
    view.picks
        .insert("cantrip-2".to_owned(), "ray-of-frost".to_owned());
    let blocks = panels_of(&view, &ui);
    assert_eq!(head_badge(&blocks), "3 of 3 · Ready");
    let full = rows(&blocks);
    assert_eq!(full[0].state, SkillRowState::Locked);
    assert!(full[0].action.is_none());
    assert_eq!(
        full[2].action,
        Some(
            BuildTap::Pick {
                set: Vec::new(),
                clear: vec!["cantrip-3".to_owned()],
            }
            .action()
        )
    );
    // Full class skills also lock unpicked rows.
    view.picks
        .insert("class-skill-2".to_owned(), "history".to_owned());
    view.picks
        .insert("class-skill-1".to_owned(), "survival".to_owned());
    let mut skills = view.clone();
    skills.groups[2].options.push(option("arcana", "Arcana"));
    let skill_ui = BuildUi {
        part: Some(BuildPart::Skills),
        ..BuildUi::default()
    };
    let skill_rows = panels_of(&skills, &skill_ui)
        .into_iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::SkillList { rows }) => Some(rows),
            _ => None,
        })
        .expect("skill rows");
    assert_eq!(skill_rows[2].state, SkillRowState::Locked);
    assert!(skill_rows[2].action.is_none());
}

#[test]
fn the_last_roll_is_a_full_card_only_while_the_screen_shows_it_and_nothing_is_asked() {
    use super::sheet::{roll_card_up, roll_summary};
    use crate::fixture::{RollTarget, RollView};
    let roll: RollView = serde_json::from_value(serde_json::json!({
        "id": "roll-7",
        "title": "History",
        "kind": "skill_check",
        "dice": [{"sides": 20, "face": 15, "role": "test"}],
        "modifiers": [{"label": "INT", "value": 2}],
        "total": 17,
        "outcome": "success"
    }))
    .expect("a roll");
    let roll = RollView {
        target: Some(RollTarget {
            label: "DC".to_owned(),
            value: 10,
        }),
        ..roll
    };
    assert!(roll_card_up(false, &roll, Some("roll-7")));
    assert!(
        !roll_card_up(true, &roll, Some("roll-7")),
        "a new question comes first"
    );
    assert!(
        !roll_card_up(false, &roll, None),
        "the screen let the card go"
    );
    assert!(!roll_card_up(false, &roll, Some("roll-8")));
    assert_eq!(roll_summary(&roll), "History 17 vs DC 10: success");
}

#[test]
fn a_table_that_cannot_apply_a_cast_lists_spells_without_cast_buttons_and_says_so() {
    use super::wire::{SheetSlots, SheetSpell, SheetSpellcasting};
    let spell = |id: &str, level: u8, ritual: bool| SheetSpell {
        id: id.to_owned(),
        source: "class".to_owned(),
        grant: "class~int~-".to_owned(),
        name: id.to_owned(),
        level,
        school: "Divination".to_owned(),
        ritual,
        concentration: false,
        prepared: true,
        counted: level > 0,
        granted_by: None,
        ability: None,
        restriction: None,
        casting_time: "Action".to_owned(),
        range: "Self".to_owned(),
        duration: "Instantaneous".to_owned(),
        summary: String::new(),
    };
    let mut sheet = sheet();
    sheet.spellcasting = Some(SheetSpellcasting {
        ability: "Intelligence".to_owned(),
        save_dc: 13,
        attack_bonus: 5,
        prepared_max: 1,
        casting_available: false,
        spells: vec![spell("light", 0, false), spell("detect_magic", 1, true)],
        slots: vec![SheetSlots {
            level: 1,
            left: 2,
            maximum: 2,
        }],
    });
    let pages = SeatPages {
        sheet: Some(sheet),
        ..SeatPages::default()
    };
    let hero = hero_page(&pages, "Mara", None);
    let rows: Vec<_> = hero
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Rows { rows } => Some(rows.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let spells: Vec<_> = rows
        .iter()
        .filter(|row| row.label.starts_with("light") || row.label.starts_with("detect_magic"))
        .collect();
    assert_eq!(spells.len(), 2, "no 'as a ritual' row: {spells:?}");
    for row in spells {
        assert!(
            row.action.is_none() && row.change.is_none(),
            "{}",
            row.label
        );
        assert!(
            row.because
                .as_deref()
                .is_some_and(|text| text.contains("not available at this table yet")),
            "{}",
            row.label
        );
    }
}

#[test]
fn point_buy_shows_live_budget_steppers_affordability_guard_and_inline_bonuses() {
    let mut view = view();
    view.picks
        .insert("ability-method".to_owned(), "point-buy".to_owned());
    view.picks
        .insert("ability-increase".to_owned(), "two-and-one".to_owned());
    view.picks.insert("strength".to_owned(), "15".to_owned());
    view.picks.insert("dexterity".to_owned(), "14".to_owned());
    view.picks
        .insert("constitution".to_owned(), "13".to_owned());
    view.picks
        .insert("intelligence".to_owned(), "10".to_owned());
    view.picks.insert("wisdom".to_owned(), "10".to_owned());
    view.picks.insert("charisma".to_owned(), "8".to_owned());
    view.picks
        .insert("increase-two".to_owned(), "strength".to_owned());
    view.picks
        .insert("increase-one".to_owned(), "constitution".to_owned());
    view.point_buy = Some(PointBuyMeta {
        budget: 27,
        spent: 26,
        remaining: 1,
        costs: vec![
            (8, 0),
            (9, 1),
            (10, 2),
            (11, 3),
            (12, 4),
            (13, 5),
            (14, 7),
            (15, 9),
        ],
    });
    view.groups.retain(|group| group.id != "ability-scores");
    view.groups.push(group(
        "ability-scores",
        &[
            "strength",
            "dexterity",
            "constitution",
            "intelligence",
            "wisdom",
            "charisma",
        ],
        vec![
            option("8", "8"),
            option("9", "9"),
            option("10", "10"),
            option("11", "11"),
            option("12", "12"),
            option("13", "13"),
            option("14", "14"),
            option("15", "15"),
        ],
    ));
    view.groups.push(BuildGroup {
        label: "Increase one by 2 and another by 1".to_owned(),
        ..group(
            "increases",
            &["increase-two", "increase-one"],
            vec![
                option("strength", "Strength"),
                option("dexterity", "Dexterity"),
                option("constitution", "Constitution"),
            ],
        )
    });

    let panels = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi {
            part: Some(BuildPart::Abilities),
            ..BuildUi::default()
        },
        scene: None,
    });

    // Live budget bar reflects host PointBuyMeta (1 of 27 left).
    assert!(panels.blocks.iter().any(|block| matches!(
        block,
        Block::Creator(CreatorBlock::AbilityBar {
            mode: AbilityBarMode::PointBuy {
                remaining: 1,
                budget: 27,
                ..
            },
            ..
        })
    )));

    let rows = panels
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::AbilityMatrix { rows }) => Some(rows),
            _ => None,
        })
        .expect("ability matrix");

    // Strength (15, +2 bonus) shows Base -> +Bonus -> Final (Mod), max bound disables +.
    assert_eq!(rows[0].formula, "15 · +2 → 17 (+3)");
    assert!(rows[0].inc_action.is_none(), "+ disabled at max 15");
    assert!(rows[0].dec_action.is_some());
    assert!(rows[0].bonus.as_ref().is_some_and(|b| b.two_active));

    // Dexterity (14 -> 15 costs 2pt, only 1pt left): + is disabled so over-budget is impossible!
    assert_eq!(rows[1].inc_cost.as_deref(), Some("2pt"));
    assert!(
        rows[1].inc_action.is_none(),
        "+ must be disabled when step cost exceeds remaining budget"
    );

    // Intelligence (10 -> 11 costs 1pt, 1pt left): + is affordable and enabled.
    assert_eq!(rows[3].inc_cost.as_deref(), Some("1pt"));
    assert!(rows[3].inc_action.is_some());
    // Ineligible ability shows no background bonus toggles.
    assert!(rows[3].bonus.is_none());

    // Charisma (8, min bound): - is disabled.
    assert!(rows[5].dec_action.is_none(), "- disabled at min 8");

    // Guided dock has Overview + Next: Skills (primary CTA).
    assert_eq!(panels.buttons.len(), 2);
    assert_eq!(panels.buttons[0].label, "Overview");
    assert_eq!(panels.buttons[1].label, "Next: Skills");
}

#[test]
fn review_sheet_shows_tools_in_skills_and_tools_row() {
    let mut view = view();
    view.sheet
        .as_mut()
        .expect("sheet")
        .tools
        .push("Dragonchess".to_owned());
    let panels = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi::default(),
        scene: None,
    });
    let skills_row = panels
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::ReviewList { items }) => {
                items.iter().find(|item| item.title == "Skills and tools")
            }
            _ => None,
        })
        .expect("skills and tools row");
    let value = skills_row.summary.as_deref().expect("row summary");
    assert!(
        value.contains("Tools: Dragonchess"),
        "missing Tools line: {value}"
    );
}

#[test]
fn backstory_part_shows_two_layer_studio_sparks_cues_and_dock_actions() {
    let mut view = view();
    view.backstory = super::creation::HeroBackstory {
        quick: "A quick-hit summary of Mara.".to_owned(),
        details: "Longer manual backstory notes for Mara.".to_owned(),
    };
    let review = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi::default(),
        scene: None,
    });
    let backstory_row = review
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::ReviewList { items }) => {
                items.iter().find(|item| item.title == "Backstory")
            }
            _ => None,
        })
        .expect("backstory row on review");
    assert!(
        backstory_row
            .summary
            .as_deref()
            .is_some_and(|s| s.contains("A quick-hit summary of Mara."))
    );

    let editor = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi {
            part: Some(BuildPart::Backstory),
            ..BuildUi::default()
        },
        scene: None,
    });
    let studio = editor
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::BackstoryStudio(studio)) => Some(studio),
            _ => None,
        })
        .expect("backstory studio block");
    assert_eq!(studio.quick_value, "A quick-hit summary of Mara.");
    assert_eq!(
        studio.details_value,
        "Longer manual backstory notes for Mara."
    );
    assert_eq!(studio.generate_action, BuildTap::GenerateBackstory.action());
    assert_eq!(studio.sparks.len(), 2);
    assert_eq!(studio.cues.len(), 4);
    assert!(studio.saved && !studio.unsaved);
    assert_eq!(editor.buttons.len(), 2);
    assert_eq!(
        editor.buttons[0].action,
        Some(BuildTap::Open(None).action())
    );
    assert_eq!(
        editor.buttons[1].action,
        Some(BuildTap::SaveBackstory.action())
    );
}

#[test]
fn campaign_backstory_diff_offers_reset_and_promote_and_review_drawer_shows_account_and_pack() {
    use crate::look::wire::{HeroPack, PackStatus};
    let mut view = view();
    view.revision = 2;
    view.account_id = Some("cam@dungeonflux.com".to_owned());
    view.base_backstory = super::creation::HeroBackstory {
        quick: "Original base quick hit.".to_owned(),
        details: "Original base details.".to_owned(),
    };
    view.backstory = super::creation::HeroBackstory {
        quick: "Updated after the Ember Roads campaign.".to_owned(),
        details: "Original base details.".to_owned(),
    };
    view.pack = HeroPack {
        headshot: PackStatus::Ready {
            picture: "head-1.png".to_owned(),
        },
        sheet: PackStatus::Ready {
            picture: "ref-1.png".to_owned(),
        },
        ..HeroPack::default()
    };

    let editor = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi {
            part: Some(BuildPart::Backstory),
            ..BuildUi::default()
        },
        scene: None,
    });
    let studio = editor
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::BackstoryStudio(studio)) => Some(studio),
            _ => None,
        })
        .expect("backstory studio");
    let diff = studio.campaign_diff.as_ref().expect("campaign diff strip");
    assert_eq!(diff.reset_action, BuildTap::ResetBackstory.action());
    assert_eq!(diff.promote_action, BuildTap::PromoteBackstory.action());

    // Collapsed by default on review; expands when SaveAndShare drawer is open.
    let collapsed = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi::default(),
        scene: None,
    });
    assert!(collapsed.blocks.iter().any(|block| matches!(
        block,
        Block::Creator(CreatorBlock::DrawerToggle { open: false, summary, .. })
            if summary.contains("cam@dungeonflux.com")
    )));
    let expanded = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi {
            open_drawer: Some(CreatorDrawer::SaveAndShare),
            ..BuildUi::default()
        },
        scene: None,
    });
    assert!(expanded.blocks.iter().any(|block| matches!(
        block,
        Block::Strip { label, items }
            if label.contains("2 of 4 ready") && items.len() == 4
    )));
    assert!(expanded.blocks.iter().any(|block| matches!(
        block,
        Block::Creator(CreatorBlock::Banner { text, .. })
            if text.contains("cam@dungeonflux.com") && text.contains("rev 2")
    )));
}

#[test]
fn single_slot_radio_groups_never_clear_on_retap_and_always_allow_switching() {
    let mut view = view();
    view.groups.push(group(
        "ability-method",
        &["ability-method"],
        vec![
            option("standard-array", "Standard Array"),
            option("point-buy", "Point Buy"),
        ],
    ));
    view.groups.push(group(
        "ability-increase",
        &["ability-increase"],
        vec![
            option("two-and-one", "+2 and +1"),
            option("one-each", "+1 to all three"),
        ],
    ));
    view.picks
        .insert("ability-increase".to_owned(), "two-and-one".to_owned());

    let blocks = panels_of(
        &view,
        &BuildUi {
            part: Some(BuildPart::Abilities),
            ..BuildUi::default()
        },
    );
    let segments: Vec<_> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::Creator(CreatorBlock::SegmentBar { options, .. }) => Some(options.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(segments.len(), 2);
    assert!(segments[0][0].active);
    assert_eq!(
        segments[0][0].action,
        Some(
            BuildTap::Pick {
                set: vec![("ability-method".to_owned(), "standard-array".to_owned())],
                clear: Vec::new(),
            }
            .action()
        )
    );
    assert_eq!(
        segments[0][1].action,
        Some(
            BuildTap::Pick {
                set: vec![("ability-method".to_owned(), "point-buy".to_owned())],
                clear: Vec::new(),
            }
            .action()
        )
    );
    assert_eq!(
        segments[1][1].action,
        Some(
            BuildTap::Pick {
                set: vec![("ability-increase".to_owned(), "one-each".to_owned())],
                clear: Vec::new(),
            }
            .action()
        )
    );
}

#[test]
fn inline_background_bonus_toggles_are_explicit_and_never_silent() {
    let mut view = view();
    view.picks
        .insert("ability-increase".to_owned(), "two-and-one".to_owned());
    view.picks
        .insert("increase-two".to_owned(), "strength".to_owned());
    view.picks
        .insert("increase-one".to_owned(), "dexterity".to_owned());
    view.groups.push(BuildGroup {
        label: "Increase one by 2 and another by 1".to_owned(),
        ..group(
            "increases",
            &["increase-two", "increase-one"],
            vec![
                option("strength", "Strength"),
                option("dexterity", "Dexterity"),
            ],
        )
    });

    let blocks = panels_of(
        &view,
        &BuildUi {
            part: Some(BuildPart::Abilities),
            ..BuildUi::default()
        },
    );
    let rows = blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::AbilityMatrix { rows }) => Some(rows),
            _ => None,
        })
        .expect("ability matrix");
    let str_bonus = rows[0].bonus.as_ref().expect("strength eligible");
    assert!(str_bonus.two_active && !str_bonus.one_active);
    // Tapping active +2 clears increase-two explicitly.
    assert_eq!(
        str_bonus.two_action,
        Some(
            BuildTap::Pick {
                set: Vec::new(),
                clear: vec!["increase-two".to_owned()],
            }
            .action()
        )
    );
    // Tapping +2 on Dexterity (which holds +1) explicitly swaps +2 and +1.
    let dex_bonus = rows[1].bonus.as_ref().expect("dexterity eligible");
    assert!(dex_bonus.one_active);
    assert_eq!(
        dex_bonus.two_action,
        Some(
            BuildTap::Pick {
                set: vec![
                    ("increase-two".to_owned(), "dexterity".to_owned()),
                    ("increase-one".to_owned(), "strength".to_owned()),
                ],
                clear: Vec::new(),
            }
            .action()
        )
    );
}

#[test]
fn standard_array_handles_unassigned_slot_without_creating_duplicate_score() {
    let mut view = view();
    view.picks.remove("strength");
    view.picks.insert("dexterity".to_owned(), "14".to_owned());
    let blocks = panels_of(
        &view,
        &BuildUi {
            part: Some(BuildPart::Abilities),
            focused_ability: Some("strength".to_owned()),
            ..BuildUi::default()
        },
    );
    let pool = blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::AbilityBar {
                mode: AbilityBarMode::StandardArray { pool, .. },
                ..
            }) => Some(pool),
            _ => None,
        })
        .expect("standard array pool");
    assert_eq!(
        pool[1].action,
        Some(
            BuildTap::Pick {
                set: vec![
                    ("strength".to_owned(), "14".to_owned()),
                    ("dexterity".to_owned(), "15".to_owned()),
                ],
                clear: Vec::new(),
            }
            .action()
        )
    );
}

#[test]
fn backstory_editor_preserves_unsaved_drafts_across_busy_error_and_reopen() {
    use super::build::{BackstoryDraft, BuildBusyAction};
    let mut view = view();
    view.backstory = super::creation::HeroBackstory {
        quick: "Old server quick hit.".to_owned(),
        details: "Old server details.".to_owned(),
    };
    let ui = BuildUi {
        part: Some(BuildPart::Backstory),
        busy: true,
        busy_action: Some(BuildBusyAction::SaveBackstory),
        problem: None,
        notice: None,
        backstory_draft: BackstoryDraft {
            prompt: "ex-guard seeking redemption".to_owned(),
            quick: Some("Edited quick hit not yet saved.".to_owned()),
            details: Some("Edited manual details not yet saved.".to_owned()),
        },
        ..BuildUi::default()
    };
    let busy_panels = build_panels(&BuildInput {
        view: Some(&view),
        ui: &ui,
        scene: None,
    });
    let studio = busy_panels
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::BackstoryStudio(studio)) => Some(studio),
            _ => None,
        })
        .expect("backstory studio");
    assert_eq!(studio.prompt_value, "ex-guard seeking redemption");
    assert_eq!(studio.quick_value, "Edited quick hit not yet saved.");
    assert_eq!(studio.details_value, "Edited manual details not yet saved.");
    assert!(studio.unsaved);
    assert_eq!(busy_panels.buttons[1].label, "Saving...");
    assert!(!busy_panels.buttons[1].enabled);
    assert!(!studio.generate_enabled);

    // After error and navigating away/back, draft survives untouched.
    let reopened = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi {
            busy: false,
            busy_action: None,
            problem: Some("The table could not be reached. Try again.".to_owned()),
            ..ui
        },
        scene: None,
    });
    assert!(reopened.buttons.iter().all(|btn| btn.enabled));
    assert_eq!(reopened.buttons[1].label, "Save backstory");
    let studio = reopened
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::BackstoryStudio(studio)) => Some(studio),
            _ => None,
        })
        .expect("reopened studio");
    assert_eq!(studio.quick_value, "Edited quick hit not yet saved.");
    assert_eq!(studio.generate_label, "Reroll");
}

#[test]
fn skills_part_distinguishes_granted_background_skills_and_shows_live_modifier_previews() {
    let mut view = view();
    // Athletics is already granted by Soldier background on sheet(); Arcana is untrained (-1).
    view.groups[2] = group(
        "class-skills",
        &["class-skill-1", "class-skill-2"],
        vec![
            option("athletics", "Athletics"),
            option("arcana", "Arcana"),
            option("survival", "Survival"),
        ],
    );
    let blocks = panels_of(
        &view,
        &BuildUi {
            part: Some(BuildPart::Skills),
            ..BuildUi::default()
        },
    );
    let lists: Vec<_> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::Creator(CreatorBlock::SkillList { rows }) => Some(rows),
            _ => None,
        })
        .collect();
    assert_eq!(lists.len(), 2, "pickable skills + Already trained list");
    // Arcana is pickable and previews untrained (-1) -> trained (+1) using host proficiency_bonus.
    let arcana = lists[0]
        .iter()
        .find(|row| row.title == "Arcana")
        .expect("arcana pickable");
    assert_eq!(arcana.state, SkillRowState::Available);
    assert_eq!(arcana.ability.as_deref(), Some("INT"));
    assert_eq!(arcana.modifier.as_deref(), Some("-1 → +1"));
    // Athletics is granted by Background: shown in Already trained with no class-pick tap.
    let athletics = lists[1]
        .iter()
        .find(|row| row.title == "Athletics")
        .expect("athletics granted");
    assert_eq!(athletics.state, SkillRowState::Granted);
    assert!(athletics.action.is_none());
    assert_eq!(
        athletics.badge.as_ref().map(|m| m.text.as_str()),
        Some("Background")
    );
    assert_eq!(athletics.modifier.as_deref(), Some("+5"));
}

#[test]
fn background_screen_shows_structured_tags_single_story_card_and_backstory_link() {
    let mut view = view();
    view.groups[0] = BuildGroup {
        options: vec![
            BuildOption {
                detail: Some(
                    "Forged by military drills, watch duty, and battlefield camaraderie."
                        .to_owned(),
                ),
                tags: vec![
                    "Feat: Savage Attacker".to_owned(),
                    "Athletics".to_owned(),
                    "Intimidation".to_owned(),
                    "Gaming Set".to_owned(),
                ],
                ..option("soldier", "Soldier")
            },
            BuildOption {
                detail: Some(
                    "Spent years among dusty archives and forgotten manuscripts.".to_owned(),
                ),
                tags: vec![
                    "Feat: Magic Initiate (Wizard)".to_owned(),
                    "Arcana".to_owned(),
                    "History".to_owned(),
                ],
                ..option("sage", "Sage")
            },
        ],
        ..group("background", &["background"], Vec::new())
    };

    let panels = build_panels(&BuildInput {
        view: Some(&view),
        ui: &BuildUi {
            part: Some(BuildPart::Background),
            ..BuildUi::default()
        },
        scene: None,
    });
    let cards = panels
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::OptionCards { cards }) => Some(cards),
            _ => None,
        })
        .expect("background option cards");
    assert_eq!(cards.len(), 2);
    assert!(cards[0].tags.contains(&"Feat: Savage Attacker".to_owned()));
    assert!(cards[1].tags.contains(&"Arcana".to_owned()));
    assert_eq!(
        cards[0].badge.as_ref().map(|mark| mark.text.as_str()),
        Some("✓ Chosen")
    );
    // Description appears once in the chosen story card with a direct link to Backstory.
    let story = panels
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Creator(CreatorBlock::BackgroundStory {
                title,
                story,
                backstory_action,
            }) => Some((title, story, backstory_action)),
            _ => None,
        })
        .expect("chosen background story");
    assert!(story.0.contains("Soldier"));
    assert!(story.1.contains("military drills"));
    assert_eq!(
        story.2,
        &BuildTap::Open(Some(BuildPart::Backstory)).action()
    );
}
