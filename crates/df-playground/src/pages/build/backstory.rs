//! Two-layer Backstory Studio screen for the Character Creator (`pages::build`).

use super::super::creation::CreationView;
use super::blocks::{BackstoryDiffView, BackstoryStudioView, CreatorBlock, CreatorChip};
use super::model::{BackstoryCue, BuildBusyAction, BuildTap, BuildUi};
use super::shared::{button, selected_option};
use crate::phone_kit::page::Block;
use crate::phone_kit::shell::{ButtonKind, ButtonSpec};

/// Compact two-layer Backstory Studio: Quick-Hit Summary + inline AI Storyteller Assist & 1-tap
/// sparks, plus Full Backstory Notes with persistent Origin/Bond/Flaw/Goal cue chips.
pub(super) fn backstory_blocks(
    view: &CreationView,
    ui: &BuildUi,
    blocks: &mut Vec<Block>,
) -> Vec<ButtonSpec> {
    let background_chip = selected_option(view, "background").map(|bg| {
        if bg.tags.is_empty() {
            bg.label.clone()
        } else {
            let headline: Vec<&str> = bg.tags.iter().take(3).map(String::as_str).collect();
            format!("{} · {}", bg.label, headline.join(" · "))
        }
    });
    let quick_value = ui
        .backstory_draft
        .quick
        .clone()
        .unwrap_or_else(|| view.backstory.quick.clone());
    let details_value = ui
        .backstory_draft
        .details
        .clone()
        .unwrap_or_else(|| view.backstory.details.clone());
    let unsaved = quick_value != view.backstory.quick || details_value != view.backstory.details;
    let saved = !unsaved && !view.backstory.is_empty();
    let saving = ui.busy && ui.busy_action == Some(BuildBusyAction::SaveBackstory);
    let generating = ui.busy && ui.busy_action == Some(BuildBusyAction::GenerateBackstory);

    let sparks = view
        .backstory_sparks
        .iter()
        .enumerate()
        .map(|(index, spark)| CreatorChip {
            label: spark.label.clone(),
            sub: None,
            active: ui.backstory_draft.prompt.trim() == spark.prompt.trim(),
            action: Some(BuildTap::BackstorySpark(index).action()),
        })
        .collect();
    let cues = BackstoryCue::ALL
        .into_iter()
        .map(|cue| CreatorChip {
            label: format!("+ {}", cue.label()),
            sub: None,
            active: details_value.contains(cue.heading_prefix()),
            action: Some(BuildTap::BackstoryCue(cue).action()),
        })
        .collect();
    let campaign_diff = (!view.base_backstory.is_empty() && view.backstory != view.base_backstory)
        .then(|| BackstoryDiffView {
            summary: format!("Changed since base hero (rev {})", view.revision.max(1)),
            reset_action: BuildTap::ResetBackstory.action(),
            promote_action: BuildTap::PromoteBackstory.action(),
            enabled: !ui.busy,
        });

    let generate_label = if generating {
        "Writing...".to_owned()
    } else if quick_value.trim().is_empty() {
        "Generate".to_owned()
    } else {
        "Reroll".to_owned()
    };

    blocks.push(Block::Creator(CreatorBlock::BackstoryStudio(
        BackstoryStudioView {
            background_chip,
            unsaved,
            saved,
            prompt_value: ui.backstory_draft.prompt.clone(),
            quick_value,
            details_value,
            generate_label,
            generate_enabled: !ui.busy,
            generate_action: BuildTap::GenerateBackstory.action(),
            sparks,
            cues,
            campaign_diff,
        },
    )));

    vec![
        button(
            "Overview",
            ButtonKind::Secondary,
            &BuildTap::Open(None),
            !ui.busy,
        ),
        button(
            if saving {
                "Saving..."
            } else {
                "Save backstory"
            },
            ButtonKind::Primary,
            &BuildTap::SaveBackstory,
            !ui.busy,
        ),
    ]
}
