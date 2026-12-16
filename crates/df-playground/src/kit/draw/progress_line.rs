//! Draws the scene progress line (`kit::progress_line`).

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, text_element};
use crate::home::glyph::HomeGlyph;
use crate::kit::draw::track;
use crate::kit::progress_line::ProgressLine;
use crate::view::kit::{kit_badge, kit_wrap, page_glyph};

/// The line, or `None` for a run of one scene.
pub fn draw(document: &Document, line: &ProgressLine) -> Result<Option<Element>, JsValue> {
    if !line.is_drawn() {
        return Ok(None);
    }
    let root = element(document, "div", "kit-progress")?;
    let label = element(document, "div", "kit-progress-label")?;
    if line.show_play {
        let play = page_glyph(document, HomeGlyph::Play, "kit-play-icon")?;
        append(&label, &kit_wrap(document, "span", "kit-play", &play)?)?;
    }
    append(
        &label,
        &text_element(document, "span", "kit-progress-count", &line.count_text())?,
    )?;
    if let Some(title) = line.title() {
        append(&label, &kit_badge(document, "kit-sep", "\u{2022}")?)?;
        append(
            &label,
            &text_element(document, "span", "kit-progress-title", title)?,
        )?;
    }
    append(&root, &label)?;
    let segments = track(
        document,
        "kit-progress-track",
        "kit-segment",
        &line.segments(),
        true,
    )?;
    segments.set_attribute("aria-hidden", "true")?;
    append(&root, &segments)?;
    if let Some(word) = line.continue_label() {
        let capsule = element(document, "span", "kit-progress-continue")?;
        append(&capsule, &element(document, "span", "kit-continue-inlay")?)?;
        append(
            &capsule,
            &text_element(document, "span", "kit-progress-continue-word", word)?,
        )?;
        append(
            &capsule,
            &page_glyph(document, HomeGlyph::Play, "kit-play-icon")?,
        )?;
        append(&root, &capsule)?;
    }
    Ok(Some(root))
}
