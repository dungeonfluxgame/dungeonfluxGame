//! The Roll panel as elements: the check card, the die with the result, and the big Roll button
//! low on the screen.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, text_element};
use crate::fixture::RollMode;
use crate::kit::roll_card::{RollCard, Tone, outcome_word};
use crate::phone_kit::draw::{glyph, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::roll::{InitiativeCard, RollPanel, RollState, kept_text, sum_text};
use crate::phone_kit::shell::PillTone;
use crate::view::kit::{kit_badge, kit_button, kit_card, kit_text_notice};

fn die(document: &Document, state: &RollState) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-result")?;
    let (face, class) = match state {
        RollState::Ready => ("20".to_owned(), "ph-die"),
        RollState::Rolling => ("?".to_owned(), "ph-die ph-die-rolling"),
        RollState::Done(result) => (
            RollCard::from(result.as_ref()).total_text(),
            "ph-die ph-die-done",
        ),
    };
    let shape = element(document, "div", class)?;
    shape.set_attribute("aria-hidden", "true")?;
    append(
        &shape,
        &text_element(document, "span", "ph-die-face", &face)?,
    )?;
    append(&wrap, &shape)?;
    if let RollState::Done(result) = state {
        let words = element(document, "div", "ph-result-words")?;
        let total = kit_text_notice(
            document,
            "p",
            "ph-total",
            "status",
            &format!("You rolled {face}"),
        )?;
        append(&words, &total)?;
        append(
            &words,
            &text_element(document, "p", "ph-sum", &sum_text(result))?,
        )?;
        if let Some(kept) = kept_text(result) {
            append(&words, &text_element(document, "p", "ph-kept", &kept)?)?;
        }
        if let Some((word, tone)) = result.outcome.map(outcome_word) {
            let class = match tone {
                Tone::Positive => "good",
                Tone::Negative => "danger",
                Tone::Neutral => "neutral",
            };
            append(
                &words,
                &kit_badge(
                    document,
                    &format!("ph-pill ph-outcome ph-pill-{class}"),
                    word,
                )?,
            )?;
        }
        append(&wrap, &words)?;
    }
    Ok(wrap)
}

/// The panel for the check that was called.
pub fn panel(document: &Document, panel: &RollPanel) -> Result<Element, JsValue> {
    let section = element(document, "section", "ph-roll")?;
    let card = kit_card(document, "div", "ph-glass ph-roll-card", None)?;
    let title = element(document, "div", "ph-roll-title")?;
    append(&title, &glyph(document, PhoneGlyph::Roll, "ph-roll-glyph")?)?;
    append(
        &title,
        &text_element(document, "h2", "ph-check", &panel.check)?,
    )?;
    append(&card, &title)?;
    if let Some(basis) = &panel.basis {
        append(&card, &text_element(document, "p", "ph-basis", basis)?)?;
    }
    append(
        &card,
        &text_element(document, "p", "ph-stakes", &panel.stakes)?,
    )?;
    if let Some(words) = panel.mode_pill() {
        let tone = match panel.mode {
            RollMode::Disadvantage => "warn",
            RollMode::Advantage | RollMode::Normal => "good",
        };
        append(
            &card,
            &kit_badge(document, &format!("ph-pill ph-pill-{tone}"), &words)?,
        )?;
    }
    if let Some(reason) = &panel.mode_reason {
        append(
            &card,
            &text_element(document, "p", "ph-edge-reason", reason)?,
        )?;
    }
    append(&section, &card)?;
    append(&section, &die(document, &panel.state)?)?;
    let roll = kit_button(
        document,
        "ph-btn ph-btn-primary ph-btn-big",
        &panel.button_label(),
        None,
        !panel.can_roll(),
    )?;
    append(&section, &roll)?;
    Ok(section)
}

/// Renders the Roll tab's one-tap "Roll Initiative" CTA card (or active-battle status banner)
/// at the top of the live Roll panel (`ALPHA-129`).
pub fn initiative_card(document: &Document, card: &InitiativeCard) -> Result<Element, JsValue> {
    if card.in_battle {
        return shell::notice(
            document,
            PillTone::Accent,
            "ph-initiative-active",
            Some(PhoneGlyph::Roll),
            card.title,
        );
    }
    let section = kit_card(
        document,
        "section",
        "ph-glass ph-lit ph-initiative-card",
        None,
    )?;
    let head = element(document, "div", "ph-initiative-head")?;
    append(
        &head,
        &glyph(document, PhoneGlyph::Roll, "ph-initiative-glyph")?,
    )?;
    let copy = element(document, "div", "ph-initiative-copy")?;
    append(
        &copy,
        &text_element(document, "h3", "ph-initiative-title", card.title)?,
    )?;
    append(
        &copy,
        &text_element(document, "p", "ph-initiative-sub", card.subtitle)?,
    )?;
    append(&head, &copy)?;
    append(&section, &head)?;

    let button = kit_button(
        document,
        "ph-btn ph-btn-primary ph-initiative-btn",
        card.button_label,
        card.action,
        !card.enabled,
    )?;
    append(&section, &button)?;

    if let Some(status) = &card.status {
        append(
            &section,
            &shell::notice(
                document,
                PillTone::Warn,
                "ph-initiative-status",
                Some(PhoneGlyph::Warning),
                status,
            )?,
        )?;
    }
    Ok(section)
}
