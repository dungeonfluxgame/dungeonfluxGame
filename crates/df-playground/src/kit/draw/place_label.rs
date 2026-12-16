//! Draws a map place label (`kit::place_label`).

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::set_style;
use crate::kit::place_label::PlaceLabel;
use crate::view::kit::{icon, kit_pill};

/// The label, or `None` when it has no words.
pub fn draw(document: &Document, label: &PlaceLabel) -> Result<Option<Element>, JsValue> {
    let Some(text) = label.text() else {
        return Ok(None);
    };
    let glyph = label
        .glyph
        .map(|which| icon(document, which, "kit-place-icon"))
        .transpose()?;
    let root = kit_pill(
        document,
        "div",
        &format!("kit-place kit-place-{}", label.look.key()),
        glyph.as_ref(),
        "kit-place-text",
        text,
    )?;
    let (x_permille, y_permille) = label.held_permille();
    set_style(
        &root,
        &format!(
            "left:{:.1}%;top:{:.1}%",
            f32::from(x_permille) / 10.0,
            f32::from(y_permille) / 10.0
        ),
    )?;
    Ok(Some(root))
}
