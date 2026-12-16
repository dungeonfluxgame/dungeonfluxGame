//! The top bar of the shared screen: the pills at the right. The logo is the brand mark's
//! (`view::brand`).
//!
//! The session's name, the party's count, the balance and the rate are drawn only when the scene
//! carries them, and as the words the server gave: the public pricing shows what tables pay, so
//! this page never works a figure out. A pure function of the scene's data (`lobby::model`).

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, text_element};
use crate::fixture::TvScene;
use crate::lobby::model::{TopBar, party_text, session_text};
use crate::overlay::Glyph;
use crate::view::icons::{Icon, icon};
use crate::view::kit::{glyph, kit_pill};

/// The top bar of `scene`, or `None` when it has neither pills nor a room code to display.
pub fn build(
    document: &Document,
    scene: &TvScene,
    room_code: Option<&str>,
) -> Result<Option<Element>, JsValue> {
    // The lobby already renders the large join panel when it carries a game code.
    let show_code = room_code.filter(|code| {
        !code.trim().is_empty()
            && scene
                .lobby
                .as_ref()
                .and_then(|lobby| lobby.join.as_ref())
                .and_then(|join| join.game_code.as_deref())
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .is_none()
    });
    // The landing page's top bar (`view::home::chrome::top`) draws these same pills with its bell.
    if scene.home.as_ref().is_some_and(|home| home.top.is_some()) {
        return Ok(None);
    }
    if scene.pills.is_none() && show_code.is_none() {
        return Ok(None);
    }
    let bar = scene.pills.clone().unwrap_or_default();
    let root = element(document, "div", "tb")?;
    append(&root, &pills(document, &bar, None, show_code)?)?;
    Ok(Some(root))
}

/// A plain pill: a picture and a line.
fn pill(
    document: &Document,
    picture: Element,
    words: &str,
    class: &str,
) -> Result<Element, JsValue> {
    kit_pill(
        document,
        "div",
        &format!("tb-pill {class}"),
        Some(&picture),
        "tb-pill-text",
        words,
    )
}

/// A prominent room-code pill for the TV top bar when a table code is active and not already
/// displayed by the full lobby join card.
fn room_code_pill(document: &Document, code: &str) -> Result<Element, JsValue> {
    let pill = element(document, "div", "tb-pill tb-room-code")?;
    pill.set_attribute("data-component", "tv-room-code")?;
    pill.set_attribute("aria-label", &format!("Room code {code}"))?;
    append(
        &pill,
        &text_element(
            document,
            "span",
            "tb-pill-text tb-room-code-label",
            "Room code:",
        )?,
    )?;
    append(
        &pill,
        &text_element(document, "strong", "tb-room-code-value", code)?,
    )?;
    Ok(pill)
}

/// The pills of `bar`, with `bell` (the landing page's) before the profile mark and an optional
/// prominent room-code pill.
pub(crate) fn pills(
    document: &Document,
    bar: &TopBar,
    bell: Option<Element>,
    room_code: Option<&str>,
) -> Result<Element, JsValue> {
    let group = element(document, "div", "tb-pills")?;
    if let Some(code) = room_code.map(str::trim).filter(|c| !c.is_empty()) {
        append(&group, &room_code_pill(document, code)?)?;
    }
    if let Some(session) = &bar.session {
        let picture = glyph(document, Glyph::Book, "tb-pill-icon")?;
        append(
            &group,
            &pill(document, picture, &session_text(session), "tb-session")?,
        )?;
    }
    if let Some(count) = bar.party {
        let picture = icon(document, Icon::People, "tb-pill-icon")?;
        append(
            &group,
            &pill(document, picture, &party_text(count), "tb-party")?,
        )?;
    }
    if bar.balance.is_some() || bar.rate.is_some() {
        let money = element(document, "div", "tb-pill tb-money")?;
        if let Some(balance) = &bar.balance {
            append(
                &money,
                &icon(document, Icon::Coins, "tb-pill-icon tb-coins")?,
            )?;
            let words = element(document, "span", "tb-pill-text")?;
            append(&words, &text_element(document, "span", "", "Balance: ")?)?;
            append(
                &words,
                &text_element(document, "span", "tb-balance", balance)?,
            )?;
            append(&money, &words)?;
        }
        if let Some(rate) = &bar.rate {
            append(&money, &icon(document, Icon::Bolt, "tb-pill-icon tb-bolt")?)?;
            append(
                &money,
                &text_element(document, "span", "tb-pill-text tb-rate", rate)?,
            )?;
        }
        append(&group, &money)?;
    }
    if let Some(bell) = bell {
        append(&group, &bell)?;
    }
    if bar.profile {
        let profile = element(document, "div", "tb-profile")?;
        profile.set_attribute("role", "img")?;
        profile.set_attribute("aria-label", "Your profile")?;
        append(&profile, &icon(document, Icon::User, "tb-profile-icon")?)?;
        append(&group, &profile)?;
    }
    Ok(group)
}
