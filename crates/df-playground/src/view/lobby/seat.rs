//! One seat card of the player lobby (renders 11 and 24, drawn for a television): a portrait or the
//! empty-seat silhouette on lit glass, the name, the class line and the seat's seal.
//!
//! A seat is in one of four states (`lobby::model::SeatState`). A locked-in hero shows the name,
//! the class and level and a gold seal; a player making a character shows the stage and a bar in
//! violet; an open seat shows a plus in a ring and the word Open; a closed seat shows a lock. The
//! host's crown sits at the top of the card. The card is a function of the seat's data: the page
//! decides nothing about the rules. The focus id is put on the element by the page.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_style, text_element};
use crate::lobby::model::{LobbySeat, SeatState, seat_view};
use crate::overlay::Glyph;
use crate::view::icons::{Icon, icon};
use crate::view::kit::{glyph, kit_card, kit_pill, photo};

/// The card of the seat at `index` (counted from 0), as a list item.
pub fn seat(document: &Document, seat: &LobbySeat, index: usize) -> Result<Element, JsValue> {
    let view = seat_view(seat, index);
    let item = element(document, "li", &format!("pl-seat pl-seat-{}", view.key))?;
    let card = kit_card(document, "div", "pl-card", None)?;
    match seat.state {
        SeatState::LockedIn | SeatState::Creating => {
            let art = element(document, "div", "pl-art")?;
            match photo(document, "pl-photo", seat.portrait.as_deref(), &view.name)? {
                Some(image) => append(&art, &image)?,
                None => append(&art, &icon(document, Icon::Silhouette, "pl-silhouette")?)?,
            }
            append(&card, &art)?;
            append(&card, &element(document, "div", "pl-shade")?)?;
            if seat.controller {
                append(&card, &icon(document, Icon::Controller, "pl-controller")?)?;
            }
            if seat.host {
                append(&card, &glyph(document, Glyph::Crown, "pl-crown")?)?;
            }
            let words = element(document, "div", "pl-words")?;
            append(
                &words,
                &text_element(document, "div", "pl-name", &view.name)?,
            )?;
            if let Some(sub_line) = &view.sub_line {
                append(&words, &sub_line_of(document, seat, sub_line)?)?;
            }
            if let Some(percent) = view.progress_percent {
                append(&words, &progress_bar(document, percent)?)?;
            }
            if let Some(badge) = &view.badge {
                append(&words, &seal(document, seat, badge)?)?;
            }
            append(&card, &words)?;
        }
        SeatState::Open | SeatState::Closed => {
            let ring = element(document, "div", "pl-ring")?;
            let mark = if seat.state == SeatState::Open {
                Glyph::Plus
            } else {
                Glyph::Lock
            };
            append(&ring, &glyph(document, mark, "pl-ring-mark")?)?;
            append(&card, &ring)?;
            let words = element(document, "div", "pl-words pl-words-open")?;
            append(
                &words,
                &text_element(document, "div", "pl-name", &view.name)?,
            )?;
            if let Some(sub_line) = &view.sub_line {
                append(
                    &words,
                    &text_element(document, "div", "pl-open-word", sub_line)?,
                )?;
            }
            append(&card, &words)?;
        }
    }
    append(&item, &card)?;
    Ok(item)
}

/// The line under a hero's name: the class with its small picture, or a maker's stage.
fn sub_line_of(document: &Document, seat: &LobbySeat, words: &str) -> Result<Element, JsValue> {
    let mark_el = (seat.state == SeatState::LockedIn)
        .then_some(seat.glyph)
        .flatten()
        .map(|mark| glyph(document, mark, "pl-line-glyph"))
        .transpose()?;
    kit_pill(document, "div", "pl-line", mark_el.as_ref(), "", words)
}

/// The bar of a player making a character; the number stays in the data.
fn progress_bar(document: &Document, percent: u8) -> Result<Element, JsValue> {
    let bar = element(document, "div", "pl-bar")?;
    bar.set_attribute("role", "progressbar")?;
    bar.set_attribute("aria-valuemin", "0")?;
    bar.set_attribute("aria-valuemax", "100")?;
    bar.set_attribute("aria-valuenow", &percent.to_string())?;
    bar.set_attribute("aria-label", "Character creation progress")?;
    let fill = element(document, "div", "pl-bar-fill")?;
    set_style(&fill, &format!("width:{percent}%;"))?;
    append(&bar, &fill)?;
    Ok(bar)
}

/// The seal at the foot of a card: gold with a check for a hero who is ready, muted amber without
/// a check when a locked-in hero is not ready or away, and violet for a player still making a
/// character.
fn seal(document: &Document, seat: &LobbySeat, words: &str) -> Result<Element, JsValue> {
    let is_ready = seat.state == SeatState::LockedIn && seat.badge.is_none();
    let class = if is_ready {
        "pl-seal pl-seal-ready"
    } else if seat.state == SeatState::LockedIn {
        "pl-seal pl-seal-waiting"
    } else {
        "pl-seal pl-seal-creating"
    };
    let check = is_ready
        .then(|| glyph(document, Glyph::Check, "pl-seal-mark"))
        .transpose()?;
    kit_pill(document, "div", class, check.as_ref(), "", words)
}
