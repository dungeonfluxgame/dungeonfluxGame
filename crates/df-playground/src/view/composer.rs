//! The phone's composer as elements: who to talk to, the strip that shows a recording, a note, and
//! the row with the microphone, the box and Send.
//!
//! It draws a `ComposerView` and decides nothing. The composer is built with the phone, and after
//! that `sync` brings the same elements up to date in place, so the box keeps its focus, caret and
//! text while a recording runs or a question is on its way. Text is set as text, never as markup,
//! and every element a later update needs carries a `data-composer` marker.

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element, HtmlInputElement};

use crate::composer::{ComposerState, ComposerView, MicLook};
use crate::dom::{append, button, document, element, set_action, text_element};
use crate::phone_kit::draw::glyph;
use crate::phone_kit::glyph::PhoneGlyph;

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

/// Selector matching the live Act composer bar (never `.composer.composer-talk` on the Talk tab).
const BAR_SELECTOR: &str = ".composer[data-composer=\"bar\"]";

/// The composer, drawn for `view`, with `draft` in its box.
pub fn build(document: &Document, view: &ComposerView, draft: &str) -> Result<Element, JsValue> {
    let bar = element(document, "div", "composer")?;
    mark(&bar, "bar")?;

    let who = element(document, "details", "composer-who composer-who-picker")?;
    mark(&who, "who")?;
    let summary = element(document, "summary", "composer-who-chip")?;
    let who_avatar = element(document, "span", "composer-who-avatar")?;
    mark(&who_avatar, "who-avatar")?;
    append(&summary, &who_avatar)?;
    let who_label = text_element(document, "span", "composer-who-label", "To: Everyone")?;
    mark(&who_label, "who-label")?;
    append(&summary, &who_label)?;
    append(&who, &summary)?;
    let strip = element(document, "div", "ph-cast composer-who-strip")?;
    mark(&strip, "who-strip")?;
    append(&who, &strip)?;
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
        &marked_button(document, "mic", "composer-mic", "Mic", "mic")?,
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
    let Some(bar) = document()?.query_selector(BAR_SELECTOR)? else {
        return Ok(());
    };
    apply(&bar, view)
}

/// Brings the composer inside `slot` up to date with `view` in place, without replacing DOM nodes
/// or touching the text box's value, focus, or caret. Returns `true` when an existing composer was
/// updated, or `false` when `slot` has no composer yet and must be built.
pub fn sync_in(slot: &Element, view: &ComposerView) -> Result<bool, JsValue> {
    let Some(bar) = slot.query_selector(BAR_SELECTOR)? else {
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
    // `build()` already seeded `field.value()` from authoritative `app.voice.draft`; never
    // re-inject stale DOM text over an intentionally cleared composer.
    let same_text = field.value() == kept.text;
    let Some((start, end)) = kept.caret else {
        return Ok(());
    };
    if field.disabled() {
        return field.set_attribute(REFOCUS_MARK, "");
    }
    field.focus()?;
    if same_text {
        field.set_selection_range(start, end)
    } else {
        Ok(())
    }
}

/// Puts `text` in the box (a transcript, or nothing after an answer) and, when asked, gives the
/// box the focus so the person can read and change it.
pub fn set_text(text: &str, focus: bool) -> Result<(), JsValue> {
    let Some(bar) = document()?.query_selector(BAR_SELECTOR)? else {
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

    let who = find(bar, "who")?;
    set_flag(&who, "hidden", view.targets.is_empty())?;
    let selected_id = view.selected.as_deref();
    let selected_target = selected_id.and_then(|id| {
        view.targets.iter().find(|target| target.id == id)
    });
    let selected_label = match selected_target {
        Some(target) if !target.id.is_empty() => format!("To: {}", target.name),
        Some(_) => "To: Everyone".to_owned(),
        None => "To: Choose recipient".to_owned(),
    };
    if let Ok(label_el) = find(bar, "who-label") {
        label_el.set_text_content(Some(&selected_label));
    }
    if let Ok(avatar_slot) = find(bar, "who-avatar") {
        avatar_slot.set_text_content(None);
        let resolved = selected_target
            .filter(|t| !t.id.is_empty())
            .and_then(|target| {
                crate::app::pages::resolve_live_portrait(&target.id)
                    .or_else(|| crate::app::pages::resolve_live_portrait(&target.name))
            });
        if let Some((person_name, media, crop)) = resolved {
            append(
                &avatar_slot,
                &crate::phone_kit::draw::talk::mini_avatar(
                    &document,
                    Some(&media),
                    crop,
                    &person_name,
                    false,
                )?,
            )?;
        } else if let Some(target) = selected_target.filter(|t| !t.id.is_empty()) {
            append(
                &avatar_slot,
                &crate::phone_kit::draw::talk::mini_avatar(
                    &document,
                    None,
                    None,
                    &target.name,
                    false,
                )?,
            )?;
        } else {
            let badge = element(&document, "span", "ph-attr-avatar ph-attr-room")?;
            badge.set_attribute("aria-hidden", "true")?;
            append(
                &badge,
                &glyph(&document, PhoneGlyph::Talk, "ph-attr-glyph")?,
            )?;
            append(&avatar_slot, &badge)?;
        }
    }
    if let Ok(strip) = find(bar, "who-strip") {
        let sig = format!(
            "{}|{}",
            selected_id.unwrap_or("<none>"),
            view.targets
                .iter()
                .map(|t| format!("{}:{}", t.id, t.name))
                .collect::<Vec<_>>()
                .join(",")
        );
        if strip.get_attribute("data-sig").as_deref() != Some(sig.as_str()) {
            strip.set_attribute("data-sig", &sig)?;
            strip.set_text_content(None);
            for target in &view.targets {
                let on = selected_id == Some(target.id.as_str());
                let chip = element(
                    &document,
                    "button",
                    if on {
                        "ph-cast-chip ph-cast-on"
                    } else {
                        "ph-cast-chip"
                    },
                )?;
                chip.set_attribute("type", "button")?;
                chip.set_attribute("aria-pressed", if on { "true" } else { "false" })?;
                let display_name = if target.id.is_empty() {
                    "Everyone"
                } else {
                    target.name.as_str()
                };
                chip.set_attribute("title", display_name)?;
                set_action(&chip, &format!("talk-pick:{}", target.id))?;
                if target.id.is_empty() {
                    let room_face = element(&document, "span", "ph-cast-portrait ph-cast-room")?;
                    append(
                        &room_face,
                        &glyph(&document, PhoneGlyph::Talk, "ph-cast-glyph")?,
                    )?;
                    append(&chip, &room_face)?;
                } else {
                    let resolved = crate::app::pages::resolve_live_portrait(&target.id)
                        .or_else(|| crate::app::pages::resolve_live_portrait(&target.name));
                    let (media, crop) = match resolved {
                        Some((_, m, c)) => (Some(m), c),
                        None => (None, None),
                    };
                    let face = element(&document, "span", "ph-cast-portrait")?;
                    append(
                        &face,
                        &crate::phone_kit::draw::talk::mini_avatar(
                            &document,
                            media.as_deref(),
                            crop,
                            display_name,
                            false,
                        )?,
                    )?;
                    append(&chip, &face)?;
                }
                append(
                    &chip,
                    &text_element(&document, "span", "ph-cast-name", display_name)?,
                )?;
                append(&strip, &chip)?;
            }
        }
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
    // `Idle` strictly means `voice.draft` is empty; self-heal any stale DOM text left behind by
    // tab switches or concurrent redraws.
    if view.state == ComposerState::Idle && !field.value().is_empty() {
        field.set_value("");
    }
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
