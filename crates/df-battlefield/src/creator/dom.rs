//! DOM element lookup, text status updates, and listener binding helpers for the Character Creator.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;
use web_sys::{
    AddEventListenerOptions, Document, Element, EventTarget, HtmlElement, HtmlInputElement,
    HtmlSelectElement,
};

use super::CreatorApp;

pub(super) fn on<F>(
    app: &Rc<RefCell<CreatorApp>>,
    target: &EventTarget,
    kind: &str,
    passive: bool,
    mut handler: F,
) -> Result<(), String>
where
    F: FnMut(&mut CreatorApp, &web_sys::Event) + 'static,
{
    let weak: Weak<RefCell<CreatorApp>> = Rc::downgrade(app);
    let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
        if let Some(rc) = weak.upgrade() {
            handler(&mut rc.borrow_mut(), &ev);
        }
    });
    let opts = AddEventListenerOptions::new();
    opts.set_passive(passive);
    target
        .add_event_listener_with_callback_and_add_event_listener_options(
            kind,
            listener.as_ref().unchecked_ref(),
            &opts,
        )
        .map_err(|_| format!("failed to bind {kind}"))?;
    app.borrow_mut().listeners.push(listener);
    Ok(())
}

pub(super) fn on_el<F>(
    app: &Rc<RefCell<CreatorApp>>,
    el: &Element,
    kind: &str,
    handler: F,
) -> Result<(), String>
where
    F: FnMut(&mut CreatorApp, &web_sys::Event) + 'static,
{
    on(app, el.as_ref(), kind, false, handler)
}

pub(super) fn on_id<F>(
    app: &Rc<RefCell<CreatorApp>>,
    doc: &Document,
    id: &str,
    kind: &str,
    handler: F,
) -> Result<(), String>
where
    F: FnMut(&mut CreatorApp, &web_sys::Event) + 'static,
{
    if let Some(el) = doc.get_element_by_id(id) {
        on_el(app, &el, kind, handler)?;
    }
    Ok(())
}

pub(super) fn input_f32(ev: &web_sys::Event) -> Option<f32> {
    ev.target()?
        .dyn_into::<HtmlInputElement>()
        .ok()?
        .value()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

pub(super) fn get_select(doc: &Document, id: &str) -> Option<HtmlSelectElement> {
    doc.get_element_by_id(id)?.dyn_into().ok()
}

pub(super) fn get_input(doc: &Document, id: &str) -> Option<HtmlInputElement> {
    doc.get_element_by_id(id)?.dyn_into().ok()
}

pub(super) fn set_text(doc: &Document, id: &str, text: &str) {
    if let Some(el) = doc.get_element_by_id(id) {
        el.set_text_content(Some(text));
    }
}

pub(super) fn set_status(doc: &Document, msg: &str, is_error: bool) {
    if let Some(el) = doc.get_element_by_id("cc-status") {
        el.set_text_content(Some(msg));
        el.set_class_name(if is_error {
            "cc-status error"
        } else {
            "cc-status"
        });
    }
}

pub(super) fn show_error(doc: &Document, msg: &str) {
    set_text(doc, "cc-error-msg", msg);
    if let Some(box_el) = doc
        .get_element_by_id("cc-error")
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    {
        box_el.set_hidden(false);
    }
}

pub(super) fn linear_to_hex(lin: [f32; 3]) -> String {
    let to_u8 = |v: f32| -> u8 {
        let v = v.clamp(0.0, 1.0);
        let srgb = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (srgb * 255.0).round().clamp(0.0, 255.0) as u8
    };
    format!(
        "#{:02x}{:02x}{:02x}",
        to_u8(lin[0]),
        to_u8(lin[1]),
        to_u8(lin[2])
    )
}
