//! The phone's pages in the browser: the clickable demo (`?phone_kit=demo`) and the live phone's
//! tab bar. Both keep one `PhoneNav` here, take their taps as action strings through the page's
//! one click routing (`app::events`), and redraw the page in place. Nothing here asks the host:
//! the live phone's other pages are its seat's live pages (`app::pages`) where they are built, and
//! the gallery's sample pages elsewhere.

use std::cell::RefCell;

use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Element};

use crate::dom::{append, clear, element, js_message, text_element};
#[cfg(debug_assertions)]
use crate::phone_kit::draw::ensure_style;
use crate::phone_kit::draw::glyph;
use crate::phone_kit::draw::{body, screen, shell};
use crate::phone_kit::glyph::PhoneGlyph;
use crate::phone_kit::nav::{
    CANCEL_CONFIRM_ACTION, CLOSE_MORE_ACTION, CONFIRM_COMPUTE_ACTION, MoreConfirm, NavAction,
    PhoneNav, SESSION_COMPUTE_PRESET_CENTS, page_action, select_compute_action,
};
use crate::phone_kit::shell::{
    ButtonKind, ButtonSpec, EmptyState, MoreControlGroup, MoreLink, MoreSection, TabBar, TabKey,
};
use crate::phone_kit::{AutoNext, PhonePanels, PhoneScreen};
use crate::seat::screen::SeatTap;
use crate::seat::wire::LobbyStep;
use crate::timeline::ErrorSource;
use crate::view::kit::{kit_button_box, kit_dialog, kit_scrim};

/// The page the demo and the live phone open on: Act, where the player answers the table.
const FIRST_PAGE: &str = "act";
/// The class of the demo's page, which `on_action` looks for to know it redraws the demo.
const DEMO_ROOT_CLASS: &str = "ph-demo-root";

thread_local! {
    static NAV: RefCell<PhoneNav> = RefCell::new(PhoneNav::new(FIRST_PAGE));
}

/// Whose bar it is: the live phone's or the clickable demo's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bar {
    Live,
    Demo,
}

/// The pages and controls the "more" sheet reaches beyond the panels. The live phone's include
/// its live pages, client mute toggle, and in-game controls (session pool top-up, pause/save for
/// host, leave the table). The demo's are its sample pages: the creator, the look studio and a
/// fight.
fn more_links(bar: Bar) -> Vec<MoreLink> {
    match bar {
        Bar::Live => {
            let mut links =
                crate::pages::screens::live_more_links(crate::pages::screens::LiveMoreInputs {
                    has_paintings: crate::app::pages::has_paintings(),
                    sound_on: crate::app::sound::is_sound_on(),
                    is_host: crate::app::seat::is_host(),
                    in_game: crate::app::seat::in_game(),
                    battle_active: crate::app::seat::battle_active(),
                    session_pool_micro_usd: crate::app::seat::session_pool_micro_usd(),
                });
            links.extend(crate::app::seat::host_seat_more_links());
            links
        }
        Bar::Demo => [
            ("Make a hero", "create", PhoneGlyph::Hero),
            ("Look studio", "studio", PhoneGlyph::Look),
            ("Battle mode", "battle", PhoneGlyph::Roll),
        ]
        .into_iter()
        .map(|(label, page, icon)| MoreLink {
            label: label.to_owned(),
            action: page_action(page),
            section: MoreSection::Pages,
            glyph: Some(icon),
            state: None,
            danger: false,
        })
        .collect(),
    }
}

fn current() -> PhoneNav {
    NAV.with(|nav| nav.borrow().clone())
}

/// Currently selected Shared Session Compute Authorization amount (in cents).
pub fn selected_compute_cents() -> u64 {
    NAV.with(|nav| nav.borrow().compute_cents)
}

/// The sample page named `key`: the gallery's, in a development build.
#[cfg(debug_assertions)]
fn sample_screen(key: &str) -> Option<PhoneScreen> {
    crate::phone_kit::gallery::PhoneGallery::read()
        .ok()?
        .boards
        .into_iter()
        .flat_map(|board| board.screens)
        .find(|sample| sample.key.as_deref() == Some(key))
}

/// A release build has no sample pages.
#[cfg(not(debug_assertions))]
fn sample_screen(_key: &str) -> Option<PhoneScreen> {
    None
}

/// The panel of the bar a page belongs to.
fn tab_of(page: &str) -> Option<TabKey> {
    TabKey::ALL
        .into_iter()
        .find(|tab| tab.page_key() == page)
        .or_else(|| crate::pages::screens::tab_of(page))
        .or_else(|| sample_screen(page).and_then(|sample| sample.tab))
}

fn more_groups(bar: Bar) -> Vec<MoreControlGroup> {
    match bar {
        Bar::Live => crate::pages::screens::live_more_host_controls(
            crate::app::seat::is_host(),
            crate::app::seat::visual_mode(),
        ),
        Bar::Demo => Vec::new(),
    }
}

fn tabs_for(nav: &PhoneNav, bar: Bar) -> TabBar {
    TabBar {
        active: tab_of(&nav.page),
        tabs: TabKey::ALL.to_vec(),
        // The live phone marks the tabs where the table waits on the player.
        badges: match bar {
            Bar::Live => crate::app::pages::table_waits().badges(),
            Bar::Demo => Vec::new(),
        },
        more_open: nav.more_open,
        working: Vec::new(),
        links: more_links(bar),
        more_groups: more_groups(bar),
    }
}

/// The live phone's bar, lit where the phone is.
pub fn live_tabs() -> TabBar {
    tabs_for(&current(), Bar::Live)
}

/// The scrim under the open "more" sheet or confirm sheet: a tap on it closes the sheet.
fn scrim(document: &Document) -> Result<Element, JsValue> {
    kit_scrim(document, "ph-more-scrim", CLOSE_MORE_ACTION)
}

/// The scrim under an open confirm sheet (sits above the bottom tab bar so tabs never peek).
fn confirm_scrim(document: &Document) -> Result<Element, JsValue> {
    kit_scrim(document, "ph-confirm-scrim", CANCEL_CONFIRM_ACTION)
}

/// An explicit confirmation bottom sheet for high-stakes actions (Leave the table or Shared
/// Session Compute Authorization), shared by the More sheet and the Lobby.
pub fn confirm_sheet(
    document: &Document,
    kind: MoreConfirm,
    balance_micro_usd: u64,
    cap_micro_usd: u64,
    cancel_action: &str,
) -> Result<Element, JsValue> {
    let sheet = kit_dialog(document, "section", "ph-confirm-sheet", None, true)?;
    match kind {
        MoreConfirm::ComputeAuth => {
            let selected_cents = selected_compute_cents();
            let model = crate::pages::screens::compute_confirm_model(
                selected_cents,
                balance_micro_usd,
                cap_micro_usd,
            );
            append(
                &sheet,
                &text_element(
                    document,
                    "h2",
                    "ph-confirm-title",
                    "Shared Session Compute Authorization",
                )?,
            )?;
            append(
                &sheet,
                &text_element(
                    document,
                    "p",
                    "ph-confirm-copy",
                    &format!(
                        "Authorize {} of prepaid closed-loop compute credits for this table's \
                         shared AI narration and imagery. Credits are non-transferable and never \
                         expire.",
                        model.amount_text
                    ),
                )?,
            )?;
            let facts = element(document, "dl", "ph-confirm-facts")?;
            for (label, value) in [
                ("Authorization", model.amount_text.as_str()),
                ("Current session balance", model.balance_text.as_str()),
                ("Per-session cap", model.cap_text.as_str()),
            ] {
                let row = element(document, "div", "ph-confirm-fact")?;
                append(&row, &text_element(document, "dt", "ph-confirm-dt", label)?)?;
                append(&row, &text_element(document, "dd", "ph-confirm-dd", value)?)?;
                append(&facts, &row)?;
            }
            append(&sheet, &facts)?;
            // Selectable amount preset chips ($5, $10, $25, $50, $100) that update the single
            // primary confirmation button below without spending immediately (`BL-20`).
            let presets = element(document, "div", "ph-confirm-presets")?;
            presets.set_attribute("role", "group")?;
            presets.set_attribute("aria-label", "Authorization amount")?;
            for cents in SESSION_COMPUTE_PRESET_CENTS {
                let preset = crate::pages::screens::compute_confirm_model(
                    cents,
                    balance_micro_usd,
                    cap_micro_usd,
                );
                let is_selected = cents == model.amount_cents;
                let wrap = shell::button(
                    document,
                    &ButtonSpec {
                        label: format!("${}", cents / 100),
                        kind: ButtonKind::Secondary,
                        enabled: preset.can_authorize,
                        reason: None,
                        action: preset.can_authorize.then(|| select_compute_action(cents)),
                    },
                )?;
                if let Some(btn) = wrap.query_selector("button")? {
                    btn.set_attribute("aria-pressed", if is_selected { "true" } else { "false" })?;
                    if is_selected {
                        let existing = btn.class_name();
                        let updated = if existing.is_empty() {
                            "is-selected".to_owned()
                        } else {
                            format!("{existing} is-selected")
                        };
                        btn.set_class_name(&updated);
                    }
                }
                append(&presets, &wrap)?;
            }
            append(&sheet, &presets)?;
            if let Some(reason) = &model.disabled_reason {
                append(
                    &sheet,
                    &text_element(document, "p", "ph-confirm-warn", reason)?,
                )?;
            }
            let actions = element(document, "div", "ph-confirm-actions")?;
            append(
                &actions,
                &shell::button(
                    document,
                    &ButtonSpec {
                        label: "Cancel".to_owned(),
                        kind: ButtonKind::Secondary,
                        enabled: true,
                        reason: None,
                        action: Some(cancel_action.to_owned()),
                    },
                )?,
            )?;
            append(
                &actions,
                &shell::button(
                    document,
                    &ButtonSpec {
                        label: model.authorize_label,
                        kind: ButtonKind::Primary,
                        enabled: model.can_authorize,
                        reason: None,
                        action: model
                            .can_authorize
                            .then(|| SeatTap::ContributePool(model.amount_cents).action()),
                    },
                )?,
            )?;
            append(&sheet, &actions)?;
        }
        MoreConfirm::Leave => {
            append(
                &sheet,
                &text_element(document, "h2", "ph-confirm-title", "Leave the table?")?,
            )?;
            append(
                &sheet,
                &text_element(
                    document,
                    "p",
                    "ph-confirm-copy",
                    "Your hero and progress stay saved with the host. You can rejoin any time \
                     with the room code.",
                )?,
            )?;
            let actions = element(document, "div", "ph-confirm-actions")?;
            append(
                &actions,
                &shell::button(
                    document,
                    &ButtonSpec {
                        label: "Stay".to_owned(),
                        kind: ButtonKind::Secondary,
                        enabled: true,
                        reason: None,
                        action: Some(cancel_action.to_owned()),
                    },
                )?,
            )?;
            append(
                &actions,
                &shell::button(
                    document,
                    &ButtonSpec {
                        label: "Leave the table".to_owned(),
                        kind: ButtonKind::Danger,
                        enabled: true,
                        reason: None,
                        action: Some(SeatTap::Act(LobbyStep::Leave).action()),
                    },
                )?,
            )?;
            append(&sheet, &actions)?;
        }
    }
    Ok(sheet)
}

fn schedule(auto: AutoNext, from: String) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let wait = i32::try_from(auto.after_ms).unwrap_or(i32::MAX);
    let next = Closure::once_into_js(move || {
        if current().page == from {
            on_action(&page_action(&auto.page));
        }
    });
    if let Err(error) =
        window.set_timeout_with_callback_and_timeout_and_arguments_0(next.unchecked_ref(), wait)
    {
        note_failure(&error);
    }
}

fn demo_screen(document: &Document, nav: &PhoneNav) -> Result<Element, JsValue> {
    let sample = sample_screen(&nav.page)
        .or_else(|| sample_screen(FIRST_PAGE))
        .ok_or_else(|| JsValue::from_str("the demo has no sample pages"))?;
    let mut panels: PhonePanels = sample.panels;
    panels.tabs = Some(tabs_for(nav, Bar::Demo));
    let drawn = screen(document, &panels)?;
    if nav.more_open {
        append(&drawn, &scrim(document)?)?;
    }
    if let Some(auto) = sample.auto {
        schedule(auto, nav.page.clone());
    }
    Ok(drawn)
}

/// The demo's page, a single phone screen filling the window, or `None` when the address does
/// not ask for it (`?phone_kit=demo`).
#[cfg(debug_assertions)]
pub fn demo_page(document: &Document) -> Result<Option<Element>, JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("the page has no window"))?;
    let query = window.location().search()?;
    if crate::path::query_value(&query, crate::phone_kit::gallery::GALLERY_QUERY_KEY)
        != Some("demo")
    {
        return Ok(None);
    }
    ensure_style(document)?;
    let root = element(document, "div", DEMO_ROOT_CLASS)?;
    append(&root, &demo_screen(document, &current())?)?;
    Ok(Some(root))
}

/// A release build has no demo.
#[cfg(not(debug_assertions))]
pub fn demo_page(_document: &Document) -> Result<Option<Element>, JsValue> {
    Ok(None)
}

/// Dresses a live phone's screen for the page the phone is on: which of Story, Act or a sample
/// page shows, the bar and the "more" sheet's scrim.
pub fn paint_live(document: &Document, screen: &Element) -> Result<(), JsValue> {
    let nav = current();
    let page = match nav.page.as_str() {
        "story" => "story",
        "act" => "act",
        _ => "other",
    };
    let was = screen.get_attribute("data-page");
    screen.set_attribute("data-page", page)?;
    // Story opens at its newest line, and follows new ones while the reader stays at the bottom.
    if page == "story" {
        crate::view::phone::follow_story(was.as_deref() != Some("story"))?;
    }
    if let Some(old) = screen.query_selector(".ph-tabs-wrap")? {
        let fresh = shell::tab_bar(document, &tabs_for(&nav, Bar::Live))?;
        old.replace_with_with_node_1(&fresh)?;
    }
    if let Some(old) = screen.query_selector(".ph-more-scrim")? {
        old.remove();
    }
    // A question or a roll the table waits on, named on the pages where it is not answered: a tap
    // goes there. The phone never leaves the page on its own.
    if let Some(old) = screen.query_selector(".ph-wait-banner")? {
        old.remove();
    }
    if let Some(banner) = crate::app::pages::table_waits().banner(&nav.page)
        && let Some(dock) = screen.query_selector(".ph-dock")?
    {
        let line = kit_button_box(document, "ph-wait-banner", Some(&banner.action))?;
        line.set_attribute("title", &banner.text)?;
        if let Some((who, media, crop)) = crate::app::pages::resolve_live_portrait(&banner.text) {
            append(
                &line,
                &crate::phone_kit::draw::talk::mini_avatar(
                    document,
                    Some(&media),
                    crop,
                    &who,
                    false,
                )?,
            )?;
        }
        append(
            &line,
            &text_element(document, "span", "ph-wait-banner-text", &banner.text)?,
        )?;
        append(
            &line,
            &glyph(document, PhoneGlyph::ChevronRight, "ph-wait-banner-chevron")?,
        )?;
        dock.insert_before(&line, dock.first_child().as_ref())?;
    }
    if let Some(old) = screen.query_selector(".ph-confirm-scrim")? {
        old.remove();
    }
    if let Some(old) = screen.query_selector(".ph-confirm-sheet")? {
        old.remove();
    }
    if let Some(old) = screen.query_selector(".ph-roll-dock-cta")? {
        old.remove();
    }
    if let Some(old) = screen.query_selector(".ph-pool-banner")? {
        old.remove();
    }
    // Surface an unmistakable one-tap `Add credit` alert whenever the shared session compute pool
    // runs dry (all players) or drops below $0.50 (Host) (`BL-02`).
    if let Some((balance, true)) = crate::app::seat::session_pool_status()
        && let Some(dock) = screen.query_selector(".ph-dock")?
    {
        let warning_text = if balance == 0 {
            Some("Voice & artwork paused — session credit empty".to_owned())
        } else if balance < 500_000 && crate::app::seat::is_host() {
            let cents = balance / 10_000;
            Some(format!("Low session credit ($0.{cents:02} left)"))
        } else {
            None
        };
        if let Some(text) = warning_text {
            let bar = element(document, "div", "ph-pool-banner")?;
            bar.set_attribute("role", "status")?;
            append(
                &bar,
                &text_element(document, "span", "ph-pool-banner-text", &text)?,
            )?;
            append(
                &bar,
                &shell::button(
                    document,
                    &ButtonSpec {
                        label: "Add credit".to_owned(),
                        kind: ButtonKind::Primary,
                        enabled: true,
                        reason: None,
                        action: Some(CONFIRM_COMPUTE_ACTION.to_owned()),
                    },
                )?,
            )?;
            dock.insert_before(&bar, dock.first_child().as_ref())?;
        }
    }
    // On Roll, pin a thumb-zone one-tap CTA for any active called check right above the tab bar.
    if nav.page == crate::pages::sheet::ROLL_PAGE
        && let Some(label) = crate::app::seat::with_seat_view(|view| {
            let called = view.pending_roll.as_deref()?;
            let mut label = format!("Roll {}", called.title.trim_end_matches(" check"));
            if let Some(target) = &called.target {
                label.push_str(&format!(" · {} {}", target.label, target.value));
            }
            Some(label)
        })
        .flatten()
        && let Some(dock) = screen.query_selector(".ph-dock")?
    {
        let bar = element(document, "div", "ph-roll-dock-cta")?;
        append(
            &bar,
            &shell::button(
                document,
                &ButtonSpec {
                    label,
                    kind: ButtonKind::Primary,
                    enabled: true,
                    reason: None,
                    action: Some(SeatTap::Roll.action()),
                },
            )?,
        )?;
        dock.insert_before(&bar, dock.first_child().as_ref())?;
    }
    if nav.more_open {
        append(screen, &scrim(document)?)?;
    }
    if let Some(confirm) = nav.confirm {
        let balance = crate::app::seat::session_pool_micro_usd().unwrap_or(0);
        append(screen, &confirm_scrim(document)?)?;
        append(
            screen,
            &confirm_sheet(
                document,
                confirm,
                balance,
                crate::pages::screens::SESSION_COMPUTE_CAP_MICRO_USD,
                CANCEL_CONFIRM_ACTION,
            )?,
        )?;
    }
    if let Some(old_modal) = screen.query_selector(".ph-clue-gallery-modal")? {
        old_modal.remove();
    }
    if let Some(sample) = screen.query_selector(".ph-sample")? {
        let preserved_combine_title = document
            .get_element_by_id(crate::pages::screens::CLUE_COMBINE_TITLE_ID)
            .and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok())
            .map(|input| input.value());
        clear(&sample);
        if page == "other" {
            if nav.page == crate::pages::screens::CLUES_PAGE {
                let mut view = crate::app::seat::clues_tab_view();
                if let (Some(typed), Some(bar)) =
                    (preserved_combine_title, view.combine_bar.as_mut())
                    && !typed.is_empty()
                {
                    bar.title_draft = typed;
                }
                let drawn = crate::phone_kit::draw::page::draw_clues_tab(document, &view)?;
                append(&sample, &drawn)?;
                if let Some(modal) = &view.modal {
                    let overlay =
                        crate::phone_kit::draw::page::draw_clue_gallery_modal(document, modal)?;
                    append(screen, &overlay)?;
                }
                sample.remove_attribute("hidden")?;
            } else {
                // The live phone shows its own pages only, never the demo's sample hero.
                let panels = match crate::app::pages::live_panels(&nav.page) {
                    Some(panels) => panels,
                    None => PhonePanels {
                        empty: Some(EmptyState {
                            title: "Not open yet".to_owned(),
                            text: "This page is not built into the live phone yet.".to_owned(),
                            glyph: None,
                        }),
                        ..PhonePanels::default()
                    },
                };
                let drawn = body(document, &panels)?;
                while let Some(child) = drawn.first_element_child() {
                    append(&sample, &child)?;
                }
                // On Roll, the called check and any last-roll card lead the page; the optional
                // "Roll Initiative" combat launcher sits after them so it never pushes a called
                // check below the fold (`ALPHA-129`).
                if nav.page == crate::pages::sheet::ROLL_PAGE {
                    if let Some(roll) = crate::app::pages::last_roll() {
                        let card = crate::view::roll::phone_card(document, &roll)?;
                        sample.insert_before(&card, sample.first_child().as_ref())?;
                    }
                    if let Some(initiative) = crate::app::seat::roll_initiative_card() {
                        let banner =
                            crate::phone_kit::draw::roll::initiative_card(document, &initiative)?;
                        append(&sample, &banner)?;
                    }
                }
                sample.remove_attribute("hidden")?;
            }
        } else {
            sample.set_attribute("hidden", "")?;
        }
    }
    crate::app::pages::paint_clue_viewer(
        document,
        screen,
        nav.page == crate::pages::screens::CLUES_PAGE,
    )
}

/// Takes a tap's action when it is navigation, and redraws the page for it. Returns whether it
/// was.
pub fn on_action(action: &str) -> bool {
    let Some(nav_action) = NavAction::parse(action) else {
        return false;
    };
    NAV.with(|nav| nav.borrow_mut().apply(nav_action));
    if let Err(error) = redraw() {
        note_failure(&error);
    }
    true
}

/// Closes the "more" sheet when open and redraws the bar so non-navigation actions inside the
/// sheet (such as mute, session pool top-up, pause/save, or leave) dismiss it cleanly.
pub fn close_more() {
    let was_open = NAV.with(|nav| {
        let mut nav = nav.borrow_mut();
        let open = nav.more_open;
        nav.apply(NavAction::CloseMore);
        open
    });
    if was_open && let Err(error) = redraw() {
        note_failure(&error);
    }
}

/// Draws the open page again, as it is now: the live pages changed.
pub fn refresh() {
    if let Err(error) = redraw() {
        note_failure(&error);
    }
}

fn redraw() -> Result<(), JsValue> {
    let document = crate::dom::document()?;
    let nav = current();
    if let Some(root) = document.query_selector(&format!(".{DEMO_ROOT_CLASS}"))? {
        clear(&root);
        return append(&root, &demo_screen(&document, &nav)?);
    }
    if let Some(live) = document.query_selector(".ph-live")? {
        return paint_live(&document, &live);
    }
    Ok(())
}

/// Says a page change failed: on the console and in the page's report.
fn note_failure(error: &JsValue) {
    let message = format!("the phone's page could not be drawn: {}", js_message(error));
    web_sys::console::error_1(&JsValue::from_str(&message));
    crate::page_log::note_error(ErrorSource::Draw, &message);
}
