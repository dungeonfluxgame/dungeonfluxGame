//! Inline rear-camera QR code scanner for the phone room-code join screen.
//!
//! Uses `navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment" } })` and the
//! browser `BarcodeDetector` API via `js_sys::Reflect`. Every open `MediaStream` track is stopped
//! on Cancel, successful scan, or leaving the room-code screen.

use std::cell::{Cell, RefCell};

use js_sys::{Array, Function, Object, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Document, Element, HtmlVideoElement, MediaStream, MediaStreamConstraints, MediaStreamTrack,
};

use super::frames::wait_ms;
use crate::dom::{append, element, set_action, text_element};
use crate::qr_scan::{ScannedQr, parse_qr_payload};
use crate::seat::screen::SeatTap;

/// DOM id of the inline QR scanner panel inserted into `.ph-join-body`.
const PANEL_ID: &str = "ph-qr-scanner";
/// DOM id of the inline `<video>` viewfinder.
const VIDEO_ID: &str = "ph-qr-video";
/// DOM id of the scanner's live status or fallback message.
const STATUS_ID: &str = "ph-qr-status";
/// Interval between `BarcodeDetector.detect()` frames while scanning, in milliseconds.
const SCAN_INTERVAL_MS: u64 = 250;

const NO_DETECTOR_WORDS: &str = "In-browser QR scanning isn't available in this browser. \
    Point your phone's camera app at the TV's QR code, or type the 6-character code above.";
const NO_CAMERA_WORDS: &str = "Camera access wasn't allowed or no camera was found. \
    Point your phone's camera app at the TV's QR code, or type the 6-character code above.";
const READY_WORDS: &str = "Point your camera at the QR code on the table's screen.";

thread_local! {
    /// Monotonic generation incremented on every start/stop so stale async loops exit and release
    /// any late `getUserMedia` streams immediately.
    static GENERATION: Cell<u64> = const { Cell::new(0) };
    /// Active camera stream whose tracks are stopped when the scanner closes.
    static ACTIVE_STREAM: RefCell<Option<MediaStream>> = const { RefCell::new(None) };
}

fn next_generation() -> u64 {
    GENERATION.with(|cell| {
        let next = cell.get().wrapping_add(1);
        cell.set(next);
        next
    })
}

fn current_generation() -> u64 {
    GENERATION.with(Cell::get)
}

fn stop_stream_tracks(stream: &MediaStream) {
    let tracks = stream.get_tracks();
    for index in 0..tracks.length() {
        if let Ok(track) = tracks.get(index).dyn_into::<MediaStreamTrack>() {
            track.stop();
        }
    }
}

fn clear_active_stream() {
    if let Some(stream) = ACTIVE_STREAM.with(|slot| slot.borrow_mut().take()) {
        stop_stream_tracks(&stream);
    }
}

/// Stops any running QR scanner loop, releases all camera tracks, and removes the inline panel.
pub(super) fn stop() {
    next_generation();
    clear_active_stream();
    if let Some(panel) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(PANEL_ID))
    {
        panel.remove();
    }
}

/// Opens the inline QR scanner viewfinder under `.ph-join-body` and begins scanning.
pub(super) fn start() {
    stop();
    let generation = next_generation();
    let Ok(document) = crate::dom::document() else {
        return;
    };
    let Some(body) = document.query_selector(".ph-join-body").ok().flatten() else {
        return;
    };
    let Ok(panel) = build_panel(&document) else {
        return;
    };
    if append(&body, &panel).is_err() {
        return;
    }
    spawn_local(run_scanner(generation));
}

fn build_panel(document: &Document) -> Result<Element, JsValue> {
    let panel = element(document, "section", "ph-glass ph-qr-scanner")?;
    panel.set_attribute("id", PANEL_ID)?;
    let video = element(document, "video", "ph-qr-video")?;
    video.set_attribute("id", VIDEO_ID)?;
    video.set_attribute("playsinline", "")?;
    video.set_attribute("muted", "")?;
    video.set_attribute("autoplay", "")?;
    video.set_attribute("hidden", "")?;
    append(&panel, &video)?;
    let status = text_element(document, "p", "ph-qr-status", "Opening camera...")?;
    status.set_attribute("id", STATUS_ID)?;
    status.set_attribute("role", "status")?;
    append(&panel, &status)?;
    let cancel = text_element(document, "button", "ph-btn ph-btn-secondary", "Cancel")?;
    cancel.set_attribute("type", "button")?;
    set_action(&cancel, &SeatTap::CancelScanQr.action())?;
    append(&panel, &cancel)?;
    Ok(panel)
}

fn set_status(text: &str) {
    if let Some(status) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(STATUS_ID))
    {
        status.set_text_content(Some(text));
    }
}

fn make_qr_detector(window: &web_sys::Window) -> Option<JsValue> {
    let ctor = Reflect::get(window, &JsValue::from_str("BarcodeDetector"))
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    let formats = Array::new();
    formats.push(&JsValue::from_str("qr_code"));
    let options = Object::new();
    Reflect::set(&options, &JsValue::from_str("formats"), &formats).ok()?;
    let args = Array::new();
    args.push(&options);
    Reflect::construct(&ctor, &args).ok()
}

async fn run_scanner(generation: u64) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(detector) = make_qr_detector(&window) else {
        set_status(NO_DETECTOR_WORDS);
        return;
    };
    let Ok(media_devices) = window.navigator().media_devices() else {
        set_status(NO_CAMERA_WORDS);
        return;
    };
    let video_opts = Object::new();
    let _ = Reflect::set(
        &video_opts,
        &JsValue::from_str("facingMode"),
        &JsValue::from_str("environment"),
    );
    let constraints = MediaStreamConstraints::new();
    constraints.set_video(&video_opts.into());
    let Ok(promise) = media_devices.get_user_media_with_constraints(&constraints) else {
        set_status(NO_CAMERA_WORDS);
        return;
    };
    let Ok(stream_js) = JsFuture::from(promise).await else {
        if current_generation() == generation {
            set_status(NO_CAMERA_WORDS);
        }
        return;
    };
    let Ok(stream) = stream_js.dyn_into::<MediaStream>() else {
        if current_generation() == generation {
            set_status(NO_CAMERA_WORDS);
        }
        return;
    };
    if current_generation() != generation {
        stop_stream_tracks(&stream);
        return;
    }
    ACTIVE_STREAM.with(|slot| {
        if let Some(old) = slot.borrow_mut().replace(stream.clone()) {
            stop_stream_tracks(&old);
        }
    });
    let Some(video) = window
        .document()
        .and_then(|document| document.get_element_by_id(VIDEO_ID))
        .and_then(|element| element.dyn_into::<HtmlVideoElement>().ok())
    else {
        stop();
        return;
    };
    video.set_muted(true);
    let _ = video.remove_attribute("hidden");
    video.set_src_object(Some(&stream));
    if let Ok(play_promise) = video.play() {
        let _ = JsFuture::from(play_promise).await;
    }
    if current_generation() != generation {
        clear_active_stream();
        return;
    }
    set_status(READY_WORDS);
    let origin = window.location().origin().unwrap_or_default();
    let Ok(detect_fn) = Reflect::get(&detector, &JsValue::from_str("detect"))
        .and_then(|value| value.dyn_into::<Function>())
    else {
        set_status(NO_DETECTOR_WORDS);
        clear_active_stream();
        return;
    };
    while current_generation() == generation {
        if video.ready_state() >= 2
            && let Ok(promise_js) = detect_fn.call1(&detector, &video)
            && let Ok(promise) = promise_js.dyn_into::<Promise>()
            && let Ok(found_js) = JsFuture::from(promise).await
        {
            if current_generation() != generation {
                break;
            }
            if let Some(raw) = first_raw_value(&found_js) {
                match parse_qr_payload(&raw, &origin) {
                    Ok(ScannedQr::Navigate(relative_url)) => {
                        stop();
                        let _ = window.location().assign(&relative_url);
                        return;
                    }
                    Ok(ScannedQr::RoomCode(code)) => {
                        stop();
                        super::seat::submit_scanned_code(code).await;
                        return;
                    }
                    Err(error) => set_status(&error.to_string()),
                }
            }
        }
        wait_ms(SCAN_INTERVAL_MS).await;
    }
}

fn first_raw_value(found: &JsValue) -> Option<String> {
    let array = found.dyn_ref::<Array>()?;
    for index in 0..array.length() {
        let item = array.get(index);
        if let Ok(raw) = Reflect::get(&item, &JsValue::from_str("rawValue"))
            && let Some(text) = raw.as_string()
            && !text.trim().is_empty()
        {
            return Some(text);
        }
    }
    None
}
