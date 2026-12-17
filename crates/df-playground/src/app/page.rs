//! The page as drawn: the toolbar, the scenario strip and the devices, kept as pieces so a change
//! redraws only what it touches. A real phone (`PageRole::Phone`) has no toolbar or strip: only its
//! own screen, filling the window, and a line that says when its link to the host is down.
//!
//! `draw_plan` says what to redraw from the state last drawn and the state now. The leaving copy
//! of a scene change lives beside the devices, not in them, so a redraw never takes it away and a
//! transition in progress is never cut short. A copy that leaves is frozen where its original
//! stood: a clone of an element with a running animation would start that animation again.
//!
//! Every draw that rebuilds the devices or some of their pieces is a timeline record, and after
//! every draw and every stage move the page says what the shared screen shows now (`page_log`), so
//! the host can time each line, plate, figure and scene.

use std::collections::HashMap;

use wasm_bindgen::{JsCast, JsValue};
#[cfg(feature = "studio")]
use web_sys::HtmlElement;
use web_sys::{Document, Element};

use super::state::{App, ROOT_ID, log_error, stage_elements_of, with_app, with_app_mut};
#[cfg(feature = "studio")]
use super::toolbar::toolbar;
use crate::audio;
#[cfg(feature = "studio")]
use crate::choices::build;
use crate::controls::{Transition, TransitionStyle};
use crate::decisions::is_animating;
#[cfg(feature = "studio")]
use crate::dom::text_element;
use crate::dom::{append, clear, document, element, js_message};
use crate::draw_plan::{DrawPlan, Part, is_leaving, leaving_class};
use crate::fixture::Fixture;
use crate::media::AudioState;
use crate::motion_style::{frozen_card_style, frozen_world_style};
use crate::page_log::{now_ms, with_log};
use crate::role::PageRole;
use crate::timeline::{ErrorSource, Showing};
use crate::view;

/// The pieces of the page once it is drawn.
pub struct Page {
    /// The playground's toolbar and scenario strip, or a phone's link line.
    chrome: Chrome,
    /// The role container (`.studio`, `.tv-role`, or `.phone-role`) mounted inside `#root`.
    shell: Element,
    wrap: Element,
    devices: Element,
    tv: Option<view::tv::TvHandles>,
    slots: HashMap<Part, Element>,
}

/// What the page draws around the devices.
enum Chrome {
    /// The playground: the toolbar, the scenario strip and the live phones. The strip is kept and
    /// only its words are redrawn, so it stays open or closed; the live phones are only shown or
    /// hidden, so they never reload (`view::live_phone`). Only the studio client has it.
    #[cfg(feature = "studio")]
    Studio {
        toolbar: Element,
        notes: Notes,
        live_phones: view::live_phone::LivePhones,
    },
    /// A real phone or shared TV: only the line that says its link is down, shown or hidden.
    Phone { link: Element },
    /// A shared TV display at `/tv`: full-viewport shared screen with the link-lost line.
    Tv { link: Element },
}

#[cfg(feature = "studio")]
/// The scenario strip: the `details`, its `summary` and its body, each kept across redraws.
struct Notes {
    details: Element,
    summary: Element,
    body: Element,
}

#[cfg(feature = "studio")]
impl Notes {
    fn new(document: &Document) -> Result<Self, JsValue> {
        let details = element(document, "details", "studio-notes")?;
        let summary = element(document, "summary", "studio-notes-summary")?;
        let body = element(document, "div", "studio-notes-body")?;
        append(&details, &summary)?;
        append(&details, &body)?;
        Ok(Self {
            details,
            summary,
            body,
        })
    }
}

/// The devices as built: the element, and what the page keeps of them.
struct Devices {
    element: Element,
    tv: Option<view::tv::TvHandles>,
    slots: HashMap<Part, Element>,
}

fn replace(old: &Element, new: &Element) -> Result<(), JsValue> {
    old.replace_with_with_node_1(new)
}

fn fill(slot: &Element, content: Option<Element>) -> Result<(), JsValue> {
    clear(slot);
    match content {
        Some(content) => append(slot, &content),
        None => Ok(()),
    }
}

fn shown_fixture(app: &App) -> Option<&Fixture> {
    match app.shown.as_deref() {
        Some(Ok(fixture)) => Some(fixture),
        _ => None,
    }
}

fn build_part(
    document: &Document,
    part: Part,
    fixture: &Fixture,
    app: &App,
) -> Result<Option<Element>, JsValue> {
    if view::tv::PARTS.contains(&part) {
        view::tv::build_part(
            document,
            part,
            &fixture.tv,
            &app.controls,
            app.room_code.as_deref(),
        )
    } else if part == Part::PhoneComposer {
        let (view, draft) = super::voice::composer_inputs(app);
        view::composer::build(document, &view, &draft).map(Some)
    } else {
        // Only Act says which seat answered the party's ask.
        let answered_by = (part == Part::PhoneChoices)
            .then(|| super::seat::with_seat_view(|view| view.answered_by.clone()).flatten())
            .flatten();
        let live = view::phone::LivePhone {
            act: app.seat_play.as_ref().map(|play| &play.act),
            header: app.seat_header.as_ref(),
            seen: app
                .seat_play
                .as_ref()
                .map_or(&[], |play| play.seen.as_slice()),
            tv: app.seat_play.as_ref().map(|_| &fixture.tv),
            answered_by: answered_by.as_ref(),
        };
        view::phone::build_part(
            document,
            part,
            &fixture.phone,
            &app.controls,
            app.role,
            live,
        )
    }
}

/// Builds both devices from the fixture shown, every piece drawn.
fn build_devices(document: &Document, app: &App) -> Result<Devices, JsValue> {
    let stage = element(document, "main", "devices")?;
    let mut slots = HashMap::new();
    let mut tv = None;
    let Some(fixture) = shown_fixture(app) else {
        return Ok(Devices {
            element: stage,
            tv,
            slots,
        });
    };
    if app.controls.device.shows_tv() {
        let shell = view::tv::shell(document)?;
        for (part, holder) in &shell.slots {
            fill(holder, build_part(document, *part, fixture, app)?)?;
        }
        let mut handles = shell.handles;
        handles.sync(
            document,
            app.stage_elements(),
            fixture.tv.camera.as_ref(),
            fixture.tv.backdrop_layout(),
            app.controls.zoom_limit,
        )?;
        slots.extend(shell.slots);
        append(&stage, &shell.section)?;
        tv = Some(handles);
    }
    // Beside the shared screen the playground shows the live phone, drawn apart from the devices.
    #[cfg(feature = "studio")]
    let live_phone =
        app.role == PageRole::Playground && view::live_phone::shows(app.controls.device);
    #[cfg(not(feature = "studio"))]
    let live_phone = false;
    if app.controls.device.shows_phone() && !live_phone {
        let shell = view::phone::shell(document, app.role)?;
        view::phone::paint_scene(&shell.section, app.role, view::phone::scene_of(&fixture.tv))?;
        for (part, holder) in &shell.slots {
            fill(holder, build_part(document, *part, fixture, app)?)?;
        }
        slots.extend(shell.slots);
        append(&stage, &shell.section)?;
    }
    Ok(Devices {
        element: stage,
        tv,
        slots,
    })
}

#[cfg(feature = "studio")]
fn pill(document: &Document, kind: &str, text: &str) -> Result<Element, JsValue> {
    let pill = text_element(document, "span", &format!("studio-pill {kind}"), text)?;
    pill.set_attribute("title", text)?;
    Ok(pill)
}

#[cfg(feature = "studio")]
/// The words of the scenario strip, written into the strip `details`, `summary` and body that the
/// page keeps, so whether it is open and a focus on its summary survive every redraw. Closed, the
/// strip still shows the scenario's title, its file, and a pill for live changes, for contract
/// warnings and for a problem; open, it shows the description, the warnings and the problem in
/// full.
fn fill_notes(document: &Document, notes: &Notes, app: &App) -> Result<(), JsValue> {
    let Notes { summary, body, .. } = notes;
    clear(summary);
    clear(body);
    let mut warnings = Vec::new();
    let title = match app.shown.as_deref() {
        Some(Ok(fixture)) => {
            if app.controls.device.shows_phone() {
                warnings = build(&fixture.phone, app.controls.show_unavailable)
                    .warnings
                    .iter()
                    .map(ToString::to_string)
                    .collect();
            }
            fixture.name.as_str()
        }
        Some(Err(_)) => "This scenario cannot be read",
        None => "No scenario is loaded",
    };
    append(
        summary,
        &text_element(document, "h2", "studio-notes-title", title)?,
    )?;
    if let Some(file) = &app.loaded_name {
        append(
            summary,
            &text_element(document, "span", "studio-file", file)?,
        )?;
    }
    if !app.scene.is_empty() {
        append(summary, &pill(document, "is-live", "Live changes")?)?;
    }
    if !warnings.is_empty() {
        let count = match warnings.len() {
            1 => "1 contract warning".to_owned(),
            many => format!("{many} contract warnings"),
        };
        append(summary, &pill(document, "is-warn", &count)?)?;
    }
    if let Some(Err(_)) = app.shown.as_deref() {
        append(summary, &pill(document, "is-error", "Cannot be read")?)?;
    }
    if let Some(problem) = &app.connection_problem {
        append(summary, &pill(document, "is-error", &problem.to_string())?)?;
        append(
            body,
            &text_element(document, "pre", "note-error", &problem.to_string())?,
        )?;
    }
    match app.shown.as_deref() {
        Some(Ok(fixture)) => {
            if let Some(first_line) = fixture.description.lines().next() {
                append(
                    summary,
                    &text_element(document, "span", "studio-summary-text", first_line)?,
                )?;
            }
            if !app.scene.is_empty() {
                append(
                    body,
                    &text_element(
                        document,
                        "p",
                        "studio-live",
                        "Live changes are drawn over this scenario; scene reset removes them.",
                    )?,
                )?;
            }
            if !fixture.description.is_empty() {
                append(
                    body,
                    &text_element(document, "p", "", &fixture.description)?,
                )?;
            }
        }
        Some(Err(message)) => append(body, &text_element(document, "pre", "note-error", message)?)?,
        None => {}
    }
    if !warnings.is_empty() {
        append(
            body,
            &text_element(
                document,
                "h3",
                "",
                "Where this scenario breaks the contract",
            )?,
        )?;
        let list = element(document, "ul", "studio-warnings")?;
        for warning in &warnings {
            append(&list, &text_element(document, "li", "", warning)?)?;
        }
        append(body, &list)?;
    }
    Ok(())
}

/// Freezes the animation of the element `selector` finds in `copy`, at the place the same element
/// of `original` has now. Only an element that is animating (its style says so) is touched.
fn freeze(
    original: &Element,
    copy: &Element,
    selector: &str,
    property: &str,
    style_for: fn(&str) -> String,
) -> Result<(), JsValue> {
    let (Some(from), Some(to)) = (
        original.query_selector(selector)?,
        copy.query_selector(selector)?,
    ) else {
        return Ok(());
    };
    if !from
        .get_attribute("style")
        .is_some_and(|style| is_animating(&style))
    {
        return Ok(());
    }
    let computed = web_sys::window()
        .ok_or_else(|| JsValue::from_str("the page has no window"))?
        .get_computed_style(&from)?
        .ok_or_else(|| JsValue::from_str("the browser gave no computed style"))?
        .get_property_value(property)?;
    to.set_attribute("style", &style_for(&computed))
}

/// A copy of the devices on screen, dressed to leave: it lies over the new scene and a CSS
/// animation takes it away, so the new scene is revealed underneath. Its pictures stop counting as
/// shown, and the animations of the original
/// (a slide, a camera move) are frozen where they stand instead of starting again.
fn leaving_copy(old: &Element, transition: Transition) -> Result<Element, JsValue> {
    let copy = old
        .clone_node_with_deep(true)?
        .dyn_into::<Element>()
        .map_err(|_| JsValue::from_str("the copy of the devices is not an element"))?;
    copy.set_attribute("class", leaving_class(transition.style))?;
    copy.set_attribute(
        "style",
        &format!("--transition-ms: {}ms;", transition.duration_ms),
    )?;
    copy.set_attribute("aria-hidden", "true")?;
    let pictures = copy.query_selector_all("img[data-media]")?;
    for index in 0..pictures.length() {
        if let Some(picture) = pictures
            .item(index)
            .and_then(|node| node.dyn_into::<Element>().ok())
        {
            picture.remove_attribute("data-media")?;
        }
    }
    freeze(old, &copy, ".tv-world", "transform", frozen_world_style)?;
    freeze(old, &copy, ".tv-world-top", "transform", frozen_world_style)?;
    freeze(old, &copy, ".tv-card", "left", frozen_card_style)?;
    Ok(copy)
}

/// A stage of the roll card has begun: the card that begins to leave lets the panels it covered
/// return, and the inventory panel is drawn again for it.
pub fn on_animation_start(target: &Element) {
    match view::roll::on_animation_start(target) {
        Ok(true) => render(),
        Ok(false) => {}
        Err(error) => {
            log_error(ErrorSource::Draw, &js_message(&error));
        }
    }
}

/// Takes the leaving copy away when its animation has ended.
pub fn on_animation_end(target: &Element) {
    match view::roll::on_animation_end(target) {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            log_error(ErrorSource::Draw, &js_message(&error));
        }
    }
    match view::clues::on_animation_end(target) {
        Ok(true) => {
            // The board folded: the bubbles are placed again, now clear of the strip.
            place_bubbles();
            return;
        }
        Ok(false) => {}
        Err(error) => {
            log_error(ErrorSource::Draw, &js_message(&error));
        }
    }
    match view::plate_fade::on_animation_end(target) {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            log_error(ErrorSource::Draw, &js_message(&error));
        }
    }
    if target
        .get_attribute("class")
        .is_some_and(|class| is_leaving(&class))
    {
        target.remove();
    }
}

#[cfg(feature = "studio")]
/// Replaces the toolbar, and gives the focus back to the same control when it had it.
fn rebuild_toolbar(document: &Document, current: &mut Element, app: &App) -> Result<(), JsValue> {
    let focused = document
        .active_element()
        .filter(|active| current.contains(Some(active)))
        .and_then(|active| active.get_attribute("data-action"));
    let bar = toolbar(document, app)?;
    replace(current, &bar)?;
    *current = bar;
    if let Some(action) = focused
        && let Some(control) = current.query_selector(&format!("[data-action=\"{action}\"]"))?
        && let Ok(control) = control.dyn_into::<HtmlElement>()
    {
        control.focus()?;
    }
    Ok(())
}

/// Rebuilds the devices, leaving the old ones with `leaving`. Returns the transition drawn.
fn rebuild_devices(
    document: &Document,
    page: &mut Page,
    app: &App,
    leaving: Option<Transition>,
) -> Result<Option<Transition>, JsValue> {
    view::plate_fade::reset();
    let copy = leaving
        .map(|transition| leaving_copy(&page.devices, transition))
        .transpose()?;
    let built = build_devices(document, app)?;
    replace(&page.devices, &built.element)?;
    page.devices = built.element;
    page.tv = built.tv;
    page.slots = built.slots;
    if let Some(copy) = copy {
        append(&page.wrap, &copy)?;
    }
    #[cfg(feature = "studio")]
    if let Chrome::Studio { live_phones, .. } = &page.chrome {
        live_phones.show(app.controls.device)?;
        if shown_fixture(app).is_some_and(|fixture| fixture.tv.active_battle.is_some()) {
            live_phones.wake_for_battle();
        }
        let hide_stage =
            !app.controls.device.shows_tv() && view::live_phone::shows(app.controls.device);
        if hide_stage {
            page.wrap.set_attribute("hidden", "")?;
        } else {
            page.wrap.remove_attribute("hidden")?;
        }
    }
    Ok(leaving)
}

/// Redraws the TV top-bar and panel slots in place when the table's room code arrives or changes.
pub fn redraw_tv_room_code() {
    let Ok(document) = document() else {
        return;
    };
    with_app(|app| {
        let Some(page) = app.page.as_ref() else {
            return;
        };
        let parts = [Part::TvPills, Part::TvPanels];
        if let Err(error) = redraw_parts(&document, page, app, parts.into_iter()) {
            log_error(ErrorSource::Draw, &js_message(&error));
        }
    });
}

/// Redraws the TV full-screen clue popover slot in place when a collapsed clue chip is tapped.
pub fn redraw_tv_shown_clue() {
    let Ok(document) = document() else {
        return;
    };
    with_app(|app| {
        let Some(page) = app.page.as_ref() else {
            return;
        };
        if let Err(error) = redraw_parts(&document, page, app, std::iter::once(Part::TvShownClue)) {
            log_error(ErrorSource::Draw, &js_message(&error));
        }
    });
}

fn redraw_parts(
    document: &Document,
    page: &Page,
    app: &App,
    parts: impl Iterator<Item = Part>,
) -> Result<(), JsValue> {
    let Some(fixture) = shown_fixture(app) else {
        return Ok(());
    };
    for part in parts {
        if let Some(slot) = page.slots.get(&part) {
            // Update the composer in place whenever its DOM already exists so live status flips
            // (e.g. another player's turn starting or finishing) never replace the text input,
            // drop the mobile keyboard, or disturb the player's draft and caret.
            if part == Part::PhoneComposer {
                let (view, draft) = super::voice::composer_inputs(app);
                if !view::composer::sync_in(slot, &view)? {
                    fill(slot, Some(view::composer::build(document, &view, &draft)?))?;
                }
                continue;
            }
            let built = build_part(document, part, fixture, app)?;
            match part {
                // A new plate fades in over the old one (`view::plate_fade`).
                Part::TvBackdrop => view::plate_fade::swap(slot, built, app.controls.transition)?,
                // A speaker's card or a close-up's title card that goes or is replaced fades out
                // (`view::overlays`).
                Part::TvPanels => fill(slot, view::overlays::carry_over(document, slot, built)?)?,
                // A note already on screen does not fade in again (`view::clues`).
                Part::TvClues => fill(slot, view::clues::carry_over(slot, built)?)?,
                // A strip that showed fades out in place when it is hidden (`view::seats`).
                Part::TvParty if view::seats::fade_out(slot, fixture.tv.party_hidden)? => {}
                // Bubbles that would vanish in a plate change fade out with the stage instead.
                Part::TvAnchors if view::plate_fade::hold_anchors(slot, &built)? => {}
                Part::TvBattle => {
                    fill(slot, built)?;
                    #[cfg(feature = "studio")]
                    if fixture.tv.active_battle.is_some()
                        && let Chrome::Studio { live_phones, .. } = &page.chrome
                    {
                        live_phones.wake_for_battle();
                    }
                }
                _ => fill(slot, built)?,
            }
        }
    }
    Ok(())
}

/// Builds the page from nothing: the studio around the devices, or a phone's own screen.
/// A real phone's page: its own screen filling the window, and the line that says its link is down.
fn phone_chrome(
    document: &Document,
    wrap: &Element,
    app: &App,
) -> Result<(Element, Chrome), JsValue> {
    crate::phone_kit::draw::ensure_style(document)?;
    let shell = element(document, "div", "phone-role")?;
    let link = view::phone::link_line(document)?;
    view::phone::show_link_line(&link, app.connection_problem.is_some())?;
    append(&shell, &link)?;
    append(&shell, wrap)?;
    Ok((shell, Chrome::Phone { link }))
}

/// A shared TV display's page: only the shared screen filling the window, and the floating
/// reconnect pill shown when the frame link drops (`failures >= 2`).
fn tv_chrome(document: &Document, wrap: &Element, app: &App) -> Result<(Element, Chrome), JsValue> {
    let shell = element(document, "div", "tv-role")?;
    let link = view::overlays::disconnect_pill(document)?;
    view::overlays::sync_disconnect_pill(&link, app.tv_disconnected)?;
    append(&shell, &link)?;
    append(&shell, wrap)?;
    Ok((shell, Chrome::Tv { link }))
}

/// Updates the TV's floating `"Reconnecting to table…"` status pill in place without redrawing the
/// stage.
pub fn sync_tv_disconnect_pill() {
    with_app(|app| {
        if let Some(Page {
            chrome: Chrome::Tv { link },
            ..
        }) = app.page.as_ref()
            && let Err(error) = view::overlays::sync_disconnect_pill(link, app.tv_disconnected)
        {
            log_error(ErrorSource::Draw, &js_message(&error));
        }
    });
}

/// Keeps `data-aspect` and `data-resolution` on the root `.studio` / `.tv-role` container in
/// sync with `app.controls` so strict 16:9 framing applies immediately on both Studio TV and
/// standalone `/tv`.
fn sync_aspect_attributes(shell: &Element, app: &App) -> Result<(), JsValue> {
    #[cfg(feature = "studio")]
    let applies = matches!(app.role, PageRole::Playground | PageRole::Tv);
    #[cfg(not(feature = "studio"))]
    let applies = app.role == PageRole::Tv;
    if !applies {
        return Ok(());
    }
    if app.controls.maintain_aspect_16_9 {
        shell.set_attribute("data-aspect", "16:9")?;
    } else {
        shell.remove_attribute("data-aspect")?;
    }
    shell.set_attribute("data-resolution", app.controls.stage_resolution.key())?;
    Ok(())
}

fn build_page(document: &Document, root: &Element, app: &App) -> Result<Page, JsValue> {
    let wrap = element(document, "div", "stage-wrap")?;
    let built = build_devices(document, app)?;
    append(&wrap, &built.element)?;
    let (shell, chrome) = match app.role {
        #[cfg(feature = "studio")]
        PageRole::Playground => {
            let shell = element(document, "div", "studio")?;
            let bar = toolbar(document, app)?;
            append(&shell, &bar)?;
            let body = element(document, "div", "studio-body")?;
            let notes = Notes::new(document)?;
            fill_notes(document, &notes, app)?;
            append(&body, &notes.details)?;
            let stage = element(document, "div", "studio-stage")?;
            if !app.controls.device.shows_tv() && view::live_phone::shows(app.controls.device) {
                wrap.set_attribute("hidden", "")?;
            }
            append(&stage, &wrap)?;
            let live_phones =
                view::live_phone::LivePhones::build(document, &stage, app.controls.device)?;
            live_phones.refit_on(&notes.details, "toggle")?;
            append(&body, &stage)?;
            append(&shell, &body)?;
            let chrome = Chrome::Studio {
                toolbar: bar,
                notes,
                live_phones,
            };
            (shell, chrome)
        }
        PageRole::Tv => tv_chrome(document, &wrap, app)?,
        // The release client has no studio: every non-TV page is a phone's.
        #[cfg(feature = "studio")]
        PageRole::Phone => phone_chrome(document, &wrap, app)?,
        #[cfg(not(feature = "studio"))]
        PageRole::Phone | PageRole::Playground => phone_chrome(document, &wrap, app)?,
    };
    sync_aspect_attributes(&shell, app)?;
    clear(root);
    append(root, &shell)?;
    Ok(Page {
        chrome,
        shell,
        wrap,
        devices: built.element,
        tv: built.tv,
        slots: built.slots,
    })
}

/// Which live phone parts a [`render_tracking`] pass already painted.
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::app) struct RenderedPhone {
    pub choices: bool,
    pub narration: bool,
}

/// What a draw changed on the devices, for its timeline record.
#[derive(Default)]
struct DrawnChange {
    devices: bool,
    parts: Vec<String>,
    transition: Option<TransitionStyle>,
    /// Only the figures and the camera were moved.
    stage_only: bool,
    phone: RenderedPhone,
}

/// Notes a draw on the page's timeline: a record for one that rebuilt the devices or pieces of
/// them, a count of moves for one that only moved the stage.
fn note_draw(app: &App, change: &DrawnChange) {
    let now = now_ms();
    if change.devices || !change.parts.is_empty() {
        let parts = change.parts.clone();
        with_log(|log| log.note_draw(app.frame, change.devices, parts, change.transition, now));
    } else if change.stage_only {
        with_log(|log| log.note_stage_move());
    }
}

/// Tells the page's log what the shared screen shows now, so it can open and close records.
fn observe_shown(app: &App, transition: Option<TransitionStyle>) {
    let showing = Showing {
        transition,
        ..Showing::of(
            app.loaded_name.as_deref(),
            shown_fixture(app),
            app.stage_elements(),
            app.controls.pace,
            app.controls.device.shows_tv(),
        )
    };
    let now = now_ms();
    with_log(|log| log.observe(showing, now));
}

fn draw(document: &Document, root: &Element, app: &mut App) -> Result<RenderedPhone, JsValue> {
    let unlocked = audio::state() == AudioState::Unlocked;
    let now = app.snapshot(unlocked);
    let Some(mut page) = app.page.take() else {
        app.page = Some(build_page(document, root, app)?);
        app.drawn = Some(now);
        crate::app::lua_ui::reapply(document);
        place_bubbles_of(app);
        let change = DrawnChange {
            devices: true,
            ..DrawnChange::default()
        };
        note_draw(app, &change);
        observe_shown(app, None);
        return Ok(RenderedPhone {
            choices: true,
            narration: true,
        });
    };
    let plan = DrawPlan::between(app.drawn.as_ref(), &now);
    let aspect_changed = app.drawn.as_ref().is_some_and(|old| {
        old.controls.maintain_aspect_16_9 != now.controls.maintain_aspect_16_9
            || old.controls.stage_resolution != now.controls.stage_resolution
    });
    let mut result = sync_aspect_attributes(&page.shell, app)
        .and_then(|()| apply_plan(document, &mut page, app, &plan));
    // A real phone's scene follows the shared screen's place as it changes, without a rebuild.
    if result.is_ok()
        && app.role == PageRole::Phone
        && let Some(scene) =
            shown_fixture(app).and_then(|fixture| view::phone::scene_of(&fixture.tv))
        && let Err(error) = view::phone::fade_scene(&page.devices, scene)
    {
        result = Err(error);
    }
    app.page = Some(page);
    app.drawn = Some(now);
    let change = result?;
    if change.devices || !change.parts.is_empty() || aspect_changed {
        crate::app::lua_ui::reapply(document);
        place_bubbles_of(app);
    }
    // A full-frame picture (a reveal, a close-up insert) or the roll card fades the inventory
    // panel out in place.
    let covered = shown_fixture(app).is_some_and(|fixture| {
        crate::inventory::is_covered(
            &app.controls.plate,
            fixture.tv.backdrop.as_ref().map(|image| image.plate),
            view::roll::is_up(&fixture.tv),
        )
    });
    if view::inventory::settle_cover(document, covered)?
        && let Some(page) = &app.page
    {
        // The room is back: the panel is drawn again, so the moves that came meanwhile flash now.
        redraw_parts(document, page, app, std::iter::once(Part::TvInventory))?;
    }
    // The toolbar or the scenario strip may have changed height: the live phones fit below them.
    #[cfg(feature = "studio")]
    if let Some(Page {
        chrome: Chrome::Studio { live_phones, .. },
        ..
    }) = &app.page
    {
        live_phones.refit()?;
    }
    note_draw(app, &change);
    observe_shown(app, change.transition);
    Ok(change.phone)
}

fn apply_plan(
    document: &Document,
    page: &mut Page,
    app: &mut App,
    plan: &DrawPlan,
) -> Result<DrawnChange, JsValue> {
    let mut change = DrawnChange::default();
    #[cfg(feature = "studio")]
    if plan.toolbar
        && let Chrome::Studio { toolbar, .. } = &mut page.chrome
    {
        rebuild_toolbar(document, toolbar, app)?;
    }
    if plan.devices {
        let leaving = app.pending_transition.take();
        let drawn = rebuild_devices(document, page, app, leaving)?;
        change.devices = true;
        change.transition = drawn.map(|transition| transition.style);
        change.phone = RenderedPhone {
            choices: true,
            narration: true,
        };
    } else {
        change.parts = plan
            .parts
            .iter()
            .filter(|part| page.slots.contains_key(part))
            .map(|part| part.dom_marker().to_owned())
            .collect();
        change.phone = RenderedPhone {
            choices: plan.parts.contains(&Part::PhoneChoices)
                && page.slots.contains_key(&Part::PhoneChoices),
            narration: plan.parts.contains(&Part::PhoneNarration)
                && page.slots.contains_key(&Part::PhoneNarration),
        };
        change.stage_only = plan.stage && change.parts.is_empty();
        redraw_parts(document, page, app, plan.parts.iter().copied())?;
        if plan.stage
            && let Some(tv) = &mut page.tv
        {
            let camera = shown_fixture(app).and_then(|fixture| fixture.tv.camera.as_ref());
            let layout = shown_fixture(app).and_then(|fixture| fixture.tv.backdrop_layout());
            let zoom_limit = app.controls.zoom_limit;
            tv.sync(document, app.stage_elements(), camera, layout, zoom_limit)?;
        }
    }
    // The notes follow the connection problem, so a phone's link line or TV's reconnect pill
    // follows them too.
    if plan.notes {
        match &page.chrome {
            #[cfg(feature = "studio")]
            Chrome::Studio { notes, .. } => fill_notes(document, notes, app)?,
            Chrome::Phone { link } => {
                view::phone::show_link_line(link, app.connection_problem.is_some())?;
            }
            Chrome::Tv { link } => {
                view::overlays::sync_disconnect_pill(link, app.tv_disconnected)?;
            }
        }
    }
    Ok(change)
}

/// Places the anchored bubbles of the shared screen clear of the chrome and of each other. The
/// page was just drawn or laid out again, so the bubbles are measured as they stand.
fn place_bubbles_of(app: &mut App) {
    if let Some(tv) = app.page.as_mut().and_then(|page| page.tv.as_mut())
        && let Err(error) = tv.place_bubbles()
    {
        view::bubble_layout::log_failure(&error);
    }
}

/// Places the anchored bubbles again after the stage's size or a picture's size changed. A
/// placement that did not change writes nothing.
pub fn place_bubbles() {
    with_app_mut(place_bubbles_of);
}

/// Gives the composer's box what the person had in it before a draw that built it anew: the text,
/// the focus and the caret (`view::composer::restore_field`), so a draw never wipes a line being
/// typed or takes the keyboard away.
fn kept_back(kept: Option<&view::composer::KeptField>) -> Result<(), JsValue> {
    match kept {
        Some(kept) => view::composer::restore_field(kept),
        None => Ok(()),
    }
}

/// Draws what changed since the last draw.
/// Draws the phone's `part` again from the state now: a live seat's Act page that changed while
/// the scene it is drawn beside did not.
pub fn redraw_part(part: Part) {
    let kept = view::composer::keep_field();
    let drawn = document().and_then(|document| {
        with_app(|app| match &app.page {
            Some(page) => redraw_parts(&document, page, app, std::iter::once(part)),
            None => Ok(()),
        })
    });
    let drawn = drawn.and_then(|()| kept_back(kept.as_ref()));
    if let Err(error) = drawn {
        log_error(
            ErrorSource::Draw,
            &format!("could not draw the phone again: {}", js_message(&error)),
        );
    }
}

pub(in crate::app) fn render_tracking() -> RenderedPhone {
    let kept = view::composer::keep_field();
    let drawn = document().and_then(|document| {
        let root = document
            .get_element_by_id(ROOT_ID)
            .ok_or_else(|| JsValue::from_str("the playground root is missing"))?;
        with_app_mut(|app| draw(&document, &root, app))
    });
    let drawn = drawn.and_then(|phone| kept_back(kept.as_ref()).map(|()| phone));
    match drawn {
        Ok(phone) => phone,
        Err(error) => {
            log_error(
                ErrorSource::Draw,
                &format!("could not draw the playground: {}", js_message(&error)),
            );
            RenderedPhone::default()
        }
    }
}

pub fn render() {
    let _ = render_tracking();
}

/// Moves the figures to the newest canvas and frames the camera again, leaving everything else as
/// it is.
pub fn update_stage() {
    let moved = document().and_then(|document| {
        with_app_mut(|app| {
            let App {
                shown,
                live,
                page,
                controls,
                ..
            } = app;
            let (camera, layout) = match shown.as_deref() {
                Some(Ok(fixture)) => (fixture.tv.camera.as_ref(), fixture.tv.backdrop_layout()),
                _ => (None, None),
            };
            let elements = stage_elements_of(shown.as_deref(), live.as_ref());
            match page.as_mut().and_then(|page| page.tv.as_mut()) {
                Some(tv) => tv.sync(&document, elements, camera, layout, controls.zoom_limit),
                None => Ok(()),
            }
        })
    });
    if let Err(error) = moved {
        view::tv::log_sync_failure(&error);
    }
    with_log(|log| log.note_stage_move());
    with_app(|app| observe_shown(app, None));
}
