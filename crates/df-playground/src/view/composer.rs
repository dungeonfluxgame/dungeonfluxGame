//! The phone's composer as elements: who to talk to, the strip that shows a recording, a note, and
//! the row with the microphone, the box and Send.
//!
//! It draws a `ComposerView` and decides nothing. The composer is built with the phone, and after
//! that `sync` brings the same elements up to date in place, so the box keeps its focus, caret and
//! text while a recording runs or a question is on its way. Text is set as text, never as markup,
//! and every element a later update needs carries a `data-composer` marker.

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element, HtmlInputElement, HtmlSelectElement};

use crate::composer::{ComposerState, ComposerView, MicLook};
use crate::dom::{append, button, document, element, option, select, text_element};

const MAXIMUM_LEVEL_PERMILLE: u16 = 1_000;

fn mark(element: &Element, name: &str) -> Result<(), JsValue> {
    element.set_attribute("data-composer", name)
}

fn find(root: &Element, name: &str) -> Result<Element, JsValue> {
    root.query_selector(&format!("[data-composer=\"{name}\"]"))?
        .ok_or_else(|| JsValue::from_str(&format!("the composer has no {name}")))
}

fn set_flag(element: &Element, attribute: &str, on: bool) -> Result<(), JsValue> {
    if element.has_attribute(attribute) == on {
        return Ok(());
    }
    if on {
        element.set_attribute(attribute, "")
    } else {
        element.remove_attribute(attribute)
    }
}

/// A button with a marker, so `sync` finds it again.
fn marked_button(
    document: &Document,
    name: &str,
    class: &str,
    label: &str,
    action: &str,
) -> Result<Element, JsValue> {
    let control = button(document, class, label, action)?;
    mark(&control, name)?;
    Ok(control)
}

/// The composer, drawn for `view`, with `draft` in its box.
pub fn build(document: &Document, view: &ComposerView, draft: &str) -> Result<Element, JsValue> {
    let bar = element(document, "div", "composer")?;

    let who = element(document, "label", "composer-who")?;
    mark(&who, "who")?;
    append(
        &who,
        &text_element(document, "span", "composer-who-label", "Talk to")?,
    )?;
    let menu = select(document, "Talk to", "talk-to")?;
    mark(&menu, "menu")?;
    append(&who, &menu)?;
    append(&bar, &who)?;

    let live = element(document, "div", "composer-live")?;
    mark(&live, "live")?;
    append(&live, &element(document, "span", "composer-rec-dot")?)?;
    let live_text = element(document, "span", "composer-live-text")?;
    mark(&live_text, "live-text")?;
    append(&live, &live_text)?;
    let level = element(document, "span", "composer-level")?;
    mark(&level, "level")?;
    append(&level, &element(document, "i", "")?)?;
    append(&live, &level)?;
    append(
        &live,
        &marked_button(
            document,
            "cancel",
            "composer-cancel",
            "Cancel",
            "mic-cancel",
        )?,
    )?;
    append(&bar, &live)?;

    let note = element(document, "div", "composer-note")?;
    mark(&note, "note")?;
    note.set_attribute("role", "status")?;
    append(&bar, &note)?;

    let row = element(document, "div", "composer-row")?;
    append(
        &row,
        &marked_button(document, "mic", "composer-mic", "Talk", "mic")?,
    )?;
    let field_wrap = element(document, "div", "composer-field-wrap")?;
    mark(&field_wrap, "field-wrap")?;
    let field = element(document, "input", "composer-field")?;
    mark(&field, "field")?;
    field.set_attribute("type", "text")?;
    field.set_attribute("size", "1")?;
    field.set_attribute("autocomplete", "off")?;
    field.set_attribute("enterkeyhint", "send")?;
    field.set_attribute("aria-label", "Say or do something")?;
    field
        .clone()
        .dyn_into::<HtmlInputElement>()?
        .set_value(draft);
    append(&field_wrap, &field)?;
    let clear = marked_button(
        document,
        "clear",
        "composer-clear",
        "\u{00d7}",
        "composer-clear",
    )?;
    clear.set_attribute("aria-label", "Clear text")?;
    clear.set_attribute("title", "Clear text")?;
    append(&field_wrap, &clear)?;
    append(&row, &field_wrap)?;
    append(
        &row,
        &marked_button(document, "send", "composer-send", "Send", "send")?,
    )?;
    append(&bar, &row)?;

    apply(&bar, view)?;
    Ok(bar)
}

/// Brings the composer on the page up to date with `view`, without touching its box's text.
pub fn sync(view: &ComposerView) -> Result<(), JsValue> {
    let Some(bar) = document()?.query_selector(".composer")? else {
        return Ok(());
    };
    apply(&bar, view)
}

/// Brings the composer inside `slot` up to date with `view` in place, without replacing DOM nodes
/// or touching the text box's value, focus, or caret. Returns `true` when an existing composer was
/// updated, or `false` when `slot` has no composer yet and must be built.
pub fn sync_in(slot: &Element, view: &ComposerView) -> Result<bool, JsValue> {
    let Some(bar) = slot.query_selector(".composer")? else {
        return Ok(false);
    };
    apply(&bar, view)?;
    Ok(true)
}

/// The attribute on the box while it is disabled after it had the focus: enabled again, it takes
/// the focus back, so a box the table blocked for a moment does not drop the person typing.
const REFOCUS_MARK: &str = "data-refocus";

/// The composer's box as the person left it before a redraw: the element, its text, and the caret
/// (its selection) when it had the focus or was waiting to take it back.
pub struct KeptField {
    field: HtmlInputElement,
    text: String,
    caret: Option<(u32, u32)>,
}

/// The box on the page now, as it is, when there is one.
pub fn keep_field() -> Option<KeptField> {
    let document = document().ok()?;
    let field = document
        .query_selector(".composer [data-composer=\"field\"]")
        .ok()??
        .dyn_into::<HtmlInputElement>()
        .ok()?;
    let focused = document
        .active_element()
        .is_some_and(|active| active.is_same_node(Some(&field)));
    let caret = (focused || field.has_attribute(REFOCUS_MARK)).then(|| {
        let start = field.selection_start().ok().flatten().unwrap_or(0);
        let end = field.selection_end().ok().flatten().unwrap_or(start);
        (start, end)
    });
    Some(KeptField {
        text: field.value(),
        caret,
        field,
    })
}

/// Gives the box a redraw built anew what `kept` held: the text the person had typed, and the
/// focus and caret when it had them (taken back once it is enabled, when it is drawn disabled). A
/// box the redraw left in place keeps all of it already.
pub fn restore_field(kept: &KeptField) -> Result<(), JsValue> {
    let Some(field) = document()?.query_selector(".composer [data-composer=\"field\"]")? else {
        return Ok(());
    };
    if field.is_same_node(Some(&kept.field)) {
        return Ok(());
    }
    let field = field.dyn_into::<HtmlInputElement>()?;
    field.set_value(&kept.text);
    let Some((start, end)) = kept.caret else {
        return Ok(());
    };
    if field.disabled() {
        return field.set_attribute(REFOCUS_MARK, "");
    }
    field.focus()?;
    field.set_selection_range(start, end)
}

/// Puts `text` in the box (a transcript, or nothing after an answer) and, when asked, gives the
/// box the focus so the person can read and change it.
pub fn set_text(text: &str, focus: bool) -> Result<(), JsValue> {
    let Some(bar) = document()?.query_selector(".composer")? else {
        return Ok(());
    };
    let field = find(&bar, "field")?.dyn_into::<HtmlInputElement>()?;
    field.set_value(text);
    if focus {
        field.focus()?;
    }
    Ok(())
}

fn apply(bar: &Element, view: &ComposerView) -> Result<(), JsValue> {
    let document = document()?;
    bar.set_attribute("data-state", view.state.key())?;
    set_flag(bar, "data-waiting", view.send_waiting)?;

    set_flag(&find(bar, "who")?, "hidden", view.targets.is_empty())?;
    let menu = find(bar, "menu")?;
    let listed = menu.children();
    let same = listed.length() as usize == view.targets.len()
        && view.targets.iter().enumerate().all(|(index, target)| {
            u32::try_from(index)
                .ok()
                .and_then(|index| listed.item(index))
                .is_some_and(|item| {
                    item.get_attribute("value").as_deref() == Some(target.id.as_str())
                        && item.text_content().as_deref() == Some(target.name.as_str())
                })
        });
    if !same {
        menu.set_text_content(None);
        for target in &view.targets {
            let chosen = view.selected.as_deref() == Some(target.id.as_str());
            append(&menu, &option(&document, &target.id, &target.name, chosen)?)?;
        }
    }
    if let Some(selected) = &view.selected {
        menu.dyn_into::<HtmlSelectElement>()?.set_value(selected);
    }

    let live = find(bar, "live")?;
    set_flag(&live, "hidden", view.live.is_none())?;
    find(bar, "live-text")?.set_text_content(view.live.as_deref());
    let level = find(bar, "level")?;
    set_flag(&level, "hidden", view.state != ComposerState::Recording)?;
    level.set_attribute(
        "style",
        &format!(
            "--level: {}%",
            view.level_permille.min(MAXIMUM_LEVEL_PERMILLE) / 10
        ),
    )?;
    let cancel = find(bar, "cancel")?;
    set_flag(&cancel, "hidden", !view.cancel_visible)?;
    let cancel_label = if view.state == ComposerState::Transcribing {
        "Cancel transcription"
    } else {
        "Cancel recording"
    };
    cancel.set_attribute("aria-label", cancel_label)?;
    cancel.set_attribute("title", cancel_label)?;

    let (note, is_hint) = match (&view.note, &view.mic) {
        (Some(note), _) => (Some(note.as_str()), false),
        (None, MicLook::Unavailable { reason }) => (Some(reason.as_str()), true),
        (None, _) => (None, false),
    };
    let note_element = find(bar, "note")?;
    note_element.set_text_content(note);
    set_flag(&note_element, "hidden", note.is_none())?;
    set_flag(&note_element, "data-hint", is_hint)?;

    let mic = find(bar, "mic")?;
    let mic_title = view.mic.title();
    mic.set_text_content(Some(view.mic.label()));
    mic.set_attribute("title", &mic_title)?;
    mic.set_attribute("aria-label", &mic_title)?;
    mic.set_attribute(
        "aria-pressed",
        if view.mic == MicLook::Recording {
            "true"
        } else {
            "false"
        },
    )?;
    set_flag(&mic, "disabled", !view.mic.enabled())?;

    let field = find(bar, "field")?.dyn_into::<HtmlInputElement>()?;
    if field.placeholder() != view.field_placeholder {
        field.set_placeholder(view.field_placeholder);
    }
    // Disabled while the person types (e.g. session end), the box takes the focus back if it is
    // enabled again, unless they moved on to something else meanwhile. A box disabled for a
    // question on its way does not: the answer leaves it empty.
    let focused = document
        .active_element()
        .is_some_and(|active| active.is_same_node(Some(&field)));
    let in_flight = matches!(
        view.state,
        ComposerState::Transcribing | ComposerState::Sending
    );
    if !view.field_enabled && focused && !in_flight {
        field.set_attribute(REFOCUS_MARK, "")?;
    }
    if field.disabled() != !view.field_enabled {
        field.set_disabled(!view.field_enabled);
    }
    if view.field_enabled && field.has_attribute(REFOCUS_MARK) {
        field.remove_attribute(REFOCUS_MARK)?;
        let elsewhere = document.active_element().is_some_and(|active| {
            document
                .body()
                .is_none_or(|body| !body.is_same_node(Some(&active)))
        });
        if !elsewhere {
            field.focus()?;
        }
    }
    let limit = i32::try_from(view.field_limit).unwrap_or(i32::MAX);
    if field.max_length() != limit {
        field.set_max_length(limit);
    }

    let field_wrap = find(bar, "field-wrap")?;
    set_flag(&field_wrap, "data-has-clear", view.clear_visible)?;
    let clear = find(bar, "clear")?;
    set_flag(&clear, "hidden", !view.clear_visible)?;

    let send = find(bar, "send")?;
    if send.text_content().as_deref() != Some(view.send_label) {
        send.set_text_content(Some(view.send_label));
    }
    send.set_attribute("title", view.send_title)?;
    send.set_attribute("aria-label", view.send_title)?;
    set_flag(&send, "disabled", !view.send_enabled)?;
    set_flag(&send, "data-waiting", view.send_waiting)?;
    Ok(())
}
