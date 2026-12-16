//! Skills & Tools Allotment screen for the Character Creator (`pages::build`).

use super::super::creation::CreationView;
use super::blocks::{CreatorBlock, SkillRow, SkillRowState};
use super::model::{BuildPart, BuildUi, CLASS_SKILLS};
use super::shared::{
    find_sheet_skill, part_dock_buttons, pick_row_state, pick_tap, short_ability, signed,
};
use crate::phone_kit::page::{Block, Mark};
use crate::phone_kit::shell::{ButtonSpec, PillTone};

fn skill_pick_badge(state: SkillRowState) -> Option<Mark> {
    match state {
        SkillRowState::Picked => Some(Mark {
            text: "✓ Picked".to_owned(),
            tone: PillTone::Good,
        }),
        SkillRowState::Locked => Some(Mark {
            text: "Full".to_owned(),
            tone: PillTone::Neutral,
        }),
        SkillRowState::Available | SkillRowState::Granted => None,
    }
}

/// Skills & Tools Allotment: sticky live counter, pickable class skills with live ability +
/// modifier preview, distinct Already-Trained skills (Background / Species), and compact tool rows.
pub(super) fn skills_blocks(
    view: &CreationView,
    ui: &BuildUi,
    blocks: &mut Vec<Block>,
) -> Vec<ButtonSpec> {
    let pb = view.sheet.as_ref().map_or(2, |sheet| {
        i8::try_from(sheet.proficiency_bonus).unwrap_or(2)
    });

    for group in view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(BuildPart::Skills))
    {
        let total = group.slots.len();
        let chosen_count = group
            .slots
            .iter()
            .filter(|slot| view.picks.contains_key(*slot))
            .count();
        let percent = chosen_count
            .saturating_mul(100)
            .checked_div(total)
            .and_then(|share| u8::try_from(share).ok())
            .unwrap_or(100);
        let unit = if group.id == CLASS_SKILLS {
            "skills"
        } else if group.id == "instruments" {
            "instruments"
        } else {
            "picks"
        };
        let badge = if chosen_count >= total {
            Mark {
                text: format!("{chosen_count} of {total} {unit} · Ready"),
                tone: PillTone::Good,
            }
        } else {
            Mark {
                text: format!("{chosen_count} of {total} {unit} picked"),
                tone: PillTone::Accent,
            }
        };
        blocks.push(Block::Creator(CreatorBlock::SectionHead {
            title: group.label.clone(),
            badge: Some(badge),
            hint: (total > 1)
                .then(|| "Tap any row to toggle; tap a picked row to swap.".to_owned()),
            sticky: group.id == CLASS_SKILLS,
            progress_percent: Some(percent),
        }));

        if group.id == CLASS_SKILLS {
            let mut pickable = Vec::new();
            let mut granted = Vec::new();
            for option in &group.options {
                let is_class_pick = group
                    .slots
                    .iter()
                    .any(|slot| view.picks.get(slot) == Some(&option.id));
                let sheet_skill = view
                    .sheet
                    .as_ref()
                    .and_then(|sheet| find_sheet_skill(sheet, &option.id));
                let external_source = sheet_skill
                    .and_then(|skill| skill.source.as_deref())
                    .filter(|_| !is_class_pick);

                if let Some(source) = external_source {
                    let source_tag = compact_source_badge(source);
                    granted.push(SkillRow {
                        title: option.label.clone(),
                        ability: sheet_skill.map(|s| short_ability(&s.ability).to_owned()),
                        detail: None,
                        modifier: sheet_skill.map(|s| signed(i64::from(s.bonus))),
                        badge: Some(Mark {
                            text: source_tag,
                            tone: PillTone::Neutral,
                        }),
                        state: SkillRowState::Granted,
                        action: None,
                    });
                    continue;
                }

                let (tap, chosen) = pick_tap(view, group, &option.id);
                let state = pick_row_state(chosen, tap.is_some());
                let modifier = sheet_skill.map(|skill| match state {
                    SkillRowState::Available => {
                        let preview = i64::from(skill.bonus) + i64::from(pb);
                        format!("{} → {}", signed(i64::from(skill.bonus)), signed(preview))
                    }
                    _ => signed(i64::from(skill.bonus)),
                });
                pickable.push(SkillRow {
                    title: option.label.clone(),
                    ability: sheet_skill.map(|s| short_ability(&s.ability).to_owned()),
                    detail: None,
                    modifier,
                    badge: skill_pick_badge(state),
                    state,
                    action: tap.map(|tap| tap.action()),
                });
            }
            blocks.push(Block::Creator(CreatorBlock::SkillList { rows: pickable }));
            if !granted.is_empty() {
                blocks.push(Block::Creator(CreatorBlock::SectionHead {
                    title: "Already trained".to_owned(),
                    badge: Some(Mark {
                        text: format!("{} granted", granted.len()),
                        tone: PillTone::Neutral,
                    }),
                    hint: Some(
                        "Granted by your background or species — no class pick needed.".to_owned(),
                    ),
                    sticky: false,
                    progress_percent: None,
                }));
                blocks.push(Block::Creator(CreatorBlock::SkillList { rows: granted }));
            }
        } else {
            let rows = group
                .options
                .iter()
                .map(|option| {
                    let (tap, chosen) = pick_tap(view, group, &option.id);
                    let state = pick_row_state(chosen, tap.is_some());
                    SkillRow {
                        title: option.label.clone(),
                        ability: None,
                        detail: option.detail.clone(),
                        modifier: None,
                        badge: skill_pick_badge(state),
                        state,
                        action: tap.map(|tap| tap.action()),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::SkillList { rows }));
        }
    }

    part_dock_buttons(view, ui, BuildPart::Skills)
}

fn compact_source_badge(source: &str) -> String {
    let lower = source.to_ascii_lowercase();
    if lower.contains("background") {
        "Background".to_owned()
    } else if lower.contains("human")
        || lower.contains("elf")
        || lower.contains("species")
        || lower.contains("skillful")
        || lower.contains("senses")
    {
        "Species".to_owned()
    } else {
        "Granted".to_owned()
    }
}
