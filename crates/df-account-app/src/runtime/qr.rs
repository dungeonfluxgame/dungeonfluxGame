use js_sys::{Array, Function, Object, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{HtmlVideoElement, MediaStream, MediaStreamConstraints, MediaStreamTrack, Window};

use crate::{
    qr_scan::{QR_VIDEO_ID, QrScanOutcome, QrScanProblem, parse_qr_payload},
    state::Msg,
};

use super::{
    App,
    browser::{Timeout, refused},
};

/// Interval between `BarcodeDetector.detect()` frames while scanning a QR code, in milliseconds.
const QR_SCAN_INTERVAL_MS: i32 = 250;

/// An active inline camera QR scanner owned by the runtime; stopping it releases all video tracks.
pub(super) struct QrScanner {
    id: u64,
    generation: u64,
    pub(super) stream: Option<MediaStream>,
    detector: JsValue,
    timer: Option<Timeout>,
}

impl App {
    pub(super) fn stop_qr_scanner(&self) {
        let scanner = self.state.borrow_mut().qr_scanner.take();
        if let Some(scanner) = scanner {
            if let Some(stream) = scanner.stream {
                stop_stream_tracks(&stream);
            }
            if let Some(timer) = scanner.timer {
                self.retire(timer);
            }
        }
    }

    pub(super) fn start_qr_scanner(&self, generation: u64) {
        self.stop_qr_scanner();
        let Some(detector) = make_qr_detector(&self.window) else {
            self.enqueue(vec![Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoDetector),
            }]);
            return;
        };
        let Ok(media_devices) = self.window.navigator().media_devices() else {
            self.enqueue(vec![Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoCamera),
            }]);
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
            self.enqueue(vec![Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoCamera),
            }]);
            return;
        };
        let id = self.state.borrow_mut().next_id();
        self.state.borrow_mut().qr_scanner = Some(QrScanner {
            id,
            generation,
            stream: None,
            detector,
            timer: None,
        });
        let this = self.this.clone();
        spawn_local(async move {
            let outcome = JsFuture::from(promise).await;
            let Some(app) = this.upgrade() else {
                if let Ok(stream_js) = outcome
                    && let Ok(stream) = stream_js.dyn_into::<MediaStream>()
                {
                    stop_stream_tracks(&stream);
                }
                return;
            };
            app.drop_retired();
            app.on_qr_stream_ready(id, generation, outcome);
        });
    }

    fn on_qr_stream_ready(&self, id: u64, generation: u64, outcome: Result<JsValue, JsValue>) {
        let stream = match outcome.and_then(|value| value.dyn_into::<MediaStream>()) {
            Ok(stream) => stream,
            Err(_) => {
                let active = self
                    .state
                    .borrow()
                    .qr_scanner
                    .as_ref()
                    .is_some_and(|scanner| scanner.id == id);
                if active {
                    self.stop_qr_scanner();
                    self.dispatch(Msg::QrScanOutcome {
                        generation,
                        outcome: QrScanOutcome::Unavailable(QrScanProblem::NoCamera),
                    });
                }
                return;
            }
        };
        let attached = {
            let mut state = self.state.borrow_mut();
            match state.qr_scanner.as_mut() {
                Some(scanner) if scanner.id == id => {
                    scanner.stream = Some(stream.clone());
                    true
                }
                _ => false,
            }
        };
        if !attached {
            stop_stream_tracks(&stream);
            return;
        }
        let Some(video) = self
            .window
            .document()
            .and_then(|document| document.get_element_by_id(QR_VIDEO_ID))
            .and_then(|element| element.dyn_into::<HtmlVideoElement>().ok())
        else {
            self.stop_qr_scanner();
            return;
        };
        video.set_muted(true);
        video.set_src_object(Some(&stream));
        if let Ok(play_promise) = video.play() {
            spawn_local(async move {
                let _ = JsFuture::from(play_promise).await;
            });
        }
        self.schedule_qr_tick(id, generation);
    }

    fn schedule_qr_tick(&self, id: u64, generation: u64) {
        let this = self.this.clone();
        let started = Timeout::start(&self.window, QR_SCAN_INTERVAL_MS, move || {
            if let Some(app) = this.upgrade() {
                app.drop_retired();
                app.qr_scan_tick(id, generation);
            }
        });
        match started {
            Ok(timeout) => {
                let replaced = {
                    let mut state = self.state.borrow_mut();
                    match state.qr_scanner.as_mut() {
                        Some(scanner) if scanner.id == id => scanner.timer.replace(timeout),
                        _ => Some(timeout),
                    }
                };
                if let Some(old) = replaced {
                    self.retire(old);
                }
            }
            Err(_) => {
                refused("timer");
                self.stop_qr_scanner();
            }
        }
    }

    fn qr_scan_tick(&self, id: u64, generation: u64) {
        let (detector, old_timer) = {
            let mut state = self.state.borrow_mut();
            let Some(scanner) = state.qr_scanner.as_mut().filter(|s| s.id == id) else {
                return;
            };
            (scanner.detector.clone(), scanner.timer.take())
        };
        if let Some(timer) = old_timer {
            self.retire(timer);
        }
        let Some(video) = self
            .window
            .document()
            .and_then(|document| document.get_element_by_id(QR_VIDEO_ID))
            .and_then(|element| element.dyn_into::<HtmlVideoElement>().ok())
        else {
            self.stop_qr_scanner();
            return;
        };
        if video.ready_state() < 2 {
            self.schedule_qr_tick(id, generation);
            return;
        }
        let Ok(detect_fn) = Reflect::get(&detector, &JsValue::from_str("detect"))
            .and_then(|value| value.dyn_into::<Function>())
        else {
            self.stop_qr_scanner();
            self.dispatch(Msg::QrScanOutcome {
                generation,
                outcome: QrScanOutcome::Unavailable(QrScanProblem::NoDetector),
            });
            return;
        };
        let Ok(promise) = detect_fn
            .call1(&detector, &video)
            .and_then(|value| value.dyn_into::<Promise>())
        else {
            self.schedule_qr_tick(id, generation);
            return;
        };
        let this = self.this.clone();
        let origin = self.window.location().origin().unwrap_or_default();
        spawn_local(async move {
            let detected = JsFuture::from(promise).await.ok();
            let Some(app) = this.upgrade() else {
                return;
            };
            app.drop_retired();
            let still_active = app
                .state
                .borrow()
                .qr_scanner
                .as_ref()
                .is_some_and(|scanner| scanner.id == id && scanner.generation == generation);
            if !still_active {
                return;
            }
            if let Some(raw) = detected.as_ref().and_then(first_qr_raw_value) {
                match parse_qr_payload(&raw, &origin) {
                    Ok(scanned) => {
                        app.stop_qr_scanner();
                        app.dispatch(Msg::QrScanOutcome {
                            generation,
                            outcome: QrScanOutcome::Scanned(scanned),
                        });
                        return;
                    }
                    Err(problem) => {
                        app.dispatch(Msg::QrScanOutcome {
                            generation,
                            outcome: QrScanOutcome::Problem(problem),
                        });
                    }
                }
            }
            let still_active = app
                .state
                .borrow()
                .qr_scanner
                .as_ref()
                .is_some_and(|scanner| scanner.id == id && scanner.generation == generation);
            if still_active {
                app.schedule_qr_tick(id, generation);
            }
        });
    }
}

pub(super) fn stop_stream_tracks(stream: &MediaStream) {
    let tracks = stream.get_tracks();
    for index in 0..tracks.length() {
        if let Ok(track) = tracks.get(index).dyn_into::<MediaStreamTrack>() {
            track.stop();
        }
    }
}

fn make_qr_detector(window: &Window) -> Option<JsValue> {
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

fn first_qr_raw_value(found: &JsValue) -> Option<String> {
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
