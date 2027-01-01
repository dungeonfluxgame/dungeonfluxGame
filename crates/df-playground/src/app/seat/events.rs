//! Phone seat boot (`start`), DOM event wiring, action dispatch, room-code/join flows, and
//! Roll Initiative CTA.

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, Element, Event, HtmlInputElement, KeyboardEvent, Window};

use super::clues::handle_clue_tap;
use super::poll::{poll_once, run};
use super::queries::in_game;
use super::render::{draw, on_popstate};
use super::rpc::{apply, battle_error_detail, player_words, post, refusal_words, settle};
use super::state::{
    CODE_FIELD_ID, CODE_SHAPE_WORDS, SEAT, SeatPage, clear_stored_account_token, input_by_id,
    kept_seat_key, seat_key, set_field_value_by_id, take_and_scrub_url_secrets, with_seat,
};
use super::taps::on_tap;
use crate::app::events::action_of;
use crate::app::frames::seat_link_back;
use crate::app::state::log_error;
use crate::dom::{append, element};
use crate::limits::WORK_REQUEST_TIMEOUT_MS;
use crate::lobby::model::room_code;
use crate::net::{Call, CallError};
use crate::pages::screens::{ClueTabUi, ClueTap};
use crate::path::{PLAY_JOIN, PLAY_JOIN_CODE};
use crate::scene::VisualDisplayMode;
use crate::seat::play::RollSeen;
use crate::seat::screen::{LobbyTap, SeatTap};
use crate::seat::wire::{
    CodeCheck, CodeTaken, JoinRequest, JoinStatus, SEAT_TROUBLE_WORDS, SeatErrorKind,
};
use crate::seat::{HeroPickerPanel, SeatEvent, SeatMachine, SeatState};
use crate::timeline::ErrorSource;
use crate::view::seat::NAME_FIELD_ID;

/// Starts the join screens over a real phone's page, and the loop that follows the host.
pub fn start(document: &Document, window: &Window) -> Result<(), JsValue> {
    let key = kept_seat_key(window)?;
    let (code, host_key, account_token) = take_and_scrub_url_secrets(window);
    if let Some(token) = &account_token {
        crate::net::set_link_token(token);
    }
    // The join screens are the phone's first screen, before the page draws: they need the kit's
    // look from their first draw.
    crate::phone_kit::draw::ensure_style(document)?;
    let body = document
        .body()
        .ok_or_else(|| JsValue::from_str("the page has no body"))?;
    let layer = element(document, "div", "ph-join-layer")?;
    let click = Closure::<dyn FnMut(Event)>::new(|event: Event| on_click(&event));
    layer.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
    let key_down = Closure::<dyn FnMut(Event)>::new(|event: Event| on_key(&event));
    layer.add_event_listener_with_callback("keydown", key_down.as_ref().unchecked_ref())?;
    let changed = Closure::<dyn FnMut(Event)>::new(|event: Event| on_change(&event));
    layer.add_event_listener_with_callback("change", changed.as_ref().unchecked_ref())?;
    let typed = Closure::<dyn FnMut(Event)>::new(|event: Event| on_input(&event));
    layer.add_event_listener_with_callback("input", typed.as_ref().unchecked_ref())?;
    let zoom =
        Closure::<dyn FnMut(Event)>::new(|event: Event| crate::app::look::on_double_tap(&event));
    layer.add_event_listener_with_callback("dblclick", zoom.as_ref().unchecked_ref())?;
    let pressed =
        Closure::<dyn FnMut(Event)>::new(|event: Event| crate::app::look::on_press(&event));
    layer.add_event_listener_with_callback("pointerdown", pressed.as_ref().unchecked_ref())?;
    let released =
        Closure::<dyn FnMut(Event)>::new(|event: Event| crate::app::look::on_release(&event));
    layer.add_event_listener_with_callback("pointerup", released.as_ref().unchecked_ref())?;
    let popstate = Closure::<dyn FnMut(Event)>::new(|_: Event| on_popstate());
    window.add_event_listener_with_callback("popstate", popstate.as_ref().unchecked_ref())?;
    let battle_wake = Closure::<dyn FnMut(Event)>::new(|event: Event| {
        let Ok(msg) = event.dyn_into::<web_sys::MessageEvent>() else {
            return;
        };
        let origin = msg.origin();
        let is_loopback = origin.starts_with("http://127.0.0.1:")
            || origin.starts_with("http://localhost:")
            || origin == "http://127.0.0.1"
            || origin == "http://localhost";
        if !is_loopback || msg.data().as_string().as_deref() != Some("df:battle-wake") {
            return;
        }
        let unseated = with_seat(|page| {
            matches!(
                page.machine.state(),
                SeatState::WhoAreYou | SeatState::Room | SeatState::RoomNotOpen
            )
        }) == Some(true);
        if unseated {
            super::poll::host_restarted();
        }
    });
    window.add_event_listener_with_callback("message", battle_wake.as_ref().unchecked_ref())?;
    append(&body, &layer)?;
    SEAT.with(|seat| {
        *seat.borrow_mut() = Some(SeatPage {
            machine: SeatMachine::default(),
            key,
            layer,
            drawn: None,
            look_drawn: None,
            viewing: None,
            code,
            host_key,
            account_token,
            host_asked: false,
            code_problem: None,
            name: None,
            stepping: None,
            roll_seen: RollSeen::default(),
            initiative_rolling: false,
            initiative_error: None,
            last_battle_active: false,
            last_visual_mode: VisualDisplayMode::default(),
            clue_ui: ClueTabUi::default(),
            last_clue_board_id: None,
            seat_load_error: None,
            _listeners: [
                click,
                key_down,
                changed,
                typed,
                zoom,
                pressed,
                released,
                popstate,
                battle_wake,
            ],
        });
    });
    draw();
    spawn_local(run());
    Ok(())
}

fn on_click(event: &Event) {
    if let Some((_, action)) = action_of(event) {
        dispatch(&action);
    }
}

/// Takes a tap's action: the look studio's, the lobby viewer's (the hero's pictures full screen,
/// from the lobby or the play screen's header), or a seat's. Returns whether it was one.
pub(in crate::app) fn dispatch(action: &str) -> bool {
    if crate::app::look::on_action(action) {
        return true;
    }
    // The hero build's taps (`pages::build`), drawn on this layer over the lobby.
    if crate::app::pages::dispatch(action) {
        return true;
    }
    if matches!(
        crate::phone_kit::nav::NavAction::parse(action),
        Some(crate::phone_kit::nav::NavAction::SelectComputeCents(_))
    ) {
        let _ = crate::phone_kit::draw::nav::on_action(action);
        with_seat(|page| page.drawn = None);
        draw();
        return true;
    }
    if let Some(tap) = LobbyTap::from_action(action) {
        with_seat(|page| {
            page.viewing = match tap {
                LobbyTap::View(picture) => Some(picture),
                LobbyTap::Close => None,
            }
        });
        draw();
        return true;
    }
    on_action(action)
}

/// Typing in the look studio's name or portrait description/refinement fields.
fn on_input(event: &Event) {
    let Some(element) = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
    else {
        return;
    };
    let id = element.id();
    let value = js_sys::Reflect::get(&element, &JsValue::from_str("value"))
        .ok()
        .and_then(|val| val.as_string());
    let Some(value) = value else {
        return;
    };
    if id == crate::look::studio::NAME_FIELD_ID {
        crate::app::look::typed_name(value);
    } else if id == crate::look::studio::REFINE_PROMPT_FIELD_ID
        || id == crate::look::studio::WORDS_FIELD_ID
    {
        crate::app::look::typed_prompt(value);
    }
}

/// A look studio slider let go: its action with the value it was left at.
fn on_change(event: &Event) {
    let Some((carrier, action)) = action_of(event) else {
        return;
    };
    if let Ok(input) = carrier.dyn_into::<HtmlInputElement>() {
        crate::app::look::on_action(&format!("{action}:{}", input.value()));
    }
}

/// Takes a tap's action when it is a seat's (a join screen's, Roll Initiative, Clues tab, or a
/// suggested line of the play screen's Act page). Returns whether it was.
pub fn on_action(action: &str) -> bool {
    if action == crate::phone_kit::roll::ROLL_INITIATIVE_ACTION {
        trigger_roll_initiative();
        return true;
    }
    if let Some(clue_tap) = ClueTap::from_action(action) {
        handle_clue_tap(clue_tap);
        return true;
    }
    let Some(tap) = SeatTap::from_action(action) else {
        return false;
    };
    spawn_local(on_tap(tap));
    true
}

/// Enter in the name field joins as a guest; in the code field it takes the code.
fn on_key(event: &Event) {
    let Some(key_event) = event.dyn_ref::<KeyboardEvent>() else {
        return;
    };
    if key_event.key() != "Enter" {
        return;
    }
    let target = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok());
    if target
        .as_ref()
        .is_some_and(|el| el.tag_name().eq_ignore_ascii_case("textarea"))
    {
        return;
    }
    let field = target.map(|target| target.id());
    match field.as_deref() {
        Some(NAME_FIELD_ID) => {
            let enter_tap = with_seat(|page| match page.machine.state() {
                SeatState::Guest => Some(SeatTap::JoinGuest),
                SeatState::ChooseHero { .. }
                    if page.machine.hero_panel() == HeroPickerPanel::Import =>
                {
                    Some(SeatTap::ImportHero)
                }
                _ => None,
            })
            .flatten();
            if let Some(tap) = enter_tap {
                spawn_local(on_tap(tap));
            }
        }
        Some(CODE_FIELD_ID) => spawn_local(on_tap(SeatTap::EnterCode)),
        _ => {}
    }
}

/// Back from the look studio to the player's heroes.
pub(in crate::app) fn back() {
    apply(SeatEvent::Back);
    spawn_local(async {
        poll_once().await;
    });
}

/// Leaves the look studio to take the seat with locked hero `hero`, immediately triggering the
/// seat and creation poll so the Build screen opens without waiting for a background poll tick.
pub(in crate::app) fn take_seat_hero(hero: u64) {
    apply(SeatEvent::Back);
    spawn_local(on_tap(SeatTap::PlayHero(hero)));
}

/// Returns from the seated lobby or hero build review to the hero picker without leaving the table.
pub(in crate::app) fn switch_hero() {
    apply(SeatEvent::SwitchHero);
    spawn_local(async {
        poll_once().await;
    });
}

/// Reopens the look studio from a seated hero's build review.
pub(in crate::app) fn reopen_look() {
    apply(SeatEvent::MakeHero);
}

/// Populates the room-code input from a scanned QR code and submits it immediately.
pub(in crate::app) async fn submit_scanned_code(code: String) {
    set_field_value_by_id(CODE_FIELD_ID, &code);
    enter_code().await;
}

/// Takes the code typed in the code field when the host says it is the table's
/// (`path::PLAY_JOIN_CODE`); else says why not: not a room code's shape, the host's refusal, or
/// that it did not reach the table.
pub(super) async fn enter_code() {
    let typed = input_by_id(CODE_FIELD_ID)
        .map(|field| field.value())
        .unwrap_or_default();
    let checked = match room_code(&typed) {
        None => Err(CODE_SHAPE_WORDS.to_owned()),
        Some(code) => post::<_, CodeTaken>(PLAY_JOIN_CODE, &CodeCheck { code: code.clone() })
            .await
            .map(|CodeTaken {}| code)
            .map_err(|error| player_words(&error)),
    };
    with_seat(|page| match checked {
        Ok(code) => {
            page.code = Some(code);
            page.code_problem = None;
        }
        Err(problem) => {
            page.code = None;
            page.code_problem = Some(problem);
        }
    });
    draw();
}

/// Asks for a seat the way `request` says. A code the host refuses is forgotten, and the code
/// screen asks again with the reason. Consumed join secrets (`code`, `account_token`) are cleared
/// from memory once the request settles.
pub(super) async fn join(request: &JoinRequest) {
    let answer = post(PLAY_JOIN, request).await;
    if let Err(CallError::Refused(rejection)) = &answer
        && matches!(
            rejection.kind,
            Some(SeatErrorKind::CodeMismatch | SeatErrorKind::TooManyGuesses)
        )
    {
        let words = refusal_words(rejection.kind);
        with_seat(|page| {
            page.code = None;
            page.code_problem = Some(words);
        });
        draw();
        return;
    }
    match &answer {
        Ok(JoinStatus::Seated { .. }) => {
            clear_stored_account_token();
            crate::net::clear_link_token();
            with_seat(|page| {
                page.code = None;
                page.account_token = None;
            });
        }
        Ok(_) => {
            crate::net::clear_link_token();
            with_seat(|page| {
                page.code = None;
                page.account_token = None;
            });
        }
        Err(CallError::Refused(_)) if matches!(request, JoinRequest::Account { .. }) => {
            clear_stored_account_token();
            crate::net::clear_link_token();
            with_seat(|page| page.account_token = None);
        }
        Err(_) => {}
    }
    settle(answer, SeatEvent::JoinAnswered);
}

fn trigger_roll_initiative() {
    let started = with_seat(|page| {
        let already_in_battle = page
            .machine
            .view()
            .is_some_and(|view| view.active_battle.is_some());
        if page.initiative_rolling || already_in_battle {
            return false;
        }
        page.initiative_rolling = true;
        page.initiative_error = None;
        true
    });
    if started != Some(true) {
        return;
    }
    crate::phone_kit::draw::nav::refresh();
    spawn_local(roll_initiative());
}

async fn roll_initiative() {
    let Some(key) = seat_key() else {
        with_seat(|page| {
            page.initiative_rolling = false;
            page.initiative_error = Some(SEAT_TROUBLE_WORDS.to_owned());
        });
        crate::phone_kit::draw::nav::refresh();
        return;
    };
    #[derive(serde::Serialize)]
    struct EmptyBody {}
    let request = Call::post(
        crate::phone_kit::roll::PLAY_SEAT_BATTLE_INITIATIVE,
        &EmptyBody {},
    )
    .with_seat_key(&key)
    .within(WORK_REQUEST_TIMEOUT_MS);
    match crate::net::text(request).await {
        Ok(_) => {
            seat_link_back();
            with_seat(|page| {
                page.initiative_rolling = false;
                page.initiative_error = None;
            });
        }
        Err(error) => {
            let detail = battle_error_detail(&error);
            let message = format!("Could not start 3D battle: {detail}");
            log_error(ErrorSource::Net, &message);
            with_seat(|page| {
                page.initiative_rolling = false;
                page.initiative_error = Some(message.clone());
            });
            if in_game() {
                crate::app::voice::show_refusal(&message);
            }
        }
    }
    poll_once().await;
    crate::phone_kit::draw::nav::refresh();
}
