//! A real phone's way to a seat: the seat key it keeps, the seat machine (`seat`) it follows, the
//! asks it makes of the host's seat routes and the join screens it draws in the phone page's place.
//!
//! The key is 256 random bits from the browser's cryptographic source, kept in the browser's
//! storage apart from the page's name and sent only in `path::SEAT_KEY_HEADER`. The machine moves
//! on the host's answers; a tap only sends the player's choice and draws what comes back. A join
//! screen takes the phone page's place (the page is hidden while it shows, so the phone has one
//! screen and one scrolling body), with its own listeners kept for the page's life; once the
//! seat's table moves on from the lobby it hides and the play screen shows. Every ask goes through
//! `seat_call` (`net::call` with the seat key). A failed ask keeps the screen as it is and is
//! noted; one that did not reach the host shows the link line until a seat route answers again,
//! and the next poll waits longer after each failure (`backoff`), but no longer than until the page
//! is woken (`frames::wake`: shown again, back online, or the link back). A seat action (`act`)
//! whose answer did not come is never dropped: it is sent again with its own `said` id until the
//! host answers it, so a tap made while the link is down is done once when the link is back.
//!
//! A new way in (Guest, Friend, Sign in) carries the room code the table shows: the phone asks for
//! it first ("Room code", its field drawn here), unless the page's link carried it (`?code=`). Next
//! asks the host whether the code is the table's (`path::PLAY_JOIN_CODE`, under the same wait after
//! a wrong code as a join), so a wrong one is asked again before the player names themselves; a
//! code a join still refuses (`code_mismatch`, a new code since Next) is forgotten and asked again.
//! The name typed is kept while the code screen shows. Coming back to the seat the key holds needs
//! none.

use std::cell::RefCell;

use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, Element, Event, HtmlInputElement, KeyboardEvent, Window};

use super::events::action_of;
use super::frames::{seat_link_back, seat_link_lost, wait_or_wake, wake};
use super::kept_in_storage;
use super::page::{redraw_part, render};
use super::state::{ROOT_ID, log_error, with_app, with_app_mut};
use crate::backoff::retry_delay_ms;
use crate::dev_reply::ErrorTag;
use crate::dev_reply::Rejection;
use crate::dom::{append, clear, element, js_message, text_element};
use crate::draw_plan::Part;
use crate::limits::WORK_REQUEST_TIMEOUT_MS;
use crate::lobby::model::room_code;
use crate::net::{Call, CallError, NetError, call};
use crate::pages::screens::{
    CLUE_COMBINE_TITLE_ID, ClueTabUi, ClueTap, CluesTabView, build_clues_tab,
};
use crate::pages::wire::PagesErrorKind;
use crate::path::{
    PLAY_HELLO, PLAY_HERO_ACCOUNT, PLAY_HERO_CHRONICLE, PLAY_HERO_DELETE, PLAY_HERO_EXPORT,
    PLAY_HERO_IMPORT, PLAY_HERO_RENAME, PLAY_HEROES, PLAY_JOIN, PLAY_JOIN_CODE, PLAY_JOIN_STATUS,
    PLAY_ROOM, PLAY_SEAT_ACTION, PLAY_SEAT_HOST, PLAY_SEAT_HOST_BATTLE,
    PLAY_SEAT_HOST_BATTLE_FINISH, PLAY_SEAT_HOST_KICK, PLAY_SEAT_HOST_SKIP,
    PLAY_SEAT_POOL_CONTRIBUTE, PLAY_SEAT_PRIVACY, PLAY_SEAT_VIEW, scrub_secret_query_params,
    url_param_value,
};
use crate::phone_kit::shell::PhoneHeader;
use crate::scene::VisualDisplayMode;
use crate::seat::play::{RollSeen, play_of};
use crate::seat::screen::{
    JoinScreen, LobbyTap, SeatTap, code_screen, hero_header, lobby_viewer, screen_of,
};
use crate::seat::wire::{
    ClueCombineReply, ClueCombineRequest, ClueDeleteReply, ClueDeleteRequest, ClueIllustrateReply,
    ClueIllustrateRequest, ClueRestoreReply, ClueRestoreRequest, CodeCheck, CodeTaken, HelloReply,
    HeroesReply, HostChoice, HostClaimReply, HostClaimRequest, JoinRequest, JoinStatus, LobbyStep,
    PLAY_SEAT_CLUES_COMBINE, PLAY_SEAT_CLUES_DELETE, PLAY_SEAT_CLUES_ILLUSTRATE,
    PLAY_SEAT_CLUES_RESTORE, PLAY_SEAT_VISUAL_MODE, RoomPrivacyReply, RoomPrivacyRequest,
    RoomReply, SAID_TIME_SHIFT, SEAT_TROUBLE_WORDS, SayKind, SeatAction, SeatActionErrorKind,
    SeatErrorKind, SeatOutcome, SeatPollDecision, SeatView, VisualModeReply, VisualModeRequest,
    hex_digits, is_seat_key, seat_background_poll_decision, seat_poll_wait_ms,
};
use crate::seat::{HeroPickerPanel, SeatEvent, SeatMachine, SeatPoll, SeatState, Unsettled};
use crate::timeline::ErrorSource;
use crate::view::seat::{NAME_FIELD_ID, build};

/// Where a phone keeps its seat key in the browser's storage, apart from its name.
const SEAT_KEY_STORAGE: &str = "df-phone-seat-key";
/// Where a phone keeps a signed `#account_token=` in `sessionStorage` (keyed by session id)
/// across reloads until `PLAY_JOIN` seats the phone.
const ACCOUNT_TOKEN_STORAGE: &str = "df-phone-account-token";
/// The id of the room code field, read when Next is tapped.
const CODE_FIELD_ID: &str = "ph-join-code";
/// The page address's query key of the room code a join link carries.
const CODE_QUERY_KEY: &str = "code";
/// The page address's query key of the host key a host link carries.
const HOST_QUERY_KEY: &str = "host";
/// The page address's query key of an account grant token a sign-in link carries.
const ACCOUNT_TOKEN_QUERY_KEY: &str = "account_token";
/// What the player is told when the typed code is not six of the code's letters and digits.
const CODE_SHAPE_WORDS: &str = "A room code is six letters and digits, as on the screen.";
/// The join screens of this page.
struct SeatPage {
    machine: SeatMachine,
    key: String,
    layer: Element,
    drawn: Option<Option<JoinScreen>>,
    /// The look studio's change count when it was last drawn, while it shows.
    look_drawn: Option<u64>,
    /// The picture of the player's hero the lobby shows full screen, when one is open.
    viewing: Option<String>,
    /// The room code a new way in carries: the link's, or the one typed; cleared once consumed.
    code: Option<String>,
    /// The host key the page's link carried (`?host=` / `#host=`), cleared once claimed/refused.
    host_key: Option<String>,
    /// Account grant token read once from the page link (`?account_token=` / `#account_token=`)
    /// and cleared from memory once consumed.
    account_token: Option<String>,
    /// Whether the host seat was claimed with that key, or the host refused it: asked once.
    host_asked: bool,
    /// Why the last code was not taken.
    code_problem: Option<String>,
    /// The name last typed in the name field, kept while another screen (the code's) shows.
    name: Option<String>,
    /// The lobby step on its way to the host, until the seat's view after it is drawn.
    stepping: Option<LobbyStep>,
    /// The seat's last roll as Act first saw it, so a result clears with the next ask.
    roll_seen: RollSeen,
    /// True while a one-tap "Roll Initiative" battle launch request is in flight (`ALPHA-129`).
    initiative_rolling: bool,
    /// Last "Roll Initiative" launch failure message shown inside the Roll tab (`ALPHA-129`).
    initiative_error: Option<String>,
    /// Last observed `active_battle.is_some()` state so Roll tab refreshes when combat toggles.
    last_battle_active: bool,
    /// Last observed TV visual display mode so More -> Host controls refreshes when toggled.
    last_visual_mode: VisualDisplayMode,
    /// Interactive Phone `Clues` tab state (selection, delete confirm, undo, visual gallery).
    clue_ui: ClueTabUi,
    /// Last observed `tv.clues` board identity so live visual completions refresh the Clues tab.
    last_clue_board_id: Option<String>,
    /// The layer's listeners (and window `popstate`), kept as long as the page.
    _listeners: [Closure<dyn FnMut(Event)>; 8],
}

thread_local! {
    static SEAT: RefCell<Option<SeatPage>> = const { RefCell::new(None) };
    /// The actions sent whose fate is not known yet (on their way, sent again while the link is
    /// down, or answered unreadably): sending the same action again sends it with its `said` id,
    /// so the host does it once.
    static UNSETTLED: RefCell<Unsettled> = RefCell::new(Unsettled::default());
    /// Whether the unsettled actions kept in the session storage were read yet (once a load).
    static UNSETTLED_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a single in-app browser history guard entry is pushed so OS Back pops in-app first.
    static BROWSER_HISTORY_GUARD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// True while `watch_seat_grpc()` holds a live healthy `WatchSeat` stream so `run()`
    /// suppresses redundant 2s background REST polls.
    static WS_SEAT_HEALTHY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Last `(revision, story_lines, battle_active)` fingerprint synced to `pages::poll()` from
    /// `watch_seat_grpc()` so duplicate stream snapshots never trigger redundant REST page reads.
    static WS_LAST_PAGES_SYNC: std::cell::Cell<Option<(u64, usize, bool)>> =
        const { std::cell::Cell::new(None) };
}

/// Pushes a single non-URL-changing `history.pushState` guard entry whenever the phone enters a
/// navigable sub-view so pressing the mobile OS Back / swipe-back gesture pops one in-app state
/// instead of accidentally leaving `/s/<sid>/play`.
pub(super) fn sync_browser_history_guard(can_go_back: bool) {
    if !can_go_back || BROWSER_HISTORY_GUARD.get() {
        return;
    }
    if let Some(history) = web_sys::window().and_then(|window| window.history().ok())
        && history
            .push_state_with_url(&JsValue::from_str("df-phone-nav"), "", None)
            .is_ok()
    {
        BROWSER_HISTORY_GUARD.set(true);
    }
}

/// Whether the phone currently has any active in-app Back target (live play or lobby/setup).
fn current_can_go_back() -> bool {
    let lobby_state = SEAT.with(|cell| {
        let borrowed = cell.borrow();
        let page = borrowed.as_ref()?;
        if page.viewing.is_some() || page.clue_ui.inspecting.is_some() {
            return Some((true, false));
        }
        let in_live = page.machine.view().is_some_and(|view| view.story.is_some());
        if in_live {
            return Some((false, true));
        }
        let building = matches!(
            page.machine.state(),
            SeatState::Seated {
                seat,
                view: Some(view),
            } if super::pages::shows_build(seat, view)
        );
        Some((building || page.machine.can_go_back(), false))
    });
    match lobby_state {
        Some((true, _)) => true,
        Some((false, true)) => super::pages::can_go_back(),
        _ => false,
    }
}

/// Pops one in-app mobile navigation state in response to a browser `popstate` (OS Back) event.
fn handle_in_app_back() -> bool {
    let closed_viewer = with_seat(|page| {
        if page.viewing.is_some() {
            page.viewing = None;
            true
        } else {
            false
        }
    }) == Some(true);
    if closed_viewer {
        draw();
        return true;
    }
    let closed_clue_modal = with_seat(|page| {
        if page.clue_ui.inspecting.is_some() {
            page.clue_ui.inspecting = None;
            true
        } else {
            false
        }
    }) == Some(true);
    if closed_clue_modal {
        crate::phone_kit::draw::nav::refresh();
        return true;
    }
    if in_game() {
        return super::pages::pop_back();
    }
    enum LobbyBack {
        Build,
        HostBack,
        Creation,
        MachineBack,
        None,
    }
    let next = SEAT
        .with(|cell| {
            let borrowed = cell.borrow();
            let page = borrowed.as_ref()?;
            if let SeatState::Seated {
                seat,
                view: Some(view),
            } = page.machine.state()
                && super::pages::shows_build(seat, view)
            {
                return Some(LobbyBack::Build);
            }
            if page.machine.back_uses_host_choice() {
                return Some(LobbyBack::HostBack);
            }
            if matches!(page.machine.state(), SeatState::Creation { .. }) {
                return Some(LobbyBack::Creation);
            }
            if page.machine.can_go_back() {
                return Some(LobbyBack::MachineBack);
            }
            Some(LobbyBack::None)
        })
        .unwrap_or(LobbyBack::None);
    match next {
        LobbyBack::Build => super::pages::pop_build_back(),
        LobbyBack::HostBack => {
            spawn_local(on_tap(SeatTap::Host(HostChoice::Back)));
            true
        }
        LobbyBack::Creation => {
            back();
            true
        }
        LobbyBack::MachineBack => {
            apply(SeatEvent::Back);
            true
        }
        LobbyBack::None => false,
    }
}

fn on_popstate() {
    BROWSER_HISTORY_GUARD.set(false);
    if handle_in_app_back() {
        sync_browser_history_guard(current_can_go_back());
    }
}

/// Whether this phone currently holds the host seat.
pub(crate) fn is_host() -> bool {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|page| page.machine.is_host() || page.host_key.is_some())
    })
}

/// Whether this phone is currently in active gameplay (`view.story.is_some()`).
pub(crate) fn in_game() -> bool {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .is_some_and(|view| view.story.is_some())
    })
}

/// Builds the live Phone `Roll` tab's "Roll Initiative" CTA card model (`ALPHA-129`).
pub(crate) fn roll_initiative_card() -> Option<crate::phone_kit::roll::InitiativeCard> {
    use crate::phone_kit::roll::{InitiativeCard, InitiativeState};
    SEAT.with(|cell| {
        let borrowed = cell.borrow();
        let page = borrowed.as_ref()?;
        let view = page.machine.view()?;
        let live = view.story.is_some();
        let state = if view.active_battle.is_some() {
            InitiativeState::InBattle
        } else if page.initiative_rolling {
            InitiativeState::Rolling
        } else if let Some(error) = &page.initiative_error {
            InitiativeState::Failed(error.clone())
        } else {
            InitiativeState::Ready
        };
        InitiativeCard::for_live_play(live, &state)
    })
}

/// Builds the live Phone `Clues` tab presentation view from the shared TV clue board and
/// client-local interactive clue UI state (`ALPHA-125` / `ALPHA-126` / `ALPHA-135`).
pub(crate) fn clues_tab_view() -> CluesTabView {
    let (board, on_table) = super::state::try_with_app(|app| match app.shown.as_deref() {
        Some(Ok(fixture)) => (fixture.tv.clues.clone(), fixture.tv.shown_clue.clone()),
        _ => (None, None),
    })
    .unwrap_or_default();
    let ui = SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|page| page.clue_ui.clone())
            .unwrap_or_default()
    });
    build_clues_tab(board.as_ref(), on_table.as_deref(), &ui)
}

/// Active TV visual display mode reported by the host (defaults to `FullFrame`).
pub(crate) fn visual_mode() -> VisualDisplayMode {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .map(|view| view.visual_mode)
            .unwrap_or_default()
    })
}

/// Current session pool balance in micro-USD, if reported by the host.
pub(crate) fn session_pool_micro_usd() -> Option<u64> {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .and_then(|view| view.session_pool.as_ref())
            .map(|pool| pool.balance_micro_usd)
    })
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
fn clear_stored_account_token() {
    let key = account_token_storage_key();
    if let Some(storage) =
        web_sys::window().and_then(|window| window.session_storage().ok().flatten())
    {
        let _ = storage.remove_item(&key);
    }
}

fn saved_adventure_id(index: usize) -> Option<String> {
    SEAT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|page| page.machine.view())
            .and_then(|view| view.saved_adventures.get(index))
            .map(|save| save.id.clone())
    })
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
fn with_unsettled<R>(change: impl FnOnce(&mut Unsettled) -> R) -> R {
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
fn kept_seat_key(window: &Window) -> Result<String, JsValue> {
    let storage_key = match crate::path::current_session_id() {
        Some(session_id) => format!("{SEAT_KEY_STORAGE}:{session_id}"),
        None => SEAT_KEY_STORAGE.to_owned(),
    };
    kept_in_storage(window, &storage_key, "seat key", is_seat_key, || {
        new_seat_key(window)
    })
}

fn on_click(event: &Event) {
    if let Some((_, action)) = action_of(event) {
        dispatch(&action);
    }
}

/// Takes a tap's action: the look studio's, the lobby viewer's (the hero's pictures full screen,
/// from the lobby or the play screen's header), or a seat's. Returns whether it was one.
pub(super) fn dispatch(action: &str) -> bool {
    if super::look::on_action(action) {
        return true;
    }
    // The hero build's taps (`pages::build`), drawn on this layer over the lobby.
    if super::pages::dispatch(action) {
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

/// Typing in the look studio's name field.
fn on_input(event: &Event) {
    let Some(input) = event
        .target()
        .and_then(|target| target.dyn_into::<HtmlInputElement>().ok())
    else {
        return;
    };
    if input.id() == crate::look::studio::NAME_FIELD_ID {
        super::look::typed_name(input.value());
    }
}

/// A look studio slider let go: its action with the value it was left at.
fn on_change(event: &Event) {
    let Some((carrier, action)) = action_of(event) else {
        return;
    };
    if let Ok(input) = carrier.dyn_into::<HtmlInputElement>() {
        super::look::on_action(&format!("{action}:{}", input.value()));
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

fn handle_clue_tap(tap: ClueTap) {
    match tap {
        ClueTap::Inspect {
            clue_id,
            image_index,
        } => {
            with_seat(|page| {
                page.clue_ui.inspecting = Some((clue_id, image_index));
                page.clue_ui.problem = None;
            });
            sync_browser_history_guard(true);
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CloseInspect => {
            with_seat(|page| {
                page.clue_ui.inspecting = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::ShowOnTv(clue) => {
            spawn_local(send_show_clue(Some(clue)));
        }
        ClueTap::TakeOffTv => {
            spawn_local(send_show_clue(None));
        }
        ClueTap::ToggleSelect(clue_id) => {
            let typed_title = field_value_by_id(CLUE_COMBINE_TITLE_ID);
            with_seat(|page| {
                if let Some(title) = typed_title {
                    page.clue_ui.combine_title = title;
                }
                if let Some(pos) = page.clue_ui.selected.iter().position(|id| id == &clue_id) {
                    page.clue_ui.selected.remove(pos);
                } else {
                    page.clue_ui.selected.push(clue_id);
                }
                page.clue_ui.confirm_delete = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CancelCombine => {
            with_seat(|page| {
                page.clue_ui.selected.clear();
                page.clue_ui.combine_title.clear();
                page.clue_ui.problem = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CombineSelected => {
            let typed_title = field_value_by_id(CLUE_COMBINE_TITLE_ID);
            let req = with_seat(|page| {
                if page.clue_ui.busy || page.clue_ui.selected.len() < 2 {
                    return None;
                }
                if let Some(title) = typed_title {
                    page.clue_ui.combine_title = title;
                }
                page.clue_ui.busy = true;
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
                let trimmed = page.clue_ui.combine_title.trim();
                Some(ClueCombineRequest {
                    clue_ids: page.clue_ui.selected.clone(),
                    name: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                    detail: None,
                })
            })
            .flatten();
            if let Some(request) = req {
                crate::phone_kit::draw::nav::refresh();
                spawn_local(send_combine_clues(request));
            }
        }
        ClueTap::ConfirmDelete(clue_id) => {
            with_seat(|page| {
                page.clue_ui.confirm_delete = Some(clue_id);
                page.clue_ui.problem = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::CancelDelete => {
            with_seat(|page| {
                page.clue_ui.confirm_delete = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::Delete(clue_id) => {
            let title = super::state::try_with_app(|app| match app.shown.as_deref() {
                Some(Ok(fixture)) => fixture
                    .tv
                    .clues
                    .as_ref()
                    .and_then(|board| board.note(&clue_id))
                    .map(|note| note.name.clone()),
                _ => None,
            })
            .flatten()
            .unwrap_or_else(|| clue_id.clone());
            with_seat(|page| {
                page.clue_ui.confirm_delete = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
            });
            spawn_local(send_delete_clue(clue_id, title));
        }
        ClueTap::Restore(clue_id) => {
            with_seat(|page| {
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
            });
            spawn_local(send_restore_clue(clue_id));
        }
        ClueTap::DismissUndo => {
            with_seat(|page| {
                page.clue_ui.last_deleted = None;
            });
            crate::phone_kit::draw::nav::refresh();
        }
        ClueTap::Illustrate(clue_id) => {
            let started = with_seat(|page| {
                if page.clue_ui.illustrating.iter().any(|id| id == &clue_id) {
                    return false;
                }
                page.clue_ui.illustrating.push(clue_id.clone());
                page.clue_ui.problem = None;
                page.clue_ui.notice = None;
                true
            });
            if started == Some(true) {
                crate::phone_kit::draw::nav::refresh();
                spawn_local(send_illustrate_clue(clue_id));
            }
        }
    }
}

async fn send_show_clue(clue: Option<String>) {
    let action = match clue {
        Some(clue) => SeatAction::ShowClue { said: 0, clue },
        None => SeatAction::CloseClue { said: 0 },
    };
    let problem = match act(action, None).await {
        Ok(_) => None,
        Err(CallError::Refused(rejection)) => Some(if rejection.message.is_empty() {
            SEAT_TROUBLE_WORDS.to_owned()
        } else {
            rejection.message
        }),
        Err(_) => Some("The table could not be reached. Try again.".to_owned()),
    };
    with_seat(|page| page.clue_ui.problem = problem);
    super::frames::wake();
    crate::phone_kit::draw::nav::refresh();
}

async fn post_clue_json<B: Serialize, R: DeserializeOwned>(
    path: &str,
    body: &B,
) -> Result<R, String> {
    let Some(key) = seat_key() else {
        return Err(SEAT_TROUBLE_WORDS.to_owned());
    };
    let request = Call::post(path, body)
        .with_seat_key(&key)
        .within(WORK_REQUEST_TIMEOUT_MS);
    match crate::net::text(request).await {
        Ok(raw) => {
            seat_link_back();
            serde_json::from_str::<R>(&raw)
                .map_err(|_| "Unexpected response from table.".to_owned())
        }
        Err(error) => Err(battle_error_detail(&error)),
    }
}

async fn send_delete_clue(clue_id: String, title: String) {
    let answer = post_clue_json::<_, ClueDeleteReply>(
        PLAY_SEAT_CLUES_DELETE,
        &ClueDeleteRequest {
            clue_id: clue_id.clone(),
        },
    )
    .await;
    match answer {
        Ok(_) => {
            with_seat(|page| {
                page.clue_ui.selected.retain(|id| id != &clue_id);
                page.clue_ui.illustrating.retain(|id| id != &clue_id);
                if page
                    .clue_ui
                    .inspecting
                    .as_ref()
                    .is_some_and(|(id, _)| id == &clue_id)
                {
                    page.clue_ui.inspecting = None;
                }
                page.clue_ui.last_deleted = Some((clue_id, title));
                page.clue_ui.problem = None;
            });
            super::frames::wake();
            poll_once().await;
        }
        Err(message) => {
            with_seat(|page| page.clue_ui.problem = Some(message));
        }
    }
    crate::phone_kit::draw::nav::refresh();
}

async fn send_restore_clue(clue_id: String) {
    let answer = post_clue_json::<_, ClueRestoreReply>(
        PLAY_SEAT_CLUES_RESTORE,
        &ClueRestoreRequest { clue_id },
    )
    .await;
    match answer {
        Ok(reply) => {
            with_seat(|page| {
                page.clue_ui.last_deleted = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = Some(format!("Restored \"{}\".", reply.clue.name));
            });
            super::frames::wake();
            poll_once().await;
        }
        Err(message) => {
            with_seat(|page| page.clue_ui.problem = Some(message));
        }
    }
    crate::phone_kit::draw::nav::refresh();
}

async fn send_combine_clues(request: ClueCombineRequest) {
    let answer = post_clue_json::<_, ClueCombineReply>(PLAY_SEAT_CLUES_COMBINE, &request).await;
    match answer {
        Ok(reply) => {
            with_seat(|page| {
                page.clue_ui.busy = false;
                page.clue_ui.selected.clear();
                page.clue_ui.combine_title.clear();
                page.clue_ui.confirm_delete = None;
                page.clue_ui.problem = None;
                page.clue_ui.notice = Some(format!(
                    "Combined {} clues into \"{}\".",
                    reply.merged_count, reply.clue.name
                ));
            });
            super::frames::wake();
            poll_once().await;
        }
        Err(message) => {
            with_seat(|page| {
                page.clue_ui.busy = false;
                page.clue_ui.problem = Some(message);
            });
        }
    }
    crate::phone_kit::draw::nav::refresh();
}

async fn send_illustrate_clue(clue_id: String) {
    let answer = post_clue_json::<_, ClueIllustrateReply>(
        PLAY_SEAT_CLUES_ILLUSTRATE,
        &ClueIllustrateRequest {
            clue_id: clue_id.clone(),
        },
    )
    .await;
    match answer {
        Ok(_) => {
            with_seat(|page| {
                page.clue_ui.problem = None;
                page.clue_ui.notice =
                    Some("Developing visual evidence photograph — it will appear shortly.".into());
            });
            super::frames::wake();
        }
        Err(message) => {
            with_seat(|page| {
                page.clue_ui.illustrating.retain(|id| id != &clue_id);
                page.clue_ui.problem = Some(message);
            });
        }
    }
    crate::phone_kit::draw::nav::refresh();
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

fn battle_error_detail(error: &NetError) -> String {
    match error {
        NetError::Status { body, .. } => serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|value| {
                value
                    .get("error")
                    .or_else(|| value.get("message"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|msg| !msg.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| SEAT_TROUBLE_WORDS.to_owned()),
        NetError::TimedOut { .. } => {
            "Timed out starting the 3D battle. Check the battle server and try again.".to_owned()
        }
        _ => SEAT_TROUBLE_WORDS.to_owned(),
    }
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
                super::voice::show_refusal(&message);
            }
        }
    }
    poll_once().await;
    crate::phone_kit::draw::nav::refresh();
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

/// Reads `?code=`, `?host=`, and `?account_token=` (or their `#...` fragment equivalents) once
/// during phone boot, persists `#account_token` in `sessionStorage` keyed by `session_id` before
/// scrubbing so a mobile refresh on flaky Wi-Fi before `PLAY_JOIN` completes never loses it, and
/// immediately scrubs sensitive parameters from the browser address bar via `history.replaceState`.
fn take_and_scrub_url_secrets(window: &Window) -> (Option<String>, Option<String>, Option<String>) {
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
    let zoom = Closure::<dyn FnMut(Event)>::new(|event: Event| super::look::on_double_tap(&event));
    layer.add_event_listener_with_callback("dblclick", zoom.as_ref().unchecked_ref())?;
    let pressed = Closure::<dyn FnMut(Event)>::new(|event: Event| super::look::on_press(&event));
    layer.add_event_listener_with_callback("pointerdown", pressed.as_ref().unchecked_ref())?;
    let released = Closure::<dyn FnMut(Event)>::new(|event: Event| super::look::on_release(&event));
    layer.add_event_listener_with_callback("pointerup", released.as_ref().unchecked_ref())?;
    let popstate = Closure::<dyn FnMut(Event)>::new(|_: Event| on_popstate());
    window.add_event_listener_with_callback("popstate", popstate.as_ref().unchecked_ref())?;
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
            _listeners: [
                click, key_down, changed, typed, zoom, pressed, released, popstate,
            ],
        });
    });
    draw();
    spawn_local(run());
    Ok(())
}

fn with_seat<T>(act: impl FnOnce(&mut SeatPage) -> T) -> Option<T> {
    SEAT.with(|seat| seat.borrow_mut().as_mut().map(act))
}

/// The value of the name field now, if it is shown.
fn typed_name() -> Option<String> {
    field_value_by_id(NAME_FIELD_ID)
}

/// Whether the screen of `page` asks for the room code first: a new way in is chosen (or about to
/// be, with no seat to continue as) and no code or signed account grant is known.
fn needs_code(page: &SeatPage) -> bool {
    page.code.is_none()
        && page.account_token.is_none()
        && match page.machine.state() {
            SeatState::WhoAreYou => page.machine.returning().is_none(),
            SeatState::Guest | SeatState::Friend | SeatState::SigningIn { .. } => true,
            _ => false,
        }
}

/// The room code field, put in the code screen's body after its words.
fn code_field(document: &Document, drawn: &Element) -> Result<(), JsValue> {
    let Some(body) = drawn.query_selector(".ph-join-body")? else {
        return Ok(());
    };
    let label = element(document, "label", "ph-join-field")?;
    append(
        &label,
        &text_element(document, "span", "ph-join-field-label", "Code")?,
    )?;
    let input = element(document, "input", "ph-join-name")?;
    for (name, value) in [
        ("id", CODE_FIELD_ID),
        ("type", "text"),
        ("autocomplete", "off"),
        ("autocapitalize", "characters"),
        ("spellcheck", "false"),
        ("enterkeyhint", "go"),
        ("placeholder", "ABC234"),
    ] {
        input.set_attribute(name, value)?;
    }
    append(&label, &input)?;
    append(&body, &label)
}

/// Shows `shown` and hides `hidden`, so one screen (and its one scrolling body) is on the phone.
fn swap(shown: &Element, hidden: &Element) -> Result<(), JsValue> {
    hidden.set_attribute("hidden", "")?;
    shown.remove_attribute("hidden")
}

/// Draws the screen of the machine's state when it changed: a join screen in place of the phone
/// page, or the phone page once the seat's table has moved on from the lobby. The name a guest
/// typed is kept.
fn draw() {
    let typed = typed_name();
    let typed_code = input_by_id(CODE_FIELD_ID).map(|field| field.value());
    let result = with_seat(|page| -> Result<(), JsValue> {
        if typed.is_some() {
            page.name.clone_from(&typed);
        }
        let asks_code = needs_code(page);
        if !asks_code {
            super::qr_scan::stop();
        }
        let mut screen = if asks_code {
            Some(code_screen(&page.machine, page.code_problem.as_deref()))
        } else {
            screen_of(&page.machine)
        };
        // Friends and sign-in are the development host's stand-ins for accounts: a production host
        // has no approval to wait for and no accounts yet (#1848), so its phones are not offered
        // either.
        if !with_app(|app| app.dev_host == Some(true))
            && let Some(screen) = screen.as_mut()
        {
            screen
                .cards
                .retain(|card| !matches!(card.tap, SeatTap::Friend | SeatTap::SignIn));
        }
        if let (
            Some(picture),
            SeatState::Seated {
                view: Some(view), ..
            },
        ) = (page.viewing.as_deref(), page.machine.state())
        {
            // From the play screen's header the viewer opens over the play page, alone.
            screen.get_or_insert_with(JoinScreen::default).viewer = lobby_viewer(view, picture);
        }
        let document = crate::dom::document()?;
        let phone_page = document
            .get_element_by_id(ROOT_ID)
            .ok_or_else(|| JsValue::from_str("the page has no root"))?;
        // A locked-in hero not yet submitted builds over the lobby (`pages::build`).
        if let SeatState::Seated {
            seat,
            view: Some(view),
        } = page.machine.state()
            && super::pages::shows_build(seat, view)
        {
            let scene = page.machine.room().and_then(|room| room.picture.clone());
            super::pages::draw_build(&page.layer, scene.as_deref())?;
            let action = super::pages::build_back_action();
            crate::view::phone::sync_header_back_button(&document, &page.layer, Some(&action))?;
            sync_browser_history_guard(true);
            swap(&page.layer, &phone_page)?;
            page.drawn = None;
            page.look_drawn = None;
            return Ok(());
        }
        if let SeatState::Creation { seat } = page.machine.state() {
            let revision = super::look::revision();
            if page.drawn.as_ref() == Some(&screen) && page.look_drawn == Some(revision) {
                return Ok(());
            }
            let header = PhoneHeader {
                name: seat.name.clone(),
                subtitle: Some("Making your hero".to_owned()),
                portrait: None,
                hp: None,
            };
            let scene = page.machine.room().and_then(|room| room.picture.clone());
            super::look::draw_into(&page.layer, &header, scene.as_deref())?;
            let action = SeatTap::Back.action();
            crate::view::phone::sync_header_back_button(&document, &page.layer, Some(&action))?;
            sync_browser_history_guard(true);
            swap(&page.layer, &phone_page)?;
            page.drawn = Some(screen);
            page.look_drawn = Some(revision);
            return Ok(());
        }
        page.look_drawn = None;
        if page.drawn.as_ref() == Some(&screen) {
            return Ok(());
        }
        clear(&page.layer);
        match &screen {
            None => {
                swap(&phone_page, &page.layer)?;
                sync_browser_history_guard(super::pages::can_go_back() || page.viewing.is_some());
            }
            Some(join) => {
                let drawn = build(&document, join)?;
                if asks_code {
                    code_field(&document, &drawn)?;
                }
                let lobby_back = if asks_code {
                    None
                } else if page.machine.back_uses_host_choice() {
                    Some(SeatTap::Host(HostChoice::Back).action())
                } else if page.machine.can_go_back() {
                    Some(SeatTap::Back.action())
                } else {
                    None
                };
                crate::view::phone::sync_header_back_button(
                    &document,
                    &drawn,
                    lobby_back.as_deref(),
                )?;
                sync_browser_history_guard(lobby_back.is_some() || page.viewing.is_some());
                append(&page.layer, &drawn)?;
                swap(&page.layer, &phone_page)?;
            }
        }
        page.drawn = Some(screen);
        Ok(())
    });
    if let Some(Err(error)) = result {
        log_error(ErrorSource::Draw, &js_message(&error));
    }
    let kept_name = with_seat(|page| page.name.clone()).flatten();
    if let Some(name) = kept_name {
        set_field_value_by_id(NAME_FIELD_ID, &name);
    }
    if let (Some(code), Some(field)) = (typed_code, input_by_id(CODE_FIELD_ID)) {
        field.set_value(&code);
    }
}

fn input_by_id(id: &str) -> Option<HtmlInputElement> {
    let document = web_sys::window()?.document()?;
    document
        .get_element_by_id(id)?
        .dyn_into::<HtmlInputElement>()
        .ok()
}

fn field_value_by_id(id: &str) -> Option<String> {
    let element = web_sys::window()?.document()?.get_element_by_id(id)?;
    if let Ok(input) = element.clone().dyn_into::<HtmlInputElement>() {
        return Some(input.value());
    }
    js_sys::Reflect::get(&element, &"value".into())
        .ok()
        .and_then(|value| value.as_string())
}

fn set_field_value_by_id(id: &str, value: &str) {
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

/// Populates the room-code input from a scanned QR code and submits it immediately.
pub(super) async fn submit_scanned_code(code: String) {
    set_field_value_by_id(CODE_FIELD_ID, &code);
    enter_code().await;
}

/// Takes the code typed in the code field when the host says it is the table's
/// (`path::PLAY_JOIN_CODE`); else says why not: not a room code's shape, the host's refusal, or
/// that it did not reach the table.
async fn enter_code() {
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

/// The room code a new way in carries now (empty when none is known: the host refuses it).
fn code_now() -> String {
    with_seat(|page| page.code.clone())
        .flatten()
        .unwrap_or_default()
}

/// Applies `event` to the machine and draws what changed.
fn apply(event: SeatEvent) {
    change_machine(|machine| {
        machine.apply(event);
    });
}

/// Changes the machine and draws what changed. Entering `creation` opens the look studio; leaving
/// it lets the studio go.
fn change_machine(change: impl FnOnce(&mut SeatMachine)) {
    let creating = || {
        with_seat(|page| matches!(page.machine.state(), SeatState::Creation { .. }))
            .unwrap_or(false)
    };
    let was_creating = creating();
    with_seat(|page| change(&mut page.machine));
    let seated_now = with_seat(|page| {
        matches!(
            page.machine.state(),
            SeatState::Seated { .. } | SeatState::ChooseHero { .. } | SeatState::Creation { .. }
        )
    })
    .unwrap_or(false);
    if seated_now {
        clear_stored_account_token();
    }
    match (was_creating, creating()) {
        (false, true) => super::look::enter(),
        (true, false) => super::look::leave(),
        _ => {}
    }
    draw();
    follow_play();
}

/// The host restarted: what the phone follows is of the old run, so it asks the room, says hello
/// and reads its seat's view again, and only then draws: a phone whose key holds a seat (the host
/// seats it again by itself) goes straight back to its seated view, without the join screens in
/// between. A step that fails leaves the machine where it got to, and the poll loop goes on from
/// there.
pub(super) fn host_restarted() {
    if seat_key().is_none() {
        // Not a phone: there is no seat to follow.
        return;
    }
    spawn_local(async {
        let mut machine = SeatMachine::default();
        if let Ok(room) = get::<RoomReply>(PLAY_ROOM).await {
            machine.apply(SeatEvent::RoomLoaded(room));
        }
        if machine.poll() == Some(SeatPoll::Room)
            && let Ok(hello) = post::<_, HelloReply>(PLAY_HELLO, &HelloBody {}).await
        {
            machine.apply(SeatEvent::HelloAnswered(hello));
        }
        if machine.poll() == Some(SeatPoll::SeatView)
            && let Ok(view) = get::<SeatView>(PLAY_SEAT_VIEW).await
        {
            machine.apply(SeatEvent::ViewLoaded(Box::new(view)));
        }
        change_machine(|kept| *kept = machine);
    });
}

/// Draws the join layer again: the look studio changed.
pub(super) fn redraw() {
    draw();
}

/// Back from the look studio to the player's heroes.
pub(super) fn back() {
    apply(SeatEvent::Back);
    spawn_local(async {
        poll_once().await;
    });
}

/// Returns from the seated lobby or hero build review to the hero picker without leaving the table.
pub(super) fn switch_hero() {
    apply(SeatEvent::SwitchHero);
    spawn_local(async {
        poll_once().await;
    });
}

/// Reopens the look studio from a seated hero's build review.
pub(super) fn reopen_look() {
    apply(SeatEvent::MakeHero);
}

/// Puts the seat's live story and asks on the phone's play screen when they changed: the Story
/// page through the page's own redraw, the Act page in its slot.
fn follow_play() {
    let play = with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            view: Some(view), ..
        } => {
            let roll_current = page.roll_seen.still_current(view);
            play_of(view).map(|mut play| {
                if !roll_current {
                    play.act.last_roll = None;
                }
                play
            })
        }
        _ => None,
    })
    .flatten();
    let header = with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            view: Some(view), ..
        } => hero_header(view),
        _ => None,
    })
    .flatten();
    let header_changed = with_app_mut(|app| {
        if app.seat_header == header {
            return false;
        }
        app.seat_header = header;
        true
    });
    if header_changed {
        redraw_part(Part::PhoneHead);
    }
    let (changed, act_changed) = with_app_mut(|app| {
        if app.seat_play == play {
            return (false, false);
        }
        let act_changed =
            app.seat_play.as_ref().map(|play| &play.act) != play.as_ref().map(|play| &play.act);
        app.seat_play = play;
        app.reshow();
        (true, act_changed)
    });
    if changed {
        render();
        super::voice::refresh();
        super::pages::on_story_updated();
    }
    if act_changed {
        redraw_part(Part::PhoneChoices);
        redraw_part(Part::PhoneNarration);
    }
    sync_phone_battle_overlay();
    sync_host_table_bar();
    let clue_board_id = super::state::try_with_app(|app| match app.shown.as_deref() {
        Some(Ok(fixture)) => fixture
            .tv
            .clues
            .as_ref()
            .map(crate::clues::ClueBoard::board_identity),
        _ => None,
    })
    .flatten();
    let battle_or_clues_changed = with_seat(|page| {
        let mut needs_refresh = false;
        let active = page
            .machine
            .view()
            .is_some_and(|view| view.active_battle.is_some());
        if page.last_battle_active != active {
            page.last_battle_active = active;
            if active {
                page.initiative_rolling = false;
                page.initiative_error = None;
            }
            needs_refresh = true;
        }
        let current_visual_mode = page
            .machine
            .view()
            .map(|view| view.visual_mode)
            .unwrap_or_default();
        if page.last_visual_mode != current_visual_mode {
            page.last_visual_mode = current_visual_mode;
            needs_refresh = true;
        }
        if page.last_clue_board_id != clue_board_id {
            page.last_clue_board_id = clue_board_id;
            page.clue_ui.illustrating.clear();
            needs_refresh = true;
        }
        needs_refresh
    });
    if battle_or_clues_changed == Some(true) {
        crate::phone_kit::draw::nav::refresh();
    }
}

/// Keeps a compact collapsible Host Controls drawer on Seat 1's phone during active play so the
/// host can launch/end a 3D tactical battle, skip an AFK player's turn, or kick a dropped seat
/// without leaving their phone.
fn sync_host_table_bar() {
    struct HostOtherSeat {
        seat: u64,
        name: String,
        present: bool,
    }
    struct HostBarState {
        battle_active: bool,
        visual_mode: VisualDisplayMode,
        others: Vec<HostOtherSeat>,
    }

    let host_state = with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            view: Some(view), ..
        } if view.is_host && view.stage == crate::seat::wire::TableStage::Playing => {
            let others = view
                .players
                .iter()
                .filter(|player| !player.you && player.seat != 0)
                .map(|player| HostOtherSeat {
                    seat: player.seat,
                    name: player.name.clone(),
                    present: player.present,
                })
                .collect();
            Some(HostBarState {
                battle_active: view.active_battle.is_some(),
                visual_mode: view.visual_mode,
                others,
            })
        }
        _ => None,
    })
    .flatten();

    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let existing = document.get_element_by_id("phone-host-controls");
    let Some(HostBarState {
        battle_active,
        visual_mode,
        others,
    }) = host_state
    else {
        if let Some(node) = existing {
            node.remove();
        }
        return;
    };

    let sig = format!(
        "battle:{battle_active}|visual:{}|{}",
        visual_mode.key(),
        others
            .iter()
            .map(|other| format!("{}:{}:{}", other.seat, other.name, other.present))
            .collect::<Vec<_>>()
            .join("|")
    );
    let was_open = existing
        .as_ref()
        .is_some_and(|node| node.has_attribute("open"));
    if let Some(node) = existing {
        if node.get_attribute("data-sig").as_deref() == Some(sig.as_str()) {
            return;
        }
        node.remove();
    }

    let Ok(details) = document.create_element("details") else {
        return;
    };
    let _ = details.set_attribute("id", "phone-host-controls");
    let _ = details.set_attribute("class", "phone-host-controls");
    let _ = details.set_attribute("data-sig", &sig);
    if was_open {
        let _ = details.set_attribute("open", "");
    }
    if let Ok(summary) = document.create_element("summary") {
        let _ = summary.set_attribute("class", "phone-host-summary");
        let summary_text = if others.is_empty() {
            "Host".to_owned()
        } else {
            format!("Host · {} players", others.len() + 1)
        };
        summary.set_text_content(Some(&summary_text));
        let _ = details.append_child(&summary);
    }
    if let Ok(list) = document.create_element("div") {
        let _ = list.set_attribute("class", "phone-host-list");
        if let Ok(row) = document.create_element("div") {
            let _ = row.set_attribute("class", "phone-host-row phone-host-row-stack");
            if let Ok(label) = document.create_element("span") {
                let _ = label.set_attribute("class", "phone-host-name");
                label.set_text_content(Some("TV display mode"));
                let _ = row.append_child(&label);
            }
            if let Ok(seg) = document.create_element("div") {
                let _ = seg.set_attribute("class", "phone-host-segmented");
                let _ = seg.set_attribute("role", "group");
                let _ = seg.set_attribute("aria-label", "TV display mode");
                for option in VisualDisplayMode::ALL {
                    if let Ok(pill) = document.create_element("button") {
                        let active = option == visual_mode;
                        let class = if active {
                            "phone-host-seg-pill phone-host-seg-pill-active"
                        } else {
                            "phone-host-seg-pill"
                        };
                        let _ = pill.set_attribute("type", "button");
                        let _ = pill.set_attribute("class", class);
                        let _ = pill
                            .set_attribute("aria-pressed", if active { "true" } else { "false" });
                        let _ = pill
                            .set_attribute("data-action", &SeatTap::VisualMode(option).action());
                        pill.set_text_content(Some(option.short_label()));
                        let _ = seg.append_child(&pill);
                    }
                }
                let _ = row.append_child(&seg);
            }
            let _ = list.append_child(&row);
        }
        if let Ok(row) = document.create_element("div") {
            let _ = row.set_attribute("class", "phone-host-row");
            if let Ok(label) = document.create_element("span") {
                let _ = label.set_attribute("class", "phone-host-name");
                label.set_text_content(Some("3D Tactical Battle"));
                let _ = row.append_child(&label);
            }
            if let Ok(actions) = document.create_element("div") {
                let _ = actions.set_attribute("class", "phone-host-actions");
                if let Ok(battle_btn) = document.create_element("button") {
                    let _ = battle_btn.set_attribute("type", "button");
                    if battle_active {
                        let _ = battle_btn
                            .set_attribute("class", "phone-host-btn phone-host-btn-danger");
                        let _ = battle_btn
                            .set_attribute("data-action", &SeatTap::HostBattleFinish.action());
                        battle_btn.set_text_content(Some("End 3D battle"));
                    } else {
                        let _ = battle_btn.set_attribute("class", "phone-host-btn");
                        let _ = battle_btn
                            .set_attribute("data-action", &SeatTap::HostBattleLaunch.action());
                        battle_btn.set_text_content(Some("Launch 3D battle"));
                    }
                    let _ = actions.append_child(&battle_btn);
                }
                let _ = row.append_child(&actions);
            }
            let _ = list.append_child(&row);
        }
        for HostOtherSeat {
            seat,
            name,
            present,
        } in &others
        {
            let Ok(row) = document.create_element("div") else {
                continue;
            };
            let _ = row.set_attribute("class", "phone-host-row");
            if let Ok(label) = document.create_element("span") {
                let _ = label.set_attribute("class", "phone-host-name");
                let suffix = if *present { "" } else { " (away)" };
                label.set_text_content(Some(&format!("Seat {seat} · {name}{suffix}")));
                let _ = row.append_child(&label);
            }
            if let Ok(actions) = document.create_element("div") {
                let _ = actions.set_attribute("class", "phone-host-actions");
                if let Ok(skip_btn) = document.create_element("button") {
                    let _ = skip_btn.set_attribute("type", "button");
                    let _ = skip_btn.set_attribute("class", "phone-host-btn");
                    let _ =
                        skip_btn.set_attribute("data-action", &SeatTap::HostSkip(*seat).action());
                    skip_btn.set_text_content(Some("Skip turn"));
                    let _ = actions.append_child(&skip_btn);
                }
                if let Ok(kick_btn) = document.create_element("button") {
                    let _ = kick_btn.set_attribute("type", "button");
                    let _ = kick_btn.set_attribute("class", "phone-host-btn phone-host-btn-danger");
                    let _ =
                        kick_btn.set_attribute("data-action", &SeatTap::HostKick(*seat).action());
                    kick_btn.set_text_content(Some("Kick"));
                    let _ = actions.append_child(&kick_btn);
                }
                let _ = row.append_child(&actions);
            }
            let _ = list.append_child(&row);
        }
        let _ = details.append_child(&list);
    }
    let handler = Closure::<dyn Fn(web_sys::Event)>::new(|event: web_sys::Event| {
        let Some(target) = event.target() else {
            return;
        };
        let Ok(el) = target.dyn_into::<Element>() else {
            return;
        };
        if let Ok(Some(button)) = el.closest("[data-action]")
            && let Some(action) = button.get_attribute("data-action")
        {
            event.prevent_default();
            let _ = on_action(&action);
        }
    });
    let _ = details.add_event_listener_with_callback("click", handler.as_ref().unchecked_ref());
    handler.forget();
    if let Some(body) = document.body() {
        let _ = body.append_child(&details);
    }
}

/// Keeps a persistent full-viewport 3D battle handset iframe mounted on the phone while the table
/// is inside an active 3D tactical encounter, and removes it cleanly when combat finishes.
fn sync_phone_battle_overlay() {
    let battle_state = with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            view: Some(view), ..
        } => view
            .active_battle
            .clone()
            .map(|battle| (battle, view.is_host)),
        _ => None,
    })
    .flatten();
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let existing = document.get_element_by_id("phone-battle-overlay");
    let Some((battle, is_host)) = battle_state else {
        if let Some(node) = existing {
            node.remove();
        }
        return;
    };
    let Some(src) = crate::scene_apply::safe_battle_phone_iframe_src(&battle) else {
        if let Some(node) = existing {
            node.remove();
        }
        return;
    };
    let host_flag = if is_host { "1" } else { "0" };
    if let Some(node) = existing {
        if node.get_attribute("data-src").as_deref() == Some(src.as_str())
            && node.get_attribute("data-host").as_deref() == Some(host_flag)
        {
            return;
        }
        node.remove();
    }
    let Ok(overlay) = document.create_element("div") else {
        return;
    };
    let _ = overlay.set_attribute("id", "phone-battle-overlay");
    let _ = overlay.set_attribute("class", "phone-battle-overlay");
    let _ = overlay.set_attribute("data-src", &src);
    let _ = overlay.set_attribute("data-host", host_flag);
    let _ = overlay.set_attribute("data-battle-level", &battle.level);
    let Ok(frame) = document.create_element("iframe") else {
        return;
    };
    let _ = frame.set_attribute("class", "phone-battle-frame");
    let _ = frame.set_attribute("src", &src);
    let _ = frame.set_attribute("title", &battle.title);
    let _ = frame.set_attribute("allow", "autoplay");
    let _ = overlay.append_child(&frame);
    if is_host && let Ok(exit_btn) = document.create_element("button") {
        let _ = exit_btn.set_attribute("type", "button");
        let _ = exit_btn.set_attribute("id", "phone-battle-host-exit");
        let _ = exit_btn.set_attribute("class", "phone-host-btn phone-host-btn-danger");
        let _ = exit_btn.set_attribute(
            "style",
            "position:fixed;top:8px;right:8px;z-index:970;box-shadow:0 4px 16px rgba(0,0,0,0.55);",
        );
        let _ = exit_btn.set_attribute("data-action", &SeatTap::HostBattleFinish.action());
        exit_btn.set_text_content(Some("Return to tabletop"));
        let handler = Closure::<dyn Fn(web_sys::Event)>::new(|event: web_sys::Event| {
            event.prevent_default();
            let _ = on_action(&SeatTap::HostBattleFinish.action());
        });
        let _ =
            exit_btn.add_event_listener_with_callback("click", handler.as_ref().unchecked_ref());
        handler.forget();
        let _ = overlay.append_child(&exit_btn);
    }
    if let Some(body) = document.body() {
        let _ = body.append_child(&overlay);
    }
}

/// Says `line` as the seat's character, as written, to the character `to` of the shown scene when
/// one is named: the answer to what the table asks it, or talk of its own (`kind`). A suggested
/// card's line carries the thing the card is about (`thing`, its id), a typed line none. Why it
/// was not taken, when it was not (`player_words` says it to the player).
///
/// Each draft has its own `said` id. A draft sent again after an answer that never came (the same
/// words, to the same character, of the same kind and card) is sent with the same body and id, so
/// the host answers it as before and the character says it once; a new draft gets a new id.
pub async fn say(
    line: &str,
    to: Option<String>,
    kind: SayKind,
    thing: Option<String>,
) -> Result<(), CallError<SeatErrorKind>> {
    // An answer names the ask the phone shows, so one to an ask the table has replaced is refused
    // (`stale_ask`), never taken as the next ask's answer.
    let action = match kind {
        SayKind::Answer => SeatAction::Answer {
            said: 0,
            ask: with_seat(|page| match page.machine.state() {
                SeatState::Seated {
                    view: Some(view), ..
                } => view.ask.as_ref().map(|asked| asked.id),
                _ => None,
            })
            .flatten(),
            text: line.to_owned(),
            to,
            thing,
        },
        SayKind::Talk => SeatAction::Talk {
            said: 0,
            text: line.to_owned(),
            to,
        },
    };
    let said = act(action, None).await;
    // What the table asks next (or that it asks nothing now) shows at once.
    poll_once().await;
    said.map(|_| ()).map_err(seat_error)
}

/// Does `action` as this seat (`path::PLAY_SEAT_ACTION`), within `timeout_ms` when it may wait
/// on work: what it came to, or why not. The action gets a new `said` id, but an action equal to
/// one whose answer has not come gets that one's id, so the host does it once.
///
/// An action that did not reach the host, whose answer was lost on the way, or that the host is
/// still doing (`in_flight`) is sent again with the same id after the backoff's wait, or at once
/// when the link is back (`frames::wake`), until the host answers it: a tap made while the link is
/// down is never dropped, and the link line says why it waits. Done or refused (but for the
/// table's own refusal, `settles`), it is settled; an answer that cannot be read, or a request
/// that cannot be made, is returned as it is and the action stays unsettled for a tap again.
pub(super) async fn act(
    action: SeatAction,
    timeout_ms: Option<u64>,
) -> Result<SeatOutcome, CallError<SeatActionErrorKind>> {
    let action = with_unsettled(|unsettled| unsettled.take_up(&action, new_said_id()));
    let mut failures = 0_u32;
    loop {
        let request = Call::post(PLAY_SEAT_ACTION, &action);
        let request = match timeout_ms {
            Some(timeout_ms) => request.within(timeout_ms),
            None => request,
        };
        let answer = seat_call::<SeatOutcome, SeatActionErrorKind>(request).await;
        if !answer_lost(&answer) {
            if settles(&answer) {
                with_unsettled(|unsettled| unsettled.settle(action.said()));
            }
            return answer;
        }
        failures = failures.saturating_add(1);
        wait_or_wake(retry_delay_ms(failures)).await;
    }
}

/// Whether the host's answer ends the action: done, or refused for good. The table's own refusal
/// (`Engine`) does not: it is also what a held or revoked seat is answered, an action the table may
/// already have done, so the next tap of the same action is sent again with the same id and the
/// host answers it from what it did, never does it twice.
fn settles(answer: &Result<SeatOutcome, CallError<SeatActionErrorKind>>) -> bool {
    match answer {
        Ok(_) => true,
        Err(CallError::Refused(rejection)) => {
            // `store_unconfirmed`: the purchase may have landed, so the next tap of the same
            // action keeps its `said` id and the host answers it from its receipt.
            !matches!(
                rejection.kind,
                Some(SeatActionErrorKind::Seat(SeatErrorKind::Engine))
                    | Some(SeatActionErrorKind::Pages(PagesErrorKind::StoreUnconfirmed))
            )
        }
        _ => false,
    }
}

/// Whether an action's answer never came, so it is sent again: the request did not reach the
/// host, no whole answer came back, or the host is still doing it (`in_flight`).
fn answer_lost(answer: &Result<SeatOutcome, CallError<SeatActionErrorKind>>) -> bool {
    match answer {
        Err(CallError::Net(
            NetError::Unreachable { .. }
            | NetError::TimedOut { .. }
            | NetError::NotAResponse { .. }
            | NetError::Unreadable { .. },
        )) => true,
        Err(CallError::Refused(rejection)) => {
            rejection.kind == Some(SeatActionErrorKind::Seat(SeatErrorKind::InFlight))
        }
        _ => false,
    }
}

/// An action's refusal as the seat routes word it.
pub(super) fn seat_error(error: CallError<SeatActionErrorKind>) -> CallError<SeatErrorKind> {
    match error {
        CallError::Refused(rejection) => CallError::Refused(Rejection {
            kind: rejection.kind.and_then(SeatActionErrorKind::seat),
            message: rejection.message,
        }),
        CallError::Net(error) => CallError::Net(error),
        CallError::Unreadable { address, cause } => CallError::Unreadable { address, cause },
        CallError::Unwritable { address, cause } => CallError::Unwritable { address, cause },
    }
}

/// The part of an action's outcome the caller asked for, or the outcome as unreadable when the
/// host answered with another kind.
pub(super) fn outcome<T, K>(
    answer: Result<SeatOutcome, CallError<K>>,
    pick: impl FnOnce(SeatOutcome) -> Option<T>,
) -> Result<T, CallError<K>> {
    let outcome = answer?;
    let what = format!("{outcome:?}");
    pick(outcome).ok_or(CallError::Unreadable {
        address: PLAY_SEAT_ACTION.to_owned(),
        cause: format!("another outcome than asked: {what}"),
    })
}

/// A new draft's `said` id: 64 random bits, so two drafts of one seat never share one.
fn new_said_id() -> u64 {
    // The time in the high bits, so the host can tell an old action from a new one; the rest is
    // random, so two taps in one millisecond are two actions.
    let now_ms = js_sys::Date::now() as u64;
    let random = (u64::from(super::random_bits()) << 32) | u64::from(super::random_bits());
    (now_ms << SAID_TIME_SHIFT) | (random & ((1 << SAID_TIME_SHIFT) - 1))
}

/// A seat refusal that came through another route (the look studio's): the machine follows it as
/// it follows the seat routes' own, so a key the host lost goes back to "Who are you?".
pub(super) fn seat_refused(kind: SeatErrorKind) {
    apply(SeatEvent::Refused {
        kind: Some(kind),
        message: refusal_words(Some(kind)),
    });
}

/// The player's words for a refusal of kind `kind` (the host's own sentence stays in the log).
pub(super) fn refusal_words(kind: Option<SeatErrorKind>) -> String {
    kind.map_or(SEAT_TROUBLE_WORDS, SeatErrorKind::player_words)
        .to_owned()
}

/// What the player is told when a seat route gave no value: the words for the host's refusal, or
/// that it did not reach the table.
pub(super) fn player_words(error: &CallError<SeatErrorKind>) -> String {
    match error {
        CallError::Refused(rejection) => refusal_words(rejection.kind),
        CallError::Net(_) | CallError::Unreadable { .. } | CallError::Unwritable { .. } => {
            SEAT_TROUBLE_WORDS.to_owned()
        }
    }
}

/// Asks a seat route (or a look route) as this phone's seat key: the value, or why not, noted with
/// its address. An ask that did not reach the host shows the link line; any answer ends it.
pub(super) async fn seat_call<T: DeserializeOwned, K: ErrorTag>(
    request: Call<'_>,
) -> Result<T, CallError<K>> {
    let address = request.address().to_owned();
    let Some(key) = seat_key() else {
        return Err(CallError::Unwritable {
            address,
            cause: "the phone has no seat key".to_owned(),
        });
    };
    let answer = call(request.with_seat_key(&key)).await;
    match &answer {
        Ok(_) => seat_link_back(),
        Err(CallError::Net(error)) => {
            log_error(ErrorSource::Net, &error.to_string());
            seat_link_lost(error.clone());
        }
        Err(error) => {
            seat_link_back();
            log_error(ErrorSource::Net, &format!("{address}: {error}"));
        }
    }
    answer
}

pub(super) fn seat_key() -> Option<String> {
    with_seat(|page| page.key.clone())
}

/// The seat's latest view, while the phone is seated and has one.
pub(super) fn seat_view() -> Option<SeatView> {
    with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            view: Some(view), ..
        } => Some(view.as_ref().clone()),
        _ => None,
    })
    .flatten()
}

/// Reads the seat route at `address`.
pub(super) async fn get<T: DeserializeOwned>(address: &str) -> Result<T, CallError<SeatErrorKind>> {
    seat_call(Call::get(address)).await
}

/// Posts `body` to the seat route at `address`.
pub(super) async fn post<Body: Serialize, T: DeserializeOwned>(
    address: &str,
    body: &Body,
) -> Result<T, CallError<SeatErrorKind>> {
    seat_call(Call::post(address, body)).await
}

/// Applies a value as `event`, or the refusal in the player's words. `false` when the ask failed.
fn settle<T>(
    answer: Result<T, CallError<SeatErrorKind>>,
    event: impl FnOnce(T) -> SeatEvent,
) -> bool {
    match answer {
        Ok(value) => apply(event(value)),
        Err(CallError::Refused(rejection)) => apply(SeatEvent::Refused {
            kind: rejection.kind,
            message: refusal_words(rejection.kind),
        }),
        Err(CallError::Net(_) | CallError::Unreadable { .. } | CallError::Unwritable { .. }) => {
            return false;
        }
    }
    true
}

/// The body of `PLAY_HELLO`: nothing but the key in its header.
#[derive(Serialize)]
struct HelloBody {}

/// Asks the host what the machine's state needs. `false` when the ask failed.
async fn poll_once() -> bool {
    match with_seat(|page| page.machine.poll()).flatten() {
        Some(SeatPoll::Room) => {
            if !settle(get::<RoomReply>(PLAY_ROOM).await, SeatEvent::RoomLoaded) {
                return false;
            }
            let still_in_room = with_seat(|page| page.machine.poll() == Some(SeatPoll::Room));
            if still_in_room != Some(true) {
                return true;
            }
            let hello = post::<_, HelloReply>(PLAY_HELLO, &HelloBody {}).await;
            let settled = settle(hello, SeatEvent::HelloAnswered);
            // When launched from `/app/dashboard` with a signed `#account_token=DFACCT1:...`,
            // automatically join this session without asking the user to paste tokens or codes.
            let auto_token = with_seat(|page| {
                matches!(page.machine.state(), SeatState::WhoAreYou)
                    .then(|| page.account_token.clone())
                    .flatten()
            })
            .flatten();
            if let Some(token) = auto_token {
                join(&JoinRequest::Account {
                    code: code_now(),
                    token: Some(token),
                })
                .await;
            }
            settled
        }
        Some(SeatPoll::JoinStatus) => settle(
            get::<JoinStatus>(PLAY_JOIN_STATUS).await,
            SeatEvent::JoinAnswered,
        ),
        Some(SeatPoll::Heroes) => settle(get::<HeroesReply>(PLAY_HEROES).await, |reply| {
            SeatEvent::HeroesLoaded(reply.heroes)
        }),
        Some(SeatPoll::SeatView) => {
            let viewed = settle(get::<SeatView>(PLAY_SEAT_VIEW).await, |v| {
                SeatEvent::ViewLoaded(Box::new(v))
            });
            sync_seat_side_pages().await;
            viewed
        }
        None => true,
    }
}

fn is_document_hidden() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .is_some_and(|document| document.hidden())
}

async fn sync_seat_side_pages() {
    if seat_view().is_some_and(|view| view.story.is_some()) {
        super::pages::poll().await;
    }
    let building = with_seat(|page| match page.machine.state() {
        SeatState::Seated {
            seat,
            view: Some(view),
        } => super::pages::may_build(seat, view),
        _ => false,
    });
    if building == Some(true) {
        super::pages::poll_build().await;
    }
}

/// Streams `SeatView` updates over gRPC-over-WebSocket (`PlaygroundService.WatchSeat`) while the
/// phone is seated, pushing real-time updates without waiting for the HTTP poll timer. While the
/// stream is live and healthy (`WS_SEAT_HEALTHY`), `run()` suppresses redundant 2s background REST
/// polling and automatically falls back whenever this stream disconnects.
async fn watch_seat_grpc() {
    let mut ws_failures = 0_u32;
    loop {
        let ready = with_seat(|page| {
            (page.machine.poll() == Some(SeatPoll::SeatView)).then(|| page.key.clone())
        })
        .flatten();
        let Some(key) = ready else {
            if WS_SEAT_HEALTHY.replace(false) {
                WS_LAST_PAGES_SYNC.set(None);
                wake();
            }
            ws_failures = 0;
            gloo_timers::future::TimeoutFuture::new(500).await;
            continue;
        };
        let url = web_sys::window().and_then(|w| {
            let loc = w.location();
            let proto = loc.protocol().ok()?;
            let host = loc.host().ok()?;
            let scheme = if proto == "https:" { "wss" } else { "ws" };
            let path = crate::path::scoped_path("/playground/grpc");
            Some(format!("{scheme}://{host}{path}"))
        });
        let mut received_message = false;
        if let Some(url) = url
            && let Ok((_conn, channel)) = df_rpc_bridge::BrowserConnection::connect(&url).await
        {
            let mut client =
                df_protocol::playground::playground_service_client::PlaygroundServiceClient::new(
                    channel,
                )
                .max_decoding_message_size(4 * 1024 * 1024)
                .max_encoding_message_size(4 * 1024 * 1024);
            if let Ok(response) = client
                .watch_seat(df_protocol::playground::WatchSeatRequest { seat_key: key })
                .await
            {
                WS_SEAT_HEALTHY.set(true);
                let mut stream = response.into_inner();
                while let Ok(Some(event)) = stream.message().await {
                    received_message = true;
                    ws_failures = 0;
                    #[derive(serde::Deserialize)]
                    struct StreamMediaLinks {
                        #[serde(default)]
                        media_links: Option<String>,
                    }
                    if let Ok(extra) =
                        serde_json::from_slice::<StreamMediaLinks>(&event.seat_view_json)
                        && let Some(links) = extra.media_links.as_deref()
                    {
                        crate::path::remember_media_links(links);
                    }
                    if let Ok(view) = serde_json::from_slice::<SeatView>(&event.seat_view_json) {
                        let fingerprint = (
                            view.revision,
                            view.story.as_ref().map_or(0, |story| story.lines.len()),
                            view.active_battle.is_some(),
                        );
                        apply(SeatEvent::ViewLoaded(Box::new(view)));
                        if WS_LAST_PAGES_SYNC.get() != Some(fingerprint) {
                            WS_LAST_PAGES_SYNC.set(Some(fingerprint));
                            sync_seat_side_pages().await;
                        }
                    }
                }
            }
        }
        let was_healthy = WS_SEAT_HEALTHY.replace(false);
        WS_LAST_PAGES_SYNC.set(None);
        if was_healthy {
            // Stream disconnected: wake `run()` immediately so REST fallback resumes without delay.
            wake();
        }
        ws_failures = if received_message {
            1
        } else {
            ws_failures.saturating_add(1)
        };
        wait_or_wake(retry_delay_ms(ws_failures)).await;
    }
}

/// Polls the host when needed, suppressing redundant 2s REST polls while `watch_seat_grpc()` is
/// live and healthy, slowing fallback polls while `document.hidden == true`, and resyncing
/// immediately when woken (`visibilitychange` -> visible, `online`, or stream disconnect).
async fn run() {
    spawn_local(watch_seat_grpc());
    let mut failures = 0_u32;
    let mut woken = false;
    loop {
        claim_host().await;
        let poll_kind = with_seat(|page| page.machine.poll()).flatten();
        let has_poll = poll_kind.is_some();
        let polling_seat_view = poll_kind == Some(SeatPoll::SeatView);
        let grpc_healthy = WS_SEAT_HEALTHY.get();
        let hidden = is_document_hidden();
        let decision =
            seat_background_poll_decision(has_poll, polling_seat_view, grpc_healthy, hidden, woken);
        if decision == SeatPollDecision::Poll {
            failures = if poll_once().await {
                0
            } else {
                failures.saturating_add(1)
            };
        }
        let poll_kind_after = with_seat(|page| page.machine.poll()).flatten();
        let wait_ms = seat_poll_wait_ms(
            poll_kind_after == Some(SeatPoll::SeatView),
            WS_SEAT_HEALTHY.get(),
            is_document_hidden(),
            retry_delay_ms(failures),
        );
        woken = wait_or_wake(wait_ms).await;
        if woken {
            failures = 0;
        }
    }
}

/// Once the phone holds a seat and its link carried a host key, claims the host seat with it
/// (`path::PLAY_SEAT_HOST`). The host's refusal shows as any seat refusal does; a claim that did
/// not reach the host is asked again with the next poll.
async fn claim_host() {
    let key = with_seat(|page| {
        let seated = matches!(
            page.machine.state(),
            SeatState::ChooseHero { .. } | SeatState::Creation { .. } | SeatState::Seated { .. }
        );
        if seated && !page.host_asked {
            page.host_key.clone()
        } else {
            None
        }
    })
    .flatten();
    let Some(key) = key else {
        return;
    };
    match post::<_, HostClaimReply>(PLAY_SEAT_HOST, &HostClaimRequest { key }).await {
        Ok(HostClaimReply {}) => {
            with_seat(|page| {
                page.host_asked = true;
                page.host_key = None;
            });
        }
        Err(CallError::Refused(rejection)) => {
            with_seat(|page| {
                page.host_asked = true;
                page.host_key = None;
            });
            apply(SeatEvent::Refused {
                kind: rejection.kind,
                message: refusal_words(rejection.kind),
            });
        }
        Err(CallError::Net(_) | CallError::Unreadable { .. } | CallError::Unwritable { .. }) => {}
    }
}

/// Asks for a seat the way `request` says. A code the host refuses is forgotten, and the code
/// screen asks again with the reason. Consumed join secrets (`code`, `account_token`) are cleared
/// from memory once the request settles.
async fn join(request: &JoinRequest) {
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

async fn on_tap(tap: SeatTap) {
    match tap {
        SeatTap::Continue => join(&JoinRequest::Returning).await,
        SeatTap::Guest => apply(SeatEvent::ChoseGuest),
        SeatTap::Friend => apply(SeatEvent::ChoseFriend),
        SeatTap::SignIn => {
            apply(SeatEvent::ChoseSignIn);
            let token = with_seat(|page| page.account_token.clone())
                .flatten()
                .or_else(|| {
                    typed_name()
                        .map(|text| text.trim().to_owned())
                        .filter(|text| !text.is_empty())
                });
            join(&JoinRequest::Account {
                code: code_now(),
                token,
            })
            .await;
        }
        SeatTap::Back => {
            apply(SeatEvent::Back);
            if with_seat(|page| page.machine.poll() == Some(SeatPoll::Heroes)) == Some(true) {
                poll_once().await;
            }
        }
        SeatTap::JoinGuest => {
            let name = typed_name().unwrap_or_default().trim().to_owned();
            join(&JoinRequest::Guest {
                name,
                code: code_now(),
            })
            .await;
        }
        SeatTap::PickFriend(profile) => {
            join(&JoinRequest::Friend {
                profile,
                code: code_now(),
            })
            .await;
        }
        SeatTap::EnterCode => enter_code().await,
        SeatTap::ScanQr => super::qr_scan::start(),
        SeatTap::CancelScanQr => super::qr_scan::stop(),
        SeatTap::RoomPrivacy(private) => {
            let answer =
                post::<_, RoomPrivacyReply>(PLAY_SEAT_PRIVACY, &RoomPrivacyRequest { private })
                    .await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not update room privacy: {}", player_words(&error)),
                );
            }
            poll_once().await;
        }
        SeatTap::VisualMode(mode) => {
            let answer =
                post::<_, VisualModeReply>(PLAY_SEAT_VISUAL_MODE, &VisualModeRequest { mode })
                    .await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not update TV display mode: {}", player_words(&error)),
                );
            }
            poll_once().await;
            crate::phone_kit::draw::nav::refresh();
        }
        SeatTap::Host(choice) => {
            // The host's own story is the words in the box.
            let text = if choice == HostChoice::Custom {
                typed_name()
            } else {
                None
            };
            let answer = act(
                SeatAction::Host {
                    said: 0,
                    choice,
                    text,
                },
                None,
            )
            .await;
            let done = outcome(answer, |done| match done {
                SeatOutcome::Hosted { choice } => Some(choice),
                _ => None,
            });
            match done.map_err(seat_error) {
                Ok(choice) => {
                    apply(SeatEvent::ShowSettings(choice == HostChoice::Settings));
                    if choice == HostChoice::Characters {
                        apply(SeatEvent::MakeHero);
                    }
                }
                Err(error) => {
                    if let CallError::Refused(rejection) = &error {
                        apply(SeatEvent::Refused {
                            kind: rejection.kind,
                            message: refusal_words(rejection.kind),
                        });
                    }
                }
            }
            poll_once().await;
        }
        SeatTap::ResumeSave(index) => {
            if let Some(id) = saved_adventure_id(index) {
                let answer = act(
                    SeatAction::Host {
                        said: 0,
                        choice: HostChoice::ResumeSave,
                        text: Some(id),
                    },
                    None,
                )
                .await;
                let done = outcome(answer, |done| match done {
                    SeatOutcome::Hosted { choice } => Some(choice),
                    _ => None,
                });
                if let Err(CallError::Refused(rejection)) = done.map_err(seat_error) {
                    apply(SeatEvent::Refused {
                        kind: rejection.kind,
                        message: refusal_words(rejection.kind),
                    });
                }
                poll_once().await;
            }
        }
        SeatTap::DeleteSave(index) => {
            if let Some(id) = saved_adventure_id(index) {
                let answer = act(
                    SeatAction::Host {
                        said: 0,
                        choice: HostChoice::DeleteSave,
                        text: Some(id),
                    },
                    None,
                )
                .await;
                let done = outcome(answer, |done| match done {
                    SeatOutcome::Hosted { choice } => Some(choice),
                    _ => None,
                });
                if let Err(CallError::Refused(rejection)) = done.map_err(seat_error) {
                    apply(SeatEvent::Refused {
                        kind: rejection.kind,
                        message: refusal_words(rejection.kind),
                    });
                }
                poll_once().await;
            }
        }
        SeatTap::HostSkip(seat) => {
            #[derive(serde::Serialize)]
            struct Body {
                seat: u64,
            }
            let answer = post::<_, serde_json::Value>(PLAY_SEAT_HOST_SKIP, &Body { seat }).await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not skip seat {seat}: {}", player_words(&error)),
                );
            }
            poll_once().await;
        }
        SeatTap::HostKick(seat) => {
            #[derive(serde::Serialize)]
            struct Body {
                seat: u64,
            }
            let answer = post::<_, serde_json::Value>(PLAY_SEAT_HOST_KICK, &Body { seat }).await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not kick seat {seat}: {}", player_words(&error)),
                );
            }
            poll_once().await;
        }
        SeatTap::HostBattleLaunch | SeatTap::HostBattleFinish => {
            let Some(key) = seat_key() else {
                return;
            };
            let (route, verb) = match tap {
                SeatTap::HostBattleLaunch => (PLAY_SEAT_HOST_BATTLE, "launch"),
                SeatTap::HostBattleFinish => (PLAY_SEAT_HOST_BATTLE_FINISH, "end"),
                _ => return,
            };
            #[derive(serde::Serialize)]
            struct EmptyBody {}
            match crate::net::text(Call::post(route, &EmptyBody {}).with_seat_key(&key)).await {
                Ok(_) => seat_link_back(),
                Err(error) => {
                    let detail = battle_error_detail(&error);
                    let message = format!("Could not {verb} 3D battle: {detail}");
                    log_error(ErrorSource::Net, &message);
                    if in_game() {
                        super::pages::note_problem(Some(message.clone()));
                        super::voice::show_refusal(&message);
                    }
                }
            }
            poll_once().await;
        }
        SeatTap::ChronicleKeepAll | SeatTap::ChronicleKeepStory | SeatTap::ChronicleDiscard => {
            let decision = crate::seat::wire::ChronicleDecision {
                keep_story: !matches!(tap, SeatTap::ChronicleDiscard),
                keep_items: matches!(tap, SeatTap::ChronicleKeepAll),
            };
            let answer =
                post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_CHRONICLE, &decision).await;
            if let Err(error) = answer {
                log_error(
                    ErrorSource::Net,
                    &format!("could not save chronicle choice: {}", player_words(&error)),
                );
            }
            poll_once().await;
        }
        SeatTap::OpenHeroManage(hero) => {
            with_seat(|page| page.name = None);
            apply(SeatEvent::OpenHeroManage(hero));
        }
        SeatTap::OpenHeroImport => {
            with_seat(|page| page.name = None);
            apply(SeatEvent::OpenHeroImport);
        }
        SeatTap::CloseHeroPanel => {
            with_seat(|page| page.name = None);
            apply(SeatEvent::CloseHeroPanel);
        }
        SeatTap::InspectHero(hero) => apply(SeatEvent::InspectHero(hero)),
        SeatTap::CloseHeroInspect => apply(SeatEvent::CloseHeroInspect),
        SeatTap::ImportHero => {
            let code = typed_name().unwrap_or_default();
            if code.trim().is_empty() {
                let message = "Paste a DFHERO1:... passport code in the field first.";
                log_error(ErrorSource::Net, message);
                apply(SeatEvent::Refused {
                    kind: None,
                    message: message.to_owned(),
                });
                return;
            }
            let body = crate::seat::wire::HeroImportRequest { code };
            match post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_IMPORT, &body).await {
                Ok(_) => {
                    with_seat(|page| page.name = None);
                    if let Ok(reply) = get::<HeroesReply>(PLAY_HEROES).await {
                        apply(SeatEvent::HeroesLoaded(reply.heroes));
                    }
                    apply(SeatEvent::CloseHeroPanel);
                }
                Err(error) => {
                    let message = format!("Could not import hero: {}", player_words(&error));
                    log_error(ErrorSource::Net, &message);
                    apply(SeatEvent::Refused {
                        kind: None,
                        message,
                    });
                }
            }
        }
        SeatTap::ExportHero(hero) => {
            let body = crate::seat::wire::HeroExportRequest { hero };
            match post::<_, crate::seat::wire::HeroPassportReply>(PLAY_HERO_EXPORT, &body).await {
                Ok(reply) => {
                    with_seat(|page| page.name = Some(reply.code.clone()));
                    set_field_value_by_id(NAME_FIELD_ID, &reply.code);
                }
                Err(error) => {
                    let message = format!("Could not export hero: {}", player_words(&error));
                    log_error(ErrorSource::Net, &message);
                    apply(SeatEvent::Refused {
                        kind: None,
                        message,
                    });
                }
            }
        }
        SeatTap::RenameHero(hero) => {
            let name = typed_name().unwrap_or_default();
            if name.trim().is_empty() {
                let message = "Type the new hero name in the field first.";
                log_error(ErrorSource::Net, message);
                apply(SeatEvent::Refused {
                    kind: None,
                    message: message.to_owned(),
                });
                return;
            }
            let body = crate::seat::wire::HeroRenameRequest { hero, name };
            match post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_RENAME, &body).await {
                Ok(_) => {
                    with_seat(|page| page.name = None);
                    if let Ok(reply) = get::<HeroesReply>(PLAY_HEROES).await {
                        apply(SeatEvent::HeroesLoaded(reply.heroes));
                    }
                }
                Err(error) => {
                    let message = format!("Could not rename hero: {}", player_words(&error));
                    log_error(ErrorSource::Net, &message);
                    apply(SeatEvent::Refused {
                        kind: None,
                        message,
                    });
                }
            }
        }
        SeatTap::DeleteHero(hero) => {
            let body = crate::seat::wire::HeroDeleteRequest { hero };
            match post::<_, HeroesReply>(PLAY_HERO_DELETE, &body).await {
                Ok(reply) => {
                    with_seat(|page| page.name = None);
                    apply(SeatEvent::HeroesLoaded(reply.heroes));
                }
                Err(error) => {
                    let message = format!("Could not delete hero: {}", player_words(&error));
                    log_error(ErrorSource::Net, &message);
                    apply(SeatEvent::Refused {
                        kind: None,
                        message,
                    });
                }
            }
        }
        SeatTap::LinkHeroAccount(hero) => {
            let account_id = typed_name().unwrap_or_default();
            let body = crate::seat::wire::HeroAccountLinkRequest { hero, account_id };
            match post::<_, crate::seat::wire::HeroCard>(PLAY_HERO_ACCOUNT, &body).await {
                Ok(_) => {
                    with_seat(|page| page.name = None);
                    if let Ok(reply) = get::<HeroesReply>(PLAY_HEROES).await {
                        apply(SeatEvent::HeroesLoaded(reply.heroes));
                    }
                }
                Err(error) => {
                    let message = format!("Could not link hero account: {}", player_words(&error));
                    log_error(ErrorSource::Net, &message);
                    apply(SeatEvent::Refused {
                        kind: None,
                        message,
                    });
                }
            }
        }
        SeatTap::ContributePool(amount_cents) => {
            let body = crate::seat::wire::PoolContributeRequest {
                amount_cents,
                operation_id: None,
            };
            match post::<_, crate::seat::wire::SessionPoolView>(PLAY_SEAT_POOL_CONTRIBUTE, &body)
                .await
            {
                Ok(_) => {
                    if let Ok(view) = get::<SeatView>(PLAY_SEAT_VIEW).await {
                        apply(SeatEvent::ViewLoaded(Box::new(view)));
                        crate::phone_kit::draw::nav::refresh();
                    }
                }
                Err(error) => {
                    let message =
                        format!("Could not add to session pool: {}", player_words(&error));
                    log_error(ErrorSource::Net, &message);
                    if in_game() {
                        super::pages::note_problem(Some(message.clone()));
                        super::voice::show_refusal(&message);
                    }
                }
            }
        }
        SeatTap::PlayHero(hero) => {
            let answer = act(SeatAction::Hero { said: 0, hero }, None).await;
            let card = outcome(answer, |done| match done {
                SeatOutcome::Hero { seat } => Some(seat),
                _ => None,
            });
            settle(card.map_err(seat_error), SeatEvent::HeroChosen);
        }
        SeatTap::MakeHero => apply(SeatEvent::MakeHero),
        SeatTap::SwitchHero => {
            apply(SeatEvent::SwitchHero);
            poll_once().await;
        }
        SeatTap::Act(action) => {
            // A tap again on the same step while it is on its way is the same press: the screen
            // it answers is not drawn yet, and the button there is about to become another one.
            let first = with_seat(|page| {
                if page.stepping == Some(action) {
                    return false;
                }
                page.stepping = Some(action);
                true
            });
            if first != Some(true) {
                return;
            }
            // Starting the game runs the table's scenario, so a lobby action may wait on work.
            let answer = act(
                SeatAction::Lobby {
                    said: 0,
                    step: action,
                },
                Some(WORK_REQUEST_TIMEOUT_MS),
            )
            .await;
            let reply = outcome(answer, |done| match done {
                SeatOutcome::Lobby { lobby } => Some(lobby),
                _ => None,
            });
            settle(reply.map_err(seat_error), SeatEvent::IntentAnswered);
            // The screen follows the step at once: the seat's view after it, not at the next poll.
            poll_once().await;
            with_seat(|page| page.stepping = None);
        }
        SeatTap::Retry => {
            with_seat(|page| page.machine = SeatMachine::default());
            draw();
            // A failed ask is noted where it failed; the loop asks again.
            poll_once().await;
        }
        SeatTap::Roll => {
            // The tap answers the roll the phone shows; the host rolls the dice.
            let Some(call) = seat_view()
                .and_then(|view| view.pending_roll)
                .map(|roll| roll.roll_id)
            else {
                return;
            };
            let answer = act(SeatAction::Roll { said: 0, call }, None).await;
            if let Err(error) = answer {
                let message = player_words(&seat_error(error));
                log_error(
                    ErrorSource::Net,
                    &format!("the roll was not taken: {message}"),
                );
                super::voice::show_refusal(&message);
            }
            poll_once().await;
        }
        SeatTap::Say(index) => {
            let line = with_seat(|page| match page.machine.state() {
                SeatState::Seated {
                    view: Some(view), ..
                } => view
                    .ask
                    .as_ref()
                    .and_then(|ask| ask.cards.get(index))
                    .map(|card| (card.line.clone(), card.thing.clone())),
                _ => None,
            })
            .flatten();
            let Some((line, thing)) = line else {
                return;
            };
            // A refused card stays where it is, and the player is told why wherever they tapped it:
            // under the Act page's composer and on the live page it came from.
            let said = say(&line, None, SayKind::Answer, thing).await;
            let problem = said.err().map(|error| player_words(&error));
            if let Some(message) = &problem {
                log_error(
                    ErrorSource::Net,
                    &format!("the line was not taken: {message}"),
                );
                super::voice::show_refusal(message);
            }
            super::pages::note_problem(problem);
        }
    }
}
