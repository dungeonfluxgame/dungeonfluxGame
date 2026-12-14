//! The phone's frame as elements: the link line, the header, the pills, the health bar, the
//! buttons, the toast, the empty and loading states and the bottom bar.

use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

use crate::dom::{append, element, set_action, set_style, text_element};
use crate::phone_kit::draw::glyph;
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::nav::{MORE_ACTION, page_action};
use crate::phone_kit::shell::{
    ButtonSpec, EmptyState, HpBar, LoadingState, MoreLink, MoreSection, MoreState, PhoneHeader,
    Pill, PillTone, TabBar, TabKey, Toast,
};
use crate::view::kit::portrait;

const OFF_TAB_WORDS: &str = "Not open yet";

/// The line that says the link to the host is down. It sits in the column above the header, so it
/// pushes the screen down and never covers the hero's name.
pub fn link_bar(document: &Document, words: &str) -> Result<Element, JsValue> {
    let bar = element(document, "div", "ph-link")?;
    bar.set_attribute("role", "status")?;
    bar.set_attribute("aria-live", "polite")?;
    append(&bar, &glyph(document, PhoneGlyph::Wifi, "ph-link-glyph")?)?;
    append(
        &bar,
        &text_element(document, "span", "ph-link-words", words)?,
    )?;
    Ok(bar)
}

/// A health bar with its words under it.
pub fn hp_bar(document: &Document, hp: &HpBar) -> Result<Element, JsValue> {
    let bar = element(document, "div", "ph-hp")?;
    bar.set_attribute("data-tier", hp.tier().dom_marker())?;
    bar.set_attribute("role", "img")?;
    bar.set_attribute("aria-label", &hp.text())?;
    let track = element(document, "div", "ph-hp-track")?;
    let fill = element(document, "div", "ph-hp-fill")?;
    set_style(&fill, &format!("width:{:.1}%", hp.percent()))?;
    append(&track, &fill)?;
    if hp.temporary > 0 {
        let temporary = element(document, "div", "ph-hp-temp")?;
        set_style(
            &temporary,
            &format!(
                "left:{:.1}%;width:{:.1}%",
                hp.percent(),
                hp.temporary_percent()
            ),
        )?;
        append(&track, &temporary)?;
    }
    append(&bar, &track)?;
    append(
        &bar,
        &text_element(document, "span", "ph-hp-text", &hp.text())?,
    )?;
    Ok(bar)
}

/// The hero: portrait, name, the place and, when sent, the health bar.
pub fn header(document: &Document, header: &PhoneHeader) -> Result<Element, JsValue> {
    let head = element(document, "header", "ph-head")?;
    append(
        &head,
        &portrait(
            document,
            "ph-portrait",
            header.portrait.as_deref(),
            &header.name,
        )?,
    )?;
    let text = element(document, "div", "ph-head-text")?;
    append(
        &text,
        &text_element(document, "div", "ph-name", &header.name)?,
    )?;
    if let Some(subtitle) = &header.subtitle {
        append(
            &text,
            &text_element(document, "div", "ph-subtitle", subtitle)?,
        )?;
    }
    append(&head, &text)?;
    if let Some(hp) = &header.hp {
        let wrap = element(document, "div", "ph-head-hp")?;
        append(&wrap, &hp_bar(document, hp)?)?;
        append(&head, &wrap)?;
    }
    Ok(head)
}

/// A small rounded mark.
pub fn pill(document: &Document, pill: &Pill) -> Result<Element, JsValue> {
    let mark = element(document, "span", &pill_class(pill.tone))?;
    if let Some(drawing) = pill.glyph {
        append(&mark, &glyph(document, drawing, "ph-pill-glyph")?)?;
    }
    append(&mark, &text_element(document, "span", "", &pill.text)?)?;
    Ok(mark)
}

fn pill_class(tone: PillTone) -> String {
    format!("ph-pill ph-pill-{}", tone.key())
}

/// The status row under the header: one pill, on its own line.
pub fn status(document: &Document, status: &Pill) -> Result<Element, JsValue> {
    let row = element(document, "div", "ph-status")?;
    row.set_attribute("role", "status")?;
    append(&row, &pill(document, status)?)?;
    Ok(row)
}

/// A button of the kit; off, it says why under itself.
pub fn button(document: &Document, spec: &ButtonSpec) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-button-wrap")?;
    let control = text_element(
        document,
        "button",
        &format!("ph-btn ph-btn-{}", spec.kind.key()),
        &spec.label,
    )?;
    control.set_attribute("type", "button")?;
    if let Some(action) = &spec.action {
        set_action(&control, action)?;
    }
    if !spec.enabled {
        control.set_attribute("disabled", "")?;
    }
    append(&wrap, &control)?;
    if let Some(reason) = spec.reason.as_ref().filter(|_| !spec.enabled) {
        append(&wrap, &text_element(document, "p", "ph-reason", reason)?)?;
    }
    Ok(wrap)
}

/// The pop-up with its Keep button.
pub fn toast(document: &Document, toast: &Toast) -> Result<Element, JsValue> {
    let card = element(document, "div", "ph-toast")?;
    card.set_attribute("role", "status")?;
    append(
        &card,
        &glyph(document, PhoneGlyph::Inbox, "ph-toast-glyph")?,
    )?;
    let text = element(document, "div", "ph-toast-text")?;
    append(
        &text,
        &text_element(document, "div", "ph-toast-kind", &toast.kind)?,
    )?;
    append(
        &text,
        &text_element(document, "div", "ph-toast-line", &toast.text)?,
    )?;
    append(&card, &text)?;
    let keep = text_element(
        document,
        "button",
        "ph-btn ph-btn-primary ph-btn-small",
        &toast.keep_label,
    )?;
    keep.set_attribute("type", "button")?;
    append(&card, &keep)?;
    let close = element(document, "button", "ph-icon-btn")?;
    close.set_attribute("type", "button")?;
    close.set_attribute("aria-label", "Dismiss")?;
    append(
        &close,
        &glyph(document, PhoneGlyph::Close, "ph-icon-glyph")?,
    )?;
    append(&card, &close)?;
    Ok(card)
}

/// What a panel shows when it has nothing yet.
pub fn empty(document: &Document, state: &EmptyState) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-empty")?;
    let medallion = element(document, "div", "ph-medallion")?;
    append(
        &medallion,
        &glyph(
            document,
            state.glyph.unwrap_or(PhoneGlyph::Inbox),
            "ph-medallion-glyph",
        )?,
    )?;
    append(&wrap, &medallion)?;
    append(
        &wrap,
        &text_element(document, "h2", "ph-empty-title", &state.title)?,
    )?;
    append(
        &wrap,
        &text_element(document, "p", "ph-empty-text", &state.text)?,
    )?;
    Ok(wrap)
}

/// A turning ring over the hero's silhouette, for whatever the host is making.
pub fn loader(document: &Document) -> Result<Element, JsValue> {
    let loader = element(document, "div", "ph-loader")?;
    loader.set_attribute("aria-hidden", "true")?;
    append(&loader, &element(document, "span", "ph-loader-ring")?)?;
    append(
        &loader,
        &element(document, "span", "ph-loader-ring ph-loader-ring-back")?,
    )?;
    append(
        &loader,
        &glyph(document, PhoneGlyph::Hero, "ph-loader-glyph")?,
    )?;
    Ok(loader)
}

/// What a panel shows while the host answers.
pub fn loading(document: &Document, state: &LoadingState) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-loading")?;
    wrap.set_attribute("role", "status")?;
    append(&wrap, &loader(document)?)?;
    append(
        &wrap,
        &text_element(document, "p", "ph-loading-text", &state.text)?,
    )?;
    Ok(wrap)
}

fn tab_button(
    document: &Document,
    bar: &TabBar,
    tab: TabKey,
    class: &str,
    on_bar: bool,
) -> Result<Element, JsValue> {
    let active = if on_bar {
        bar.bar_tab_is_active(tab)
    } else {
        bar.active == Some(tab)
    };
    let center = if on_bar && tab == TabKey::Act {
        " ph-tab-center"
    } else {
        ""
    };
    let active_cls = if active {
        if on_bar {
            " ph-tab-active"
        } else {
            " ph-more-tile-current"
        }
    } else {
        ""
    };
    let button = element(document, "button", &format!("{class}{center}{active_cls}"))?;
    button.set_attribute("type", "button")?;
    button.set_attribute("data-tab", tab.key())?;
    set_action(&button, &page_action(tab.page_key()))?;
    if active {
        button.set_attribute("aria-current", "page")?;
    }
    if !bar.works(tab) {
        button.set_attribute("disabled", "")?;
        button.set_attribute("title", OFF_TAB_WORDS)?;
    }
    append(&button, &glyph(document, tab.glyph(), "ph-tab-glyph")?)?;
    append(
        &button,
        &text_element(document, "span", "ph-tab-label", tab.label())?,
    )?;
    if bar.waits(tab) {
        let dot = element(document, "span", "ph-badge ph-badge-wait")?;
        dot.set_attribute("aria-label", "Waiting for you")?;
        append(&button, &dot)?;
    } else if let Some(count) = bar.badge(tab) {
        append(
            &button,
            &text_element(document, "span", "ph-badge", &count.to_string())?,
        )?;
    }
    Ok(button)
}

fn more_link_row(document: &Document, link: &MoreLink) -> Result<Element, JsValue> {
    let class = if link.danger {
        "ph-more-item ph-more-link ph-more-danger"
    } else {
        "ph-more-item ph-more-link"
    };
    let item = element(document, "button", class)?;
    item.set_attribute("type", "button")?;
    set_action(&item, &link.action)?;
    append(
        &item,
        &glyph(
            document,
            link.glyph.unwrap_or(PhoneGlyph::ChevronRight),
            "ph-more-icon",
        )?,
    )?;
    append(
        &item,
        &text_element(document, "span", "ph-more-label", &link.label)?,
    )?;
    if let Some(state) = &link.state {
        let (state_cls, text) = match state {
            MoreState::On => ("ph-more-state ph-more-state-on", "On"),
            MoreState::Off => ("ph-more-state", "Off"),
            MoreState::Text(text) => ("ph-more-state", text.as_str()),
        };
        append(&item, &text_element(document, "span", state_cls, text)?)?;
    }
    Ok(item)
}

fn more_section(
    document: &Document,
    heading: &str,
    links: &[&MoreLink],
) -> Result<Option<Element>, JsValue> {
    if links.is_empty() {
        return Ok(None);
    }
    let section = element(document, "div", "ph-more-section")?;
    append(
        &section,
        &text_element(document, "div", "ph-more-group-title", heading)?,
    )?;
    for link in links {
        if link.danger {
            append(&section, &element(document, "div", "ph-more-divider")?)?;
        }
        append(&section, &more_link_row(document, link)?)?;
    }
    Ok(Some(section))
}

/// Whether the "more" slot leads anywhere: a panel that works, a link, or a control group.
fn has_more_that_works(bar: &TabBar, more: &[TabKey]) -> bool {
    !bar.links.is_empty() || !bar.more_groups.is_empty() || more.iter().any(|tab| bar.works(*tab))
}

/// The bottom bar, with the "more" slot and its grouped, opaque bottom sheet ordered with
/// most-used secondary pages in a 3-column icon grid nearest the thumb.
pub fn tab_bar(document: &Document, bar: &TabBar) -> Result<Element, JsValue> {
    let wrap = element(document, "div", "ph-tabs-wrap")?;
    let layout = bar.layout();
    let has_more = !layout.more.is_empty() || !bar.links.is_empty() || !bar.more_groups.is_empty();
    if bar.more_open && has_more {
        let sheet = element(document, "div", "ph-more-sheet")?;
        sheet.set_attribute("role", "dialog")?;
        sheet.set_attribute("aria-label", "More menu")?;

        let account_links: Vec<&MoreLink> = bar
            .links
            .iter()
            .filter(|link| link.section == MoreSection::Account)
            .collect();
        let host_links: Vec<&MoreLink> = bar
            .links
            .iter()
            .filter(|link| link.section == MoreSection::Host)
            .collect();
        let table_links: Vec<&MoreLink> = bar
            .links
            .iter()
            .filter(|link| link.section == MoreSection::Table)
            .collect();
        let page_links: Vec<&MoreLink> = bar
            .links
            .iter()
            .filter(|link| link.section == MoreSection::Pages)
            .collect();

        // Top: Account (least frequent + danger-guarded Leave), then Host, then Table, then
        // Pages 3-column icon grid at the very bottom right above the thumb.
        if let Some(section) = more_section(document, "Account", &account_links)? {
            append(&sheet, &section)?;
        }
        if !host_links.is_empty() || !bar.more_groups.is_empty() {
            let host = element(document, "div", "ph-more-section")?;
            append(
                &host,
                &text_element(document, "div", "ph-more-group-title", "Host")?,
            )?;
            for link in &host_links {
                append(&host, &more_link_row(document, link)?)?;
            }
            for group in &bar.more_groups {
                let box_el = element(document, "div", "ph-more-group")?;
                append(
                    &box_el,
                    &text_element(document, "div", "ph-more-group-label", &group.label)?,
                )?;
                let segmented = element(document, "div", "ph-segmented")?;
                segmented.set_attribute("role", "group")?;
                segmented.set_attribute("aria-label", &group.label)?;
                for option in &group.options {
                    let class = if option.active {
                        "ph-seg-pill ph-seg-pill-active"
                    } else {
                        "ph-seg-pill"
                    };
                    let pill = text_element(document, "button", class, &option.label)?;
                    pill.set_attribute("type", "button")?;
                    pill.set_attribute(
                        "aria-pressed",
                        if option.active { "true" } else { "false" },
                    )?;
                    set_action(&pill, &option.action)?;
                    append(&segmented, &pill)?;
                }
                append(&box_el, &segmented)?;
                append(&host, &box_el)?;
            }
            append(&sheet, &host)?;
        }
        if let Some(section) = more_section(document, "Table", &table_links)? {
            append(&sheet, &section)?;
        }
        if !layout.more.is_empty() || !page_links.is_empty() {
            let pages = element(document, "div", "ph-more-section ph-more-pages")?;
            append(
                &pages,
                &text_element(document, "div", "ph-more-group-title", "Pages")?,
            )?;
            let grid = element(document, "div", "ph-more-grid")?;
            for tab in &layout.more {
                append(
                    &grid,
                    &tab_button(document, bar, *tab, "ph-more-tile", false)?,
                )?;
            }
            for link in &page_links {
                let tile = element(document, "button", "ph-more-tile")?;
                tile.set_attribute("type", "button")?;
                set_action(&tile, &link.action)?;
                append(
                    &tile,
                    &glyph(
                        document,
                        link.glyph.unwrap_or(PhoneGlyph::Look),
                        "ph-tab-glyph",
                    )?,
                )?;
                append(
                    &tile,
                    &text_element(document, "span", "ph-tab-label", &link.label)?,
                )?;
                append(&grid, &tile)?;
            }
            append(&pages, &grid)?;
            append(&sheet, &pages)?;
        }
        append(&wrap, &sheet)?;
    }
    let nav = element(document, "nav", "ph-tabs")?;
    nav.set_attribute("aria-label", "Panels")?;
    for tab in &layout.bar {
        append(&nav, &tab_button(document, bar, *tab, "ph-tab", true)?)?;
    }
    if has_more {
        let more = element(
            document,
            "button",
            if bar.more_is_active() {
                "ph-tab ph-tab-more ph-tab-active"
            } else {
                "ph-tab ph-tab-more"
            },
        )?;
        more.set_attribute("type", "button")?;
        set_action(&more, MORE_ACTION)?;
        if !has_more_that_works(bar, &layout.more) {
            more.set_attribute("disabled", "")?;
            more.set_attribute("title", OFF_TAB_WORDS)?;
        }
        more.set_attribute(
            "aria-expanded",
            if bar.more_open { "true" } else { "false" },
        )?;
        append(&more, &glyph(document, PhoneGlyph::More, "ph-tab-glyph")?)?;
        append(
            &more,
            &text_element(document, "span", "ph-tab-label", "More")?,
        )?;
        append(&nav, &more)?;
    }
    append(&wrap, &nav)?;
    Ok(wrap)
}
