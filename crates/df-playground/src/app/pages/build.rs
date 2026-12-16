//! Pre-play hero build state, rendering, guarded request lifecycle, and creation polling.

use std::cell::RefCell;

use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::Element;

use super::build_taps::on_build_tap;
use crate::app::seat::seat_call;
use crate::net::{Call, CallError};
use crate::pages::build::{
    ACCOUNT_FIELD_ID, BACKSTORY_DETAILS_FIELD_ID, BACKSTORY_PROMPT_FIELD_ID,
    BACKSTORY_QUICK_FIELD_ID, BuildBusyAction, BuildInput, BuildPart, BuildTap, BuildUi,
    build_panels,
};
use crate::pages::creation::{BuildChoose, BuildState, CreationErrorKind, CreationView};
use crate::path::{PLAY_CREATION, PLAY_CREATION_CHOOSE};
use crate::phone_kit::PhonePanels;
use crate::seat::wire::{SeatCard, SeatView, TableStage};

/// The seat's hero build after Lock in (`pages::build`): its last answer, what the phone has open,
/// monotonic mutation epoch, in-flight request count, and whether a poll updated while typing.
#[derive(Default)]
pub(super) struct Build {
    pub(super) view: Option<CreationView>,
    pub(super) ui: BuildUi,
    pub(super) asked_to_begin: bool,
    /// Monotonic counter bumped on every local mutation or hero reset so stale poll responses
    /// never overwrite fresher server replies.
    pub(super) epoch: u64,
    /// Number of build requests currently in flight; `ui.busy` is derived from `in_flight > 0`.
    pub(super) in_flight: u32,
    /// A background poll updated `view` while the player was focused inside a build text field.
    pub(super) stale: bool,
}

thread_local! {
    static BUILD: RefCell<Build> = RefCell::new(Build::default());
    /// The build screen last drawn.
    static LAST_BUILD: RefCell<Option<PhonePanels>> = const { RefCell::new(None) };
    /// The last drawn `BuildPart` so scroll position is preserved across toggles on the same part.
    static LAST_BUILD_PART: std::cell::Cell<Option<BuildPart>> =
        const { std::cell::Cell::new(None) };
}

pub(super) fn with_build<T>(act: impl FnOnce(&mut Build) -> T) -> T {
    BUILD.with(|build| act(&mut build.borrow_mut()))
}

pub(super) fn clear_last_build() {
    LAST_BUILD.with(|last| *last.borrow_mut() = None);
}

/// The attribute the build's screen carries, so a redraw knows whether it is the one on the layer.
const BUILD_MARK: &str = "data-build";

/// Whether the player is currently focused inside one of the build screen's text fields.
fn typing_in_build() -> bool {
    let focused = crate::dom::document()
        .ok()
        .and_then(|document| document.active_element())
        .map(|element| element.id());
    focused.is_some_and(|id| {
        matches!(
            id.as_str(),
            BACKSTORY_PROMPT_FIELD_ID
                | BACKSTORY_QUICK_FIELD_ID
                | BACKSTORY_DETAILS_FIELD_ID
                | ACCOUNT_FIELD_ID
        )
    })
}

/// Captures any live text currently typed into the backstory fields into `build.ui.backstory_draft`
/// so a redraw never discards unsaved typing.
pub(super) fn snapshot_backstory_fields(build: &mut Build) {
    if build.ui.part != Some(BuildPart::Backstory) {
        return;
    }
    if let Some(prompt) = read_field_opt(BACKSTORY_PROMPT_FIELD_ID) {
        build.ui.backstory_draft.prompt = prompt;
    }
    let server_quick = build
        .view
        .as_ref()
        .map(|view| view.backstory.quick.as_str())
        .unwrap_or("");
    if let Some(quick) = read_field_opt(BACKSTORY_QUICK_FIELD_ID)
        && (quick != server_quick || build.ui.backstory_draft.quick.is_some())
    {
        build.ui.backstory_draft.quick = Some(quick);
    }
    let server_details = build
        .view
        .as_ref()
        .map(|view| view.backstory.details.as_str())
        .unwrap_or("");
    if let Some(details) = read_field_opt(BACKSTORY_DETAILS_FIELD_ID)
        && (details != server_details || build.ui.backstory_draft.details.is_some())
    {
        build.ui.backstory_draft.details = Some(details);
    }
}

/// Whether the seat builds a hero: its look is locked in, it plays no character, and the table
/// still gathers in the lobby.
pub(in crate::app) fn may_build(seat: &SeatCard, view: &SeatView) -> bool {
    seat.hero_locked
        && seat.plays.is_none()
        && view.story.is_none()
        && view.stage == TableStage::Gathering
}

/// Whether the build shows over the lobby now: it may build and its build is not submitted.
pub(in crate::app) fn shows_build(seat: &SeatCard, view: &SeatView) -> bool {
    may_build(seat, view)
        && with_build(|build| {
            build
                .view
                .as_ref()
                .is_none_or(|view| view.state != BuildState::Ready)
        })
}

/// Whether the build screen is still waiting for its initial `CreationView` ("Getting your hero
/// ready") with no error shown.
pub(in crate::app) fn build_loading() -> bool {
    with_build(|build| build.view.is_none() && build.ui.problem.is_none())
}

/// Clears cached hero-build state when entering the look studio or switching heroes so stale build
/// data from another hero can never linger or suppress `shows_build`.
pub(in crate::app) fn reset_build() {
    with_build(|build| {
        build.epoch = build.epoch.wrapping_add(1);
        build.in_flight = 0;
        build.asked_to_begin = false;
        build.stale = false;
        build.view = None;
        build.ui = BuildUi::default();
    });
    clear_last_build();
}

/// The header `← Back` action while the Hero Build screen is up: returns from a part editor to
/// the build review sheet, or from the review sheet back to the hero picker.
pub(in crate::app) fn build_back_action() -> String {
    if with_build(|build| build.ui.part.is_some()) {
        BuildTap::Open(None).action()
    } else {
        BuildTap::SwitchHero.action()
    }
}

/// Steps back one level inside the Hero Build screen (used by the OS Back `popstate` handler).
pub(in crate::app) fn pop_build_back() -> bool {
    let in_part = with_build(|build| build.ui.part.is_some());
    if in_part {
        spawn_local(on_build_tap(BuildTap::Open(None)));
    } else {
        spawn_local(on_build_tap(BuildTap::SwitchHero));
    }
    true
}

/// Draws the build into `layer`, over the room's picture `scene`, unless the same screen is up.
pub(in crate::app) fn draw_build(layer: &Element, scene: Option<&str>) -> Result<(), JsValue> {
    let shown = layer.query_selector(&format!("[{BUILD_MARK}]"))?;
    let (panels, current_part, dock_problem) = with_build(|build| {
        if shown.is_some() {
            snapshot_backstory_fields(build);
        }
        build.stale = false;
        let panels = build_panels(&BuildInput {
            view: build.view.as_ref(),
            ui: &build.ui,
            scene,
        });
        (panels, build.ui.part, build.ui.problem.clone())
    });
    if shown.is_some() && LAST_BUILD.with(|last| last.borrow().as_ref() == Some(&panels)) {
        return Ok(());
    }
    let same_part = LAST_BUILD_PART.with(|last| last.replace(current_part) == current_part);
    let document = crate::dom::document()?;
    let focused_id = document
        .active_element()
        .filter(|active| layer.contains(Some(active)))
        .map(|active| active.id())
        .filter(|id| !id.is_empty());
    let scrolled = layer
        .query_selector(".ph-body")?
        .filter(|_| shown.is_some() && same_part)
        .map(|body| body.scroll_top());
    let screen = crate::phone_kit::draw::docked_screen(&document, &panels, "")?;
    if let Some(problem) = dock_problem.as_deref().filter(|t| !t.trim().is_empty())
        && let Some(dock) = screen.query_selector(".ph-dock")?
    {
        let banner = crate::dom::text_element(
            &document,
            "div",
            "ph-notice ph-notice-warn ph-dock-notice",
            problem,
        )?;
        banner.set_attribute("role", "alert")?;
        let first = dock.first_child();
        let _ = dock.insert_before(&banner, first.as_ref());
    }
    screen.set_attribute(BUILD_MARK, "")?;
    crate::dom::clear(layer);
    crate::dom::append(layer, &screen)?;
    if let (Some(top), Some(body)) = (scrolled, layer.query_selector(".ph-body")?) {
        body.set_scroll_top(top);
    }
    if let Some(id) = focused_id
        && let Some(element) = document.get_element_by_id(&id)
        && let Ok(focus_fn) = js_sys::Reflect::get(&element, &JsValue::from_str("focus"))
        && let Ok(func) = focus_fn.dyn_into::<js_sys::Function>()
    {
        let opts = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&opts, &JsValue::from_str("preventScroll"), &JsValue::TRUE);
        let _ = func.call1(&element, &opts);
    }
    LAST_BUILD.with(|last| *last.borrow_mut() = Some(panels));
    Ok(())
}

/// Begins a guarded build mutation, bumping the epoch and marking `busy`; returns `false` if
/// another build mutation is already in flight so rapid taps never race.
pub(super) fn begin_build_request(action: BuildBusyAction) -> bool {
    let started = with_build(|build| {
        if build.in_flight > 0 {
            return false;
        }
        snapshot_backstory_fields(build);
        build.epoch = build.epoch.wrapping_add(1);
        build.in_flight = 1;
        build.ui.busy = true;
        build.ui.busy_action = Some(action);
        build.ui.problem = None;
        build.ui.notice = None;
        true
    });
    if started {
        crate::app::seat::redraw();
    }
    started
}

/// Finishes an in-flight build mutation, guaranteeing `in_flight` and `busy` always reset.
pub(super) fn finish_build_request(build: &mut Build) {
    build.in_flight = build.in_flight.saturating_sub(1);
    build.ui.busy = build.in_flight > 0;
    if !build.ui.busy {
        build.ui.busy_action = None;
    }
}

/// Keeps a creation route's answer, or why it was refused; draws the join layer again.
pub(super) fn settle_build(
    answer: Result<CreationView, CallError<CreationErrorKind>>,
    on_success: impl FnOnce(&mut Build),
) {
    let problem = match answer {
        Ok(view) => {
            with_build(|build| {
                build.view = Some(view);
                on_success(build);
            });
            None
        }
        // A refused pick says which pick and why, in the rules' own sentence.
        Err(CallError::Refused(rejection)) => Some(match rejection.kind {
            Some(CreationErrorKind::PickRefused) if !rejection.message.is_empty() => {
                rejection.message
            }
            kind => kind
                .map_or("The table did not take that. Try again.", |kind| {
                    kind.words()
                })
                .to_owned(),
        }),
        Err(_) => Some("The table could not be reached. Try again.".to_owned()),
    };
    with_build(|build| {
        build.ui.problem = problem;
        if build.ui.problem.is_some() {
            build.ui.notice = None;
        }
        finish_build_request(build);
    });
    clear_last_build();
    crate::app::seat::redraw();
}

/// Asks the host for the seat's build beside its view, and begins it once (a quick hero, every
/// slot chosen at random) when it has not begun.
pub(in crate::app) async fn poll_build() {
    let Some(start_epoch) = with_build(|build| (build.in_flight == 0).then_some(build.epoch))
    else {
        return;
    };
    let answer = seat_call::<CreationView, CreationErrorKind>(Call::get(PLAY_CREATION)).await;
    let view = match answer {
        Ok(view) => view,
        // A saved hero the table can no longer read says so, instead of a build that never loads.
        Err(CallError::Refused(rejection)) => {
            if rejection.kind == Some(CreationErrorKind::CatalogChanged) {
                with_build(|build| {
                    build.ui.problem = Some(CreationErrorKind::CatalogChanged.words().to_owned());
                });
                crate::app::seat::redraw();
            }
            return;
        }
        Err(_) => return,
    };
    // Discard stale poll responses if any local mutation started or finished while we awaited.
    let still_current = with_build(|build| build.epoch == start_epoch && build.in_flight == 0);
    if !still_current {
        return;
    }
    // A build that has begun lets the next one begin too: after a change of hero, or at the next
    // start, the host shows the seat's build as not begun again.
    if view.hero.is_some() {
        with_build(|build| build.asked_to_begin = false);
    }
    let begin = view.hero.is_none() && !with_build(|build| build.asked_to_begin);
    let (changed, stale) = with_build(|build| {
        let changed = build.view.as_ref() != Some(&view);
        build.view = Some(view);
        (changed, build.stale)
    });
    if begin {
        if !begin_build_request(BuildBusyAction::Other) {
            return;
        }
        with_build(|build| build.asked_to_begin = true);
        let request = Call::post(PLAY_CREATION_CHOOSE, &BuildChoose::default());
        let answer = seat_call(request).await;
        if answer.is_err() {
            // Asked again at the next poll.
            with_build(|build| build.asked_to_begin = false);
        }
        settle_build(answer, |_| {});
        return;
    }
    if changed || stale {
        if typing_in_build() {
            with_build(|build| build.stale = true);
        } else {
            crate::app::seat::redraw();
        }
    }
}

/// Reads an input or textarea by DOM id if it is currently mounted.
pub(super) fn read_field_opt(id: &str) -> Option<String> {
    let document = crate::dom::document().ok()?;
    let element = document.get_element_by_id(id)?;
    js_sys::Reflect::get(&element, &JsValue::from_str("value"))
        .ok()
        .and_then(|value| value.as_string())
}

/// Reads a backstory input or textarea by DOM id.
pub(super) fn backstory_field(id: &str) -> String {
    read_field_opt(id).unwrap_or_default()
}
