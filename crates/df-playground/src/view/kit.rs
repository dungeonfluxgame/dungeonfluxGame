//! Small page pieces the overlay components share: a line-drawn glyph, a portrait with a fallback
//! and a glass panel with its glow wrapper.
//!
//! Everything here is built from fixed strings of this crate and from text set as text, never as
//! markup: a glyph's drawing is a constant (`Glyph::markup`) and a picture name from a scene file
//! becomes an address only when it is a plain image name of the media library.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, line_svg, set_action, set_style, text_element};
use crate::media::{MediaKind, media_kind};
use crate::overlay::Glyph;
use crate::path::media_file;
use crate::speaker_card::PortraitCrop;
use crate::style::css_color;

/// A glyph as an `svg` of class `class`, drawn in the current text colour.
pub fn glyph(document: &Document, glyph: Glyph, class: &str) -> Result<Element, JsValue> {
    line_svg(document, glyph.markup(), "1.7", class)
}

/// A picture of the media library in an element of class `class`: the picture when `media` names
/// an image, otherwise the first letter of `name` on a plain medallion, so a card is never empty
/// and never shows a broken image.
pub fn portrait(
    document: &Document,
    class: &str,
    media: Option<&str>,
    name: &str,
) -> Result<Element, JsValue> {
    let frame = element(document, "div", class)?;
    match photo(document, "portrait-image", media, name)? {
        Some(image) => append(&frame, &image)?,
        None => {
            let initial: String = name.chars().take(1).collect();
            append(
                &frame,
                &text_element(document, "span", "portrait-initial", &initial)?,
            )?;
        }
    }
    Ok(frame)
}

/// A picture of the media library in an `img` of class `class`, or `None` when `media` does not
/// name an image.
pub fn photo(
    document: &Document,
    class: &str,
    media: Option<&str>,
    alt: &str,
) -> Result<Option<Element>, JsValue> {
    let Some(name) = media.filter(|name| media_kind(name) == Some(MediaKind::Image)) else {
        return Ok(None);
    };
    let image = element(document, "img", class)?;
    image.set_attribute("src", &media_file(name))?;
    image.set_attribute("data-media", name)?;
    image.set_attribute("alt", alt)?;
    Ok(Some(image))
}

/// A cropped region (`crop`) of a room-plate `media` picture in an `img` of class `class`, sized
/// and positioned via `PortraitCrop::frame`.
pub fn cropped_photo(
    document: &Document,
    class: &str,
    media: &str,
    crop: PortraitCrop,
    alt: &str,
) -> Result<Element, JsValue> {
    let image = element(document, "img", class)?;
    image.set_attribute("src", &media_file(media))?;
    image.set_attribute("alt", alt)?;
    let (width, height, left, top) = crop.frame();
    set_style(
        &image,
        &format!("width:{width:.2}%;height:{height:.2}%;left:{left:.2}%;top:{top:.2}%;"),
    )?;
    Ok(image)
}

/// The declaration `property:color;` when `color` is a plain hex colour of a scene file, and
/// nothing otherwise, so a colour never carries anything but a colour into a style.
pub fn accent_style(property: &str, color: Option<&str>) -> String {
    color
        .and_then(css_color)
        .map_or_else(String::new, |color| format!("{property}:{color};"))
}

/// A chamfered glass panel inside a glow wrapper: the wrapper takes the layout and the glow, the
/// inner panel the rim and fill. Returns `(wrapper, panel)`; put the content in the panel.
pub fn glass(
    document: &Document,
    wrapper_class: &str,
    panel_class: &str,
) -> Result<(Element, Element), JsValue> {
    let wrapper = element(document, "div", &format!("ui-glow {wrapper_class}"))?;
    let panel = element(document, "div", &format!("ui-glass {panel_class}"))?;
    append(&wrapper, &panel)?;
    Ok((wrapper, panel))
}

/// A text `<button type="button">` of class `class`, carrying `data-action` when `action` is
/// `Some` and `disabled=""` when `disabled` is true.
pub fn kit_button(
    document: &Document,
    class: &str,
    label: &str,
    action: Option<&str>,
    disabled: bool,
) -> Result<Element, JsValue> {
    let button = text_element(document, "button", class, label)?;
    button.set_attribute("type", "button")?;
    if let Some(action) = action {
        set_action(&button, action)?;
    }
    if disabled {
        button.set_attribute("disabled", "")?;
    }
    Ok(button)
}

/// A container `<button type="button">` of class `class`, carrying `data-action` when `action` is
/// `Some`. Append child elements (icons, avatars, labels) to the returned button.
pub fn kit_button_box(
    document: &Document,
    class: &str,
    action: Option<&str>,
) -> Result<Element, JsValue> {
    let button = element(document, "button", class)?;
    button.set_attribute("type", "button")?;
    if let Some(action) = action {
        set_action(&button, action)?;
    }
    Ok(button)
}

/// An accessible `<button type="button">` container of class `class`, carrying `aria-label`,
/// optional `data-action`, `disabled=""` when `disabled` is true, and an optional child `icon`
/// element.
pub fn kit_icon_button(
    document: &Document,
    class: &str,
    aria_label: &str,
    action: Option<&str>,
    disabled: bool,
    icon: Option<&Element>,
) -> Result<Element, JsValue> {
    let button = kit_button_box(document, class, action)?;
    button.set_attribute("aria-label", aria_label)?;
    if disabled {
        button.set_attribute("disabled", "")?;
    }
    if let Some(icon) = icon {
        append(&button, icon)?;
    }
    Ok(button)
}

/// A stateful text toggle `<button type="button">` that sets `aria-pressed` (`"true"` or
/// `"false"`), selects `active_class` when `active` else `base_class`, and carries `data-action`
/// when `action` is `Some`.
pub fn kit_toggle_button(
    document: &Document,
    base_class: &str,
    active_class: &str,
    label: &str,
    active: bool,
    action: Option<&str>,
) -> Result<Element, JsValue> {
    let class = if active { active_class } else { base_class };
    let button = kit_button(document, class, label, action, false)?;
    button.set_attribute("aria-pressed", if active { "true" } else { "false" })?;
    Ok(button)
}

/// A stateful container toggle `<button type="button">` that sets `aria-pressed` (`"true"` or
/// `"false"`), selects `active_class` when `active` else `base_class`, and carries `data-action`
/// when `action` is `Some`.
pub fn kit_toggle_box(
    document: &Document,
    base_class: &str,
    active_class: &str,
    active: bool,
    action: Option<&str>,
) -> Result<Element, JsValue> {
    let class = if active { active_class } else { base_class };
    let button = kit_button_box(document, class, action)?;
    button.set_attribute("aria-pressed", if active { "true" } else { "false" })?;
    Ok(button)
}

/// An inline badge or pill `<span class="class">text</span>`.
pub fn kit_badge(document: &Document, class: &str, text: &str) -> Result<Element, JsValue> {
    text_element(document, "span", class, text)
}

/// A pill or badge container (`<tag class="class">`) holding an optional leading `icon` element
/// followed by `<span class="text_class">text</span>`.
pub fn kit_pill(
    document: &Document,
    tag: &str,
    class: &str,
    icon: Option<&Element>,
    text_class: &str,
    text: &str,
) -> Result<Element, JsValue> {
    let pill = element(document, tag, class)?;
    if let Some(icon) = icon {
        append(&pill, icon)?;
    }
    append(&pill, &text_element(document, "span", text_class, text)?)?;
    Ok(pill)
}

/// A live-region status or alert notice `<div class="class" role="role">`, appending an optional
/// leading `icon` element followed by `<span>text</span>`.
pub fn kit_notice(
    document: &Document,
    class: &str,
    role: &str,
    icon: Option<&Element>,
    text: &str,
) -> Result<Element, JsValue> {
    let wrap = kit_pill(document, "div", class, icon, "", text)?;
    wrap.set_attribute("role", role)?;
    Ok(wrap)
}

/// A polite live-region status banner `<div class="class" role="status" aria-live="polite">` with
/// an optional leading `icon` element and `<span class="text_class">text</span>`.
pub fn kit_live_notice(
    document: &Document,
    class: &str,
    icon: Option<&Element>,
    text_class: &str,
    text: &str,
) -> Result<Element, JsValue> {
    let bar = kit_pill(document, "div", class, icon, text_class, text)?;
    bar.set_attribute("role", "status")?;
    bar.set_attribute("aria-live", "polite")?;
    Ok(bar)
}

/// A plain-text status or alert notice `<tag class="class" role="role">text</tag>` without an inner
/// `<span>` wrapper.
pub fn kit_text_notice(
    document: &Document,
    tag: &str,
    class: &str,
    role: &str,
    text: &str,
) -> Result<Element, JsValue> {
    let notice = text_element(document, tag, class, text)?;
    notice.set_attribute("role", role)?;
    Ok(notice)
}

/// A card container element (`tag` with `class`), carrying `data-action` when `action` is `Some`.
pub fn kit_card(
    document: &Document,
    tag: &str,
    class: &str,
    action: Option<&str>,
) -> Result<Element, JsValue> {
    let card = element(document, tag, class)?;
    if let Some(action) = action {
        set_action(&card, action)?;
    }
    Ok(card)
}

/// A section header `<header class="header_class">` containing
/// `<h2 class="title_class">title</h2>` and an optional `<p class="caption_class">caption</p>`.
pub fn kit_section_header(
    document: &Document,
    header_class: &str,
    title_class: &str,
    title: &str,
    caption_class: &str,
    caption: Option<&str>,
) -> Result<Element, JsValue> {
    let wrap = element(document, "header", header_class)?;
    append(&wrap, &text_element(document, "h2", title_class, title)?)?;
    if let Some(caption) = caption {
        append(&wrap, &text_element(document, "p", caption_class, caption)?)?;
    }
    Ok(wrap)
}

/// A `<section class="section_class">` beginning with an `<h3 class="title_class">title</h3>`
/// heading.
pub fn kit_labeled_section(
    document: &Document,
    section_class: &str,
    title_class: &str,
    title: &str,
) -> Result<Element, JsValue> {
    let section = element(document, "section", section_class)?;
    append(&section, &text_element(document, "h3", title_class, title)?)?;
    Ok(section)
}

/// An empty-state or placeholder block `<div class="wrap_class">` containing an optional leading
/// `medallion` element, a title `(tag, class, text)`, and a body `(tag, class, text)`.
pub fn kit_empty_block(
    document: &Document,
    wrap_class: &str,
    medallion: Option<&Element>,
    title: (&str, &str, &str),
    body: (&str, &str, &str),
) -> Result<Element, JsValue> {
    let wrap = element(document, "div", wrap_class)?;
    if let Some(medallion) = medallion {
        append(&wrap, medallion)?;
    }
    append(&wrap, &text_element(document, title.0, title.1, title.2)?)?;
    append(&wrap, &text_element(document, body.0, body.1, body.2)?)?;
    Ok(wrap)
}

/// An empty-state block `<div class="wrap_class">` containing an optional leading `medallion`
/// element, `<h2 class="title_class">title</h2>`, and `<p class="text_class">text</p>`.
pub fn kit_empty_state(
    document: &Document,
    wrap_class: &str,
    medallion: Option<&Element>,
    title_class: &str,
    title: &str,
    text_class: &str,
    text: &str,
) -> Result<Element, JsValue> {
    kit_empty_block(
        document,
        wrap_class,
        medallion,
        ("h2", title_class, title),
        ("p", text_class, text),
    )
}

/// A selectable recipient chip (`<button class="ph-cast-chip [ph-cast-on]">`) shared by the Talk
/// cast strip and the Composer `"To"` picker.
pub fn kit_recipient_chip(
    document: &Document,
    label: &str,
    title: &str,
    active: bool,
    action: Option<&str>,
    avatar: &Element,
) -> Result<Element, JsValue> {
    let chip = kit_toggle_box(
        document,
        "ph-cast-chip",
        "ph-cast-chip ph-cast-on",
        active,
        action,
    )?;
    chip.set_attribute("title", title)?;
    append(&chip, avatar)?;
    append(&chip, &text_element(document, "span", "ph-cast-name", label)?)?;
    Ok(chip)
}

/// A dialog container (`<tag class="class" role="dialog">`), setting `aria-label` when `label`
/// is `Some` and `aria-modal="true"` when `modal` is true.
pub fn kit_dialog(
    document: &Document,
    tag: &str,
    class: &str,
    label: Option<&str>,
    modal: bool,
) -> Result<Element, JsValue> {
    let dialog = element(document, tag, class)?;
    dialog.set_attribute("role", "dialog")?;
    if let Some(label) = label {
        dialog.set_attribute("aria-label", label)?;
    }
    if modal {
        dialog.set_attribute("aria-modal", "true")?;
    }
    Ok(dialog)
}

/// A clickable backdrop scrim `<div class="class" data-action="close_action">`.
pub fn kit_scrim(
    document: &Document,
    class: &str,
    close_action: &str,
) -> Result<Element, JsValue> {
    kit_card(document, "div", class, Some(close_action))
}

/// Gives the one element in `layer` whose `data-focus-id` is `id` the `hm-focused` class. An id
/// the layer has no element for leaves nothing focused; the id is validated first so it holds no
/// characters needing quoting.
pub fn mark_focus(layer: &Element, id: Option<&str>) -> Result<(), JsValue> {
    let Some(id) = id.filter(|id| crate::home::model::is_focus_id(id)) else {
        return Ok(());
    };
    if let Some(target) = layer.query_selector(&format!("[data-focus-id=\"{id}\"]"))? {
        let class = target.get_attribute("class").unwrap_or_default();
        target.set_attribute("class", &format!("{class} hm-focused"))?;
    }
    Ok(())
}
