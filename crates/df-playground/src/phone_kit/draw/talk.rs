//! The Talk panel as elements: the compact single-row cast strip with portraits, who the hero is
//! speaking to, and the conversation as speaker and line.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, text_element};
use crate::lobby::model::BubbleTone;
use crate::phone_kit::draw::glyph;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::talk::{CastMember, TalkPanel, ThreadLine};
use crate::speaker_card::PortraitCrop;
use crate::view::kit::{cropped_photo, kit_card, kit_recipient_chip, portrait};

/// Shared compact portrait avatar (26px) for every speaker/character attribution across Talk,
/// Story, Act, Wait strip, and the `"To"` selector: cropped room-plate face when `crop` is given,
/// else full portrait photo, else Storyteller glyph for narration, else brass initial monogram.
pub fn mini_avatar(
    document: &Document,
    media: Option<&str>,
    crop: Option<PortraitCrop>,
    name: &str,
    is_narrator: bool,
) -> Result<Element, JsValue> {
    if is_narrator && media.is_none() {
        let badge = element(document, "span", "ph-attr-avatar ph-attr-narrator")?;
        badge.set_attribute("aria-hidden", "true")?;
        append(
            &badge,
            &glyph(document, PhoneGlyph::Story, "ph-attr-glyph")?,
        )?;
        return Ok(badge);
    }
    if let (Some(media), Some(crop)) = (media, crop) {
        let outer = element(document, "span", "ph-attr-avatar ph-attr-cut")?;
        outer.set_attribute("aria-hidden", "true")?;
        append(
            &outer,
            &cropped_photo(document, "ph-art-cut-image", media, crop, "")?,
        )?;
        return Ok(outer);
    }
    if let Some(media) = media {
        let outer = element(document, "span", "ph-attr-avatar")?;
        outer.set_attribute("aria-hidden", "true")?;
        let image = element(document, "img", "ph-attr-img")?;
        image.set_attribute("src", &crate::path::media_file(media))?;
        image.set_attribute("alt", "")?;
        image.set_attribute("decoding", "async")?;
        append(&outer, &image)?;
        return Ok(outer);
    }
    let initial: String = name.chars().take(1).collect();
    let badge = text_element(document, "span", "ph-attr-avatar ph-attr-initial", &initial)?;
    badge.set_attribute("aria-hidden", "true")?;
    Ok(badge)
}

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
    append(
        &frame,
        &cropped_photo(document, "ph-art-cut-image", media, crop, name)?,
    )?;
    append(&outer, &frame)?;
    Ok(outer)
}

/// The shared room icon portrait used on the "Everyone" recipient chip across Talk and Composer.
pub fn room_portrait(document: &Document) -> Result<Element, JsValue> {
    let room_face = element(document, "span", "ph-cast-portrait ph-cast-room")?;
    append(
        &room_face,
        &glyph(document, PhoneGlyph::Talk, "ph-cast-glyph")?,
    )?;
    Ok(room_face)
}

/// A selectable recipient chip (`<button class="ph-cast-chip [ph-cast-on]">`) shared by the Talk
/// cast strip and the Composer `"To"` picker.
pub fn recipient_chip(
    document: &Document,
    label: &str,
    title: &str,
    active: bool,
    action: Option<&str>,
    avatar: &Element,
) -> Result<Element, JsValue> {
    kit_recipient_chip(document, label, title, active, action, avatar)
}

/// The people here, by the name the hero has learned, as a compact single-row scrollable strip
/// with the addressed person lit (the composer placeholder mirrors the target so the name is never
/// repeated three times).
pub fn cast_strip(document: &Document, panel: &TalkPanel) -> Result<Element, JsValue> {
    let wrap = element(document, "section", "ph-cast-wrap")?;
    wrap.set_attribute("aria-label", &panel.addressing_text())?;

    let strip = element(document, "div", "ph-cast")?;
    let room_on = panel.is_room_addressed();
    let room_face = room_portrait(document)?;
    let room = recipient_chip(
        document,
        "Everyone",
        "Everyone in the room",
        room_on,
        panel.room_action.as_deref(),
        &room_face,
    )?;
    append(&strip, &room)?;

    for member in &panel.cast {
        let on = panel.is_member_addressed(member);
        let avatar = cast_avatar(document, member)?;
        let chip = recipient_chip(
            document,
            &member.name,
            &member.name,
            on,
            member.action.as_deref(),
            &avatar,
        )?;
        append(&strip, &chip)?;
    }
    append(&wrap, &strip)?;
    Ok(wrap)
}

/// Attribution header row (`<div class="ph-speaker-row">`) holding a speaker's compact avatar
/// beside their name.
fn speaker_row(
    document: &Document,
    media: Option<&str>,
    crop: Option<PortraitCrop>,
    speaker: &str,
    voice: BubbleTone,
) -> Result<Element, JsValue> {
    let header = element(document, "div", "ph-speaker-row")?;
    append(
        &header,
        &mini_avatar(
            document,
            media,
            crop,
            speaker,
            voice == BubbleTone::Narrator,
        )?,
    )?;
    append(
        &header,
        &text_element(document, "div", "ph-speaker", speaker)?,
    )?;
    Ok(header)
}

/// The conversation: each turn has the speaker's portrait and name once, then the lines.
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
            &speaker_row(document, turn.portrait, turn.crop, turn.speaker, turn.voice)?,
        )?;
        for line in turn.lines {
            append(&block, &text_element(document, "p", "ph-said", line)?)?;
        }
        append(&thread, &block)?;
    }
    Ok(thread)
}

/// A list of attributed story/feed lines (Story `Now` feed), grouping consecutive entries from the
/// same speaker under one portrait attribution header so `Storyteller` never repeats four times in
/// a row on one screen.
pub fn feed_lines(document: &Document, lines: &[ThreadLine]) -> Result<Element, JsValue> {
    let list = element(document, "div", "ph-feed")?;
    let mut idx = 0;
    while idx < lines.len() {
        let first = &lines[idx];
        let mut end = idx + 1;
        while end < lines.len()
            && lines[end].speaker == first.speaker
            && lines[end].voice == first.voice
        {
            end += 1;
        }
        let card = kit_card(
            document,
            "article",
            &format!("ph-feed-entry ph-voice-{}", first.voice.key()),
            None,
        )?;
        append(
            &card,
            &speaker_row(
                document,
                first.portrait.as_deref(),
                first.crop,
                &first.speaker,
                first.voice,
            )?,
        )?;
        for line in &lines[idx..end] {
            append(&card, &text_element(document, "p", "ph-said", &line.text)?)?;
        }
        append(&list, &card)?;
        idx = end;
    }
    Ok(list)
}
