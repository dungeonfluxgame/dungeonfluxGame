//! The page: it finds its battle (`?level=<id>`, else the first level, as the battlefield page
//! does) and its hero (`?hero=<id>`, else it lists them), polls the host's [`HandView`], draws it,
//! and sends the player's taps back. Every choice it sends is an option id the host offered.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Document, Element, Event, UrlSearchParams};

use df_protocol::battle::WatchHandRequest;
use df_protocol::battle::battle_service_client::BattleServiceClient;
use df_rpc_bridge::BrowserConnection;

use crate::draw::{
    self, DO_ACT, DO_CLAIM, DO_END_ASK, DO_END_CANCEL, DO_HERO, DO_HEROES, DO_NEXT_WAVE,
    DO_RELEASE, DO_ROLL, DO_SQUARE, body, header, hero_list, patch, turn_dock,
};
use crate::fetch::{self, FetchError};
use crate::wire::{
    ActRequest, HandReply, HandView, HeroRequest, OptionId, RollRequest, level_address, path,
    view_address,
};

/// WebSocket upgrade path carrying `BattleService` gRPC-over-WebSocket streams.
const GRPC_PATH: &str = "/battle/grpc";
/// Maximum gRPC message size for `HandView` JSON snapshots (4 MiB).
const BATTLE_RPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Base delay before reconnecting the gRPC stream after a drop, in milliseconds.
const RECONNECT_BASE_MS: u32 = 500;
/// Maximum delay for full-jitter exponential reconnect backoff, in milliseconds.
const RECONNECT_MAX_MS: u32 = 15_000;
/// Wake check step during reconnect sleep so `online` / `visibilitychange` reconnect promptly.
const RECONNECT_WAKE_POLL_MS: u32 = 250;
/// How long a refusal or a lost link stays up, in milliseconds.
const NOTE_MS: i32 = 5000;
/// How long a new roll's result waits on the phone, in milliseconds: the table's dice moment
/// tells it first (an attack's moment lasts about 3.7 s, its value shows after about 3 s).
const ROLL_REVEAL_MS: f64 = 3000.0;
/// The battlefield page's level list (`df_battlefield::wire::LevelList`); the hand reads only
/// each level's id.
const LEVELS_ADDRESS: &str = "/battle/levels.json";

#[derive(Deserialize)]
struct LevelIds {
    levels: Vec<LevelId>,
}

#[derive(Deserialize)]
struct LevelId {
    id: String,
}

struct App {
    document: Document,
    head: Element,
    main: Element,
    dock: Element,
    note: Element,
    level: Option<String>,
    hero: Option<String>,
    view: Option<HandView>,
    /// Raw JSON of the last stream snapshot applied to `view`, used to skip redundant parses.
    last_stream_json: Vec<u8>,
    selected: Option<[u16; 2]>,
    /// True while the inline End Turn confirmation prompt is open in the pinned bottom dock.
    confirming_end: bool,
    /// A claim, release or choice is on its way; taps wait for its answer.
    busy: bool,
    /// Counts notes, so an older note's timer does not clear a newer one.
    note_serial: u32,
    /// The hero's newest roll and when the page first saw it (a roll already there when the
    /// page opened counts as seen long ago).
    roll_seen: Option<(u64, f64)>,
    /// Whether the last drawing showed the newest roll's result.
    drew_roll: bool,
    /// Whether a view has come yet.
    viewed: bool,
    /// Per-tab monotonic idempotency counter combined with `tab_boot_ms`.
    tab_boot_ms: u64,
    request_seq: u64,
    /// Shared flag waking reconnect / retry backoff loops on `online` or `visibilitychange`.
    reconnect_wake: Rc<Cell<bool>>,
    /// Event listeners kept for the page's life (click, online, visibilitychange).
    _listeners: Vec<Closure<dyn FnMut(Event)>>,
}

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let root = document
        .get_element_by_id("hand")
        .ok_or("the page has no #hand")?;
    let query = UrlSearchParams::new_with_str(&window.location().search()?)?;
    let note = draw::element(&document, "p", "bh-note")?;
    note.set_attribute("role", "status")?;
    note.set_attribute("aria-live", "polite")?;
    note.set_attribute("hidden", "")?;
    let head = draw::element(&document, "div", "bh-head-slot")?;
    let main = draw::element(&document, "div", "bh-main-slot")?;
    let dock = draw::element(&document, "div", "bh-dock-slot")?;
    draw::add(
        &main,
        &draw::message(&document, "Finding the battle", "One moment.")?,
    )?;
    draw::add(&root, &head)?;
    draw::add(&root, &note)?;
    draw::add(&root, &main)?;
    draw::add(&root, &dock)?;
    let reconnect_wake = Rc::new(Cell::new(false));
    let tab_boot_ms = js_sys::Date::now().max(0.0) as u64;
    let app = Rc::new(RefCell::new(App {
        document: document.clone(),
        head,
        main,
        dock,
        note,
        level: query.get("level").filter(|level| !level.is_empty()),
        hero: query.get("hero").filter(|hero| !hero.is_empty()),
        view: None,
        last_stream_json: Vec::new(),
        selected: None,
        confirming_end: false,
        busy: false,
        note_serial: 0,
        roll_seen: None,
        drew_roll: true,
        viewed: false,
        tab_boot_ms,
        request_seq: 0,
        reconnect_wake: Rc::clone(&reconnect_wake),
        _listeners: Vec::new(),
    }));
    let listener = Rc::clone(&app);
    let click = Closure::<dyn FnMut(Event)>::new(move |event: Event| on_click(&listener, &event));
    root.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
    let wake_online = Rc::clone(&reconnect_wake);
    let on_online = Closure::<dyn FnMut(Event)>::new(move |_event: Event| {
        wake_online.set(true);
    });
    let _ = window.add_event_listener_with_callback("online", on_online.as_ref().unchecked_ref());
    let wake_vis = Rc::clone(&reconnect_wake);
    let doc_vis = document.clone();
    let on_visibility = Closure::<dyn FnMut(Event)>::new(move |_event: Event| {
        if !doc_vis.hidden() {
            wake_vis.set(true);
        }
    });
    let _ = document.add_event_listener_with_callback(
        "visibilitychange",
        on_visibility.as_ref().unchecked_ref(),
    );
    app.borrow_mut()
        ._listeners
        .extend([click, on_online, on_visibility]);
    spawn_local(watch_hand(app));
    Ok(())
}

fn grpc_url() -> Option<String> {
    let location = web_sys::window()?.location();
    let protocol = location.protocol().ok()?;
    let host = location.host().ok()?;
    let scheme = if protocol == "https:" { "wss" } else { "ws" };
    let path = fetch::scoped(GRPC_PATH);
    Some(format!("{scheme}://{host}{path}"))
}

async fn sleep(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(window) = web_sys::window() {
            // Without a timer the promise never settles and the loop stops; nothing else can run
            // it.
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    // A timer promise only resolves.
    let _ = JsFuture::from(promise).await;
}

/// Schedules a one-shot redraw after `ROLL_REVEAL_MS` when a new roll arrives so the result
/// reveals on time even when no further server snapshots arrive.
fn schedule_roll_reveal(app: &Rc<RefCell<App>>) {
    let app = Rc::clone(app);
    spawn_local(async move {
        sleep(ROLL_REVEAL_MS as i32 + 50).await;
        let mut state = app.borrow_mut();
        if !state.drew_roll {
            state.draw();
        }
    });
}

/// Full-jitter exponential backoff in `[RECONNECT_WAKE_POLL_MS, min(15s, 500ms * 2^attempt)]`.
fn jittered_backoff_ms(attempt: u32) -> u32 {
    let shift = attempt.min(6);
    let ceiling = RECONNECT_BASE_MS
        .saturating_mul(1_u32 << shift)
        .min(RECONNECT_MAX_MS);
    let sample = (js_sys::Math::random() * f64::from(ceiling)).round() as u32;
    sample.clamp(RECONNECT_WAKE_POLL_MS, RECONNECT_MAX_MS)
}

/// Sleeps up to `duration_ms`, returning early when `wake` is signalled by `online` or
/// `visibilitychange`.
async fn sleep_until_woken(duration_ms: u32, wake: &Rc<Cell<bool>>) {
    let mut remaining = duration_ms;
    while remaining > 0 {
        if wake.replace(false) {
            return;
        }
        let step = remaining.min(RECONNECT_WAKE_POLL_MS);
        sleep(step as i32).await;
        remaining = remaining.saturating_sub(step);
    }
}

/// Streams `HandView` snapshots from `BattleService.WatchHand` over WebSocket, falling back to a
/// one-shot HTTP refresh and reconnecting with full-jitter exponential backoff (`500ms -> 15s`)
/// plus immediate `online` / `visibilitychange` wake.
async fn watch_hand(app: Rc<RefCell<App>>) {
    let wake = Rc::clone(&app.borrow().reconnect_wake);
    let mut attempt: u32 = 0;
    loop {
        wake.set(false);
        let Some(level_id) = level(&app).await else {
            let delay = jittered_backoff_ms(attempt);
            attempt = attempt.saturating_add(1);
            sleep_until_woken(delay, &wake).await;
            continue;
        };
        let hero = app.borrow().hero.clone().unwrap_or_default();
        if let Some(url) = grpc_url()
            && let Ok((_connection, channel)) = BrowserConnection::connect(&url).await
        {
            let mut client = BattleServiceClient::new(channel)
                .max_decoding_message_size(BATTLE_RPC_MESSAGE_BYTES)
                .max_encoding_message_size(BATTLE_RPC_MESSAGE_BYTES);
            if let Ok(response) = client
                .watch_hand(WatchHandRequest {
                    level: level_id,
                    actor_id: hero,
                })
                .await
            {
                let mut stream = response.into_inner();
                while let Ok(Some(event)) = stream.message().await {
                    attempt = 0;
                    {
                        let state = app.borrow();
                        if state.busy {
                            continue;
                        }
                        if state.drew_roll
                            && state.view.is_some()
                            && state.last_stream_json == event.hand_view_json
                        {
                            continue;
                        }
                    }
                    if let Ok(view) = serde_json::from_slice::<HandView>(&event.hand_view_json) {
                        let needs_reveal = {
                            let mut state = app.borrow_mut();
                            if state.busy {
                                false
                            } else {
                                state.last_stream_json = event.hand_view_json;
                                state.show(view);
                                !state.drew_roll
                            }
                        };
                        if needs_reveal {
                            schedule_roll_reveal(&app);
                        }
                    }
                }
            }
        }
        // Graceful HTTP fallback when the WebSocket stream is unavailable or drops.
        refresh(&app).await;
        let delay = jittered_backoff_ms(attempt);
        attempt = attempt.saturating_add(1);
        sleep_until_woken(delay, &wake).await;
    }
}

/// Reads the battle once and draws it; a failure leaves the last view up and says so.
async fn refresh(app: &Rc<RefCell<App>>) {
    let Some(level) = level(app).await else {
        return;
    };
    let address = view_address(&level, app.borrow().hero.as_deref());
    match fetch::json::<HandView>(&address).await {
        Ok(view) => {
            let needs_reveal = {
                let mut state = app.borrow_mut();
                if state.busy {
                    return;
                }
                state.last_stream_json.clear();
                state.show(view);
                !state.drew_roll
            };
            if needs_reveal {
                schedule_roll_reveal(app);
            }
        }
        Err(error) => show_note(app, &link_words(&error)),
    }
}

/// The level the page plays: the one asked for, else the first the host serves.
async fn level(app: &Rc<RefCell<App>>) -> Option<String> {
    if let Some(level) = app.borrow().level.clone() {
        return Some(level);
    }
    match fetch::json::<LevelIds>(LEVELS_ADDRESS).await {
        Ok(list) => {
            let first = list.levels.into_iter().next().map(|level| level.id);
            if first.is_none() {
                app.borrow().show_message(
                    "No battle",
                    "The battle host serves no levels. Check its levels folder.",
                );
            }
            app.borrow_mut().level.clone_from(&first);
            first
        }
        Err(error) => {
            show_error_note(app, &link_words(&error));
            None
        }
    }
}

fn link_words(error: &FetchError) -> String {
    match error {
        FetchError::Unreachable => "Lost the battle host. Trying again.".to_owned(),
        FetchError::Status(403, Some(message)) => message.clone(),
        FetchError::Status(403, None) => {
            "Action blocked — reload this page or rejoin your seat.".to_owned()
        }
        FetchError::Status(404, _) => "The battle host has no such battle.".to_owned(),
        FetchError::Status(_, Some(message)) => message.clone(),
        FetchError::Status(_, None) | FetchError::InvalidJson => {
            "The battle host answered oddly. Trying again.".to_owned()
        }
    }
}

fn show_note(app: &Rc<RefCell<App>>, words: &str) {
    show_note_with_tone(app, words, None, NOTE_MS);
}

fn show_error_note(app: &Rc<RefCell<App>>, words: &str) {
    web_sys::console::warn_1(&wasm_bindgen::JsValue::from_str(&format!(
        "df-battle-hand: {words}"
    )));
    show_note_with_tone(app, words, Some("error"), 8_000);
}

fn show_note_with_tone(app: &Rc<RefCell<App>>, words: &str, tone: Option<&str>, duration_ms: i32) {
    let serial = {
        let mut state = app.borrow_mut();
        state.note_serial = state.note_serial.wrapping_add(1);
        state.note.set_text_content(Some(words));
        match tone {
            Some(value) => {
                let _ = state.note.set_attribute("data-tone", value);
            }
            None => {
                let _ = state.note.remove_attribute("data-tone");
            }
        }
        // An attribute the page set itself cannot fail to be removed in a live document.
        let _ = state.note.remove_attribute("hidden");
        state.note_serial
    };
    let app = Rc::clone(app);
    spawn_local(async move {
        sleep(duration_ms).await;
        let state = app.borrow();
        if state.note_serial == serial {
            // An attribute the page set itself cannot fail to be set in a live document.
            let _ = state.note.set_attribute("hidden", "");
        }
    });
}

impl App {
    fn show(&mut self, view: HandView) {
        let now_ms = js_sys::Date::now();
        let newest = view
            .sheet
            .as_ref()
            .and_then(|sheet| sheet.last_roll.as_ref())
            .map(|roll| roll.seq);
        match (self.roll_seen, newest) {
            (_, None) => {}
            (Some((seen, _)), Some(seq)) if seen == seq => {}
            (None, Some(seq)) if !self.viewed => {
                self.roll_seen = Some((seq, f64::NEG_INFINITY));
            }
            (_, Some(seq)) => self.roll_seen = Some((seq, now_ms)),
        }
        self.viewed = true;
        if self.view.as_ref() == Some(&view) && self.drew_roll == self.roll_shown(now_ms) {
            return;
        }
        self.view = Some(view);
        self.draw();
    }

    /// Whether the newest roll's result may show: the table has had time to throw it.
    fn roll_shown(&self, now_ms: f64) -> bool {
        self.roll_seen
            .is_none_or(|(_, seen_ms)| now_ms - seen_ms >= ROLL_REVEAL_MS)
    }

    fn show_message(&self, title: &str, words: &str) {
        self.head.set_text_content(None);
        self.main.set_text_content(None);
        self.dock.set_text_content(None);
        if let Ok(message) = draw::message(&self.document, title, words) {
            // The slot was built by this page and is in the document.
            let _ = self.main.append_child(&message);
        }
    }

    /// Draws the view, changing only the elements that differ from what is on screen.
    fn draw(&mut self) {
        let Some(view) = &self.view else {
            return;
        };
        let roll_shown = self.roll_shown(js_sys::Date::now());
        self.drew_roll = roll_shown;
        let drawn = match (&self.hero, &view.sheet) {
            (Some(_), Some(sheet)) => header(&self.document, sheet).and_then(|head| {
                let main = body(
                    &self.document,
                    view,
                    sheet,
                    self.selected,
                    self.busy,
                    roll_shown,
                    self.confirming_end,
                )?;
                let dock = turn_dock(
                    &self.document,
                    view,
                    sheet,
                    self.selected,
                    self.confirming_end,
                )?;
                Ok((Some(head), main, dock))
            }),
            _ => hero_list(&self.document, &view.heroes).map(|list| (None, list, None)),
        };
        let patched = drawn.and_then(|(head, main, dock)| {
            match head {
                Some(head) => patch(&self.head, &[head.into()])?,
                None => patch(&self.head, &[])?,
            }
            patch(&self.main, &[main.into()])?;
            match dock {
                Some(dock) => patch(&self.dock, &[dock.into()]),
                None => patch(&self.dock, &[]),
            }
        });
        if patched.is_err() {
            self.show_message("The page failed", "Reload the page.");
        }
    }
}

fn on_click(app: &Rc<RefCell<App>>, event: &Event) {
    let Some(target) = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
    else {
        return;
    };
    let Ok(Some(control)) = target.closest("[data-do]") else {
        return;
    };
    let action = control.get_attribute("data-do").unwrap_or_default();
    if app.borrow().busy && action != DO_SQUARE {
        return;
    }
    match action.as_str() {
        DO_SQUARE => {
            let number = |name: &str| control.get_attribute(name).and_then(|n| n.parse().ok());
            if let (Some(col), Some(row)) = (number("data-col"), number("data-row")) {
                let mut state = app.borrow_mut();
                state.selected = Some([col, row]);
                state.confirming_end = false;
                state.draw();
            }
        }
        DO_END_ASK => {
            let mut state = app.borrow_mut();
            state.confirming_end = true;
            state.draw();
        }
        DO_END_CANCEL => {
            let mut state = app.borrow_mut();
            state.confirming_end = false;
            state.draw();
        }
        DO_HERO => navigate(control.get_attribute("data-hero").as_deref()),
        DO_HEROES => navigate(None),
        DO_CLAIM => spawn_local(send_hero(Rc::clone(app), path::CLAIM)),
        DO_RELEASE => spawn_local(send_hero(Rc::clone(app), path::RELEASE)),
        DO_ACT => {
            let option = control
                .get_attribute("data-option")
                .and_then(|id| id.parse::<OptionId>().ok());
            if let Some(option) = option {
                app.borrow_mut().confirming_end = false;
                spawn_local(act(Rc::clone(app), option));
            }
        }
        DO_ROLL => {
            let stamp = control
                .get_attribute("data-stamp")
                .and_then(|stamp| stamp.parse::<u64>().ok());
            if let Some(stamp) = stamp {
                spawn_local(roll(Rc::clone(app), stamp));
            }
        }
        DO_NEXT_WAVE => spawn_local(next_wave(Rc::clone(app))),
        _ => {}
    }
}

/// Opens the page for `hero`, or the hero list, on the same battle.
fn navigate(hero: Option<&str>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let level = UrlSearchParams::new_with_str(&window.location().search().unwrap_or_default())
        .ok()
        .and_then(|query| query.get("level"));
    let mut search = Vec::new();
    if let Some(level) = level {
        search.push(format!("level={level}"));
    }
    if let Some(hero) = hero {
        search.push(format!("hero={hero}"));
    }
    // A refused navigation leaves the page as it is, which the player sees.
    let _ = window.location().set_search(&search.join("&"));
}

/// The address, hero, and unique monotonic `client_request_id` of a request; marks the page busy.
fn begin_request(app: &Rc<RefCell<App>>, route: &str) -> Option<(String, String, String)> {
    let mut state = app.borrow_mut();
    let address = level_address(route, state.level.as_deref()?);
    let hero = state.hero.clone()?;
    state.request_seq = state.request_seq.wrapping_add(1);
    let request_id = format!("bh-{}-{}", state.tab_boot_ms, state.request_seq);
    state.busy = true;
    state.draw();
    Some((address, hero, request_id))
}

/// Submits an idempotent request carrying `client_request_id`, retrying transient mobile blips
/// (`Unreachable`, `408`/`429`/`502`/`503`/`504`) up to 5 times with jittered backoff so a
/// 2-second dropout or rolling deploy never drops or double-fires a combat turn.
async fn post_idempotent<B: Serialize>(
    app: &Rc<RefCell<App>>,
    address: &str,
    body: &B,
) -> Result<HandReply, FetchError> {
    let wake = Rc::clone(&app.borrow().reconnect_wake);
    let mut last_error = match fetch::post::<B, HandReply>(address, body).await {
        Ok(reply) => return Ok(reply),
        Err(error) if error.is_transient() => error,
        Err(error) => return Err(error),
    };
    show_note(app, "Reconnecting — holding your move...");
    for base_ms in fetch::RETRY_DELAYS_MS {
        let jitter = (js_sys::Math::random() * f64::from(base_ms) * 0.4).round() as u32;
        sleep_until_woken(base_ms.saturating_add(jitter), &wake).await;
        match fetch::post::<B, HandReply>(address, body).await {
            Ok(reply) => return Ok(reply),
            Err(error) if error.is_transient() => last_error = error,
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

async fn send_hero(app: Rc<RefCell<App>>, route: &'static str) {
    let Some((address, hero, request_id)) = begin_request(&app, route) else {
        return;
    };
    let reply = post_idempotent(
        &app,
        &address,
        &HeroRequest {
            hero,
            client_request_id: Some(request_id),
        },
    )
    .await;
    finish(&app, reply);
}

async fn act(app: Rc<RefCell<App>>, option: OptionId) {
    let Some((address, hero, request_id)) = begin_request(&app, path::ACT) else {
        return;
    };
    let reply = post_idempotent(
        &app,
        &address,
        &ActRequest {
            hero,
            option,
            client_request_id: Some(request_id),
        },
    )
    .await;
    finish(&app, reply);
}

async fn roll(app: Rc<RefCell<App>>, stamp: u64) {
    let Some((address, hero, request_id)) = begin_request(&app, path::ROLL) else {
        return;
    };
    let reply = post_idempotent(
        &app,
        &address,
        &RollRequest {
            hero,
            stamp,
            client_request_id: Some(request_id),
        },
    )
    .await;
    finish(&app, reply);
}

async fn next_wave(app: Rc<RefCell<App>>) {
    let address = {
        let mut state = app.borrow_mut();
        let Some(level) = state.level.as_deref() else {
            return;
        };
        let address = level_address(path::NEXT_WAVE, level);
        state.busy = true;
        state.draw();
        address
    };
    let result = fetch::post::<_, serde_json::Value>(&address, &serde_json::json!({})).await;
    {
        let mut state = app.borrow_mut();
        state.busy = false;
        state.selected = None;
    }
    match result {
        Ok(_) => {
            app.borrow_mut().draw();
            show_note(&app, "Next wave starting — watch the table.");
        }
        Err(error) => {
            app.borrow_mut().draw();
            show_error_note(&app, &link_words(&error));
        }
    }
}

fn finish(app: &Rc<RefCell<App>>, reply: Result<HandReply, FetchError>) {
    {
        let mut state = app.borrow_mut();
        state.busy = false;
        if matches!(reply, Ok(HandReply::Done { .. })) {
            state.selected = None;
        }
    }
    match reply {
        Ok(HandReply::Done { view }) => {
            let needs_reveal = {
                let mut state = app.borrow_mut();
                state.view = None;
                state.last_stream_json.clear();
                state.show(*view);
                !state.drew_roll
            };
            if needs_reveal {
                schedule_roll_reveal(app);
            }
        }
        Ok(HandReply::Rejected { error, .. }) => {
            app.borrow_mut().draw();
            show_error_note(app, error.words());
        }
        Err(error) => {
            app.borrow_mut().draw();
            show_error_note(app, &link_words(&error));
        }
    }
}
