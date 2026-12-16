//! Clues tab and click-to-inspect clue gallery modal rendering for the phone kit.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, text_element};
use crate::pages::screens::{
    CLUE_COMBINE_TITLE_ID, ClueCardView, ClueCombineBar, ClueGalleryModal, CluesTabView,
};
use crate::phone_kit::draw::{glyph, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::page::Mark;
use crate::phone_kit::shell::{EmptyState, PillTone};
use crate::view::kit::{
    kit_badge, kit_button, kit_button_box, kit_card, kit_dialog, kit_empty_block, kit_icon_button,
    kit_scrim, kit_section_header, kit_toggle_box, photo,
};

fn clue_card_element(document: &Document, card: &ClueCardView) -> Result<Element, JsValue> {
    let class = if card.selected {
        "ph-clue-card ph-clue-card-selected"
    } else {
        "ph-clue-card"
    };
    let wrap = kit_card(document, "article", class, None)?;
    wrap.set_attribute("data-clue-id", &card.id)?;

    let select_btn = kit_toggle_box(
        document,
        "ph-clue-check",
        "ph-clue-check ph-clue-check-on",
        card.selected,
        Some(&card.select_action),
    )?;
    select_btn.set_attribute(
        "aria-label",
        if card.selected {
            "Deselect clue"
        } else {
            "Select clue to combine"
        },
    )?;
    if card.selected {
        append(
            &select_btn,
            &glyph(document, PhoneGlyph::Check, "ph-clue-check-glyph")?,
        )?;
    }
    append(&wrap, &select_btn)?;

    let main = kit_button_box(document, "ph-clue-card-main", Some(&card.inspect_action))?;

    let media_wrap = element(document, "span", "ph-clue-card-media")?;
    if let Some(first) = card.pictures.first()
        && let Some(img) = photo(document, "ph-clue-card-thumb", Some(first), &card.name)?
    {
        append(&media_wrap, &img)?;
    } else {
        append(
            &media_wrap,
            &glyph(document, PhoneGlyph::Clues, "ph-clue-thumb-glyph")?,
        )?;
    }
    if card.pictures.len() > 1 {
        append(
            &media_wrap,
            &kit_badge(
                document,
                "ph-clue-photo-badge",
                &card.pictures.len().to_string(),
            )?,
        )?;
    }
    append(&main, &media_wrap)?;

    let copy = element(document, "span", "ph-clue-card-copy")?;
    append(
        &copy,
        &text_element(document, "span", "ph-clue-card-title", &card.name)?,
    )?;
    let status_mark = if card.on_table {
        Some(Mark {
            text: "On TV".to_owned(),
            tone: PillTone::Accent,
        })
    } else if card.worked_out {
        Some(Mark {
            text: "Worked out".to_owned(),
            tone: PillTone::Good,
        })
    } else if card.illustrating {
        Some(Mark {
            text: "Developing...".to_owned(),
            tone: PillTone::Accent,
        })
    } else {
        None
    };
    if status_mark.is_some() || !card.detail.is_empty() {
        let meta = element(document, "span", "ph-clue-card-meta")?;
        if let Some(m) = status_mark {
            append(&meta, &shell::mark_pill(document, &m)?)?;
        }
        if !card.detail.is_empty() {
            append(
                &meta,
                &text_element(document, "span", "ph-clue-card-detail", &card.detail)?,
            )?;
        }
        append(&copy, &meta)?;
    }
    append(&main, &copy)?;
    append(
        &main,
        &glyph(document, PhoneGlyph::ChevronRight, "ph-row-chevron")?,
    )?;
    append(&wrap, &main)?;
    Ok(wrap)
}

fn clue_combine_bar(document: &Document, bar: &ClueCombineBar) -> Result<Element, JsValue> {
    let panel = kit_card(
        document,
        "section",
        "ph-glass ph-lit ph-clue-combine-bar",
        None,
    )?;
    append(
        &panel,
        &text_element(
            document,
            "div",
            "ph-clue-combine-heading",
            &format!("Combine {} clues", bar.count),
        )?,
    )?;
    let input = element(document, "input", "ph-input ph-clue-combine-input")?;
    input.set_attribute("id", CLUE_COMBINE_TITLE_ID)?;
    input.set_attribute("type", "text")?;
    input.set_attribute("placeholder", &bar.default_title)?;
    input.set_attribute("aria-label", "Optional merged clue title")?;
    input.set_attribute("value", &bar.title_draft)?;
    append(&panel, &input)?;

    let row = element(document, "div", "ph-clue-combine-actions")?;
    let label = if bar.busy {
        "Combining...".to_owned()
    } else {
        format!("Combine {} clues", bar.count)
    };
    append(
        &row,
        &kit_button(
            document,
            "ph-btn ph-btn-primary ph-clue-act-btn",
            &label,
            Some(&bar.combine_action),
            bar.busy,
        )?,
    )?;
    append(
        &row,
        &kit_button(
            document,
            "ph-btn ph-btn-secondary ph-clue-act-btn",
            "Cancel",
            Some(&bar.cancel_action),
            bar.busy,
        )?,
    )?;
    append(&panel, &row)?;
    Ok(panel)
}

/// Renders the interactive Phone `Clues` tab (thumbnails, Show on TV, Select to combine,
/// Generate visual, Delete + Undo banner, and multi-select Combine action bar).
pub fn draw_clues_tab(document: &Document, view: &CluesTabView) -> Result<Element, JsValue> {
    let root = element(document, "div", "ph-clues-tab")?;
    let subtitle = if view.cards.is_empty() {
        "What the table has found shows up here.".to_owned()
    } else if view.cards.len() == 1 {
        "1 clue found. Tap to inspect, show on TV, or add a visual.".to_owned()
    } else {
        format!(
            "{} clues found. Tap to inspect or select 2+ to combine.",
            view.cards.len()
        )
    };
    append(
        &root,
        &kit_section_header(
            document,
            "ph-heading",
            "ph-heading-title",
            "Clues",
            "ph-heading-caption",
            Some(&subtitle),
        )?,
    )?;

    if let (Some(shown_name), Some(take_off)) = (&view.shown_on_table, &view.take_off_action) {
        let bar = element(document, "div", "ph-clue-banner ph-clue-tv-banner")?;
        append(
            &bar,
            &text_element(
                document,
                "span",
                "ph-clue-banner-text",
                &format!("Showing on TV: {shown_name}"),
            )?,
        )?;
        append(
            &bar,
            &kit_button(
                document,
                "ph-btn ph-btn-secondary ph-clue-act-btn",
                "Take off TV",
                Some(take_off),
                false,
            )?,
        )?;
        append(&root, &bar)?;
    }

    if let Some((deleted_title, restore_action, dismiss_action)) = &view.undo_banner {
        let bar = element(document, "div", "ph-clue-banner ph-clue-undo")?;
        bar.set_attribute("role", "status")?;
        append(
            &bar,
            &text_element(
                document,
                "span",
                "ph-clue-banner-text",
                &format!("Removed \"{deleted_title}\"."),
            )?,
        )?;
        let btns = element(document, "div", "ph-clue-undo-actions")?;
        append(
            &btns,
            &kit_button(
                document,
                "ph-btn ph-btn-primary ph-clue-act-btn",
                "Undo",
                Some(restore_action),
                false,
            )?,
        )?;
        append(
            &btns,
            &kit_button(
                document,
                "ph-btn ph-btn-secondary ph-clue-act-btn",
                "Dismiss",
                Some(dismiss_action),
                false,
            )?,
        )?;
        append(&bar, &btns)?;
        append(&root, &bar)?;
    }

    if let Some(msg) = &view.notice {
        append(
            &root,
            &shell::notice(document, PillTone::Good, "", None, msg)?,
        )?;
    }
    if let Some(err) = &view.problem {
        append(
            &root,
            &shell::notice(document, PillTone::Warn, "", None, err)?,
        )?;
    }

    if view.cards.is_empty() {
        append(
            &root,
            &shell::empty(
                document,
                &EmptyState {
                    title: "No clues yet".to_owned(),
                    text: "What the table finds shows up here, to inspect, illustrate, or combine."
                        .to_owned(),
                    glyph: None,
                },
            )?,
        )?;
    } else {
        let list = element(document, "div", "ph-clue-list")?;
        for card in &view.cards {
            append(&list, &clue_card_element(document, card)?)?;
        }
        append(&root, &list)?;
    }

    if let Some(bar) = &view.combine_bar {
        append(&root, &clue_combine_bar(document, bar)?)?;
    }
    Ok(root)
}

/// Renders the full-screen multi-image click-to-inspect gallery modal for one clue (`ALPHA-125`).
pub fn draw_clue_gallery_modal(
    document: &Document,
    modal: &ClueGalleryModal,
) -> Result<Element, JsValue> {
    let overlay = kit_dialog(
        document,
        "div",
        "ph-viewer ph-clue-gallery-modal",
        Some(&modal.title),
        false,
    )?;
    overlay.set_attribute("data-clue-modal", &modal.clue_id)?;

    append(
        &overlay,
        &kit_scrim(document, "ph-viewer-scrim", &modal.close_action)?,
    )?;

    let head = element(document, "header", "ph-viewer-head")?;
    let heading_label = if modal.pictures.len() > 1 {
        format!(
            "{} · Photo {} of {}",
            modal.title,
            modal.active_index + 1,
            modal.pictures.len()
        )
    } else {
        modal.title.clone()
    };
    append(
        &head,
        &text_element(document, "span", "ph-viewer-label", &heading_label)?,
    )?;
    let close_icon = glyph(document, PhoneGlyph::Close, "ph-viewer-glyph")?;
    let close = kit_icon_button(
        document,
        "ph-viewer-control",
        "Close clue viewer",
        Some(&modal.close_action),
        false,
        Some(&close_icon),
    )?;
    append(&head, &close)?;
    append(&overlay, &head)?;

    let frame = element(document, "figure", "ph-viewer-frame ph-clue-modal-stage")?;
    if let Some(active) = modal.pictures.get(modal.active_index)
        && let Some(img) = photo(document, "ph-viewer-image", Some(active), &modal.title)?
    {
        append(&frame, &img)?;
    } else {
        let dossier = kit_empty_block(
            document,
            "ph-glass ph-clue-text-card",
            None,
            ("h3", "ph-clue-text-card-title", &modal.title),
            (
                "p",
                "ph-clue-text-card-sub",
                "No visual evidence image yet.",
            ),
        )?;
        append(&frame, &dossier)?;
    }

    if let Some(prev) = &modal.previous_action {
        append(
            &frame,
            &kit_icon_button(
                document,
                "ph-viewer-control ph-viewer-previous",
                "Previous evidence photo",
                Some(prev),
                false,
                None,
            )?,
        )?;
    }
    if let Some(next) = &modal.next_action {
        append(
            &frame,
            &kit_icon_button(
                document,
                "ph-viewer-control ph-viewer-next",
                "Next evidence photo",
                Some(next),
                false,
                None,
            )?,
        )?;
    }
    append(&overlay, &frame)?;

    if modal.pictures.len() > 1 {
        let dots = element(document, "div", "ph-clue-dots")?;
        for idx in 0..modal.pictures.len() {
            let class = if idx == modal.active_index {
                "ph-clue-dot ph-clue-dot-active"
            } else {
                "ph-clue-dot"
            };
            let btn = kit_icon_button(
                document,
                class,
                &format!("Photo {}", idx + 1),
                modal.thumb_actions.get(idx).map(String::as_str),
                false,
                None,
            )?;
            if idx == modal.active_index {
                btn.set_attribute("aria-current", "true")?;
            }
            append(&dots, &btn)?;
        }
        append(&overlay, &dots)?;
    }

    let words = element(document, "div", "ph-clue-words")?;
    if !modal.detail.is_empty() {
        append(
            &words,
            &text_element(document, "p", "ph-clue-text", &modal.detail)?,
        )?;
    }
    append(&overlay, &words)?;

    let dock = element(document, "div", "ph-viewer-dock")?;
    if modal.confirming_delete {
        append(
            &dock,
            &kit_button(
                document,
                "ph-btn ph-btn-danger ph-clue-act-btn",
                "Confirm delete",
                Some(&modal.delete_action),
                false,
            )?,
        )?;
        append(
            &dock,
            &kit_button(
                document,
                "ph-btn ph-btn-secondary ph-clue-act-btn",
                "Cancel",
                Some(&modal.cancel_delete_action),
                false,
            )?,
        )?;
    } else {
        let show_label = if modal.on_table {
            "Take off TV"
        } else {
            "Show on TV"
        };
        append(
            &dock,
            &kit_button(
                document,
                "ph-btn ph-btn-primary ph-clue-act-btn",
                show_label,
                Some(&modal.show_action),
                false,
            )?,
        )?;
        if modal.illustrating {
            append(
                &dock,
                &kit_button(
                    document,
                    "ph-btn ph-btn-secondary ph-clue-act-btn",
                    "Developing...",
                    Some(""),
                    true,
                )?,
            )?;
        } else if let Some(illustrate) = &modal.illustrate_action {
            let label = if modal.pictures.is_empty() {
                "Generate visual"
            } else {
                "Add picture"
            };
            append(
                &dock,
                &kit_button(
                    document,
                    "ph-btn ph-btn-secondary ph-clue-act-btn",
                    label,
                    Some(illustrate),
                    false,
                )?,
            )?;
        }
        let trash_icon = glyph(document, PhoneGlyph::Trash, "ph-icon-glyph")?;
        let del = kit_icon_button(
            document,
            "ph-btn ph-btn-danger-ghost ph-clue-del-btn",
            "Delete clue",
            Some(&modal.delete_action),
            false,
            Some(&trash_icon),
        )?;
        append(&dock, &del)?;
    }
    append(&overlay, &dock)?;
    Ok(overlay)
}
