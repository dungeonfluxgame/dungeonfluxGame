//! The small pictures of the lobby, the pills and the loading screen: a fixed set of drawings
//! built as `svg` elements, and the join code's QR picture.
//!
//! Each drawing is a constant of this crate, never text from a scene file, and is set as the
//! inside of an `svg` made here. The icons take the current text colour, so a state recolours
//! them with CSS and no script. The QR picture draws the modules the host made of the join link
//! (`lobby::model::QrModules`), dark on light with the light border a camera needs.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::lobby::model::QrModules;

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

/// The drawings of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    People,
    Controller,
    Coins,
    Bolt,
    User,
    Play,
    Silhouette,
    Spinner,
    CheckRing,
    Waveform,
    Compass,
}

impl Icon {
    /// The inside of the icon's `svg` and the box it is drawn in.
    fn drawing(self) -> (&'static str, &'static str, bool) {
        match self {
            Self::People => (
                "0 0 32 24",
                concat!(
                    r#"<circle cx="16" cy="7" r="4.2"/>"#,
                    r#"<path d="M7.5 21c0-5 3.6-8 8.5-8s8.5 3 8.5 8z"/>"#,
                    r#"<circle cx="6" cy="9" r="3"/>"#,
                    r#"<path d="M0.5 20c0-3.6 2.2-5.8 5.5-5.8 1 0 1.8.2 2.6.6"#,
                    r#"-1.6 1.4-2.5 3.2-2.7 5.2z"/>"#,
                    r#"<circle cx="26" cy="9" r="3"/>"#,
                    r#"<path d="M31.5 20c0-3.6-2.2-5.8-5.5-5.8-1 0-1.8.2-2.6.6"#,
                    r#" 1.6 1.4 2.5 3.2 2.7 5.2z"/>"#,
                ),
                true,
            ),
            Self::Controller => (
                "0 0 24 24",
                concat!(
                    r#"<path d="M7 7h10a5 5 0 0 1 4.8 6.4l-.9 3.3"#,
                    r#"a2.4 2.4 0 0 1-4.2.8L15 15H9l-1.7 2.5"#,
                    r#"a2.4 2.4 0 0 1-4.2-.8l-.9-3.3A5 5 0 0 1 7 7z"/>"#,
                    r#"<path d="M8 10v3M6.5 11.5h3"/>"#,
                    r#"<circle cx="15.5" cy="10.5" r=".6"/>"#,
                    r#"<circle cx="17.5" cy="12.5" r=".6"/>"#,
                ),
                false,
            ),
            Self::Coins => (
                "0 0 24 24",
                concat!(
                    r#"<ellipse cx="9" cy="6" rx="6" ry="2.6"/>"#,
                    r#"<path d="M3 6v4c0 1.4 2.7 2.6 6 2.6s6-1.2 6-2.6V6"/>"#,
                    r#"<path d="M3 10v4c0 1.4 2.7 2.6 6 2.6s6-1.2 6-2.6v-4"/>"#,
                    r#"<path d="M9 17v1.4c0 1.4 2.7 2.6 6 2.6s6-1.2 6-2.6V14"#,
                    r#"c0-1.2-2-2.2-4.6-2.5"/>"#,
                ),
                false,
            ),
            Self::Bolt => (
                "0 0 24 24",
                r#"<path d="M13.5 1.5L4.5 13.5h6L9 22.5l10.5-13h-6.2z"/>"#,
                true,
            ),
            Self::User => (
                "0 0 24 24",
                concat!(
                    r#"<circle cx="12" cy="8" r="4.6"/>"#,
                    r#"<path d="M3.5 21.5c0-5.2 3.6-8 8.5-8s8.5 2.8 8.5 8z"/>"#,
                ),
                true,
            ),
            Self::Play => ("0 0 24 24", r#"<path d="M5 2.5l16.5 9.5L5 21.5z"/>"#, true),
            Self::Silhouette => (
                "0 0 100 120",
                concat!(
                    r#"<path d="M50 6c-12 0-20 9-20 21 0 8 3 14 8 18-3 3-6 5-10 6"#,
                    r#"C14 55 4 62 2 78l-2 42h100l-2-42c-2-16-12-23-26-27"#,
                    r#"-4-1-7-3-10-6 5-4 8-10 8-18C70 15 62 6 50 6z"/>"#,
                ),
                true,
            ),
            Self::Spinner => ("0 0 24 24", r#"<path d="M12 3a9 9 0 1 0 9 9"/>"#, false),
            Self::CheckRing => (
                "0 0 24 24",
                r#"<circle cx="12" cy="12" r="10"/><path d="M7 12.5l3.4 3.4L17 9"/>"#,
                false,
            ),
            Self::Waveform => (
                "0 0 120 40",
                concat!(
                    r#"<path d="M2 20h8M14 14v12M18 8v24M22 16v8M26 4v32"#,
                    r#"M30 11v18M34 15v10M38 1v38M42 9v22M46 13v14M50 5v30"#,
                    r#"M54 12v16M58 16v8M62 8v24M66 2v36M70 11v18M74 15v10"#,
                    r#"M78 6v28M82 12v16M86 17v6M90 9v22M94 14v12M98 18v4"#,
                    r#"M102 20h6M112 20h6"/>"#,
                ),
                false,
            ),
            Self::Compass => (
                "0 0 48 48",
                concat!(
                    r#"<path d="M24 1l3.4 17.6L47 24l-19.6 5.4L24 47"#,
                    r#"l-3.4-17.6L1 24l19.6-5.4z"/>"#,
                    r#"<circle cx="24" cy="24" r="8.5" fill="none""#,
                    r#" stroke="currentColor" stroke-width="1.4"/>"#,
                    r#"<path d="M24 15l1.8 7.2 7.2 1.8-7.2 1.8L24 33"#,
                    r#"l-1.8-7.2L15 24l7.2-1.8z" fill="rgb(10,16,32)"/>"#,
                ),
                true,
            ),
        }
    }
}

/// The icon as an `svg` of class `class`, drawn in the current text colour. A filled icon is
/// filled; the others are strokes.
pub fn icon(document: &Document, which: Icon, class: &str) -> Result<Element, JsValue> {
    let (view_box, markup, filled) = which.drawing();
    let svg = document.create_element_ns(Some(SVG_NAMESPACE), "svg")?;
    let (fill, stroke) = if filled {
        ("currentColor", "none")
    } else {
        ("none", "currentColor")
    };
    for (name, value) in [
        ("viewBox", view_box),
        ("fill", fill),
        ("stroke", stroke),
        ("stroke-width", "1.8"),
        ("stroke-linecap", "round"),
        ("stroke-linejoin", "round"),
        ("aria-hidden", "true"),
        ("focusable", "false"),
        ("class", class),
    ] {
        svg.set_attribute(name, value)?;
    }
    svg.set_inner_html(markup);
    Ok(svg)
}

/// The light modules around a QR code that a camera needs to find it.
const QR_QUIET_MODULES: usize = 4;

/// The QR picture of `qr`: its dark modules, one path, on a light square with the quiet border, so
/// a phone's camera reads it whatever the panel's colours.
pub fn qr_picture(document: &Document, qr: &QrModules, class: &str) -> Result<Element, JsValue> {
    let svg = document.create_element_ns(Some(SVG_NAMESPACE), "svg")?;
    let size = usize::from(qr.width) + 2 * QR_QUIET_MODULES;
    svg.set_attribute(
        "viewBox",
        &format!("-{QR_QUIET_MODULES} -{QR_QUIET_MODULES} {size} {size}"),
    )?;
    svg.set_attribute("class", class)?;
    svg.set_attribute("role", "img")?;
    svg.set_attribute("aria-label", "QR code of the join link")?;
    svg.set_attribute("shape-rendering", "crispEdges")?;
    let light = document.create_element_ns(Some(SVG_NAMESPACE), "rect")?;
    for (name, value) in [
        ("x", format!("-{QR_QUIET_MODULES}")),
        ("y", format!("-{QR_QUIET_MODULES}")),
        ("width", size.to_string()),
        ("height", size.to_string()),
        ("fill", "#fff".to_owned()),
    ] {
        light.set_attribute(name, &value)?;
    }
    svg.append_child(&light)?;
    let mut path = String::new();
    for (column, row) in qr.dark_cells() {
        path.push_str(&format!("M{column} {row}h1v1h-1z"));
    }
    let cells = document.create_element_ns(Some(SVG_NAMESPACE), "path")?;
    cells.set_attribute("d", &path)?;
    cells.set_attribute("fill", "#000")?;
    svg.append_child(&cells)?;
    Ok(svg)
}

/// Shared dark-obsidian medallion frame behind every bespoke species bust portrait (`0 0 64 64`).
const SPECIES_MEDALLION_FRAME: &str = concat!(
    r#"<circle cx="32" cy="32" r="30" fill="rgba(8,12,22,0.88)" stroke="currentColor" stroke-width="1.2" stroke-opacity="0.45"/>"#,
    r#"<circle cx="32" cy="32" r="26.8" fill="none" stroke="currentColor" stroke-width="0.7" stroke-opacity="0.24"/>"#,
);

/// Bespoke dark-fantasy character bust SVG markup (`0 0 64 64`) for each SRD 5.2.1 species.
/// Returns `None` for non-species card titles so other cards keep their standard emblem/photo.
fn species_portrait_markup(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "dragonborn" => Some(concat!(
            // Draconic shoulders & scaled collar
            r#"<path d="M12 56c2-9 9-14 20-14s18 5 20 14" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M22 43l10 6 10-6" fill="none" stroke="currentColor" stroke-width="1.2" stroke-opacity="0.75"/>"#,
            // Swept back cranial horns & crest ridges
            r#"<path d="M24 22c-3-6-8-9-11-9 3 4 5 7 6 11" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.4"/>"#,
            r#"<path d="M37 20c3-6 8-9 12-8-3 4-5 7-6 10" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.4"/>"#,
            r#"<path d="M29 18l3-5 3 5" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.2"/>"#,
            // Proud 3/4 dragonborn head, snout & jaw
            r#"<path d="M23 23c2-4 6-6 11-5 5 1 8 4 11 9l4 4-3 4-7 1-2 6h-11l-3-6c-2-4-2-9 0-13z" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.5"/>"#,
            // Fierce glowing eye & nostril ridge
            r##"<path d="M32 27l5-1-2 3z" fill="#f7e8c4" stroke="none"/>"##,
            r#"<path d="M43 31.5h2M27 36c3 1 7 1 11 0" fill="none" stroke="currentColor" stroke-width="1.2"/>"#,
        )),
        "dwarf" => Some(concat!(
            // Broad stout shoulders & pauldrons
            r#"<path d="M10 56c2-10 9-15 22-15s20 5 22 15" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            // Stout iron-rimmed brow helm & crown
            r#"<path d="M20 27c0-8 5-13 12-13s12 5 12 13z" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M18 27h28M32 14v13" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
            // Face, heavy brow & prominent nose
            r#"<path d="M22 27v7c0 3 2 5 4 6h12c2-1 4-3 4-6v-7" fill="currentColor" fill-opacity="0.12" stroke="currentColor" stroke-width="1.4"/>"#,
            r##"<path d="M25 30h4M35 30h4M32 29v5" fill="none" stroke="#f7e8c4" stroke-width="1.3"/>"##,
            // Full braided beard with twin clasps
            r#"<path d="M20 34c-1 8 3 15 12 19 9-4 13-11 12-19-4 3-8 4-12 4s-8-1-12-4z" fill="currentColor" fill-opacity="0.24" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M26 39v9M32 39v12M38 39v9" fill="none" stroke="currentColor" stroke-width="1.15" stroke-opacity="0.8"/>"#,
            r##"<path d="M24.5 45h3M36.5 45h3" fill="none" stroke="#f7e8c4" stroke-width="1.4"/>"##,
        )),
        "elf" => Some(concat!(
            // Graceful slender shoulders & high elven collar
            r#"<path d="M15 56c2-8 8-13 17-13s15 5 17 13" fill="currentColor" fill-opacity="0.15" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M23 44l9 6 9-6" fill="none" stroke="currentColor" stroke-width="1.2"/>"#,
            // Long swept pointed ears
            r#"<path d="M22 29l-9-5 6 9" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.4"/>"#,
            r#"<path d="M42 29l9-5-6 9" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.4"/>"#,
            // Flowing hair & sculpted narrow face
            r#"<path d="M21 38c-2-8-1-19 4-23 4-3 10-3 14 0 5 4 6 15 4 23" fill="currentColor" fill-opacity="0.14" stroke="currentColor" stroke-width="1.4"/>"#,
            r#"<path d="M23 25c0-6 4-10 9-10s9 4 9 10v6c0 6-4 10-9 11-5-1-9-5-9-11z" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.5"/>"#,
            // Elven circlet & serene eyes
            r##"<path d="M23 22c4-2 14-2 18 0M32 19l1.8 2.2-1.8 2.2-1.8-2.2z" fill="#f7e8c4" stroke="currentColor" stroke-width="1"/>"##,
            r##"<path d="M26.5 29.5c1.5-.8 2.8-.8 4 0M33.5 29.5c1.2-.8 2.5-.8 4 0" fill="none" stroke="#f7e8c4" stroke-width="1.3"/>"##,
        )),
        "gnome" => Some(concat!(
            // Compact lively shoulders & tinker's scarf
            r#"<path d="M16 56c2-7 8-11 16-11s14 4 16 11" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M24 45c4 3 12 3 16 0" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
            // Slightly pointed expressive ears
            r#"<path d="M21 33l-6-3 4 7M43 33l6-3-4 7" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.4"/>"#,
            // Tousled hair & tinker's brass goggles resting on brow (no garden-gnome hat!)
            r#"<path d="M20 29c-1-8 5-14 12-14s13 6 12 14" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.4"/>"#,
            r##"<circle cx="27" cy="24" r="4" fill="rgba(10,16,30,0.85)" stroke="#f7e8c4" stroke-width="1.4"/>"##,
            r##"<circle cx="37" cy="24" r="4" fill="rgba(10,16,30,0.85)" stroke="#f7e8c4" stroke-width="1.4"/>"##,
            r##"<path d="M31 24h2" fill="none" stroke="#f7e8c4" stroke-width="1.4"/>"##,
            // Cheerful round face, bright curious eyes & lively nose
            r#"<path d="M22 29v6c0 6 4.5 9.5 10 9.5s10-3.5 10-9.5v-6" fill="currentColor" fill-opacity="0.18" stroke="currentColor" stroke-width="1.5"/>"#,
            r##"<circle cx="27.5" cy="33" r="1.4" fill="#f7e8c4" stroke="none"/>"##,
            r##"<circle cx="36.5" cy="33" r="1.4" fill="#f7e8c4" stroke="none"/>"##,
            r#"<path d="M32 33.5c1.5 1.8 1.5 3.2 0 4M28.5 39.5c2.2 1.8 4.8 1.8 7 0" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
        )),
        "goliath" => Some(concat!(
            // Massive towering shoulders & stone-etched chest strap
            r#"<path d="M8 56c3-12 11-17 24-17s21 5 24 17" fill="currentColor" fill-opacity="0.18" stroke="currentColor" stroke-width="1.6"/>"#,
            r#"<path d="M18 42l14 14M46 42l-8 8" fill="none" stroke="currentColor" stroke-width="1.3" stroke-opacity="0.75"/>"#,
            // Heavy neck & angular bald craggy head
            r#"<path d="M26 37v5h12v-5" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.4"/>"#,
            r#"<path d="M22 23c0-7 4-11 10-11s10 4 10 11v8c0 5-4 8-10 9-6-1-10-4-10-9z" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.5"/>"#,
            // Geometric lithoderm stone markings across brow & cheek
            r##"<path d="M25 18l4 3-2 4M39 18l-4 3 2 4M32 14v5" fill="none" stroke="#f7e8c4" stroke-width="1.2" stroke-opacity="0.85"/>"##,
            // Stoic brow & jaw
            r#"<path d="M25.5 27.5h4.5M34 27.5h4.5M28.5 34.5h7" fill="none" stroke="currentColor" stroke-width="1.4"/>"#,
        )),
        "halfling" => Some(concat!(
            // Traveler's cloak shoulders & round leaf-clasp brooch
            r#"<path d="M14 56c2-8 8-12 18-12s16 4 18 12" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            r##"<circle cx="32" cy="48" r="2.6" fill="#f7e8c4" fill-opacity="0.85" stroke="currentColor" stroke-width="1"/>"##,
            // Curly tousled locks framing a warm face
            r#"<path d="M20 31c-2-3-1-8 2-10 1-4 5-7 10-7s9 3 10 7c3 2 4 7 2 10" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M23 24c2-2 5-2 7 0 2-2 5-2 7 0 2-1 4 0 5 2" fill="none" stroke="currentColor" stroke-width="1.2"/>"#,
            // Friendly youthful face & subtle tapered ears
            r#"<path d="M22 29v5c0 6 4.5 10 10 10s10-4 10-10v-5" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            r##"<circle cx="28" cy="32.5" r="1.3" fill="#f7e8c4" stroke="none"/>"##,
            r##"<circle cx="36" cy="32.5" r="1.3" fill="#f7e8c4" stroke="none"/>"##,
            r#"<path d="M28.5 38c2 1.8 5 1.8 7 0" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
        )),
        "human" => Some(concat!(
            // Heroic cloak & pauldron shoulders
            r#"<path d="M13 56c2-9 9-14 19-14s17 5 19 14" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M22 43l10 8 10-8" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
            // Swept adventurer hair
            r#"<path d="M21 29c-1-8 4-15 11-15 8 0 12 6 11 15-3-4-7-6-11-6s-8 2-11 6z" fill="currentColor" fill-opacity="0.24" stroke="currentColor" stroke-width="1.5"/>"#,
            // Determined sculpted face
            r#"<path d="M22 27v6c0 6 4.5 10 10 10s10-4 10-10v-6" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            r##"<path d="M26 30.5h3.5M34.5 30.5h3.5M29 37.5c2 .8 4 .8 6 0" fill="none" stroke="#f7e8c4" stroke-width="1.3"/>"##,
        )),
        "orc" => Some(concat!(
            // Broad warrior shoulders & strapped guard
            r#"<path d="M10 56c2-10 10-15 22-15s20 5 22 15" fill="currentColor" fill-opacity="0.18" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M19 42l26 11" fill="none" stroke="currentColor" stroke-width="1.4" stroke-opacity="0.75"/>"#,
            // Warrior topknot & pointed ears
            r#"<path d="M28 16c1-4 7-4 8 0l2 3h-12z" fill="currentColor" fill-opacity="0.24" stroke="currentColor" stroke-width="1.3"/>"#,
            r#"<path d="M21 29l-6-2 5 6M43 29l6-2-5 6" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.4"/>"#,
            // Heavy-browed jawed head
            r#"<path d="M21 26c0-6 5-9 11-9s11 3 11 9v8c0 5-4 9-11 9s-11-4-11-9z" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.5"/>"#,
            // Fierce brow & prominent lower-jaw tusks
            r##"<path d="M25 27l5 1.5M39 27l-5 1.5" fill="none" stroke="#f7e8c4" stroke-width="1.4"/>"##,
            r##"<path d="M25.5 38l1.8-5 2.2 5M38.5 38l-1.8-5-2.2 5" fill="#f7e8c4" stroke="currentColor" stroke-width="1.1"/>"##,
        )),
        "tiefling" => Some(concat!(
            // High-collared mantle shoulders
            r#"<path d="M14 56c2-9 8-14 18-14s16 5 18 14" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M20 44l4-5 8 7 8-7 4 5" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
            // Sweeping curved fiend horns rising from brow
            r#"<path d="M25 21c-6-2-10-7-9-13 4 4 7 6 12 7" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.5"/>"#,
            r#"<path d="M39 21c6-2 10-7 9-13-4 4-7 6-12 7" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.5"/>"#,
            // Pointed ears & angular sculpted face
            r#"<path d="M22 30l-6-3 5 7M42 30l6-3-5 7" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.3"/>"#,
            r#"<path d="M23 23c0-4 4-7 9-7s9 3 9 7v8c0 6-4 10-9 11-5-1-9-5-9-11z" fill="currentColor" fill-opacity="0.2" stroke="currentColor" stroke-width="1.5"/>"#,
            // Solid luminous golden eyes
            r##"<path d="M26 29.5c1.5-1 3-1 4.2 0-1.2 1-2.7 1-4.2 0zM33.8 29.5c1.2-1 2.7-1 4.2 0-1.5 1-3 1-4.2 0z" fill="#f7e8c4" stroke="none"/>"##,
        )),
        _ => None,
    }
}

/// Bespoke dark-fantasy character bust SVG portrait for an SRD species name, or `None` if `name`
/// is not a recognized species.
pub fn species_portrait(
    document: &Document,
    name: &str,
    class: &str,
) -> Result<Option<Element>, JsValue> {
    let Some(bust) = species_portrait_markup(name) else {
        return Ok(None);
    };
    let svg = document.create_element_ns(Some(SVG_NAMESPACE), "svg")?;
    for (attr, value) in [
        ("viewBox", "0 0 64 64"),
        ("fill", "none"),
        ("stroke", "currentColor"),
        ("stroke-linecap", "round"),
        ("stroke-linejoin", "round"),
        ("aria-hidden", "true"),
        ("focusable", "false"),
        ("class", class),
    ] {
        svg.set_attribute(attr, value)?;
    }
    svg.set_inner_html(&format!("{SPECIES_MEDALLION_FRAME}{bust}"));
    Ok(Some(svg))
}
