//! Generic Character Creator part screens (Background, Equipment, Class features, Species, and
//! Languages & outlook) (`pages::build`).

use super::super::creation::{BuildGroup, CreationView};
use super::blocks::{CreatorBlock, CreatorOptionCard, SkillRow, SkillRowState};
use super::model::{BuildPart, BuildTap, BuildUi};
use super::shared::{
    clean_equipment_pick, part_dock_buttons, pick_row_state, pick_tap, selected_option,
    single_slot_pick_action,
};
use crate::phone_kit::page::{Block, Mark};
use crate::phone_kit::shell::{ButtonSpec, PillTone};

/// Generic part screens (Background, Equipment, Class features, Species, Languages): clean
/// upright section headers, zero narration bands, zero empty art boxes, and guided bottom dock.
pub(super) fn part_blocks(
    view: &CreationView,
    ui: &BuildUi,
    part: BuildPart,
    blocks: &mut Vec<Block>,
) -> Vec<ButtonSpec> {
    for group in view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
    {
        let total = group.slots.len();
        let chosen_count = group
            .slots
            .iter()
            .filter(|slot| view.picks.contains_key(*slot))
            .count();
        let badge = if total > 1 {
            Some(if chosen_count >= total {
                Mark {
                    text: format!("{chosen_count} of {total} · Ready"),
                    tone: PillTone::Good,
                }
            } else {
                Mark {
                    text: format!("{chosen_count} of {total} chosen"),
                    tone: PillTone::Accent,
                }
            })
        } else {
            None
        };
        let progress = (total > 1).then(|| u8::try_from((chosen_count * 100) / total).unwrap_or(0));
        blocks.push(Block::Creator(CreatorBlock::SectionHead {
            title: group.label.clone(),
            badge,
            hint: (total > 1).then(|| "Tap any option to toggle or swap.".to_owned()),
            sticky: false,
            progress_percent: progress,
        }));

        if group.id == "background" {
            let cards = group
                .options
                .iter()
                .map(|option| {
                    let selected = view.picks.get(&group.slots[0]) == Some(&option.id);
                    let badge = option
                        .not_in_play
                        .as_ref()
                        .map(|_| Mark {
                            text: "Not in play yet".to_owned(),
                            tone: PillTone::Neutral,
                        })
                        .or_else(|| {
                            selected.then(|| Mark {
                                text: "✓ Chosen".to_owned(),
                                tone: PillTone::Good,
                            })
                        });
                    CreatorOptionCard {
                        title: option.label.clone(),
                        body: option.not_in_play.clone(),
                        tags: option.tags.clone(),
                        badge,
                        selected,
                        action: Some(single_slot_pick_action(&group.slots[0], &option.id)),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::OptionCards { cards }));
            if let Some(chosen) = selected_option(view, "background")
                && let Some(detail) = &chosen.detail
            {
                blocks.push(Block::Creator(CreatorBlock::BackgroundStory {
                    title: format!("{} story", chosen.label),
                    story: detail.clone(),
                    backstory_action: BuildTap::Open(Some(BuildPart::Backstory)).action(),
                }));
            }
        } else if matches!(
            group.id.as_str(),
            "class-equipment" | "background-equipment"
        ) {
            let cards = group
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| {
                    let selected = view.picks.get(&group.slots[0]) == Some(&option.id);
                    let cleaned = clean_equipment_pick(view, &option.label);
                    let is_gold_only = cleaned.ends_with("GP") && !cleaned.contains(',');
                    let title = if is_gold_only {
                        format!("Starting gold ({cleaned})")
                    } else if index == 0 {
                        "Starting kit".to_owned()
                    } else {
                        format!("Option {}", index + 1)
                    };
                    let body = (!is_gold_only).then_some(cleaned);
                    CreatorOptionCard {
                        title,
                        body,
                        tags: Vec::new(),
                        badge: selected.then(|| Mark {
                            text: "✓ Chosen".to_owned(),
                            tone: PillTone::Good,
                        }),
                        selected,
                        action: Some(single_slot_pick_action(&group.slots[0], &option.id)),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::OptionCards { cards }));
        } else if is_card_group(group) {
            let cards = group
                .options
                .iter()
                .map(|option| {
                    let selected = view.picks.get(&group.slots[0]) == Some(&option.id);
                    CreatorOptionCard {
                        title: option.label.clone(),
                        body: option.detail.clone().or_else(|| option.not_in_play.clone()),
                        tags: option.tags.clone(),
                        badge: selected.then(|| Mark {
                            text: "✓ Chosen".to_owned(),
                            tone: PillTone::Good,
                        }),
                        selected,
                        action: Some(single_slot_pick_action(&group.slots[0], &option.id)),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::OptionCards { cards }));
        } else {
            let single_slot = group.slots.len() == 1;
            let rows = group
                .options
                .iter()
                .map(|option| {
                    let (tap, chosen) = pick_tap(view, group, &option.id);
                    let tap = if single_slot && chosen { None } else { tap };
                    let state = pick_row_state(chosen, tap.is_some());
                    let badge = if chosen {
                        Some(Mark {
                            text: "✓ Chosen".to_owned(),
                            tone: PillTone::Good,
                        })
                    } else if option.not_in_play.is_some() {
                        Some(Mark {
                            text: "Not in play yet".to_owned(),
                            tone: PillTone::Neutral,
                        })
                    } else if state == SkillRowState::Locked {
                        Some(Mark {
                            text: "Full".to_owned(),
                            tone: PillTone::Neutral,
                        })
                    } else {
                        None
                    };
                    SkillRow {
                        title: option.label.clone(),
                        ability: None,
                        detail: option.detail.clone().or_else(|| option.not_in_play.clone()),
                        modifier: None,
                        badge,
                        state,
                        action: tap.map(|tap| tap.action()),
                    }
                })
                .collect();
            blocks.push(Block::Creator(CreatorBlock::SkillList { rows }));
        }
    }

    part_dock_buttons(view, ui, part)
}

fn is_card_group(group: &BuildGroup) -> bool {
    group.slots.len() == 1
        && matches!(
            group.id.as_str(),
            "background"
                | "class-equipment"
                | "background-equipment"
                | "fighting-style"
                | "versatile"
        )
}
