//! Review hub screen, completion/summary formatters, hero-photo gallery strip, and Save & share
//! account drawer for the Character Creator (`pages::build`).

use super::super::creation::{BuildState, CreationView};
use super::blocks::{AbilityBadge, CreatorBlock, CreatorChip, ReviewItem, VitalCell};
use super::model::{ACCOUNT_FIELD_ID, BuildPart, BuildTap, BuildUi, CreatorDrawer};
use super::shared::{
    banner, button, clean_equipment_pick, is_key_ability, line_value, missing_slots_in_part,
    part_has_groups, picked, selected_option, signed, truncate_chars,
};
use crate::phone_kit::page::{Block, Mark};
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, PillTone};

fn groups_line(view: &CreationView, part: BuildPart) -> String {
    let chosen: Vec<String> = view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
        .filter_map(|group| {
            let picks: Vec<String> = picked(view, &group.id)
                .into_iter()
                .map(|pick| {
                    if part == BuildPart::Equipment {
                        clean_equipment_pick(view, &pick)
                    } else {
                        pick
                    }
                })
                .collect();
            if picks.is_empty() {
                None
            } else if part == BuildPart::Equipment {
                let joined = picks.join(", ");
                let is_gold_only = joined.ends_with("GP") && !joined.contains(',');
                let prefix = if group.id == "class-equipment" {
                    "Class"
                } else if group.id == "background-equipment" {
                    "Background"
                } else {
                    group.label.as_str()
                };
                if is_gold_only {
                    Some(format!("{prefix}: {joined} starting gold"))
                } else {
                    Some(format!("{prefix}: {joined}"))
                }
            } else {
                Some(format!("{}: {}", group.label, picks.join(", ")))
            }
        })
        .collect();
    if chosen.is_empty() {
        line_value(chosen)
    } else if part == BuildPart::Equipment {
        let mut out = chosen;
        if let Some(coins) = view.sheet.as_ref().map(|s| s.coins_gp).filter(|&c| c > 0) {
            out.push(format!("{coins} GP remaining"));
        }
        out.join(" · ")
    } else {
        chosen.join(" · ")
    }
}

fn background_summary(view: &CreationView) -> String {
    let Some(chosen) = selected_option(view, "background") else {
        return "Not chosen yet".to_owned();
    };
    let mut parts = vec![chosen.label.clone()];
    if let Some(feat) = chosen.tags.first() {
        parts.push(feat.clone());
    }
    for group in view.groups.iter().filter(|group| {
        group.id != "background" && BuildPart::of(&group.id) == Some(BuildPart::Background)
    }) {
        let picks = picked(view, &group.id);
        if !picks.is_empty() {
            parts.push(picks.join(", "));
        }
    }
    parts.join(" · ")
}

fn skills_and_tools_summary(view: &CreationView) -> String {
    let skills = view.sheet.as_ref().map_or_else(Vec::new, |sheet| {
        sheet
            .skills
            .iter()
            .filter(|skill| skill.source.is_some())
            .map(|skill| format!("{} {}", skill.name, signed(i64::from(skill.bonus))))
            .collect()
    });
    let tools = view
        .sheet
        .as_ref()
        .map(|sheet| sheet.tools.clone())
        .unwrap_or_default();
    if tools.is_empty() {
        line_value(skills)
    } else if skills.is_empty() {
        format!("Tools: {}", tools.join(", "))
    } else {
        format!("{} · Tools: {}", skills.join(", "), tools.join(", "))
    }
}

fn backstory_summary(view: &CreationView) -> String {
    let quick = view.backstory.quick.trim();
    if !quick.is_empty() {
        return truncate_chars(quick, 110);
    }
    let details = view.backstory.details.trim();
    if !details.is_empty() {
        return truncate_chars(details, 110);
    }
    "Add a quick intro or detailed notes".to_owned()
}

fn completion_badge(missing: usize, reviewed: bool) -> Mark {
    if missing > 0 {
        Mark {
            text: format!("{missing} to choose"),
            tone: PillTone::Warn,
        }
    } else if reviewed {
        Mark {
            text: "✓ Reviewed".to_owned(),
            tone: PillTone::Good,
        }
    } else {
        Mark {
            text: "Auto-filled".to_owned(),
            tone: PillTone::Accent,
        }
    }
}

fn ability_badges(view: &CreationView) -> Vec<AbilityBadge> {
    let Some(sheet) = &view.sheet else {
        return Vec::new();
    };
    sheet
        .abilities
        .iter()
        .map(|ability| AbilityBadge {
            short: ability.key.to_uppercase(),
            score: ability.score,
            modifier: signed(i64::from(ability.modifier)),
            key_for_class: is_key_ability(view, &ability.roll_key)
                || is_key_ability(view, &ability.key),
        })
        .collect()
}

fn review_item(view: &CreationView, ui: &BuildUi, part: BuildPart, summary: String) -> ReviewItem {
    ReviewItem {
        title: part.title().to_owned(),
        summary: Some(summary),
        abilities: Vec::new(),
        badge: Some(completion_badge(
            missing_slots_in_part(view, part),
            ui.is_reviewed(part),
        )),
        action: BuildTap::Open(Some(part)).action(),
    }
}

/// The review hub: compact vitals strip, single incomplete bar when drafting, Core Build &
/// Details groups with live completion badges, collapsed Save & share, and a compact dock.
pub(super) fn review(
    view: &CreationView,
    ui: &BuildUi,
    blocks: &mut Vec<Block>,
) -> Vec<ButtonSpec> {
    if let Some(sheet) = &view.sheet {
        let speed = sheet
            .speed_feet
            .map_or_else(|| "—".to_owned(), |feet| format!("{feet} ft"));
        blocks.push(Block::Creator(CreatorBlock::VitalsBar {
            items: vec![
                VitalCell {
                    label: "HP".to_owned(),
                    value: sheet.hit_points.to_string(),
                },
                VitalCell {
                    label: "AC".to_owned(),
                    value: sheet.armor_class.to_string(),
                },
                VitalCell {
                    label: "Init".to_owned(),
                    value: signed(i64::from(sheet.initiative)),
                },
                VitalCell {
                    label: "Speed".to_owned(),
                    value: speed,
                },
            ],
        }));
        for mark in &sheet.marks {
            blocks.push(banner(
                PillTone::Warn,
                &format!("Not in play yet: {}", mark.note),
            ));
        }
    }

    let incomplete_parts: Vec<(BuildPart, usize)> = BuildPart::FLOW
        .into_iter()
        .filter(|part| *part != BuildPart::Backstory)
        .filter_map(|part| {
            let missing = missing_slots_in_part(view, part);
            (missing > 0).then_some((part, missing))
        })
        .collect();
    if view.state != BuildState::Reviewing {
        let total_missing: usize = incomplete_parts.iter().map(|(_, count)| *count).sum();
        let summary = if total_missing == 1 {
            "1 choice left before readying up".to_owned()
        } else if total_missing > 1 {
            format!("{total_missing} choices left before readying up")
        } else {
            view.issues
                .first()
                .cloned()
                .unwrap_or_else(|| "Finish open choices before readying up".to_owned())
        };
        let jumps = incomplete_parts
            .iter()
            .map(|(part, count)| CreatorChip {
                label: format!("{} ({count})", part.short_title()),
                sub: None,
                active: false,
                action: Some(BuildTap::Open(Some(*part)).action()),
            })
            .collect();
        blocks.push(Block::Creator(CreatorBlock::IncompleteBar {
            summary,
            jumps,
        }));
    }

    // Core build group: Background, Ability scores, Skills & tools, Class features, Species.
    blocks.push(Block::Creator(CreatorBlock::SectionHead {
        title: "Core build".to_owned(),
        badge: None,
        hint: None,
        sticky: false,
        progress_percent: None,
    }));
    let mut core_items = vec![
        review_item(view, ui, BuildPart::Background, background_summary(view)),
        ReviewItem {
            title: BuildPart::Abilities.title().to_owned(),
            summary: view.sheet.is_none().then(|| "Not chosen yet".to_owned()),
            abilities: ability_badges(view),
            badge: Some(completion_badge(
                missing_slots_in_part(view, BuildPart::Abilities),
                ui.is_reviewed(BuildPart::Abilities),
            )),
            action: BuildTap::Open(Some(BuildPart::Abilities)).action(),
        },
        review_item(view, ui, BuildPart::Skills, skills_and_tools_summary(view)),
    ];
    for part in [BuildPart::Class, BuildPart::Species] {
        if part_has_groups(view, part) {
            core_items.push(review_item(view, ui, part, groups_line(view, part)));
        }
    }
    blocks.push(Block::Creator(CreatorBlock::ReviewList {
        items: core_items,
    }));

    // Details group: Equipment, Languages & outlook, Backstory.
    blocks.push(Block::Creator(CreatorBlock::SectionHead {
        title: "Details".to_owned(),
        badge: None,
        hint: None,
        sticky: false,
        progress_percent: None,
    }));
    let backstory_written = !view.backstory.is_empty();
    let backstory_badge = if backstory_written {
        Mark {
            text: "✓ Written".to_owned(),
            tone: PillTone::Good,
        }
    } else {
        Mark {
            text: "Optional".to_owned(),
            tone: PillTone::Neutral,
        }
    };
    let mut lang_parts = picked(view, "languages");
    lang_parts.extend(picked(view, "alignment"));
    let detail_items = vec![
        review_item(
            view,
            ui,
            BuildPart::Equipment,
            groups_line(view, BuildPart::Equipment),
        ),
        review_item(view, ui, BuildPart::Languages, line_value(lang_parts)),
        ReviewItem {
            title: BuildPart::Backstory.title().to_owned(),
            summary: Some(backstory_summary(view)),
            abilities: Vec::new(),
            badge: Some(backstory_badge),
            action: BuildTap::Open(Some(BuildPart::Backstory)).action(),
        },
    ];
    blocks.push(Block::Creator(CreatorBlock::ReviewList {
        items: detail_items,
    }));

    // Collapsed Save & share drawer (keeps account & ref-sheet pack out of the main build scroll).
    let save_open = ui.open_drawer == Some(CreatorDrawer::SaveAndShare);
    let save_summary = match &view.account_id {
        Some(account) => format!("Tied to {account} · rev {}", view.revision.max(1)),
        None => "Account link, ref sheet & profile photos".to_owned(),
    };
    blocks.push(Block::Creator(CreatorBlock::DrawerToggle {
        label: "Save & share".to_owned(),
        summary: save_summary,
        open: save_open,
        action: BuildTap::ToggleDrawer(CreatorDrawer::SaveAndShare).action(),
    }));
    if save_open {
        pack_gallery_blocks(&view.pack, ui.busy, blocks);
        account_and_base_blocks(view, ui.busy, blocks);
    }

    // Hero options drawer above the dock (Edit look & Switch hero tucked cleanly out of dock).
    if ui.open_drawer == Some(CreatorDrawer::HeroMenu) {
        blocks.push(Block::Creator(CreatorBlock::HeroMenuSheet {
            items: vec![
                button(
                    "Edit look",
                    ButtonKind::Secondary,
                    &BuildTap::EditLook,
                    !ui.busy,
                ),
                button(
                    "Switch hero",
                    ButtonKind::Secondary,
                    &BuildTap::SwitchHero,
                    !ui.busy,
                ),
            ],
            close_action: BuildTap::ToggleDrawer(CreatorDrawer::HeroMenu).action(),
        }));
    }

    let ready = view.state == BuildState::Reviewing && !ui.busy;
    let ready_button = button(
        if ui.busy {
            "Entering lobby…"
        } else {
            "Enter Lobby"
        },
        ButtonKind::Primary,
        &BuildTap::Submit,
        ready,
    );
    vec![
        ready_button,
        button(
            "Surprise me",
            ButtonKind::Secondary,
            &BuildTap::Surprise,
            !ui.busy,
        ),
        button(
            if ui.open_drawer == Some(CreatorDrawer::HeroMenu) {
                "Close menu"
            } else {
                "Hero menu"
            },
            ButtonKind::Secondary,
            &BuildTap::ToggleDrawer(CreatorDrawer::HeroMenu),
            !ui.busy,
        ),
    ]
}

/// Shows the hero's generated profile photos and 3-view character reference sheet, with a button
/// to generate any missing items.
pub(crate) fn pack_gallery_blocks(
    pack: &crate::look::wire::HeroPack,
    busy: bool,
    blocks: &mut Vec<Block>,
) {
    use crate::look::wire::{PackItem, PackStatus};
    use crate::phone_kit::page::StripItem;
    let specs = [
        ("Headshot", PackItem::Headshot),
        ("Half portrait", PackItem::Portrait),
        ("Ready stance", PackItem::Ready),
        ("Reference sheet", PackItem::Sheet),
    ];
    let mut ready_count = 0usize;
    let mut pending_count = 0usize;
    let mut missing_count = 0usize;
    let mut items = Vec::new();
    for (label, item) in specs {
        match pack.get(item) {
            PackStatus::Ready { picture } => {
                ready_count += 1;
                items.push(StripItem {
                    label: label.to_owned(),
                    picture: Some(picture.clone()),
                    selected: false,
                    action: Some(crate::seat::screen::LobbyTap::View(picture.clone()).action()),
                });
            }
            PackStatus::Pending => {
                pending_count += 1;
                items.push(StripItem {
                    label: format!("{label} (making...)"),
                    picture: None,
                    selected: false,
                    action: None,
                });
            }
            PackStatus::Missing | PackStatus::Failed { .. } => {
                missing_count += 1;
                items.push(StripItem {
                    label: format!("{label} (missing)"),
                    picture: None,
                    selected: false,
                    action: None,
                });
            }
        }
    }
    if ready_count > 0 || pending_count > 0 {
        blocks.push(Block::Strip {
            label: format!("Profile photos & reference sheet ({ready_count} of 4 ready)"),
            items,
        });
    }
    if missing_count > 0 && pending_count == 0 {
        blocks.push(Block::Buttons {
            buttons: vec![button(
                "Generate ref sheet & photos",
                ButtonKind::Secondary,
                &BuildTap::GeneratePack,
                !busy,
            )],
        });
    }
}

/// Shows the saved character's revision, account link control, and base-reset action for new
/// campaigns inside the expanded Save & share section.
fn account_and_base_blocks(view: &CreationView, busy: bool, blocks: &mut Vec<Block>) {
    let status = match &view.account_id {
        Some(account) => format!(
            "Saved hero (rev {}) — tied to {account}",
            view.revision.max(1)
        ),
        None if view.revision > 0 => {
            format!(
                "Saved hero (rev {}) — link an account to sync across campaigns.",
                view.revision
            )
        }
        None => "Link your account to keep this hero's photos and base snapshot across campaigns."
            .to_owned(),
    };
    blocks.push(banner(PillTone::Neutral, &status));
    blocks.push(Block::Field {
        label: "Account ID or email".to_owned(),
        value: view.account_id.clone().unwrap_or_default(),
        placeholder: "e.g. cam@dungeonflux.com".to_owned(),
        message: None,
        tall: false,
        id: Some(ACCOUNT_FIELD_ID.to_owned()),
    });
    let mut actions = vec![button(
        if view.account_id.is_some() {
            "Update account"
        } else {
            "Tie hero to account"
        },
        ButtonKind::Secondary,
        &BuildTap::LinkAccount,
        !busy,
    )];
    if view.revision > 0 {
        actions.push(button(
            "Reset hero to base",
            ButtonKind::Secondary,
            &BuildTap::ResetHeroToBase,
            !busy,
        ));
    }
    blocks.push(Block::Buttons { buttons: actions });
}
