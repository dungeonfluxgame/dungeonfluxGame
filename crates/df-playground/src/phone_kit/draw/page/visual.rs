//! Visual block renderers (`stage`, `compare`, `strip`, `map`, `grid`, `inspect`).

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_style, text_element};
use crate::kit::Rarity;
use crate::phone_kit::draw::{glyph, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::page::{Grid, MapNode, MapWay, NodeState, StageState, StripItem, Token};
use crate::view::icons::{Icon, icon};
use crate::view::kit::{kit_button_box, kit_card, photo};

use super::{art, labelled, rarity_class};

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

pub(super) fn stage(
    document: &Document,
    (picture, state): (Option<&str>, StageState),
    caption: &str,
    action: Option<&str>,
    words: Option<&str>,
) -> Result<Element, JsValue> {
    let wrap = element(document, "figure", "ph-stage-wrap")?;
    let stage = kit_card(document, "div", "ph-stage", action)?;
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

pub(super) fn compare(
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
        let side = kit_card(
            document,
            "div",
            &format!("ph-glass ph-compare-side {class}"),
            actions
                .and_then(|actions| actions.get(index))
                .map(String::as_str),
        )?;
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

pub(super) fn strip(
    document: &Document,
    label: &str,
    items: &[StripItem],
) -> Result<Element, JsValue> {
    let wrap = labelled(document, "ph-strip", label)?;
    let row = element(document, "div", "ph-strip-row")?;
    for item in items {
        let class = if item.selected {
            "ph-strip-item ph-strip-on"
        } else {
            "ph-strip-item"
        };
        let cell = kit_button_box(document, class, item.action.as_deref())?;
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

pub(super) fn map(
    document: &Document,
    nodes: &[MapNode],
    ways: &[MapWay],
) -> Result<Element, JsValue> {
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
        let node = kit_button_box(document, &class, place.action.as_deref())?;
        if let Some(id) = &place.id {
            node.set_attribute("data-place-id", id)?;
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

pub(super) fn grid(document: &Document, grid: &Grid) -> Result<Element, JsValue> {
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

pub(super) fn inspect(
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
