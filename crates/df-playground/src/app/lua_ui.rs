//! Live poller and safe DOM patcher for server-authored Lua UI CRUD documents.
//!
//! Fetches `GET /play/ui/lua?surface=...` on a gentle interval and reconciles the stylesheet,
//! selector overrides, and custom blocks using safe DOM APIs (`create_element` and
//! `set_text_content` only; never `innerHTML`).

use std::cell::{Cell, RefCell};

use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, Element, HtmlElement};

use crate::dom::{append, class_attribute, document, element, text_element};
use crate::lua_ui_wire::{
    UiBlockKind, UiCustomBlock, UiMountSlot, UiNodeOverride, UiPatchDocument, UiSurface,
    is_safe_attr_name, is_safe_class_token, is_safe_css_prop_name, is_safe_css_selector,
    is_safe_css_value, merge_class_list, parse_ui_patch_response, render_lua_stylesheet,
    surface_matches,
};
use crate::net::fetch_text;
use crate::path::UI_LUA;
use crate::view::kit::kit_button;

/// Poll interval for Lua UI patch updates (milliseconds).
const POLL_INTERVAL_MS: u32 = 1_500;
/// Element id for the injected Lua UI `<style>` tag.
const STYLE_ELEMENT_ID: &str = "df-lua-ui-style";
/// Data attribute tagging Lua-managed custom UI blocks by id.
const BLOCK_ID_ATTR: &str = "data-lua-ui-block";

thread_local! {
    /// Ensures `start_polling` spawns at most one live poll loop per page load.
    static POLLING_STARTED: Cell<bool> = const { Cell::new(false) };
    /// Most recent Lua UI patch applied, re-applied after DOM redraws so overrides and blocks
    /// persist across device rebuilds and slot swaps.
    static LAST_PATCH: RefCell<Option<UiPatchDocument>> = const { RefCell::new(None) };
}

/// Starts the background Lua UI patch poller once per page boot.
pub fn start_polling() {
    if POLLING_STARTED.with(|started| started.replace(true)) {
        return;
    }
    spawn_local(poll_loop());
}

/// Re-applies the last fetched Lua UI patch to `dom_doc` after a DOM redraw.
pub fn reapply(dom_doc: &Document) {
    LAST_PATCH.with(|cell| {
        if let Some(patch) = cell.borrow().as_ref() {
            let surface = detect_surface(dom_doc);
            apply_patch(dom_doc, patch, surface);
        }
    });
}

/// Detects whether the current DOM represents the TV shared screen or a phone client.
fn detect_surface(doc: &Document) -> UiSurface {
    if doc.query_selector(".tv-stage").ok().flatten().is_some() {
        UiSurface::Tv
    } else {
        UiSurface::Phone
    }
}

async fn poll_loop() {
    let mut last_revision: Option<u64> = None;
    let mut last_surface: Option<UiSurface> = None;

    loop {
        if let Ok(dom_doc) = document()
            && !dom_doc.hidden()
        {
            let surface = detect_surface(&dom_doc);
            let url = format!("{UI_LUA}?surface={}", surface.as_query_str());
            if let Ok(body) = fetch_text(&url).await
                && let Ok(patch) = parse_ui_patch_response(&body)
                && (last_revision != Some(patch.revision) || last_surface != Some(surface))
            {
                apply_patch(&dom_doc, &patch, surface);
                last_revision = Some(patch.revision);
                last_surface = Some(surface);
                LAST_PATCH.with(|cell| {
                    *cell.borrow_mut() = Some(patch);
                });
            }
        }
        TimeoutFuture::new(POLL_INTERVAL_MS).await;
    }
}

/// Applies a complete [`UiPatchDocument`] to `dom_doc` for the active `surface`.
pub fn apply_patch(dom_doc: &Document, patch: &UiPatchDocument, surface: UiSurface) {
    upsert_stylesheet(dom_doc, patch, surface);
    for ov in &patch.overrides {
        if surface_matches(ov.surface, surface) {
            apply_override(dom_doc, ov);
        }
    }
    reconcile_custom_blocks(dom_doc, &patch.custom_blocks, surface);
}

fn upsert_stylesheet(dom_doc: &Document, patch: &UiPatchDocument, surface: UiSurface) {
    let css = render_lua_stylesheet(patch, surface);
    let style_el = match dom_doc.get_element_by_id(STYLE_ELEMENT_ID) {
        Some(existing) => existing,
        None => {
            let Ok(created) = dom_doc.create_element("style") else {
                return;
            };
            let _ = created.set_attribute("id", STYLE_ELEMENT_ID);
            if let Ok(Some(head)) = dom_doc.query_selector("head") {
                let _ = append(&head, &created);
            } else if let Some(body) = dom_doc.body() {
                let _ = append(&body, &created);
            }
            created
        }
    };
    style_el.set_text_content(Some(&css));
}

fn apply_override(dom_doc: &Document, ov: &UiNodeOverride) {
    let selector = ov.selector.trim();
    if !is_safe_css_selector(selector) {
        return;
    }
    let Ok(nodes) = dom_doc.query_selector_all(selector) else {
        return;
    };
    for index in 0..nodes.length() {
        let Some(el) = nodes
            .item(index)
            .and_then(|node| node.dyn_into::<Element>().ok())
        else {
            continue;
        };
        if let Some(text) = &ov.text {
            el.set_text_content(Some(text));
        }
        if !ov.add_classes.is_empty() || !ov.remove_classes.is_empty() {
            let merged =
                merge_class_list(&class_attribute(&el), &ov.add_classes, &ov.remove_classes);
            if merged.is_empty() {
                let _ = el.remove_attribute("class");
            } else {
                let _ = el.set_attribute("class", &merged);
            }
        }
        for (attr, val) in &ov.attrs {
            if is_safe_attr_name(attr) {
                let _ = el.set_attribute(attr, val);
            }
        }
        if let Some(html) = el.dyn_ref::<HtmlElement>() {
            let style = html.style();
            for (prop, val) in &ov.styles {
                let prop = prop.trim();
                let val = val.trim();
                if is_safe_css_prop_name(prop) && is_safe_css_value(val) {
                    let _ = style.set_property(prop, val);
                }
            }
            if let Some(visible) = ov.visible {
                if visible {
                    let _ = style.remove_property("display");
                } else {
                    let _ = style.set_property("display", "none");
                }
            }
            if let Some(order) = ov.order {
                let _ = style.set_property("order", &order.to_string());
            }
        }
    }
}

fn reconcile_custom_blocks(dom_doc: &Document, blocks: &[UiCustomBlock], surface: UiSurface) {
    remove_all_blocks(dom_doc);

    let mut active: Vec<&UiCustomBlock> = blocks
        .iter()
        .filter(|block| !block.id.trim().is_empty() && surface_matches(block.surface, surface))
        .collect();
    active.sort_by(|left, right| {
        left.order
            .cmp(&right.order)
            .then_with(|| left.id.cmp(&right.id))
    });

    for block in active
        .iter()
        .copied()
        .filter(|block| block.slot != UiMountSlot::MainTop)
    {
        let Some(target) = resolve_mount_target(dom_doc, block.slot) else {
            continue;
        };
        let Ok(node) = build_custom_block(dom_doc, block) else {
            continue;
        };
        let _ = append(&target, &node);
    }

    // Insert `MainTop` blocks in reverse sorted order at `first_child()` so ascending `order`
    // renders top-to-bottom (`order: 1` above `order: 2`) and stays above `MainBottom` blocks.
    for block in active
        .iter()
        .rev()
        .copied()
        .filter(|block| block.slot == UiMountSlot::MainTop)
    {
        let Some(target) = resolve_mount_target(dom_doc, block.slot) else {
            continue;
        };
        let Ok(node) = build_custom_block(dom_doc, block) else {
            continue;
        };
        let first = target.first_child();
        let _ = target.insert_before(&node, first.as_ref());
    }
}

fn remove_all_blocks(dom_doc: &Document) {
    let Ok(existing) = dom_doc.query_selector_all("[data-lua-ui-block]") else {
        return;
    };
    let mut to_remove = Vec::with_capacity(existing.length() as usize);
    for index in 0..existing.length() {
        if let Some(el) = existing
            .item(index)
            .and_then(|node| node.dyn_into::<Element>().ok())
        {
            to_remove.push(el);
        }
    }
    for el in to_remove {
        el.remove();
    }
}

fn resolve_mount_target(dom_doc: &Document, slot: UiMountSlot) -> Option<Element> {
    let primary = match slot {
        UiMountSlot::Header => "header",
        UiMountSlot::MainTop | UiMountSlot::MainBottom => "main",
        UiMountSlot::Footer => "footer",
        UiMountSlot::TvHeading => ".tv-heading",
        UiMountSlot::TvStage => ".tv-stage",
        UiMountSlot::Overlay => "body",
    };
    if let Ok(Some(found)) = dom_doc.query_selector(primary) {
        return Some(found);
    }
    if primary != "main"
        && let Ok(Some(main)) = dom_doc.query_selector("main")
    {
        return Some(main);
    }
    dom_doc.body().map(Element::from)
}

fn build_custom_block(dom_doc: &Document, block: &UiCustomBlock) -> Result<Element, JsValue> {
    let mut classes = format!("df-lua-block df-lua-block-{}", block.kind.as_str());
    if let Some(tone) = block.tone.as_deref().map(str::trim)
        && is_safe_class_token(tone)
    {
        classes.push_str(" df-lua-tone-");
        classes.push_str(tone);
    }

    let root = match block.kind {
        UiBlockKind::Button => {
            let caption = block
                .label
                .as_deref()
                .or(block.text.as_deref())
                .or(block.title.as_deref())
                .unwrap_or("");
            kit_button(dom_doc, &classes, caption, block.action.as_deref(), false)?
        }
        UiBlockKind::Banner | UiBlockKind::Card | UiBlockKind::Badge => {
            element(dom_doc, "div", &classes)?
        }
        UiBlockKind::Paragraph => element(dom_doc, "p", &classes)?,
        UiBlockKind::Divider => element(dom_doc, "hr", &classes)?,
    };
    root.set_attribute(BLOCK_ID_ATTR, &block.id)?;
    root.set_attribute("data-lua-ui-slot", block.slot.as_str())?;
    root.set_attribute("data-lua-ui-kind", block.kind.as_str())?;

    match block.kind {
        UiBlockKind::Divider | UiBlockKind::Button => {}
        UiBlockKind::Paragraph | UiBlockKind::Badge => {
            let body = block
                .text
                .as_deref()
                .or(block.title.as_deref())
                .or(block.label.as_deref())
                .unwrap_or("");
            root.set_text_content(Some(body));
        }
        UiBlockKind::Banner | UiBlockKind::Card => {
            if let Some(title) = &block.title {
                let heading = text_element(dom_doc, "div", "df-lua-block-title", title)?;
                append(&root, &heading)?;
            }
            if let Some(text) = &block.text {
                let copy = text_element(dom_doc, "p", "df-lua-block-text", text)?;
                append(&root, &copy)?;
            }
            if let Some(label) = &block.label {
                let btn = kit_button(
                    dom_doc,
                    "df-lua-block-action",
                    label,
                    block.action.as_deref(),
                    false,
                )?;
                append(&root, &btn)?;
            }
        }
    }

    if let Some(html) = root.dyn_ref::<HtmlElement>() {
        let style = html.style();
        for (prop, val) in &block.styles {
            let prop = prop.trim();
            let val = val.trim();
            if is_safe_css_prop_name(prop) && is_safe_css_value(val) {
                let _ = style.set_property(prop, val);
            }
        }
        if !block.visible {
            let _ = style.set_property("display", "none");
        }
        if block.order != 0 {
            let _ = style.set_property("order", &block.order.to_string());
        }
    }

    Ok(root)
}
