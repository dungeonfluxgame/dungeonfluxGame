//! The blocks of a phone page as elements (`phone_kit::page`): each turns one block's input into
//! page elements and decides nothing; the decisions are the model's.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_action, set_style, text_element};
use crate::kit::Rarity;
use crate::overlay::Glyph;
use crate::phone_kit::draw::{glyph, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::page::{
    Block, Chip, PickCard, Row, SliderRange, Stat, Swatch, TALLY_MARKS, bar_share, tally_text,
};
use crate::phone_kit::shell::{ButtonSpec, PillTone};
use crate::speaker_card::PortraitCrop;
use crate::style::css_color;
use crate::view::icons::species_portrait;
use crate::view::kit::{
    cropped_photo, glyph as overlay_glyph, kit_button, kit_button_box, kit_card, kit_icon_button,
    kit_labeled_section, kit_section_header, photo,
};

mod clues;
mod visual;

pub use clues::{draw_clue_gallery_modal, draw_clues_tab};

fn rarity_class(rarity: Option<Rarity>) -> String {
    rarity.map_or_else(String::new, |rarity| {
        format!(" ph-rarity ph-rarity-{}", rarity.key())
    })
}

/// A picture of the media library, else a glyph, else the first letter of `name`, in a frame.
fn art(
    document: &Document,
    class: &str,
    media: Option<&str>,
    drawing: Option<Glyph>,
    name: &str,
) -> Result<Element, JsValue> {
    let frame = element(document, "span", class)?;
    if let Some(image) = photo(document, "ph-art-image", media, name)? {
        append(&frame, &image)?;
    } else if class == "ph-pcard-art"
        && let Some(portrait) = species_portrait(document, name, "ph-art-portrait")?
    {
        append(&frame, &portrait)?;
    } else if let Some(drawing) = drawing {
        append(&frame, &overlay_glyph(document, drawing, "ph-art-glyph")?)?;
    } else {
        let initial: String = name.chars().take(1).collect();
        append(
            &frame,
            &text_element(document, "span", "ph-art-initial", &initial)?,
        )?;
    }
    Ok(frame)
}

/// A card's face cut from a room picture: the whole picture, sized and moved inside the frame so
/// only `crop` shows (`PortraitCrop::frame`), as the shared screen's speaker card cuts it.
fn cut_art(
    document: &Document,
    media: &str,
    crop: PortraitCrop,
    name: &str,
) -> Result<Element, JsValue> {
    let frame = element(document, "span", "ph-pcard-art ph-art-cut")?;
    append(
        &frame,
        &cropped_photo(document, "ph-art-cut-image", media, crop, name)?,
    )?;
    Ok(frame)
}

fn card(document: &Document, card: &PickCard, small: bool) -> Result<Element, JsValue> {
    let mut class = String::from("ph-glass ph-pcard");
    if small {
        class.push_str(" ph-pcard-small");
    }
    if card.selected {
        class.push_str(" ph-lit ph-pcard-on");
    }
    if card.off {
        class.push_str(" ph-pcard-off");
    }
    class.push_str(&rarity_class(card.rarity));
    let button = kit_button_box(document, &class, card.action.as_deref())?;
    let picture = match (card.picture.as_deref(), card.crop) {
        (Some(media), Some(crop)) => cut_art(document, media, crop, &card.title)?,
        (media, _) => art(document, "ph-pcard-art", media, card.glyph, &card.title)?,
    };
    append(&button, &picture)?;
    append(
        &button,
        &text_element(document, "span", "ph-pcard-title", &card.title)?,
    )?;
    if let Some(sub) = &card.sub {
        append(
            &button,
            &text_element(document, "span", "ph-pcard-sub", sub)?,
        )?;
    }
    if let Some(note) = &card.mark {
        append(&button, &shell::mark_pill(document, note)?)?;
    }
    Ok(button)
}

fn split_disadvantage_reason(because: &str) -> (&str, Option<&str>) {
    if let Some((ability, rest)) = because.split_once(" · Disadvantage (") {
        let source = rest.strip_suffix(')').unwrap_or(rest).trim();
        return (ability.trim(), (!source.is_empty()).then_some(source));
    }
    (because, None)
}

fn row(document: &Document, row: &Row, pad_art: bool) -> Result<Element, JsValue> {
    let whole_button = row.action.is_some();
    let is_roll_row = row.change.as_deref() == Some("Roll") && row.picture.is_none();
    let line = if whole_button {
        let class = if is_roll_row {
            "ph-row ph-row-tap ph-row-check"
        } else {
            "ph-row ph-row-tap"
        };
        kit_button_box(document, class, row.action.as_deref())?
    } else {
        element(document, "div", "ph-row")?
    };
    if let Some(picture) = &row.picture {
        append(
            &line,
            &art(document, "ph-row-art", Some(picture), None, &row.label)?,
        )?;
    } else if pad_art && !is_roll_row {
        let placeholder = element(document, "span", "ph-row-art ph-row-art-empty")?;
        placeholder.set_attribute("aria-hidden", "true")?;
        append(
            &placeholder,
            &glyph(document, PhoneGlyph::Bag, "ph-row-art-glyph")?,
        )?;
        append(&line, &placeholder)?;
    }
    if is_roll_row {
        // Compact single-line Roll row: Name · ability · [Tag]  +7 [Die]. When Disadvantage has a
        // source (e.g., armor), show only the short ability inline and the source on a clean
        // sub-line so neither the skill name nor the source ever truncates.
        let copy_wrap = element(document, "div", "ph-check-copy")?;
        let copy = element(document, "div", "ph-check-main")?;
        let is_called = row
            .mark
            .as_ref()
            .is_some_and(|m| m.text.eq_ignore_ascii_case("Called"));
        if is_called {
            let caller = crate::app::pages::resolve_called_check_caller();
            let (name, media, crop, is_narrator) = match caller {
                Some((who, media, crop)) => (who, Some(media), crop, false),
                None => ("Storyteller".to_owned(), None, None, true),
            };
            append(
                &copy,
                &crate::phone_kit::draw::talk::mini_avatar(
                    document,
                    media.as_deref(),
                    crop,
                    &name,
                    is_narrator,
                )?,
            )?;
        }
        append(
            &copy,
            &text_element(document, "span", "ph-row-label", &row.label)?,
        )?;
        let mut sub_reason: Option<String> = None;
        if let Some(because) = &row.because {
            let (ability, source) = split_disadvantage_reason(because);
            if !ability.is_empty() {
                append(
                    &copy,
                    &text_element(document, "span", "ph-check-ability", ability)?,
                )?;
            }
            if let Some(source) = source {
                sub_reason = Some(format!("From {source}"));
            }
        }
        if let Some(note) = &row.mark {
            append(&copy, &shell::mark_pill(document, note)?)?;
        }
        append(&copy_wrap, &copy)?;
        if let Some(reason) = sub_reason {
            append(
                &copy_wrap,
                &text_element(document, "span", "ph-check-sub", &reason)?,
            )?;
        }
        append(&line, &copy_wrap)?;
        let trailing = element(document, "span", "ph-row-trailing ph-check-trailing")?;
        if let Some(value) = &row.value {
            append(
                &trailing,
                &text_element(document, "span", "ph-check-mod", value)?,
            )?;
        }
        append(
            &trailing,
            &glyph(document, PhoneGlyph::Roll, "ph-row-glyph")?,
        )?;
        append(&line, &trailing)?;
        return Ok(line);
    }
    let text = element(document, "div", "ph-row-text")?;
    let head = element(document, "div", "ph-row-head")?;
    append(
        &head,
        &text_element(document, "div", "ph-row-label", &row.label)?,
    )?;
    if let Some(note) = &row.mark {
        append(&head, &shell::mark_pill(document, note)?)?;
    }
    append(&text, &head)?;
    if let Some(value) = &row.value {
        append(&text, &row_value(document, value)?)?;
    }
    if let Some(because) = &row.because {
        append(
            &text,
            &text_element(document, "div", "ph-row-because", because)?,
        )?;
    }
    append(&line, &text)?;
    if let Some(change) = &row.change {
        let trailing = element(document, "span", "ph-row-trailing")?;
        if !change.is_empty() {
            append(
                &trailing,
                &text_element(document, "span", "ph-row-cta", change)?,
            )?;
        }
        append(
            &trailing,
            &glyph(document, PhoneGlyph::ChevronRight, "ph-row-chevron")?,
        )?;
        append(&line, &trailing)?;
    }
    Ok(line)
}

/// Draws a row's value: one line as `.ph-row-value`, or newline-separated lines as a stacked
/// `.ph-row-list` where `Label: detail` splits into a subtle key and highlighted value.
fn row_value(document: &Document, value: &str) -> Result<Element, JsValue> {
    if !value.contains('\n') {
        return text_element(document, "div", "ph-row-value", value);
    }
    let list = element(document, "div", "ph-row-list")?;
    for line in value.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let item = element(document, "div", "ph-row-item")?;
        if let Some((key, detail)) = line.split_once(": ") {
            append(
                &item,
                &text_element(document, "span", "ph-row-item-key", &format!("{key}: "))?,
            )?;
            append(
                &item,
                &text_element(document, "span", "ph-row-item-val", detail)?,
            )?;
        } else {
            append(
                &item,
                &text_element(document, "span", "ph-row-item-val", line)?,
            )?;
        }
        append(&list, &item)?;
    }
    Ok(list)
}

fn chip(document: &Document, chip: &Chip) -> Result<Element, JsValue> {
    let class = if chip.selected {
        "ph-chip ph-lit"
    } else {
        "ph-chip"
    };
    let button = kit_button(document, class, &chip.text, chip.action.as_deref(), false)?;
    if chip.removable {
        append(
            &button,
            &glyph(document, PhoneGlyph::Close, "ph-chip-remove")?,
        )?;
        button.set_attribute("aria-label", &format!("Remove {}", chip.text))?;
    }
    Ok(button)
}

fn labelled(document: &Document, class: &str, label: &str) -> Result<Element, JsValue> {
    kit_labeled_section(document, class, "ph-group-name", label)
}

fn slider(
    document: &Document,
    label: &str,
    percent: u8,
    (low, high): (&str, &str),
    range: Option<&SliderRange>,
) -> Result<Element, JsValue> {
    let wrap = labelled(document, "ph-slider", label)?;
    let track = element(document, "div", "ph-slider-track")?;
    track.set_attribute("role", "img")?;
    track.set_attribute(
        "aria-label",
        &format!("{label}: {} of 100", bar_share(percent)),
    )?;
    let fill = element(document, "div", "ph-slider-fill")?;
    set_style(&fill, &format!("width:{}%", bar_share(percent)))?;
    append(&track, &fill)?;
    let thumb = element(document, "div", "ph-slider-thumb")?;
    set_style(&thumb, &format!("left:{}%", bar_share(percent)))?;
    append(&track, &thumb)?;
    if let Some(range) = range {
        let input = element(document, "input", "ph-slider-input")?;
        input.set_attribute("type", "range")?;
        input.set_attribute("min", &range.min.to_string())?;
        input.set_attribute("max", &range.max.to_string())?;
        input.set_attribute("step", "1")?;
        input.set_attribute("value", &range.value.to_string())?;
        input.set_attribute("aria-label", label)?;
        set_action(&input, &range.action)?;
        append(&track, &input)?;
    }
    append(&wrap, &track)?;
    let ends = element(document, "div", "ph-slider-ends")?;
    append(&ends, &text_element(document, "span", "", low)?)?;
    append(&ends, &text_element(document, "span", "", high)?)?;
    append(&wrap, &ends)?;
    Ok(wrap)
}

fn swatch(document: &Document, swatch: &Swatch) -> Result<Element, JsValue> {
    let class = if swatch.selected {
        "ph-swatch ph-swatch-on"
    } else {
        "ph-swatch"
    };
    let button = kit_icon_button(
        document,
        class,
        &swatch.name,
        swatch.action.as_deref(),
        false,
        None,
    )?;
    if let Some(color) = css_color(&swatch.color) {
        set_style(&button, &format!("--swatch:{color}"))?;
    }
    Ok(button)
}

fn field(
    document: &Document,
    label: &str,
    value: &str,
    placeholder: &str,
    message: Option<&str>,
    (tall, id): (bool, Option<&str>),
) -> Result<Element, JsValue> {
    let wrap = labelled(document, "ph-field", label)?;
    let input = element(
        document,
        if tall { "textarea" } else { "input" },
        "ph-input",
    )?;
    input.set_attribute("aria-label", label)?;
    input.set_attribute("placeholder", placeholder)?;
    if let Some(id) = id {
        input.set_attribute("id", id)?;
    }
    if tall {
        input.set_attribute("rows", "3")?;
        input.set_text_content(Some(value));
    } else {
        input.set_attribute("type", "text")?;
        input.set_attribute("value", value)?;
    }
    append(&wrap, &input)?;
    if let Some(words) = message {
        append(
            &wrap,
            &text_element(document, "p", "ph-field-message", words)?,
        )?;
    }
    Ok(wrap)
}

fn stat(document: &Document, stat: &Stat) -> Result<Element, JsValue> {
    let class = if stat.spent {
        "ph-glass ph-stat ph-stat-spent"
    } else {
        "ph-glass ph-stat"
    };
    let cell = kit_card(document, "div", class, None)?;
    append(
        &cell,
        &text_element(document, "div", "ph-stat-value", &stat.value)?,
    )?;
    append(
        &cell,
        &text_element(document, "div", "ph-stat-label", &stat.label)?,
    )?;
    if let Some(sub) = &stat.sub {
        append(&cell, &text_element(document, "div", "ph-stat-sub", sub)?)?;
    }
    Ok(cell)
}

fn meter(
    document: &Document,
    label: &str,
    percent: u8,
    tone: PillTone,
) -> Result<Element, JsValue> {
    let wrap = element(
        document,
        "div",
        &format!("ph-meter ph-meter-{}", tone.key()),
    )?;
    append(
        &wrap,
        &text_element(document, "span", "ph-meter-label", label)?,
    )?;
    let track = element(document, "div", "ph-meter-track")?;
    let fill = element(document, "div", "ph-meter-fill")?;
    set_style(&fill, &format!("width:{}%", bar_share(percent)))?;
    append(&track, &fill)?;
    append(&wrap, &track)?;
    Ok(wrap)
}

fn tally(
    document: &Document,
    label: &str,
    successes: u8,
    failures: u8,
) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-tally")?;
    wrap.set_attribute("role", "img")?;
    wrap.set_attribute("aria-label", &tally_text(successes, failures))?;
    append(
        &wrap,
        &text_element(document, "span", "ph-tally-label", label)?,
    )?;
    for (kind, count) in [("success", successes), ("failure", failures)] {
        let row = element(document, "span", &format!("ph-tally-row ph-tally-{kind}"))?;
        for index in 0..TALLY_MARKS {
            let class = if index < count {
                "ph-pip ph-pip-on"
            } else {
                "ph-pip"
            };
            append(&row, &element(document, "i", class)?)?;
        }
        append(&wrap, &row)?;
    }
    Ok(wrap)
}

fn buttons(document: &Document, specs: &[ButtonSpec]) -> Result<Element, JsValue> {
    let row = element(document, "div", "ph-button-row")?;
    for spec in specs {
        append(&row, &shell::button(document, spec)?)?;
    }
    Ok(row)
}

/// One block of a page.
pub fn block(document: &Document, block: &Block) -> Result<Element, JsValue> {
    match block {
        Block::Heading { text, caption } => kit_section_header(
            document,
            "ph-heading",
            "ph-heading-title",
            text,
            "ph-heading-caption",
            caption.as_deref(),
        ),
        Block::Caption { text } => {
            let band = element(document, "div", "ph-narration")?;
            append(&band, &text_element(document, "p", "ph-line", text)?)?;
            Ok(band)
        }
        Block::Paragraph { text } => text_element(document, "p", "ph-paragraph", text),
        Block::Cards { cards, small } => {
            let grid = element(document, "div", "ph-pcards")?;
            for item in cards {
                append(&grid, &card(document, item, *small)?)?;
            }
            Ok(grid)
        }
        Block::Rows { rows } => {
            let list = element(document, "div", "ph-rows")?;
            let pad_art = rows.iter().any(|item| item.picture.is_some());
            for item in rows {
                append(&list, &row(document, item, pad_art)?)?;
            }
            Ok(list)
        }
        Block::Feed { lines } => crate::phone_kit::draw::talk::feed_lines(document, lines),
        Block::Chips { label, chips } => {
            if label.is_empty() {
                let wrap = element(document, "div", "ph-seg-chips")?;
                for item in chips {
                    append(&wrap, &chip(document, item)?)?;
                }
                return Ok(wrap);
            }
            let wrap = labelled(document, "ph-group", label)?;
            let row = element(document, "div", "ph-chips")?;
            for item in chips {
                append(&row, &chip(document, item)?)?;
            }
            append(&wrap, &row)?;
            Ok(wrap)
        }
        Block::Slider {
            label,
            percent,
            low,
            high,
            range,
        } => slider(document, label, *percent, (low, high), range.as_ref()),
        Block::Swatches { label, swatches } => {
            let selected_name = swatches
                .iter()
                .find(|item| item.selected)
                .map(|item| item.name.as_str());
            let heading = match selected_name {
                Some(name) if !name.is_empty() => format!("{label} \u{00b7} {name}"),
                _ => label.clone(),
            };
            let wrap = labelled(document, "ph-group", &heading)?;
            let row = element(document, "div", "ph-swatches")?;
            for item in swatches {
                append(&row, &swatch(document, item)?)?;
            }
            append(&wrap, &row)?;
            Ok(wrap)
        }
        Block::Field {
            label,
            value,
            placeholder,
            message,
            tall,
            id,
        } => field(
            document,
            label,
            value,
            placeholder,
            message.as_deref(),
            (*tall, id.as_deref()),
        ),
        Block::Stats { stats } => {
            let grid = element(document, "div", "ph-stats")?;
            for item in stats {
                append(&grid, &stat(document, item)?)?;
            }
            Ok(grid)
        }
        Block::Meter {
            label,
            percent,
            tone,
        } => meter(document, label, *percent, *tone),
        Block::Stage {
            picture,
            state,
            caption,
            action,
            words,
        } => visual::stage(
            document,
            (picture.as_deref(), *state),
            caption,
            action.as_deref(),
            words.as_deref(),
        ),
        Block::Compare {
            kept,
            fresh,
            caption,
            actions,
        } => visual::compare(document, (kept, fresh), caption, actions.as_ref()),
        Block::Strip { label, items } => visual::strip(document, label, items),
        Block::Buttons { buttons: specs } => buttons(document, specs),
        Block::Notice { tone, text } => shell::notice(document, *tone, "", None, text),
        Block::Map { nodes, ways } => visual::map(document, nodes, ways),
        Block::Grid(board) => visual::grid(document, board),
        Block::Inspect {
            picture,
            title,
            rarity,
            text,
        } => visual::inspect(document, picture, title, *rarity, text),
        Block::Tally {
            label,
            successes,
            failures,
        } => tally(document, label, *successes, *failures),
        Block::Creator(creator_block) => {
            crate::phone_kit::draw::creator::block(document, creator_block)
        }
    }
}
