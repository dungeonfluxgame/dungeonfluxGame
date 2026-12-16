//! Shared pure helper functions used across Character Creator screens (`pages::build`).

use super::super::creation::{BuildGroup, BuildOption, CreationView};
use super::super::wire::{HeroSheetView, SheetAbility, SheetSkill};
use super::blocks::{CreatorBlock, SkillRowState};
use super::model::{BuildPart, BuildTap, BuildUi};
use crate::phone_kit::page::Block;
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, PillTone};

pub(super) fn button(label: &str, kind: ButtonKind, tap: &BuildTap, enabled: bool) -> ButtonSpec {
    ButtonSpec {
        label: label.to_owned(),
        kind,
        enabled,
        reason: None,
        action: Some(tap.action()),
    }
}

pub(super) fn banner(tone: PillTone, text: &str) -> Block {
    Block::Creator(CreatorBlock::Banner {
        tone,
        text: text.to_owned(),
    })
}

pub(super) fn signed(value: i64) -> String {
    format!("{value:+}")
}

/// The words for a title id: `high-elf` reads "High Elf".
pub(super) fn titled(id: &str) -> String {
    id.split(['-', '_'])
        .map(|word| {
            let mut characters = word.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn short_ability(slot_or_name: &str) -> &'static str {
    match slot_or_name.to_ascii_lowercase().as_str() {
        "str" | "strength" => "STR",
        "dex" | "dexterity" => "DEX",
        "con" | "constitution" => "CON",
        "int" | "intelligence" => "INT",
        "wis" | "wisdom" => "WIS",
        "cha" | "charisma" => "CHA",
        _ => "ABL",
    }
}

/// Matches a `SheetAbility` by its full `roll_key`, short `key`, or `name` (fixes P0-1 where
/// `slot` is `"strength"` and `ability.key` is `"str"`).
pub(super) fn find_sheet_ability<'s>(
    sheet: &'s HeroSheetView,
    slot: &str,
) -> Option<&'s SheetAbility> {
    sheet.abilities.iter().find(|ability| {
        ability.roll_key.eq_ignore_ascii_case(slot)
            || ability.key.eq_ignore_ascii_case(slot)
            || ability.name.eq_ignore_ascii_case(slot)
    })
}

pub(super) fn find_sheet_skill<'s>(
    sheet: &'s HeroSheetView,
    option_id: &str,
) -> Option<&'s SheetSkill> {
    let underscore = option_id.replace('-', "_");
    sheet
        .skills
        .iter()
        .find(|skill| skill.key.eq_ignore_ascii_case(&underscore))
}

fn option_label(group: Option<&BuildGroup>, option: &str) -> String {
    group
        .and_then(|group| group.options.iter().find(|known| known.id == option))
        .map_or_else(|| titled(option), |known| known.label.clone())
}

pub(super) fn group<'v>(view: &'v CreationView, id: &str) -> Option<&'v BuildGroup> {
    view.groups.iter().find(|group| group.id == id)
}

pub(super) fn picked(view: &CreationView, id: &str) -> Vec<String> {
    let Some(found) = group(view, id) else {
        return Vec::new();
    };
    found
        .slots
        .iter()
        .filter_map(|slot| view.picks.get(slot))
        .map(|option| option_label(Some(found), option))
        .collect()
}

pub(super) fn selected_option<'v>(
    view: &'v CreationView,
    group_id: &str,
) -> Option<&'v BuildOption> {
    let found = group(view, group_id)?;
    let slot = found.slots.first()?;
    let chosen = view.picks.get(slot)?;
    found.options.iter().find(|option| &option.id == chosen)
}

pub(super) fn is_key_ability(view: &CreationView, slot: &str) -> bool {
    view.key_abilities
        .iter()
        .any(|key| key.eq_ignore_ascii_case(slot) || short_ability(key) == short_ability(slot))
}

/// How many required slots in `part` are still empty (plus over/under point-buy check for
/// Abilities).
pub(super) fn missing_slots_in_part(view: &CreationView, part: BuildPart) -> usize {
    let mut missing: usize = view
        .groups
        .iter()
        .filter(|group| BuildPart::of(&group.id) == Some(part))
        .flat_map(|group| group.slots.iter())
        .filter(|slot| !view.picks.contains_key(*slot))
        .count();
    if part == BuildPart::Abilities
        && let Some(pb) = &view.point_buy
        && pb.remaining != 0
    {
        missing += 1;
    }
    missing
}

pub(super) fn part_has_groups(view: &CreationView, part: BuildPart) -> bool {
    part == BuildPart::Backstory
        || view
            .groups
            .iter()
            .any(|group| BuildPart::of(&group.id) == Some(part))
}

/// The next guided part after `current`, skipping parts with no groups for this hero.
fn next_part_after(view: &CreationView, current: BuildPart) -> Option<BuildPart> {
    let pos = BuildPart::FLOW.iter().position(|part| *part == current)?;
    BuildPart::FLOW[pos + 1..]
        .iter()
        .copied()
        .find(|part| part_has_groups(view, *part))
}

pub(super) fn line_value(values: Vec<String>) -> String {
    if values.is_empty() {
        "Not chosen yet".to_owned()
    } else {
        values.join(", ")
    }
}

pub(super) fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_owned()
    } else {
        let cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

/// Strips an option letter prefix like `"A: "` from an equipment summary and replaces the
/// placeholder `"the tool you chose"` with the hero's chosen tool when available.
pub(super) fn clean_equipment_pick(view: &CreationView, raw: &str) -> String {
    let trimmed = raw
        .strip_prefix("A: ")
        .or_else(|| raw.strip_prefix("B: "))
        .or_else(|| raw.strip_prefix("C: "))
        .unwrap_or(raw);
    if !trimmed.contains("the tool you chose") {
        return trimmed.to_owned();
    }
    let chosen_tool = ["gaming-set", "instruments", "monk-tool"]
        .into_iter()
        .flat_map(|id| picked(view, id))
        .collect::<Vec<_>>()
        .join(", ");
    if chosen_tool.is_empty() {
        trimmed.to_owned()
    } else {
        trimmed.replace("the tool you chose", &chosen_tool)
    }
}

pub(super) fn part_dock_buttons(
    view: &CreationView,
    ui: &BuildUi,
    current: BuildPart,
) -> Vec<ButtonSpec> {
    let next = next_part_after(view, current);
    let primary = match next {
        Some(next_part) => button(
            &format!("Save & Continue: {}", next_part.short_title()),
            ButtonKind::Primary,
            &BuildTap::Open(Some(next_part)),
            !ui.busy,
        ),
        None => button(
            "Save & Continue",
            ButtonKind::Primary,
            &BuildTap::Open(None),
            !ui.busy,
        ),
    };
    vec![
        button(
            "Overview",
            ButtonKind::Secondary,
            &BuildTap::Open(None),
            !ui.busy,
        ),
        primary,
    ]
}

pub(super) fn single_slot_pick_action(slot: &str, option_id: &str) -> String {
    BuildTap::Pick {
        set: vec![(slot.to_owned(), option_id.to_owned())],
        clear: Vec::new(),
    }
    .action()
}

pub(super) fn pick_row_state(chosen: bool, has_tap: bool) -> SkillRowState {
    if chosen {
        SkillRowState::Picked
    } else if has_tap {
        SkillRowState::Available
    } else {
        SkillRowState::Locked
    }
}

/// The tap on `option` of a group of picks, if any, and whether it is chosen.
pub(super) fn pick_tap(
    view: &CreationView,
    group: &BuildGroup,
    option: &str,
) -> (Option<BuildTap>, bool) {
    if let [only] = group.slots.as_slice() {
        let chosen = view.picks.get(only).map(String::as_str) == Some(option);
        let pick = BuildTap::Pick {
            set: vec![(only.clone(), option.to_owned())],
            clear: Vec::new(),
        };
        return (Some(pick), chosen);
    }
    let held = group
        .slots
        .iter()
        .find(|slot| view.picks.get(*slot).map(String::as_str) == Some(option));
    if let Some(slot) = held {
        let take_back = BuildTap::Pick {
            set: Vec::new(),
            clear: vec![slot.clone()],
        };
        return (Some(take_back), true);
    }
    if let Some(free) = group
        .slots
        .iter()
        .find(|slot| !view.picks.contains_key(*slot))
    {
        return (
            Some(BuildTap::Pick {
                set: vec![(free.clone(), option.to_owned())],
                clear: Vec::new(),
            }),
            false,
        );
    }
    (None, false)
}
