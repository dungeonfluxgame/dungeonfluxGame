//! The browser drawing of the model: each module turns one part of a scene into page elements and
//! decides nothing. `tv` and `phone` are the two screens; the others are their parts and the
//! shared kit (`kit`, `icons`) they are made with.

pub mod brand;
pub mod bubble_layout;
pub mod clues;
pub mod composer;
pub mod dice_canvas;
pub mod home;
pub mod icons;
pub mod inventory;
pub mod kit;
#[cfg(feature = "studio")]
pub mod live_phone;
pub mod lobby;
pub mod look;
pub mod overlays;
pub mod phone;
pub mod pills;
pub mod plate_fade;
pub mod roleplay;
pub mod roll;
pub mod sam;
pub mod seat;
pub mod seats;
pub mod story;
pub mod tv;

/// Renders the verbatim SRD 5.2.1 CC-BY-4.0 credits footer shared by the TV and phone shells.
pub fn srd_credits_footer(
    document: &web_sys::Document,
) -> Result<web_sys::Element, wasm_bindgen::JsValue> {
    let footer = crate::dom::element(document, "footer", crate::copy::SRD_CREDITS_FOOTER_CLASS)?;
    footer.set_attribute("aria-label", crate::copy::SRD_CREDITS_FOOTER_ARIA_LABEL)?;
    crate::dom::append(
        &footer,
        &crate::dom::text_element(
            document,
            "p",
            "srd-attribution",
            crate::copy::SRD_5_2_1_ATTRIBUTION,
        )?,
    )?;
    Ok(footer)
}
