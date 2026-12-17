//! Seat page state, thread-local storage, browser persistence, URL secret bootstrap, and DOM input
//! helpers for a real phone seat.

use std::cell::{Cell, RefCell};

use wasm_bindgen::prelude::*;
use web_sys::{Element, Event, HtmlInputElement, Window};

use crate::app::kept_in_storage;
use crate::app::state::log_error;
use crate::dom::js_message;
use crate::lobby::model::room_code;
use crate::pages::screens::ClueTabUi;
use crate::path::{scrub_secret_query_params, url_param_value};
use crate::scene::VisualDisplayMode;
use crate::seat::play::RollSeen;
use crate::seat::screen::JoinScreen;
use crate::seat::wire::{LobbyStep, SeatView, hex_digits, is_seat_key};
use crate::seat::{SeatMachine, SeatState, Unsettled};
use crate::timeline::ErrorSource;
use crate::view::seat::NAME_FIELD_ID;

/// Where a phone keeps its seat key in the browser's storage, apart from its name.
const SEAT_KEY_STORAGE: &str = "df-phone-seat-key";
/// Where a phone keeps a signed `#account_token=` in `sessionStorage` (keyed by session id)
/// across reloads until `PLAY_JOIN` seats the phone.
const ACCOUNT_TOKEN_STORAGE: &str = "df-phone-account-token";
/// The id of the room code field, read when Next is tapped.
pub(super) const CODE_FIELD_ID: &str = "ph-join-code";
/// The page address's query key of the room code a join link carries.
const CODE_QUERY_KEY: &str = "code";
/// The page address's query key of the host key a host link carries.
const HOST_QUERY_KEY: &str = "host";
/// The page address's query key of an account grant token a sign-in link carries.
const ACCOUNT_TOKEN_QUERY_KEY: &str = "account_token";
/// What the player is told when the typed code is not six of the code's letters and digits.
pub(super) const CODE_SHAPE_WORDS: &str =
    "A room code is six letters and digits, as on the screen.";

/// The join screens of this page.
pub(super) struct SeatPage {
    pub(super) machine: SeatMachine,
    pub(super) key: String,
    pub(super) layer: Element,
    pub(super) drawn: Option<Option<JoinScreen>>,
    /// The look studio's change count when it was last drawn, while it shows.
    pub(super) look_drawn: Option<u64>,
    /// The picture of the player's hero the lobby shows full screen, when one is open.
    pub(super) viewing: Option<String>,
    /// The room code a new way in carries: the link's, or the one typed; cleared once consumed.
    pub(super) code: Option<String>,
    /// The host key the page's link carried (`?host=` / `#host=`), cleared once claimed/refused.
    pub(super) host_key: Option<String>,
    /// Account grant token read once from the page link (`?account_token=` / `#account_token=`)
    /// and cleared from memory once consumed.
    pub(super) account_token: Option<String>,
    /// Whether the host seat was claimed with that key, or the host refused it: asked once.
    pub(super) host_asked: bool,
    /// Why the last code was not taken.
    pub(super) code_problem: Option<String>,
    /// The name last typed in the name field, kept while another screen (the code's) shows.
    pub(super) name: Option<String>,
    /// The lobby step on its way to the host, until the seat's view after it is drawn.
    pub(super) stepping: Option<LobbyStep>,
    /// The seat's last roll as Act first saw it, so a result clears with the next ask.
    pub(super) roll_seen: RollSeen,
    /// True while a one-tap "Roll Initiative" battle launch request is in flight (`ALPHA-129`).
    pub(super) initiative_rolling: bool,
    /// Last "Roll Initiative" launch failure message shown inside the Roll tab (`ALPHA-129`).
    pub(super) initiative_error: Option<String>,
    /// Last observed `active_battle.is_some()` state so Roll tab refreshes when combat toggles.
    pub(super) last_battle_active: bool,
    /// Last observed TV visual display mode so More -> Host controls refreshes when toggled.
    pub(super) last_visual_mode: VisualDisplayMode,
    /// Interactive Phone `Clues` tab state (selection, delete confirm, undo, visual gallery).
    pub(super) clue_ui: ClueTabUi,
    /// Last observed `tv.clues` board identity so live visual completions refresh the Clues tab.
    pub(super) last_clue_board_id: Option<String>,
    /// Failure reason when initial `/play/seat/view` load fails while seated (`view.is_none()`),
    /// surfaced with `.ph-link`, retry backoff, and a Leave escape instead of an endless spinner.
    pub(super) seat_load_error: Option<String>,
    /// The layer's listeners (plus window `popstate` and `message`), kept as long as the page.
    pub(super) _listeners: [Closure<dyn FnMut(Event)>; 9],
}

thread_local! {
    pub(super) static SEAT: RefCell<Option<SeatPage>> = const { RefCell::new(None) };
    /// The actions sent whose fate is not known yet (on their way, sent again while the link is
    /// down, or answered unreadably): sending the same action again sends it with its `said` id,
    /// so the host does it once.
    static UNSETTLED: RefCell<Unsettled> = RefCell::new(Unsettled::default());
    /// Whether the unsettled actions kept in the session storage were read yet (once a load).
    static UNSETTLED_READ: Cell<bool> = const { Cell::new(false) };
    /// Whether a single in-app browser history guard entry is pushed so OS Back pops in-app first.
    pub(super) static BROWSER_HISTORY_GUARD: Cell<bool> = const { Cell::new(false) };
    /// True while `watch_seat_grpc()` holds a live healthy `WatchSeat` stream so `run()`
    /// suppresses redundant 2s background REST polls.
    pub(super) static WS_SEAT_HEALTHY: Cell<bool> = const { Cell::new(false) };
    /// Last `(revision, story_lines, battle_active)` fingerprint synced to `pages::poll()` from
    /// `watch_seat_grpc()` so duplicate stream snapshots never trigger redundant REST page reads.
    pub(super) static WS_LAST_PAGES_SYNC: Cell<Option<(u64, usize, bool)>> =
        const { Cell::new(None) };
}

pub(super) fn with_seat<T>(act: impl FnOnce(&mut SeatPage) -> T) -> Option<T> {
    SEAT.with(|seat| seat.borrow_mut().as_mut().map(act))
}

pub(in crate::app) fn seat_key() -> Option<String> {
    with_seat(|page| page.key.clone())
}

/// The seat's latest view, while the phone is seated and has one.
pub(crate) fn seat_view() -> Option<SeatView> {
    with_seat_view(Clone::clone)
}

/// Runs `f` on the seat's latest view without cloning it, while the phone is seated and has one.
pub(crate) fn with_seat_view<R>(f: impl FnOnce(&SeatView) -> R) -> Option<R> {
    SEAT.with(|cell| {
        let borrowed = cell.borrow();
        let page = borrowed.as_ref()?;
        match page.machine.state() {
            SeatState::Seated {
                view: Some(view), ..
            } => Some(f(view)),
            _ => None,
        }
    })
}

pub(super) fn saved_adventure_id(index: usize) -> Option<String> {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .and_then(|view| view.saved_adventures.get(index))
            .map(|save| save.id.clone())
    })
}

/// The room code a new way in carries now (empty when none is known: the host refuses it).
pub(super) fn code_now() -> String {
    with_seat(|page| page.code.clone())
        .flatten()
        .unwrap_or_default()
}

/// Session-scoped `sessionStorage` key for persisting `#account_token=` until `PLAY_JOIN` seats
/// the phone.
fn account_token_storage_key() -> String {
    match crate::path::current_session_id() {
        Some(session_id) => format!("{ACCOUNT_TOKEN_STORAGE}:{session_id}"),
        None => ACCOUNT_TOKEN_STORAGE.to_owned(),
    }
}

/// Clears any persisted `#account_token=` from `sessionStorage` once the phone is seated or the
/// token was refused.
pub(super) fn clear_stored_account_token() {
    let key = account_token_storage_key();
    if let Some(storage) =
        web_sys::window().and_then(|window| window.session_storage().ok().flatten())
    {
        let _ = storage.remove_item(&key);
    }
}

/// Where a seat keeps its unsettled actions in the session storage: one entry for each seat, so a
/// reload of the tab sends an action that was not answered with the `said` it had.
fn unsettled_storage_key() -> Option<String> {
    let key = seat_key()?;
    Some(format!(
        "df-phone-unsettled-{}",
        key.chars().take(12).collect::<String>()
    ))
}

/// Runs `change` on the unsettled actions, read from the session storage first on the first use
/// of a load and written back after, so a reload never forgets an action whose answer was lost.
pub(super) fn with_unsettled<R>(change: impl FnOnce(&mut Unsettled) -> R) -> R {
    let stored = unsettled_storage_key().and_then(|name| {
        let storage = web_sys::window()?.session_storage().ok().flatten()?;
        Some((name, storage))
    });
    UNSETTLED.with(|cell| {
        let mut unsettled = cell.borrow_mut();
        if !UNSETTLED_READ.get() {
            // Only a load that has a seat reads them: until then there is nothing to name them by.
            if let Some((name, storage)) = &stored {
                UNSETTLED_READ.set(true);
                if let Ok(Some(text)) = storage.get_item(name) {
                    *unsettled = Unsettled::from_json(&text);
                }
            }
        }
        let result = change(&mut unsettled);
        if let Some((name, storage)) = &stored
            && let Err(error) = storage.set_item(name, &unsettled.to_json())
        {
            log_error(
                ErrorSource::Asset,
                &format!(
                    "could not keep the unsettled actions in the session storage: {}",
                    js_message(&error)
                ),
            );
        }
        result
    })
}

/// A new seat key from the browser's cryptographic source.
fn new_seat_key(window: &Window) -> Result<String, JsValue> {
    let mut random = [0_u8; 32];
    window
        .crypto()?
        .get_random_values_with_u8_array(&mut random)?;
    Ok(hex_digits(&random))
}

/// The seat key this phone keeps across reloads, apart from its name (`kept_in_storage`), scoped
/// per session when loaded from `/s/<session_id>/play`.
pub(super) fn kept_seat_key(window: &Window) -> Result<String, JsValue> {
    let storage_key = match crate::path::current_session_id() {
        Some(session_id) => format!("{SEAT_KEY_STORAGE}:{session_id}"),
        None => SEAT_KEY_STORAGE.to_owned(),
    };
    kept_in_storage(window, &storage_key, "seat key", is_seat_key, || {
        new_seat_key(window)
    })
}

/// Reads `?code=`, `?host=`, and `?account_token=` (or their `#...` fragment equivalents) once
/// during phone boot, persists `#account_token` in `sessionStorage` keyed by `session_id` before
/// scrubbing so a mobile refresh on flaky Wi-Fi before `PLAY_JOIN` completes never loses it, and
/// immediately scrubs sensitive parameters from the browser address bar via `history.replaceState`.
pub(super) fn take_and_scrub_url_secrets(
    window: &Window,
) -> (Option<String>, Option<String>, Option<String>) {
    let location = window.location();
    let search = location.search().unwrap_or_default();
    let hash = location.hash().unwrap_or_default();
    let code = url_param_value(&search, &hash, CODE_QUERY_KEY).and_then(room_code);
    let host_key = url_param_value(&search, &hash, HOST_QUERY_KEY)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned);
    let from_url_account_token = url_param_value(&search, &hash, ACCOUNT_TOKEN_QUERY_KEY)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned);
    let storage_key = account_token_storage_key();
    let session_storage = window.session_storage().ok().flatten();
    if let Some(token) = &from_url_account_token
        && let Some(storage) = &session_storage
    {
        let _ = storage.set_item(&storage_key, token);
    }
    if let Ok(pathname) = location.pathname()
        && let Some(cleaned) = scrub_secret_query_params(&pathname, &search, &hash)
        && let Ok(history) = window.history()
    {
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&cleaned));
    }
    let account_token = from_url_account_token.or_else(|| {
        session_storage
            .and_then(|storage| storage.get_item(&storage_key).ok().flatten())
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty())
    });
    (code, host_key, account_token)
}

/// The value of the name field now, if it is shown.
pub(super) fn typed_name() -> Option<String> {
    field_value_by_id(NAME_FIELD_ID)
}

pub(super) fn input_by_id(id: &str) -> Option<HtmlInputElement> {
    let document = web_sys::window()?.document()?;
    document
        .get_element_by_id(id)?
        .dyn_into::<HtmlInputElement>()
        .ok()
}

pub(super) fn field_value_by_id(id: &str) -> Option<String> {
    let element = web_sys::window()?.document()?.get_element_by_id(id)?;
    if let Ok(input) = element.clone().dyn_into::<HtmlInputElement>() {
        return Some(input.value());
    }
    js_sys::Reflect::get(&element, &"value".into())
        .ok()
        .and_then(|value| value.as_string())
}

pub(super) fn set_field_value_by_id(id: &str, value: &str) {
    let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(id))
    else {
        return;
    };
    if let Ok(input) = element.clone().dyn_into::<HtmlInputElement>() {
        input.set_value(value);
    } else {
        let _ = js_sys::Reflect::set(&element, &"value".into(), &value.into());
    }
}
