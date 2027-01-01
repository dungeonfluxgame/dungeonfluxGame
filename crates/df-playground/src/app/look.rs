//! A real phone's look studio (P3): shown in the join layer while the seat machine is in
//! `creation` (after "Make a new hero"), it asks the host's look routes as the seat's key and draws
//! `look::studio::LookPage`. Every result comes from the host; the phone keeps only the draft, in
//! the browser's storage so a refresh keeps it (REF-049), and its own picks. While it shows, it
//! reads the studio again every `SEAT_POLL_MS`, so a picture being made arrives by itself. A failed
//! ask keeps the screen as it is and is noted.

use std::cell::{Cell, RefCell};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Element, Headers, RequestInit, Response};

use super::frames::wait_ms;
use super::state::log_error;
use crate::dom::{append, clear, js_message};
use crate::limits::{SEAT_POLL_MS, WORK_REQUEST_TIMEOUT_MS};
use crate::look::studio::{
    LookPage, LookPhase, LookTap, NAME_FIELD_ID, REFINE_PROMPT_FIELD_ID, WORDS_FIELD_ID,
    combine_refine_prompt,
};
use crate::look::wire::{
    ExpressionManifestView, LockState, LookAgainAsk, LookControls, LookDetails, LookDetailsAsk,
    LookDraft, LookErrorKind, LookLockAsk, LookRollAsk, LookStartAsk, LookStartOptions,
    LookStudioView, LookVersion, LookVersionAsk, Model3dRetryAsk, Model3dRetryReply,
};
use crate::net::{Call, CallError};
use crate::path::{
    EXPRESSIONS, MODEL_3D_RETRY, PLAY_LOOK, PLAY_LOOK_AGAIN, PLAY_LOOK_CONTROLS, PLAY_LOOK_DETAILS,
    PLAY_LOOK_DISCARD, PLAY_LOOK_KEEP, PLAY_LOOK_LOCK, PLAY_LOOK_REFINE, PLAY_LOOK_ROLL,
    PLAY_LOOK_START, SEAT_KEY_HEADER, scoped_path,
};
use crate::phone_kit::shell::PhoneHeader;
use crate::timeline::ErrorSource;

/// Where the phone keeps its look draft in the browser's storage.
const DRAFT_STORAGE: &str = "df-phone-look-draft";

thread_local! {
    static LOOK: RefCell<LookPage> = RefCell::new(LookPage::default());
    /// Counts the changes of the page, so the seat layer redraws only what changed.
    static REVISION: Cell<u64> = const { Cell::new(0) };
    /// The phase last drawn, so the stage is brought into view once when a picture starts or
    /// lands, not on every redraw.
    static SHOWN_PHASE: Cell<Option<LookPhase>> = const { Cell::new(None) };
    /// Whether the studio shows now; its loop stops when it does not.
    static SHOWN: Cell<bool> = const { Cell::new(false) };
    /// Incremented on every `enter()` / `leave()` so stale async open/poll tasks never overwrite
    /// or run alongside a newer Look Studio session (`BL-04`).
    static POLL_EPOCH: Cell<u64> = const { Cell::new(0) };
    /// Set after keeping a portrait so the next edit redraw focuses the refinement box.
    static FOCUS_REFINE_PROMPT: Cell<bool> = const { Cell::new(false) };
}

/// The page's change count.
pub(super) fn revision() -> u64 {
    REVISION.with(Cell::get)
}

fn change(act: impl FnOnce(&mut LookPage)) {
    LOOK.with(|page| act(&mut page.borrow_mut()));
    REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    super::seat::redraw();
}

fn read<T>(look: impl FnOnce(&LookPage) -> T) -> T {
    LOOK.with(|page| look(&page.borrow()))
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// A draft as the browser keeps it: with the hero it is for, so another hero never takes it.
#[derive(Serialize, Deserialize)]
struct KeptDraft {
    hero: u64,
    draft: LookDraft,
}

/// The draft the browser keeps for `hero`; an empty one for any other hero.
fn kept_draft(hero: u64) -> LookDraft {
    storage()
        .and_then(|storage| storage.get_item(DRAFT_STORAGE).ok().flatten())
        .and_then(|text| serde_json::from_str::<KeptDraft>(&text).ok())
        .filter(|kept| kept.hero == hero)
        .map(|kept| kept.draft)
        .unwrap_or_default()
}

/// Keeps the page's draft in the browser for its hero (none until the host has named the hero).
fn keep_draft(page: &LookPage) {
    let Some(controls) = &page.controls else {
        return;
    };
    let kept = KeptDraft {
        hero: controls.hero,
        draft: page.draft.clone(),
    };
    let (Some(storage), Ok(text)) = (storage(), serde_json::to_string(&kept)) else {
        return;
    };
    if let Err(error) = storage.set_item(DRAFT_STORAGE, &text) {
        log_error(
            ErrorSource::Asset,
            &format!("could not keep the look draft: {}", js_message(&error)),
        );
    }
}

/// What an ask of a look route came back with.
type Answer<T> = Result<T, CallError<LookErrorKind>>;

/// Reads the look route at `address`.
async fn get<T: DeserializeOwned>(address: &str) -> Answer<T> {
    super::seat::seat_call(Call::get(address)).await
}

/// Posts `body` to the look route at `address`. A look's change may wait on a model or a picture,
/// so it is given the time of work.
async fn post<Body: Serialize, T: DeserializeOwned>(address: &str, body: &Body) -> Answer<T> {
    super::seat::seat_call(Call::post(address, body).within(WORK_REQUEST_TIMEOUT_MS)).await
}

/// The value, or `None` with the refusal shown (and the studio read again when it moved on).
async fn value<T>(answer: Answer<T>) -> Option<T> {
    match answer {
        Ok(value) => Some(value),
        Err(CallError::Refused(rejection)) => {
            let kind = rejection.kind;
            if let Some(LookErrorKind::Seat(seat_kind)) = kind {
                // The seat itself refused (the host lost its key, say): the player reads the
                // seat's words, and the seat machine follows it as a seat route's refusal.
                change(|page| page.notice = Some(super::seat::refusal_words(Some(seat_kind))));
                super::seat::seat_refused(seat_kind);
                return None;
            }
            let notice = if kind == Some(LookErrorKind::StudioUnavailable) {
                "The creator is not available right now.".to_owned()
            } else {
                rejection.message
            };
            change(|page| page.notice = Some(notice));
            match kind {
                Some(LookErrorKind::KeptChanged) => {
                    spawn_local(refresh(POLL_EPOCH.with(Cell::get)));
                }
                // The seat has no hero (it changed hands, say): the phone starts a new one.
                Some(LookErrorKind::NoHero) => spawn_local(start_form()),
                _ => {}
            }
            None
        }
        Err(CallError::Net(_) | CallError::Unreadable { .. } | CallError::Unwritable { .. }) => {
            change(|page| page.notice = Some("The host could not be reached.".to_owned()));
            None
        }
    }
}

fn is_locked(studio: &LookStudioView) -> bool {
    matches!(
        studio.lock.as_ref().map(|lock| &lock.state),
        Some(LockState::Locked { .. })
    )
}

/// Fetches the locked hero's expression manifest when locked, or clears it otherwise.
async fn refresh_expressions(locked: bool) {
    if !locked {
        if read(|page| page.expressions.is_some()) {
            change(|page| page.expressions = None);
        }
        return;
    }
    if let Ok(expressions) = get::<ExpressionManifestView>(EXPRESSIONS).await
        && read(|page| page.expressions.as_ref() != Some(&expressions))
    {
        change(|page| page.expressions = Some(expressions));
    }
}

/// Reads the studio again; draws it when it changed. Also retries `PLAY_LOOK_CONTROLS` or
/// `PLAY_LOOK_START` when the initial load missed them so the studio never stalls on
/// `"Opening the look studio…"` (`BL-04`).
async fn refresh(epoch: u64) {
    if POLL_EPOCH.with(Cell::get) != epoch {
        return;
    }
    if let Ok(studio) = get::<LookStudioView>(PLAY_LOOK).await {
        if POLL_EPOCH.with(Cell::get) != epoch {
            return;
        }
        let locked = is_locked(&studio);
        let open_hero = studio.has_hero && studio.lock.is_none();
        let was_locked = read(|page| page.studio.as_ref().is_some_and(is_locked));
        if read(|page| page.studio.as_ref() != Some(&studio)) {
            change(|page| {
                let before = page.phase();
                page.studio = Some(studio);
                if !locked {
                    page.expressions = None;
                }
                if page.phase() != before {
                    page.actions_open = false;
                }
            });
        }
        if open_hero && read(|page| page.controls.is_none()) {
            let _ = load_controls().await;
        } else if !open_hero && !locked && read(|page| page.options.is_none()) {
            start_form().await;
        }
        refresh_expressions(locked).await;
        if locked && !was_locked {
            spawn_local(super::pages::poll_build());
        }
    }
}

/// Opens the studio as the seat machine enters `creation`: a look in the making goes on, anything
/// else starts a new hero. Starts the loop that follows the host.
pub(super) fn enter() {
    let epoch = POLL_EPOCH.with(|cell| {
        let next = cell.get().wrapping_add(1);
        cell.set(next);
        next
    });
    SHOWN.with(|shown| shown.set(true));
    FOCUS_REFINE_PROMPT.with(|focus| focus.set(false));
    super::pages::reset_build();
    change(|page| *page = LookPage::default());
    spawn_local(open(epoch));
    spawn_local(async move {
        while SHOWN.with(Cell::get) && POLL_EPOCH.with(Cell::get) == epoch {
            wait_ms(SEAT_POLL_MS).await;
            if SHOWN.with(Cell::get) && POLL_EPOCH.with(Cell::get) == epoch {
                refresh(epoch).await;
            }
        }
    });
}

/// The seat machine left `creation`.
pub(super) fn leave() {
    POLL_EPOCH.with(|cell| cell.set(cell.get().wrapping_add(1)));
    SHOWN.with(|shown| shown.set(false));
    FOCUS_REFINE_PROMPT.with(|focus| focus.set(false));
}

async fn open(epoch: u64) {
    let Some(studio) = value(get::<LookStudioView>(PLAY_LOOK).await).await else {
        return;
    };
    if POLL_EPOCH.with(Cell::get) != epoch {
        return;
    }
    // A hero of the seat that is not locked in yet reopens its own studio, with or without a
    // version made; with no such hero (or a locked one) the player starts a new one.
    let open_hero = studio.has_hero && studio.lock.is_none();
    let locked = is_locked(&studio);
    change(|page| {
        page.studio = Some(studio);
        if !locked {
            page.expressions = None;
        }
    });
    if locked {
        refresh_expressions(true).await;
        spawn_local(super::pages::poll_build());
        return;
    }
    if open_hero {
        // Keep `studio` in place even on transient control-fetch errors; the poll loop retries
        // `load_controls()` automatically instead of overwriting with `start_form()`.
        let _ = load_controls().await;
        return;
    }
    start_form().await;
}

/// The start form of a new hero: what it may be started as.
async fn start_form() {
    if let Some(options) = value(get::<LookStartOptions>(PLAY_LOOK_START).await).await {
        change(|page| {
            page.controls = None;
            page.options = Some(options);
        });
    }
}

/// The controls of the seat's hero, and the draft the browser kept for that hero; whether the
/// seat has such a hero.
async fn load_controls() -> bool {
    let Some(controls) = value(get::<LookControls>(PLAY_LOOK_CONTROLS).await).await else {
        return false;
    };
    change(|page| {
        page.draft = kept_draft(controls.hero);
        page.controls = Some(controls);
        page.notice = None;
    });
    true
}

fn field(id: &str) -> Option<Element> {
    web_sys::window()?.document()?.get_element_by_id(id)
}

/// The value of the input or text area `id`, read as its `value` property (both have one).
fn field_value(id: &str) -> Option<String> {
    let element: JsValue = field(id)?.into();
    let value = js_sys::Reflect::get(&element, &JsValue::from_str("value")).ok()?;
    value.as_string()
}

fn set_field(id: &str, text: &str) {
    let Some(element) = field(id) else {
        return;
    };
    // A field that will not take the text keeps what it shows; nothing depends on it.
    let _ = js_sys::Reflect::set(
        &element,
        &JsValue::from_str("value"),
        &JsValue::from_str(text),
    );
}

fn field_selection(id: &str) -> Option<(u32, u32)> {
    let element: JsValue = field(id)?.into();
    let start = js_sys::Reflect::get(&element, &JsValue::from_str("selectionStart"))
        .ok()?
        .as_f64()?;
    let end = js_sys::Reflect::get(&element, &JsValue::from_str("selectionEnd"))
        .ok()?
        .as_f64()?;
    Some((start.max(0.0) as u32, end.max(0.0) as u32))
}

fn set_field_selection(element: &Element, start: u32, end: u32) {
    if let Ok(set_range) = js_sys::Reflect::get(element, &JsValue::from_str("setSelectionRange"))
        && let Ok(func) = set_range.dyn_into::<js_sys::Function>()
    {
        let _ = func.call2(
            element,
            &JsValue::from_f64(f64::from(start)),
            &JsValue::from_f64(f64::from(end)),
        );
    }
}

/// Reads custom appearance text from the studio's single description field (and any legacy
/// details field if present), falling back to the stored prompt if the field is temporarily
/// hidden, so Auto-fill traits and Refine never drop typed instructions.
fn description_text() -> Option<String> {
    let refine_prompt = field_value(REFINE_PROMPT_FIELD_ID);
    let words = field_value(WORDS_FIELD_ID);
    read(|page| {
        let effective_refine = refine_prompt.as_deref().or(Some(page.prompt.as_str()));
        combine_refine_prompt(effective_refine, words.as_deref())
    })
}

/// Sends what a tap asks of the host, then sets the page from the answer.
async fn ask(tap: LookTap) {
    // Capture live form inputs BEFORE `change(...)` sets `pending_action` and redraws — setting
    // `pending_action` optimistically hides `#ph-look-refine-prompt` while generating, so reading
    // the DOM afterward would always see `None` (`BL-17`).
    let captured_details =
        matches!(tap, LookTap::ReadDetails).then(|| description_text().unwrap_or_default());
    let captured_refine = matches!(tap, LookTap::Refine).then(|| {
        let refine_prompt = field_value(REFINE_PROMPT_FIELD_ID);
        let words = field_value(WORDS_FIELD_ID);
        if let Some(text) = refine_prompt.as_ref() {
            LOOK.with(|page| page.borrow_mut().prompt = text.clone());
        }
        read(|page| page.refine_ask(refine_prompt.as_deref(), words.as_deref()))
    });
    if matches!(tap, LookTap::Start)
        && let Some(live_name) = field_value(NAME_FIELD_ID)
    {
        LOOK.with(|page| page.borrow_mut().name = live_name);
    }
    let pending = match &tap {
        LookTap::Refine => {
            let anew = read(|page| {
                page.studio
                    .as_ref()
                    .is_none_or(|studio| studio.kept.is_none())
                    || page.fresh
            });
            Some(if anew {
                crate::look::studio::LookPendingAction::GeneratingPortrait
            } else {
                crate::look::studio::LookPendingAction::RefiningPortrait
            })
        }
        LookTap::LockIn | LookTap::KeepAndLock(_) => {
            Some(crate::look::studio::LookPendingAction::LockingLook)
        }
        _ => None,
    };
    change(|page| {
        page.sending = true;
        page.pending_action = pending;
        page.notice = None;
        page.actions_open = false;
    });
    match tap {
        LookTap::ReadDetails => {
            let words = captured_details.unwrap_or_default();
            let read =
                value(post::<_, LookDetails>(PLAY_LOOK_DETAILS, &LookDetailsAsk { words }).await)
                    .await;
            if let Some(read) = read {
                change(|page| {
                    page.apply_details(read);
                    page.prompt.clear();
                    keep_draft(page);
                });
                set_field(REFINE_PROMPT_FIELD_ID, "");
                set_field(WORDS_FIELD_ID, "");
            }
        }
        LookTap::Refine => {
            // A new roll renders a new person from the base pose; otherwise the kept look is
            // edited with only what changed (plus any custom appearance or tune-up text from
            // either input box so typed instructions are never silently dropped).
            let ask = captured_refine.unwrap_or_else(|| read(|page| page.refine_ask(None, None)));
            let made = value(post::<_, LookVersion>(PLAY_LOOK_REFINE, &ask).await).await;
            if let Some(version) = made {
                // The version's draft has every control the player left unset rolled: show it.
                change(|page| {
                    page.draft = version.draft;
                    page.prompt.clear();
                    page.fresh = false;
                    keep_draft(page);
                });
                set_field(REFINE_PROMPT_FIELD_ID, "");
                set_field(WORDS_FIELD_ID, "");
                refresh(POLL_EPOCH.with(Cell::get)).await;
            }
        }
        LookTap::Roll => {
            if let Some(draft) =
                value(post::<_, LookDraft>(PLAY_LOOK_ROLL, &LookRollAsk {}).await).await
            {
                change(|page| {
                    page.fresh = page
                        .studio
                        .as_ref()
                        .is_some_and(|studio| studio.kept.is_some());
                    page.draft = draft;
                    page.prompt.clear();
                    keep_draft(page);
                });
            }
        }
        LookTap::Keep(version) => {
            let ask = LookVersionAsk { version };
            if settle(post(PLAY_LOOK_KEEP, &ask).await, Some(version)).await {
                FOCUS_REFINE_PROMPT.with(|focus| focus.set(true));
            }
        }
        LookTap::KeepAndLock(version) => {
            let ask = LookVersionAsk { version };
            if settle(post(PLAY_LOOK_KEEP, &ask).await, Some(version)).await {
                let lock_ask = read(|page| LookLockAsk {
                    draft: page.draft.clone(),
                });
                settle(post(PLAY_LOOK_LOCK, &lock_ask).await, None).await;
            }
        }
        LookTap::KeepOld(version) => {
            let ask = LookVersionAsk { version };
            let back_to = read(|page| page.studio.as_ref().and_then(|studio| studio.kept));
            settle(post(PLAY_LOOK_DISCARD, &ask).await, back_to).await;
        }
        LookTap::StartAgain => {
            settle(post(PLAY_LOOK_AGAIN, &LookAgainAsk {}).await, None).await;
        }
        LookTap::LockIn => {
            let ask = read(|page| LookLockAsk {
                draft: page.draft.clone(),
            });
            settle(post(PLAY_LOOK_LOCK, &ask).await, None).await;
        }
        LookTap::Start => {
            let ask = read(|page| LookStartAsk {
                name: page.name.trim().to_owned(),
                species: page.species.clone().unwrap_or_default(),
                class: page.class.clone().unwrap_or_default(),
            });
            if let Some(studio) =
                value(post::<_, LookStudioView>(PLAY_LOOK_START, &ask).await).await
            {
                change(|page| {
                    page.studio = Some(studio);
                    page.options = None;
                    page.expressions = None;
                    page.draft = LookDraft::default();
                    page.prompt.clear();
                    keep_draft(page);
                });
                if !load_controls().await {
                    change(|page| {
                        page.notice = Some("Finishing setup… retrying automatically.".to_owned());
                    });
                }
            }
        }
        LookTap::PreviewModel3d(path) => {
            open_model_3d(&path).await;
        }
        LookTap::RetryModel3d => {
            if value(post::<_, Model3dRetryReply>(MODEL_3D_RETRY, &Model3dRetryAsk {}).await)
                .await
                .is_some()
            {
                let epoch = POLL_EPOCH.with(Cell::get);
                refresh(epoch).await;
            }
        }
        _ => {}
    }
    change(|page| {
        page.sending = false;
        page.pending_action = None;
    });
}

/// Fetches the seat's locked hero 3D GLB with the seat key header and triggers a browser
/// download/inspect flow for the resulting binary.
async fn open_model_3d(path: &str) {
    let Some(key) = super::seat::seat_key() else {
        change(|page| page.notice = Some("The phone has no seat key.".to_owned()));
        return;
    };
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Ok(headers) = Headers::new() else {
        change(|page| page.notice = Some("Could not open your hero preview.".to_owned()));
        return;
    };
    if headers.set(SEAT_KEY_HEADER, &key).is_err() {
        change(|page| page.notice = Some("Could not open your hero preview.".to_owned()));
        return;
    }
    let init = RequestInit::new();
    init.set_headers(&headers);
    let url = scoped_path(path);
    let response = match JsFuture::from(window.fetch_with_str_and_init(&url, &init)).await {
        Ok(value) => match value.dyn_into::<Response>() {
            Ok(response) => response,
            Err(_) => {
                change(|page| {
                    page.notice = Some("Could not open your hero preview.".to_owned());
                });
                return;
            }
        },
        Err(_) => {
            change(|page| page.notice = Some("The host could not be reached.".to_owned()));
            return;
        }
    };
    if !response.ok() {
        change(|page| {
            page.notice = Some("Hero preview isn't ready yet.".to_owned());
        });
        return;
    }
    let blob_promise = js_sys::Reflect::get(&response, &JsValue::from_str("blob"))
        .ok()
        .and_then(|func| func.dyn_into::<js_sys::Function>().ok())
        .and_then(|func| func.call0(&response).ok())
        .and_then(|value| value.dyn_into::<js_sys::Promise>().ok());
    let Some(blob_promise) = blob_promise else {
        change(|page| page.notice = Some("Could not read your hero preview.".to_owned()));
        return;
    };
    let Ok(blob) = JsFuture::from(blob_promise).await else {
        change(|page| page.notice = Some("Could not read your hero preview.".to_owned()));
        return;
    };
    let url_api = js_sys::Reflect::get(&window, &JsValue::from_str("URL")).ok();
    let object_url = url_api
        .as_ref()
        .and_then(|api| js_sys::Reflect::get(api, &JsValue::from_str("createObjectURL")).ok())
        .and_then(|func| func.dyn_into::<js_sys::Function>().ok())
        .and_then(|func| url_api.as_ref().and_then(|api| func.call1(api, &blob).ok()))
        .and_then(|value| value.as_string());
    let Some(object_url) = object_url else {
        change(|page| page.notice = Some("Could not open your hero preview.".to_owned()));
        return;
    };
    if let Ok(anchor) = document.create_element("a")
        && anchor.set_attribute("href", &object_url).is_ok()
        && anchor.set_attribute("download", "hero-3d.glb").is_ok()
        && let Ok(link) = anchor.dyn_into::<web_sys::HtmlElement>()
    {
        link.click();
    }
    wait_ms(1_000).await;
    if let Some(api) = url_api.as_ref()
        && let Ok(revoke) = js_sys::Reflect::get(api, &JsValue::from_str("revokeObjectURL"))
        && let Ok(func) = revoke.dyn_into::<js_sys::Function>()
    {
        let _ = func.call1(api, &JsValue::from_str(&object_url));
    }
}

/// Sets the studio from an answer; the draft becomes the one of version `draft_of` when it has one
/// (a version kept, or gone back to). Returns whether the host accepted the request.
async fn settle(answer: Answer<LookStudioView>, draft_of: Option<u64>) -> bool {
    let Some(studio) = value(answer).await else {
        return false;
    };
    let locked = is_locked(&studio);
    let was_locked = read(|page| page.studio.as_ref().is_some_and(is_locked));
    change(|page| {
        if let Some(version) = studio
            .versions
            .iter()
            .find(|version| Some(version.id) == draft_of)
        {
            page.draft = version.draft.clone();
            page.fresh = false;
            keep_draft(page);
        }
        page.studio = Some(studio);
        if !locked {
            page.expressions = None;
        }
        page.prompt.clear();
        page.viewing = None;
        page.actions_open = false;
    });
    if locked {
        refresh_expressions(true).await;
        if !was_locked {
            spawn_local(super::pages::poll_build());
        }
    }
    true
}

/// The new hero's name as typed. The page is drawn again only when Start's readiness changes; the
/// field keeps its focus through that (`draw_into`).
pub(super) fn typed_name(name: String) {
    let flips = read(|page| page.name.trim().is_empty() != name.trim().is_empty());
    if flips {
        change(|page| page.name = name);
    } else {
        LOOK.with(|page| page.borrow_mut().name = name);
    }
}

/// The hero description / refinement prompt as typed. Stored without triggering a redraw so
/// typing never tears down the DOM, while surviving poll redraws and failed generation attempts.
pub(super) fn typed_prompt(prompt: String) {
    LOOK.with(|page| page.borrow_mut().prompt = prompt);
}

/// Takes a tap's action when it is the look studio's. Returns whether it was.
pub(super) fn on_action(action: &str) -> bool {
    let Some(tap) = LookTap::from_action(action) else {
        return false;
    };
    // An empty description box asks nothing: auto-filling traits is always optional.
    if tap == LookTap::ReadDetails && description_text().is_none() {
        return true;
    }
    if let LookTap::TakeSeat(hero) = tap {
        leave();
        super::seat::take_seat_hero(hero);
        return true;
    }
    if tap == LookTap::Done {
        leave();
        super::seat::back();
        return true;
    }
    let local = LOOK.with(|page| {
        let mut page = page.borrow_mut();
        let applied = page.apply_local(&tap);
        if applied {
            keep_draft(&page);
        }
        applied
    });
    if local {
        REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
        super::seat::redraw();
        return true;
    }
    if !read(|page| page.sending) {
        spawn_local(ask(tap));
    }
    true
}

/// Draws the studio into `layer`, keeping what was typed and where the body was scrolled.
pub(super) fn draw_into(
    layer: &Element,
    header: &PhoneHeader,
    scene: Option<&str>,
) -> Result<(), JsValue> {
    let words = field_value(WORDS_FIELD_ID);
    let refine_prompt = field_value(REFINE_PROMPT_FIELD_ID);
    let name = field_value(NAME_FIELD_ID);
    if refine_prompt.is_some() || name.is_some() {
        LOOK.with(|page| {
            let mut page = page.borrow_mut();
            if let Some(text) = refine_prompt.as_ref() {
                page.prompt.clone_from(text);
            }
            if let Some(text) = name.as_ref() {
                page.name.clone_from(text);
            }
        });
    }
    let focused = crate::dom::document()?
        .active_element()
        .map(|element| element.id())
        .filter(|id| id == NAME_FIELD_ID || id == WORDS_FIELD_ID || id == REFINE_PROMPT_FIELD_ID);
    let selection = focused.as_deref().and_then(field_selection);
    let scrolled = layer
        .query_selector(".ph-look-body")?
        .map(|body| body.scroll_top());
    let document = crate::dom::document()?;
    let screen = read(LookPage::screen);
    let phase = read(LookPage::phase);
    let shown = SHOWN_PHASE.with(|last| last.replace(Some(phase)));
    let to_stage =
        shown != Some(phase) && matches!(phase, LookPhase::Refining(_) | LookPhase::Comparing(_));
    clear(layer);
    append(
        layer,
        &crate::view::look::build(&document, &screen, header, scene)?,
    )?;
    if let Some(words) = words {
        set_field(WORDS_FIELD_ID, &words);
    }
    if let Some(refine_prompt) = refine_prompt {
        set_field(REFINE_PROMPT_FIELD_ID, &refine_prompt);
    }
    if let Some(name) = name {
        set_field(NAME_FIELD_ID, &name);
    }
    if let (Some(top), Some(body)) = (scrolled, layer.query_selector(".ph-look-body")?) {
        body.set_scroll_top(top);
    }
    if to_stage
        && screen.viewer.is_none()
        && let Some(stage) = layer.query_selector(".ph-stage-wrap, .ph-compare")?
    {
        stage.scroll_into_view();
    }
    let focus_refine = screen.viewer.is_none()
        && FOCUS_REFINE_PROMPT.with(Cell::get)
        && field(REFINE_PROMPT_FIELD_ID).is_some();
    let focus_id = if focus_refine {
        FOCUS_REFINE_PROMPT.with(|focus| focus.set(false));
        Some(REFINE_PROMPT_FIELD_ID.to_owned())
    } else {
        focused.clone()
    };
    if let Some(element) = focus_id.as_deref().and_then(field) {
        // Keep the portrait preview pinned in view: never scroll the portrait out of view when
        // focusing the edit input.
        if let Ok(focus_fn) = js_sys::Reflect::get(&element, &JsValue::from_str("focus"))
            && let Ok(func) = focus_fn.dyn_into::<js_sys::Function>()
        {
            let opts = js_sys::Object::new();
            let _ =
                js_sys::Reflect::set(&opts, &JsValue::from_str("preventScroll"), &JsValue::TRUE);
            let _ = func.call1(&element, &opts);
        }
        if focus_id == focused
            && let Some((start, end)) = selection
        {
            set_field_selection(&element, start, end);
        }
    }
    Ok(())
}

thread_local! {
    /// Where a press on the viewer's picture began, across the screen, for a swipe.
    static PRESSED_AT: Cell<Option<f64>> = const { Cell::new(None) };
}

/// How far a press must travel across the viewer's picture to step to the next or previous one.
const SWIPE_PX: f64 = 60.0;

/// The viewer's frame `event` happened in, if any.
fn viewer_frame(event: &web_sys::Event) -> Option<Element> {
    let target = event.target()?.dyn_into::<Element>().ok()?;
    target
        .closest(&format!(".{}", crate::view::look::VIEWER_FRAME_CLASS))
        .ok()?
}

fn client_x(event: &web_sys::Event) -> Option<f64> {
    js_sys::Reflect::get(event, &JsValue::from_str("clientX"))
        .ok()?
        .as_f64()
}

/// Whether the viewer's frame is zoomed in (its class names are the viewer's own).
fn is_zoomed(frame: &Element) -> bool {
    super::events::has_class(frame, crate::view::look::ZOOMED_CLASS)
}

/// A double tap on the viewer's picture zooms it in, or back out: presentation only.
pub(super) fn on_double_tap(event: &web_sys::Event) {
    if let Some(frame) = viewer_frame(event) {
        let zoomed = is_zoomed(&frame);
        let base = crate::view::look::VIEWER_FRAME_CLASS;
        let class = if zoomed {
            base.to_owned()
        } else {
            format!("{base} {}", crate::view::look::ZOOMED_CLASS)
        };
        frame.set_class_name(&class);
    }
}

/// A press on the viewer's picture: where a swipe starts.
pub(super) fn on_press(event: &web_sys::Event) {
    let start = viewer_frame(event).and_then(|_| client_x(event));
    PRESSED_AT.with(|pressed| pressed.set(start));
}

/// A press let go: a swipe across the unzoomed picture steps to the next or previous one.
pub(super) fn on_release(event: &web_sys::Event) {
    let Some(start) = PRESSED_AT.with(|pressed| pressed.take()) else {
        return;
    };
    let zoomed = viewer_frame(event).is_some_and(|frame| is_zoomed(&frame));
    let Some(end) = client_x(event).filter(|_| !zoomed) else {
        return;
    };
    // The viewer's own step control says where a step goes, in the studio and in the lobby.
    let control = match end - start {
        moved if moved <= -SWIPE_PX => ".ph-viewer-next",
        moved if moved >= SWIPE_PX => ".ph-viewer-previous",
        _ => return,
    };
    let action = crate::dom::document()
        .ok()
        .and_then(|document| document.query_selector(control).ok().flatten())
        .and_then(|step| step.get_attribute("data-action"));
    if let Some(action) = action {
        super::seat::dispatch(&action);
    }
}
