//! The look studio page as elements (`look::studio::LookScreen`), in the phone kit's regions: the
//! header, a heading, the one scrolling body of blocks and the dock of buttons, over the scene. It
//! decides nothing; every tap is the screen's `LookTap`, carried as `data-action`.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_action, text_element};
use crate::look::studio::{LookScreen, LookTap, LookViewer};
use crate::phone_kit::draw::{glyph, page, regions, set_scene, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::shell::PhoneHeader;
use crate::view::kit::photo;

/// The class of the viewer's frame, which a double tap zooms (`ZOOMED_CLASS`) and a swipe steps.
pub const VIEWER_FRAME_CLASS: &str = "ph-viewer-frame";
/// The class the frame takes while zoomed in.
pub const ZOOMED_CLASS: &str = "ph-viewer-zoomed";

/// A round control of the viewer: a glyph or a sign, and its tap.
fn control(
    document: &Document,
    class: &str,
    label: &str,
    tap: Option<&str>,
) -> Result<Element, JsValue> {
    let button = element(document, "button", &format!("ph-viewer-control {class}"))?;
    button.set_attribute("type", "button")?;
    button.set_attribute("aria-label", label)?;
    match tap {
        Some(action) => set_action(&button, action)?,
        None => button.set_attribute("disabled", "")?,
    }
    Ok(button)
}

/// The full-screen viewer over the page: the picture fitted whole, its label and place among the
/// pictures, the steps, the close, and what can be done with the picture.
pub fn viewer(document: &Document, viewer: &LookViewer) -> Result<Element, JsValue> {
    let overlay = element(document, "div", "ph-viewer")?;
    overlay.set_attribute("role", "dialog")?;
    overlay.set_attribute("aria-label", &viewer.item.label)?;
    let close = viewer.close.clone();
    let scrim = element(document, "div", "ph-viewer-scrim")?;
    set_action(&scrim, &close)?;
    append(&overlay, &scrim)?;
    let frame = element(document, "figure", VIEWER_FRAME_CLASS)?;
    if let Some(image) = photo(
        document,
        "ph-viewer-image",
        Some(&viewer.item.picture),
        &viewer.item.label,
    )? {
        append(&frame, &image)?;
    }
    append(&overlay, &frame)?;
    let head = element(document, "div", "ph-viewer-head")?;
    append(
        &head,
        &text_element(
            document,
            "span",
            "ph-viewer-label",
            &format!(
                "{}  ({} of {})",
                viewer.item.label,
                viewer.index + 1,
                viewer.count
            ),
        )?,
    )?;
    let shut = control(document, "ph-viewer-close", "Close", Some(&close))?;
    append(
        &shut,
        &glyph(document, PhoneGlyph::Close, "ph-viewer-glyph")?,
    )?;
    append(&head, &shut)?;
    append(&overlay, &head)?;
    let previous = control(
        document,
        "ph-viewer-previous",
        "Previous picture",
        viewer.previous.as_deref(),
    )?;
    let next = control(
        document,
        "ph-viewer-next",
        "Next picture",
        viewer.next.as_deref(),
    )?;
    append(&overlay, &previous)?;
    append(&overlay, &next)?;
    if !viewer.item.buttons.is_empty() {
        let dock = element(document, "div", "ph-viewer-dock")?;
        for spec in &viewer.item.buttons {
            append(&dock, &shell::button(document, spec)?)?;
        }
        append(&overlay, &dock)?;
    }
    Ok(overlay)
}

/// The element id of the collapsible secondary-actions drawer above the look studio dock.
const DRAWER_ID: &str = "ph-look-drawer";

/// The toggle button that expands or collapses the secondary-actions drawer above the dock.
fn actions_toggle(
    document: &Document,
    open: bool,
    compact_label: bool,
) -> Result<Element, JsValue> {
    let class = if open {
        "ph-btn ph-btn-secondary ph-look-toggle ph-lit"
    } else {
        "ph-btn ph-btn-secondary ph-look-toggle"
    };
    let label = match (compact_label, open) {
        (true, false) => "\u{22ef}",
        (true, true) => "\u{00d7}",
        (false, false) => "Options",
        (false, true) => "Close",
    };
    let button = text_element(document, "button", class, label)?;
    button.set_attribute("type", "button")?;
    button.set_attribute("aria-expanded", if open { "true" } else { "false" })?;
    button.set_attribute("aria-controls", DRAWER_ID)?;
    button.set_attribute(
        "aria-label",
        if open {
            "Hide extra actions"
        } else {
            "Show extra actions"
        },
    )?;
    set_action(&button, &LookTap::ToggleActions.action())?;
    Ok(button)
}

/// The look studio page, with `scene` behind it.
pub fn build(
    document: &Document,
    screen: &LookScreen,
    header: &PhoneHeader,
    scene: Option<&str>,
) -> Result<Element, JsValue> {
    let body = element(document, "main", "ph-body ph-look-body")?;
    append(
        &body,
        &crate::phone_kit::draw::creator::creation_stepper(document, screen.step)?,
    )?;
    if let Some(portrait) = screen.pinned_portrait.as_deref() {
        let pinned = element(document, "div", "ph-look-pinned-preview")?;
        pinned.set_attribute("data-pinned-preview", "true")?;
        if let Some(thumb) = photo(
            document,
            "ph-look-pinned-thumb",
            Some(portrait),
            "Current portrait",
        )? {
            let open = element(document, "button", "ph-look-pinned-btn")?;
            open.set_attribute("type", "button")?;
            open.set_attribute("aria-label", "View current portrait full screen")?;
            set_action(&open, &LookTap::View(portrait.to_owned()).action())?;
            append(&open, &thumb)?;
            append(&pinned, &open)?;
        }
        let meta = element(document, "div", "ph-look-pinned-meta")?;
        append(
            &meta,
            &text_element(
                document,
                "span",
                "ph-look-pinned-title",
                "Editing current portrait",
            )?,
        )?;
        append(
            &meta,
            &text_element(
                document,
                "span",
                "ph-look-pinned-sub",
                "Tap thumbnail to expand · describe changes below",
            )?,
        )?;
        append(&pinned, &meta)?;
        append(&body, &pinned)?;
    }
    append(
        &body,
        &text_element(document, "h2", "ph-join-heading", &screen.heading)?,
    )?;
    for block in &screen.blocks {
        append(&body, &page::block(document, block)?)?;
    }
    let has_drawer = !screen.drawer_buttons.is_empty();
    let drawer_open = has_drawer && screen.drawer_open;
    let dock_class = if drawer_open {
        "ph-dock ph-look-dock ph-look-dock-open"
    } else {
        "ph-dock ph-look-dock"
    };
    let dock = element(document, "div", dock_class)?;
    if let Some(notice) = screen.dock_notice.as_deref().filter(|t| !t.trim().is_empty()) {
        let banner = text_element(
            document,
            "div",
            "ph-notice ph-notice-warn ph-dock-notice",
            notice,
        )?;
        banner.set_attribute("role", "alert")?;
        append(&dock, &banner)?;
    }
    if drawer_open {
        let drawer = element(document, "div", "ph-look-drawer")?;
        drawer.set_attribute("id", DRAWER_ID)?;
        drawer.set_attribute("role", "region")?;
        drawer.set_attribute("aria-label", "Extra actions")?;
        for spec in &screen.drawer_buttons {
            append(&drawer, &shell::button(document, spec)?)?;
        }
        append(&dock, &drawer)?;
    }
    let bar_class = if has_drawer && screen.buttons.len() > 1 {
        "ph-look-dock-bar ph-look-dock-bar-multi"
    } else {
        "ph-look-dock-bar"
    };
    let bar = element(document, "div", bar_class)?;
    for spec in &screen.buttons {
        append(&bar, &shell::button(document, spec)?)?;
    }
    if has_drawer {
        append(
            &bar,
            &actions_toggle(document, drawer_open, screen.buttons.len() > 1)?,
        )?;
    }
    append(&dock, &bar)?;
    let drawn = regions(
        document,
        "ph-live ph-look",
        false,
        Some(header),
        None,
        &body,
        &dock,
    )?;
    if drawer_open {
        let scrim = element(document, "div", "ph-look-drawer-scrim")?;
        scrim.set_attribute("aria-hidden", "true")?;
        set_action(&scrim, &LookTap::ToggleActions.action())?;
        append(&drawn, &scrim)?;
    }
    if let Some(open) = &screen.viewer {
        append(&drawn, &viewer(document, open)?)?;
    }
    set_scene(&drawn, scene)?;
    Ok(drawn)
}
