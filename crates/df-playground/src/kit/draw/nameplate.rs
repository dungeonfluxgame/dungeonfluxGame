//! Draws the speaker nameplate (`kit::nameplate`).

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, text_element};
use crate::kit::nameplate::Nameplate;
use crate::view::kit::kit_flanked_row;

/// The nameplate, or `None` when it has no line.
pub fn draw(document: &Document, plate: &Nameplate) -> Result<Option<Element>, JsValue> {
    let Some(text) = plate.text() else {
        return Ok(None);
    };
    let root = element(document, "div", "kit-nameplate")?;
    if let Some(speaker) = plate.speaker() {
        append(
            &root,
            &kit_flanked_row(
                document,
                "kit-np-head",
                "kit-np-rule",
                &text_element(document, "span", "kit-np-name", speaker)?,
            )?,
        )?;
    }
    append(&root, &text_element(document, "p", "kit-np-line", text)?)?;
    Ok(Some(root))
}
