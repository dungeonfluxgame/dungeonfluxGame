//! The Talk panel as elements: the compact single-row cast strip with portraits, who the hero is
//! speaking to, and the conversation as speaker and line.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_action, set_style, text_element};
use crate::phone_kit::draw::glyph;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::talk::{CastMember, TalkPanel};
use crate::speaker_card::PortraitCrop;
use crate::view::kit::portrait;

/// A cast chip's chamfered portrait: cropped from a room plate when `crop` is present, else the
/// member's portrait or initial.
fn cast_avatar(document: &Document, member: &CastMember) -> Result<Element, JsValue> {
    if let (Some(media), Some(crop)) = (member.portrait.as_deref(), member.crop) {
        return cast_cut_avatar(document, media, crop, &member.name);
    }
    portrait(
        document,
        "ph-cast-portrait",
        member.portrait.as_deref(),
        &member.name,
    )
}

fn cast_cut_avatar(
    document: &Document,
    media: &str,
    crop: PortraitCrop,
    name: &str,
) -> Result<Element, JsValue> {
    let outer = element(document, "span", "ph-cast-portrait ph-cast-cut")?;
    let frame = element(document, "span", "ph-cast-cut-frame")?;
    let image = element(document, "img", "ph-art-cut-image")?;
    image.set_attribute("src", &crate::path::media_file(media))?;
    image.set_attribute("alt", name)?;
    let (width, height, left, top) = crop.frame();
    set_style(
        &image,
        &format!("width:{width:.2}%;height:{height:.2}%;left:{left:.2}%;top:{top:.2}%;"),
    )?;
    append(&frame, &image)?;
    append(&outer, &frame)?;
    Ok(outer)
}

/// The people here, by the name the hero has learned, as a compact single-row scrollable strip
/// with the one addressed lit and a concise header line saying whom the next words go to.
pub fn cast_strip(document: &Document, panel: &TalkPanel) -> Result<Element, JsValue> {
    let wrap = element(document, "section", "ph-cast-wrap")?;
    wrap.set_attribute("aria-label", "Who is here")?;

    let head = element(document, "div", "ph-cast-head")?;
    append(
        &head,
        &text_element(document, "span", "ph-cast-title", "Who is here")?,
    )?;
    append(
        &head,
        &text_element(document, "span", "ph-cast-target", &panel.addressing_text())?,
    )?;
    append(&wrap, &head)?;

    let strip = element(document, "div", "ph-cast")?;
    let room_on = panel.is_room_addressed();
    let room = element(
        document,
        "button",
        if room_on {
            "ph-cast-chip ph-cast-on"
        } else {
            "ph-cast-chip"
        },
    )?;
    room.set_attribute("type", "button")?;
    room.set_attribute("aria-pressed", if room_on { "true" } else { "false" })?;
    room.set_attribute("title", "Everyone in the room")?;
    if let Some(action) = &panel.room_action {
        set_action(&room, action)?;
    }
    let room_face = element(document, "span", "ph-cast-portrait ph-cast-room")?;
    append(
        &room_face,
        &glyph(document, PhoneGlyph::Talk, "ph-cast-glyph")?,
    )?;
    append(&room, &room_face)?;
    append(
        &room,
        &text_element(document, "span", "ph-cast-name", "Everyone")?,
    )?;
    append(&strip, &room)?;

    for member in &panel.cast {
        let on = panel.is_member_addressed(member);
        let chip = element(
            document,
            "button",
            if on {
                "ph-cast-chip ph-cast-on"
            } else {
                "ph-cast-chip"
            },
        )?;
        chip.set_attribute("type", "button")?;
        chip.set_attribute("aria-pressed", if on { "true" } else { "false" })?;
        chip.set_attribute("title", &member.name)?;
        if let Some(action) = &member.action {
            set_action(&chip, action)?;
        }
        append(&chip, &cast_avatar(document, member)?)?;
        append(
            &chip,
            &text_element(document, "span", "ph-cast-name", &member.name)?,
        )?;
        append(&strip, &chip)?;
    }
    append(&wrap, &strip)?;
    Ok(wrap)
}

/// The conversation: each turn has the speaker's name once, then the lines.
pub fn thread(document: &Document, panel: &TalkPanel) -> Result<Element, JsValue> {
    let thread = element(document, "section", "ph-thread")?;
    thread.set_attribute("aria-label", "The conversation")?;
    for turn in panel.turns() {
        let block = element(
            document,
            "div",
            &format!("ph-turn ph-voice-{}", turn.voice.key()),
        )?;
        append(
            &block,
            &text_element(document, "div", "ph-speaker", turn.speaker)?,
        )?;
        for line in turn.lines {
            append(&block, &text_element(document, "p", "ph-said", line)?)?;
        }
        append(&thread, &block)?;
    }
    Ok(thread)
}
