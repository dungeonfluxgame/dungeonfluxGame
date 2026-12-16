//! The blocks of a phone page as elements (`phone_kit::page`): each turns one block's input into
//! page elements and decides nothing; the decisions are the model's.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_action, set_style, text_element};
use crate::kit::Rarity;
use crate::overlay::Glyph;
use crate::pages::screens::{
    CLUE_COMBINE_TITLE_ID, ClueCardView, ClueCombineBar, ClueGalleryModal, CluesTabView,
};
use crate::phone_kit::draw::{glyph, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::page::{
    Block, Chip, Grid, MapNode, MapWay, Mark, NodeState, PickCard, Row, SliderRange, StageState,
    Stat, StripItem, Swatch, TALLY_MARKS, Token, bar_share, tally_text,
};
use crate::phone_kit::shell::{ButtonSpec, EmptyState, Pill, PillTone};
use crate::speaker_card::PortraitCrop;
use crate::style::css_color;
use crate::view::icons::{Icon, icon, species_portrait};
use crate::view::kit::{glyph as overlay_glyph, photo};

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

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
    let image = element(document, "img", "ph-art-cut-image")?;
    image.set_attribute("src", &crate::path::media_file(media))?;
    image.set_attribute("alt", name)?;
    let (width, height, left, top) = crop.frame();
    set_style(
        &image,
        &format!("width:{width:.2}%;height:{height:.2}%;left:{left:.2}%;top:{top:.2}%;"),
    )?;
    append(&frame, &image)?;
    Ok(frame)
}

fn mark(document: &Document, mark: &Mark) -> Result<Element, JsValue> {
    shell::pill(
        document,
        &Pill {
            text: mark.text.clone(),
            tone: mark.tone,
            glyph: None,
        },
    )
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
    let button = element(document, "button", &class)?;
    button.set_attribute("type", "button")?;
    if let Some(action) = &card.action {
        set_action(&button, action)?;
    }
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
        append(&button, &mark(document, note)?)?;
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
        let btn = element(document, "button", class)?;
        btn.set_attribute("type", "button")?;
        if let Some(action) = &row.action {
            set_action(&btn, action)?;
        }
        btn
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
            append(&copy, &mark(document, note)?)?;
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
        append(&head, &mark(document, note)?)?;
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
    let button = text_element(document, "button", class, &chip.text)?;
    button.set_attribute("type", "button")?;
    if let Some(action) = &chip.action {
        set_action(&button, action)?;
    }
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
    let wrap = element(document, "section", class)?;
    append(
        &wrap,
        &text_element(document, "h3", "ph-group-name", label)?,
    )?;
    Ok(wrap)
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
    let button = element(document, "button", class)?;
    button.set_attribute("type", "button")?;
    button.set_attribute("aria-label", &swatch.name)?;
    if let Some(color) = css_color(&swatch.color) {
        set_style(&button, &format!("--swatch:{color}"))?;
    }
    if let Some(action) = &swatch.action {
        set_action(&button, action)?;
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
    let cell = element(document, "div", class)?;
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

fn stage(
    document: &Document,
    (picture, state): (Option<&str>, StageState),
    caption: &str,
    action: Option<&str>,
    words: Option<&str>,
) -> Result<Element, JsValue> {
    let wrap = element(document, "figure", "ph-stage-wrap")?;
    let stage = element(document, "div", "ph-stage")?;
    if let Some(action) = action {
        set_action(&stage, action)?;
    }
    stage.set_attribute(
        "data-state",
        match state {
            StageState::Ready => "ready",
            StageState::Generating => "generating",
            StageState::Failed => "failed",
        },
    )?;
    match (photo(document, "ph-stage-image", picture, caption)?, words) {
        (Some(image), _) => append(&stage, &image)?,
        (None, Some(words)) if state != StageState::Generating => {
            append(&stage, &hero_text(document, words)?)?;
        }
        (None, _) => append(
            &stage,
            &icon(document, Icon::Silhouette, "ph-stage-silhouette")?,
        )?,
    }
    if state == StageState::Generating {
        append(&stage, &shell::loader(document)?)?;
    }
    if picture.is_some() && action.is_some() && state != StageState::Generating {
        let expand = element(document, "span", "ph-stage-expand")?;
        expand.set_attribute("aria-hidden", "true")?;
        append(
            &expand,
            &glyph(document, PhoneGlyph::Expand, "ph-stage-expand-glyph")?,
        )?;
        append(&stage, &expand)?;
    }
    append(&wrap, &stage)?;
    if !caption.trim().is_empty() {
        append(
            &wrap,
            &text_element(document, "figcaption", "ph-stage-caption", caption)?,
        )?;
    }
    Ok(wrap)
}

/// A hero with no picture, as text: an initial on a tile and the hero in words beneath it.
fn hero_text(document: &Document, words: &str) -> Result<Element, JsValue> {
    let card = element(document, "div", "ph-stage-words")?;
    let initial = words
        .chars()
        .next()
        .map(|first| first.to_uppercase().collect::<String>())
        .unwrap_or_default();
    append(
        &card,
        &text_element(document, "div", "ph-stage-initial", &initial)?,
    )?;
    append(
        &card,
        &text_element(document, "div", "ph-stage-hero", words)?,
    )?;
    Ok(card)
}

fn compare(
    document: &Document,
    (kept, fresh): (&str, &str),
    caption: &str,
    actions: Option<&[String; 2]>,
) -> Result<Element, JsValue> {
    let wrap = element(document, "figure", "ph-compare")?;
    let pair = element(document, "div", "ph-compare-pair")?;
    for (index, (label, media, class)) in [
        ("Kept", kept, "ph-compare-old"),
        ("New", fresh, "ph-compare-new"),
    ]
    .into_iter()
    .enumerate()
    {
        let side = element(
            document,
            "div",
            &format!("ph-glass ph-compare-side {class}"),
        )?;
        if let Some(action) = actions.and_then(|actions| actions.get(index)) {
            set_action(&side, action)?;
        }
        append(
            &side,
            &art(document, "ph-compare-art", Some(media), None, label)?,
        )?;
        append(
            &side,
            &text_element(document, "div", "ph-compare-label", label)?,
        )?;
        append(&pair, &side)?;
    }
    append(&wrap, &pair)?;
    append(
        &wrap,
        &text_element(document, "figcaption", "ph-stage-caption", caption)?,
    )?;
    Ok(wrap)
}

fn strip(document: &Document, label: &str, items: &[StripItem]) -> Result<Element, JsValue> {
    let wrap = labelled(document, "ph-strip", label)?;
    let row = element(document, "div", "ph-strip-row")?;
    for item in items {
        let class = if item.selected {
            "ph-strip-item ph-strip-on"
        } else {
            "ph-strip-item"
        };
        let cell = element(document, "button", class)?;
        cell.set_attribute("type", "button")?;
        if let Some(action) = &item.action {
            set_action(&cell, action)?;
        }
        append(
            &cell,
            &art(
                document,
                "ph-strip-art",
                item.picture.as_deref(),
                None,
                &item.label,
            )?,
        )?;
        append(
            &cell,
            &text_element(document, "span", "ph-strip-label", &item.label)?,
        )?;
        append(&row, &cell)?;
    }
    append(&wrap, &row)?;
    Ok(wrap)
}

fn notice(document: &Document, tone: PillTone, text: &str) -> Result<Element, JsValue> {
    let wrap = element(
        document,
        "div",
        &format!("ph-notice ph-notice-{}", tone.key()),
    )?;
    wrap.set_attribute("role", "status")?;
    let drawing = match tone {
        PillTone::Warn | PillTone::Danger => PhoneGlyph::Warning,
        _ => PhoneGlyph::Inbox,
    };
    append(&wrap, &glyph(document, drawing, "ph-notice-glyph")?)?;
    append(&wrap, &text_element(document, "span", "", text)?)?;
    Ok(wrap)
}

fn map_line(
    document: &Document,
    from: [u8; 2],
    to: [u8; 2],
    blocked: bool,
    dashed: bool,
) -> Result<Element, JsValue> {
    let line = document.create_element_ns(Some(SVG_NAMESPACE), "line")?;
    let class = if blocked {
        "ph-way ph-way-blocked"
    } else if dashed {
        "ph-way ph-way-dashed"
    } else {
        "ph-way"
    };
    for (name, value) in [
        ("x1", from[0].to_string()),
        ("y1", from[1].to_string()),
        ("x2", to[0].to_string()),
        ("y2", to[1].to_string()),
        ("vector-effect", "non-scaling-stroke".to_owned()),
        ("class", class.to_owned()),
    ] {
        line.set_attribute(name, &value)?;
    }
    if !blocked {
        set_style(
            &line,
            if dashed {
                "stroke-dasharray:4 4"
            } else {
                "stroke-dasharray:none"
            },
        )?;
    }
    Ok(line)
}

fn map(document: &Document, nodes: &[MapNode], ways: &[MapWay]) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-glass ph-map")?;
    let lines = document.create_element_ns(Some(SVG_NAMESPACE), "svg")?;
    lines.set_attribute("viewBox", "0 0 100 100")?;
    lines.set_attribute("preserveAspectRatio", "none")?;
    lines.set_attribute("class", "ph-ways")?;
    lines.set_attribute("aria-hidden", "true")?;
    for way in ways {
        if let Some((from, to)) = way.ends(nodes) {
            append(
                &lines,
                &map_line(document, from, to, way.blocked, way.dashed)?,
            )?;
        }
    }
    append(&wrap, &lines)?;
    for place in nodes {
        let mut class = format!("ph-node ph-node-{}", place.state.key());
        if place.selected {
            class.push_str(" ph-lit");
        }
        let node = element(document, "button", &class)?;
        node.set_attribute("type", "button")?;
        if let Some(id) = &place.id {
            node.set_attribute("data-place-id", id)?;
        }
        if let Some(action) = &place.action {
            set_action(&node, action)?;
        }
        set_style(
            &node,
            &format!("left:{}%;top:{}%", place.x.min(100), place.y.min(100)),
        )?;
        append(
            &node,
            &art(
                document,
                "ph-node-art",
                place.plate.as_deref(),
                None,
                &place.name,
            )?,
        )?;
        append(
            &node,
            &text_element(document, "span", "ph-node-name", &place.name)?,
        )?;
        if let Some(note) = &place.note {
            if !note.is_empty() {
                append(
                    &node,
                    &text_element(document, "span", "ph-node-note", note)?,
                )?;
            }
        } else {
            match place.state {
                NodeState::Here => append(
                    &node,
                    &text_element(document, "span", "ph-node-note", "You are here")?,
                )?,
                NodeState::Unvisited => append(
                    &node,
                    &text_element(document, "span", "ph-node-note", "Not visited")?,
                )?,
                NodeState::Visited => {}
            }
        }
        append(&wrap, &node)?;
    }
    Ok(wrap)
}

fn token(document: &Document, token: &Token) -> Result<Element, JsValue> {
    let figure = element(
        document,
        "span",
        &format!("ph-token ph-token-{}", token.side.key()),
    )?;
    figure.set_attribute("title", &token.name)?;
    append(
        &figure,
        &art(
            document,
            "ph-token-art",
            token.portrait.as_deref(),
            None,
            &token.name,
        )?,
    )?;
    Ok(figure)
}

fn grid(document: &Document, grid: &Grid) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-glass ph-grid-wrap")?;
    let (columns, rows) = grid.size();
    let board = element(document, "div", "ph-grid")?;
    set_style(&board, &format!("--cols:{columns}"))?;
    for row in 0..rows {
        for column in 0..columns {
            let mut class = format!("ph-sq ph-sq-{}", grid.square(column, row).key());
            if grid.is_lit(column, row) {
                class.push_str(" ph-sq-lit");
            }
            if grid.path_step(column, row).is_some() {
                class.push_str(" ph-sq-path");
            }
            if grid.is_target(column, row) {
                class.push_str(" ph-sq-target");
            }
            let square = element(document, "div", &class)?;
            if let Some(figure) = grid.token_at(column, row) {
                append(&square, &token(document, figure)?)?;
            } else if let Some(step) = grid.path_step(column, row) {
                append(
                    &square,
                    &text_element(document, "span", "ph-step", &step.to_string())?,
                )?;
            }
            append(&board, &square)?;
        }
    }
    append(&wrap, &board)?;
    Ok(wrap)
}

fn inspect(
    document: &Document,
    picture: &str,
    title: &str,
    rarity: Option<Rarity>,
    text: &str,
) -> Result<Element, JsValue> {
    let wrap = element(
        document,
        "figure",
        &format!("ph-inspect{}", rarity_class(rarity)),
    )?;
    append(
        &wrap,
        &art(document, "ph-inspect-art", Some(picture), None, title)?,
    )?;
    let block = element(document, "figcaption", "ph-inspect-block")?;
    append(
        &block,
        &text_element(document, "h2", "ph-inspect-title", title)?,
    )?;
    if let Some(rarity) = rarity {
        append(
            &block,
            &text_element(document, "div", "ph-inspect-rarity", rarity.word())?,
        )?;
    }
    append(
        &block,
        &text_element(document, "p", "ph-inspect-text", text)?,
    )?;
    append(&wrap, &block)?;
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
        Block::Heading { text, caption } => {
            let wrap = element(document, "header", "ph-heading")?;
            append(
                &wrap,
                &text_element(document, "h2", "ph-heading-title", text)?,
            )?;
            if let Some(caption) = caption {
                append(
                    &wrap,
                    &text_element(document, "p", "ph-heading-caption", caption)?,
                )?;
            }
            Ok(wrap)
        }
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
        } => stage(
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
        } => compare(document, (kept, fresh), caption, actions.as_ref()),
        Block::Strip { label, items } => strip(document, label, items),
        Block::Buttons { buttons: specs } => buttons(document, specs),
        Block::Notice { tone, text } => notice(document, *tone, text),
        Block::Map { nodes, ways } => map(document, nodes, ways),
        Block::Grid(board) => grid(document, board),
        Block::Inspect {
            picture,
            title,
            rarity,
            text,
        } => inspect(document, picture, title, *rarity, text),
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

fn clue_action_button(
    document: &Document,
    class: &str,
    label: &str,
    action: &str,
    disabled: bool,
) -> Result<Element, JsValue> {
    let btn = text_element(document, "button", class, label)?;
    btn.set_attribute("type", "button")?;
    set_action(&btn, action)?;
    if disabled {
        btn.set_attribute("disabled", "")?;
    }
    Ok(btn)
}

fn clue_card_element(document: &Document, card: &ClueCardView) -> Result<Element, JsValue> {
    let class = if card.selected {
        "ph-clue-card ph-clue-card-selected"
    } else {
        "ph-clue-card"
    };
    let wrap = element(document, "article", class)?;
    wrap.set_attribute("data-clue-id", &card.id)?;

    let select_btn = element(
        document,
        "button",
        if card.selected {
            "ph-clue-check ph-clue-check-on"
        } else {
            "ph-clue-check"
        },
    )?;
    select_btn.set_attribute("type", "button")?;
    select_btn.set_attribute(
        "aria-label",
        if card.selected {
            "Deselect clue"
        } else {
            "Select clue to combine"
        },
    )?;
    select_btn.set_attribute("aria-pressed", if card.selected { "true" } else { "false" })?;
    set_action(&select_btn, &card.select_action)?;
    if card.selected {
        append(
            &select_btn,
            &glyph(document, PhoneGlyph::Check, "ph-clue-check-glyph")?,
        )?;
    }
    append(&wrap, &select_btn)?;

    let main = element(document, "button", "ph-clue-card-main")?;
    main.set_attribute("type", "button")?;
    set_action(&main, &card.inspect_action)?;

    let media_wrap = element(document, "span", "ph-clue-card-media")?;
    if let Some(first) = card.pictures.first()
        && let Some(img) = photo(document, "ph-clue-card-thumb", Some(first), &card.name)?
    {
        append(&media_wrap, &img)?;
    } else {
        append(
            &media_wrap,
            &glyph(document, PhoneGlyph::Clues, "ph-clue-thumb-glyph")?,
        )?;
    }
    if card.pictures.len() > 1 {
        append(
            &media_wrap,
            &text_element(
                document,
                "span",
                "ph-clue-photo-badge",
                &card.pictures.len().to_string(),
            )?,
        )?;
    }
    append(&main, &media_wrap)?;

    let copy = element(document, "span", "ph-clue-card-copy")?;
    append(
        &copy,
        &text_element(document, "span", "ph-clue-card-title", &card.name)?,
    )?;
    let status_mark = if card.on_table {
        Some(Mark {
            text: "On TV".to_owned(),
            tone: PillTone::Accent,
        })
    } else if card.worked_out {
        Some(Mark {
            text: "Worked out".to_owned(),
            tone: PillTone::Good,
        })
    } else if card.illustrating {
        Some(Mark {
            text: "Developing...".to_owned(),
            tone: PillTone::Accent,
        })
    } else {
        None
    };
    if status_mark.is_some() || !card.detail.is_empty() {
        let meta = element(document, "span", "ph-clue-card-meta")?;
        if let Some(m) = status_mark {
            append(&meta, &mark(document, &m)?)?;
        }
        if !card.detail.is_empty() {
            append(
                &meta,
                &text_element(document, "span", "ph-clue-card-detail", &card.detail)?,
            )?;
        }
        append(&copy, &meta)?;
    }
    append(&main, &copy)?;
    append(
        &main,
        &glyph(document, PhoneGlyph::ChevronRight, "ph-row-chevron")?,
    )?;
    append(&wrap, &main)?;
    Ok(wrap)
}

fn clue_combine_bar(document: &Document, bar: &ClueCombineBar) -> Result<Element, JsValue> {
    let panel = element(document, "section", "ph-glass ph-lit ph-clue-combine-bar")?;
    append(
        &panel,
        &text_element(
            document,
            "div",
            "ph-clue-combine-heading",
            &format!("Combine {} clues", bar.count),
        )?,
    )?;
    let input = element(document, "input", "ph-input ph-clue-combine-input")?;
    input.set_attribute("id", CLUE_COMBINE_TITLE_ID)?;
    input.set_attribute("type", "text")?;
    input.set_attribute("placeholder", &bar.default_title)?;
    input.set_attribute("aria-label", "Optional merged clue title")?;
    input.set_attribute("value", &bar.title_draft)?;
    append(&panel, &input)?;

    let row = element(document, "div", "ph-clue-combine-actions")?;
    let label = if bar.busy {
        "Combining...".to_owned()
    } else {
        format!("Combine {} clues", bar.count)
    };
    append(
        &row,
        &clue_action_button(
            document,
            "ph-btn ph-btn-primary ph-clue-act-btn",
            &label,
            &bar.combine_action,
            bar.busy,
        )?,
    )?;
    append(
        &row,
        &clue_action_button(
            document,
            "ph-btn ph-btn-secondary ph-clue-act-btn",
            "Cancel",
            &bar.cancel_action,
            bar.busy,
        )?,
    )?;
    append(&panel, &row)?;
    Ok(panel)
}

/// Renders the interactive Phone `Clues` tab (thumbnails, Show on TV, Select to combine,
/// Generate visual, Delete + Undo banner, and multi-select Combine action bar).
pub fn draw_clues_tab(document: &Document, view: &CluesTabView) -> Result<Element, JsValue> {
    let root = element(document, "div", "ph-clues-tab")?;
    let subtitle = if view.cards.is_empty() {
        "What the table has found shows up here.".to_owned()
    } else if view.cards.len() == 1 {
        "1 clue found. Tap to inspect, show on TV, or add a visual.".to_owned()
    } else {
        format!(
            "{} clues found. Tap to inspect or select 2+ to combine.",
            view.cards.len()
        )
    };
    let head = element(document, "header", "ph-heading")?;
    append(
        &head,
        &text_element(document, "h2", "ph-heading-title", "Clues")?,
    )?;
    append(
        &head,
        &text_element(document, "p", "ph-heading-caption", &subtitle)?,
    )?;
    append(&root, &head)?;

    if let (Some(shown_name), Some(take_off)) = (&view.shown_on_table, &view.take_off_action) {
        let bar = element(document, "div", "ph-clue-banner ph-clue-tv-banner")?;
        append(
            &bar,
            &text_element(
                document,
                "span",
                "ph-clue-banner-text",
                &format!("Showing on TV: {shown_name}"),
            )?,
        )?;
        append(
            &bar,
            &clue_action_button(
                document,
                "ph-btn ph-btn-secondary ph-clue-act-btn",
                "Take off TV",
                take_off,
                false,
            )?,
        )?;
        append(&root, &bar)?;
    }

    if let Some((deleted_title, restore_action, dismiss_action)) = &view.undo_banner {
        let bar = element(document, "div", "ph-clue-banner ph-clue-undo")?;
        bar.set_attribute("role", "status")?;
        append(
            &bar,
            &text_element(
                document,
                "span",
                "ph-clue-banner-text",
                &format!("Removed \"{deleted_title}\"."),
            )?,
        )?;
        let btns = element(document, "div", "ph-clue-undo-actions")?;
        append(
            &btns,
            &clue_action_button(
                document,
                "ph-btn ph-btn-primary ph-clue-act-btn",
                "Undo",
                restore_action,
                false,
            )?,
        )?;
        append(
            &btns,
            &clue_action_button(
                document,
                "ph-btn ph-btn-secondary ph-clue-act-btn",
                "Dismiss",
                dismiss_action,
                false,
            )?,
        )?;
        append(&bar, &btns)?;
        append(&root, &bar)?;
    }

    if let Some(msg) = &view.notice {
        append(&root, &notice(document, PillTone::Good, msg)?)?;
    }
    if let Some(err) = &view.problem {
        append(&root, &notice(document, PillTone::Warn, err)?)?;
    }

    if view.cards.is_empty() {
        append(
            &root,
            &shell::empty(
                document,
                &EmptyState {
                    title: "No clues yet".to_owned(),
                    text: "What the table finds shows up here, to inspect, illustrate, or combine."
                        .to_owned(),
                    glyph: None,
                },
            )?,
        )?;
    } else {
        let list = element(document, "div", "ph-clue-list")?;
        for card in &view.cards {
            append(&list, &clue_card_element(document, card)?)?;
        }
        append(&root, &list)?;
    }

    if let Some(bar) = &view.combine_bar {
        append(&root, &clue_combine_bar(document, bar)?)?;
    }
    Ok(root)
}

/// Renders the full-screen multi-image click-to-inspect gallery modal for one clue (`ALPHA-125`).
pub fn draw_clue_gallery_modal(
    document: &Document,
    modal: &ClueGalleryModal,
) -> Result<Element, JsValue> {
    let overlay = element(document, "div", "ph-viewer ph-clue-gallery-modal")?;
    overlay.set_attribute("role", "dialog")?;
    overlay.set_attribute("aria-label", &modal.title)?;
    overlay.set_attribute("data-clue-modal", &modal.clue_id)?;

    let scrim = element(document, "div", "ph-viewer-scrim")?;
    set_action(&scrim, &modal.close_action)?;
    append(&overlay, &scrim)?;

    let head = element(document, "header", "ph-viewer-head")?;
    let heading_label = if modal.pictures.len() > 1 {
        format!(
            "{} · Photo {} of {}",
            modal.title,
            modal.active_index + 1,
            modal.pictures.len()
        )
    } else {
        modal.title.clone()
    };
    append(
        &head,
        &text_element(document, "span", "ph-viewer-label", &heading_label)?,
    )?;
    let close = element(document, "button", "ph-viewer-control")?;
    close.set_attribute("type", "button")?;
    close.set_attribute("aria-label", "Close clue viewer")?;
    set_action(&close, &modal.close_action)?;
    append(
        &close,
        &glyph(document, PhoneGlyph::Close, "ph-viewer-glyph")?,
    )?;
    append(&head, &close)?;
    append(&overlay, &head)?;

    let frame = element(document, "figure", "ph-viewer-frame ph-clue-modal-stage")?;
    if let Some(active) = modal.pictures.get(modal.active_index)
        && let Some(img) = photo(document, "ph-viewer-image", Some(active), &modal.title)?
    {
        append(&frame, &img)?;
    } else {
        let dossier = element(document, "div", "ph-glass ph-clue-text-card")?;
        append(
            &dossier,
            &text_element(document, "h3", "ph-clue-text-card-title", &modal.title)?,
        )?;
        append(
            &dossier,
            &text_element(
                document,
                "p",
                "ph-clue-text-card-sub",
                "No visual evidence image yet.",
            )?,
        )?;
        append(&frame, &dossier)?;
    }

    if let Some(prev) = &modal.previous_action {
        let btn = element(document, "button", "ph-viewer-control ph-viewer-previous")?;
        btn.set_attribute("type", "button")?;
        btn.set_attribute("aria-label", "Previous evidence photo")?;
        set_action(&btn, prev)?;
        append(&frame, &btn)?;
    }
    if let Some(next) = &modal.next_action {
        let btn = element(document, "button", "ph-viewer-control ph-viewer-next")?;
        btn.set_attribute("type", "button")?;
        btn.set_attribute("aria-label", "Next evidence photo")?;
        set_action(&btn, next)?;
        append(&frame, &btn)?;
    }
    append(&overlay, &frame)?;

    if modal.pictures.len() > 1 {
        let dots = element(document, "div", "ph-clue-dots")?;
        for idx in 0..modal.pictures.len() {
            let class = if idx == modal.active_index {
                "ph-clue-dot ph-clue-dot-active"
            } else {
                "ph-clue-dot"
            };
            let btn = element(document, "button", class)?;
            btn.set_attribute("type", "button")?;
            btn.set_attribute("aria-label", &format!("Photo {}", idx + 1))?;
            if idx == modal.active_index {
                btn.set_attribute("aria-current", "true")?;
            }
            if let Some(action) = modal.thumb_actions.get(idx) {
                set_action(&btn, action)?;
            }
            append(&dots, &btn)?;
        }
        append(&overlay, &dots)?;
    }

    let words = element(document, "div", "ph-clue-words")?;
    if !modal.detail.is_empty() {
        append(
            &words,
            &text_element(document, "p", "ph-clue-text", &modal.detail)?,
        )?;
    }
    append(&overlay, &words)?;

    let dock = element(document, "div", "ph-viewer-dock")?;
    if modal.confirming_delete {
        append(
            &dock,
            &clue_action_button(
                document,
                "ph-btn ph-btn-danger ph-clue-act-btn",
                "Confirm delete",
                &modal.delete_action,
                false,
            )?,
        )?;
        append(
            &dock,
            &clue_action_button(
                document,
                "ph-btn ph-btn-secondary ph-clue-act-btn",
                "Cancel",
                &modal.cancel_delete_action,
                false,
            )?,
        )?;
    } else {
        let show_label = if modal.on_table {
            "Take off TV"
        } else {
            "Show on TV"
        };
        append(
            &dock,
            &clue_action_button(
                document,
                "ph-btn ph-btn-primary ph-clue-act-btn",
                show_label,
                &modal.show_action,
                false,
            )?,
        )?;
        if modal.illustrating {
            append(
                &dock,
                &clue_action_button(
                    document,
                    "ph-btn ph-btn-secondary ph-clue-act-btn",
                    "Developing...",
                    "",
                    true,
                )?,
            )?;
        } else if let Some(illustrate) = &modal.illustrate_action {
            let label = if modal.pictures.is_empty() {
                "Generate visual"
            } else {
                "Add picture"
            };
            append(
                &dock,
                &clue_action_button(
                    document,
                    "ph-btn ph-btn-secondary ph-clue-act-btn",
                    label,
                    illustrate,
                    false,
                )?,
            )?;
        }
        let del = element(
            document,
            "button",
            "ph-btn ph-btn-danger-ghost ph-clue-del-btn",
        )?;
        del.set_attribute("type", "button")?;
        del.set_attribute("aria-label", "Delete clue")?;
        set_action(&del, &modal.delete_action)?;
        append(&del, &glyph(document, PhoneGlyph::Trash, "ph-icon-glyph")?)?;
        append(&dock, &del)?;
    }
    append(&overlay, &dock)?;
    Ok(overlay)
}
