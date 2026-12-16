use std::rc::Rc;

use js_sys::{Date, Function, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Event, EventTarget, Window, console};

use crate::{
    diagnostics::{self, Event as Log},
    entry::{Host, Location},
    state::Msg,
};

use super::{APP, App};

/// The `sessionStorage` key that keeps the language chosen by `?lang=` for the browser session.
pub(super) const LANGUAGE_KEY: &str = "df-language";

pub(super) fn console_error(event: Log<'_>) {
    console::error_1(&JsValue::from_str(&diagnostics::line(event)));
}

pub(super) fn console_warn(event: Log<'_>) {
    console::warn_1(&JsValue::from_str(&diagnostics::line(event)));
}

pub(super) fn refused(what: &'static str) {
    console_error(Log::BrowserRefused { what });
}

fn now_ms() -> u64 {
    // `Date.now()` is a whole number of milliseconds, never negative.
    Date::now().max(0.0) as u64
}

/// The page's monotonic clock: milliseconds since the page opened (`performance.now()`), which a
/// change of the device's time never moves. The page's timers (polling, freshness, the retries of
/// an acknowledgement) run on it.
pub(super) fn elapsed_ms() -> u64 {
    // Never negative; the fraction is dropped. Every browser that runs this page has
    // `performance`; without it the wall clock still keeps the timers going.
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or_else(now_ms, |performance| performance.now().max(0.0) as u64)
}

/// Both of the browser's clocks, as the model takes them.
pub(super) fn clock() -> Msg {
    Msg::Clock {
        now_ms: now_ms(),
        elapsed_ms: elapsed_ms(),
    }
}

/// A `setTimeout` whose closure it owns; dropping it clears the timer.
pub(super) struct Timeout {
    window: Window,
    handle: i32,
    _closure: Closure<dyn FnMut()>,
}

impl Timeout {
    pub(super) fn start(
        window: &Window,
        delay_ms: i32,
        callback: impl FnMut() + 'static,
    ) -> Result<Self, JsValue> {
        let closure = Closure::<dyn FnMut()>::new(callback);
        let handle = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            closure.as_ref().unchecked_ref(),
            delay_ms,
        )?;
        Ok(Self {
            window: window.clone(),
            handle,
            _closure: closure,
        })
    }

    pub(super) fn cancel(&self) {
        self.window.clear_timeout_with_handle(self.handle);
    }
}

impl Drop for Timeout {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// A listener and its closure; dropping it removes the listener.
pub(super) struct Listener {
    target: EventTarget,
    kind: &'static str,
    closure: Closure<dyn FnMut(Event)>,
}

impl Listener {
    pub(super) fn add(
        target: &EventTarget,
        kind: &'static str,
        handler: impl FnMut(Event) + 'static,
    ) -> Result<Self, JsValue> {
        let closure = Closure::<dyn FnMut(Event)>::new(handler);
        target.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref())?;
        Ok(Self {
            target: target.clone(),
            kind,
            closure,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if self
            .target
            .remove_event_listener_with_callback(self.kind, self.closure.as_ref().unchecked_ref())
            .is_err()
        {
            refused("listener");
        }
    }
}

/// Calls `target[name](argument)` and returns what it returned.
fn call_method(
    target: &JsValue,
    name: &str,
    argument: Option<&JsValue>,
) -> Result<JsValue, JsValue> {
    let function = Reflect::get(target, &JsValue::from_str(name))?
        .dyn_into::<Function>()
        .map_err(|_| JsValue::from_str("not a function"))?;
    match argument {
        Some(argument) => function.call1(target, argument),
        None => function.call0(target),
    }
}

/// Starts `navigator.clipboard.writeText` inside the click that asked for it (the browser only
/// allows it during a user gesture) and logs a refusal when it fails.
pub(super) fn copy_text(window: &Window, text: &str) {
    let started = Reflect::get(&window.navigator(), &JsValue::from_str("clipboard"))
        .and_then(|clipboard| call_method(&clipboard, "writeText", Some(&JsValue::from_str(text))))
        .and_then(|promise| promise.dyn_into::<Promise>());
    match started {
        Ok(promise) => spawn_local(async move {
            if JsFuture::from(promise).await.is_err() {
                refused("clipboard");
            }
        }),
        Err(_) => refused("clipboard"),
    }
}

/// Hands a text file to the browser through a temporary object URL and anchor. The browser reports
/// nothing back about the download itself: `true` means the link was prepared and clicked, not
/// that a file was saved.
pub(super) fn download_text(window: &Window, filename: &str, content: &str) -> bool {
    let parts = js_sys::Array::new();
    parts.push(&JsValue::from_str(content));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else {
        refused("download");
        return false;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        refused("download");
        return false;
    };
    let anchor = window
        .document()
        .and_then(|document| document.create_element("a").ok())
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok());
    let is_started = anchor.is_some_and(|anchor| {
        let is_prepared = anchor.set_attribute("href", &url).is_ok()
            && anchor.set_attribute("download", filename).is_ok();
        if is_prepared {
            anchor.click();
        }
        is_prepared
    });
    if !is_started {
        refused("download");
    }
    let _ = web_sys::Url::revoke_object_url(&url);
    is_started
}

pub(super) fn read_location(window: &Window) -> Location {
    let location = window.location();
    let read = |value: Result<String, JsValue>| {
        value.unwrap_or_else(|_| {
            refused("location");
            String::new()
        })
    };
    let search = read(location.search());
    let hash = read(location.hash());
    Location {
        path: read(location.pathname()),
        query: search.strip_prefix('?').unwrap_or(&search).to_owned(),
        fragment: hash.strip_prefix('#').unwrap_or(&hash).to_owned(),
    }
}

pub(super) fn location_key(location: &Location) -> String {
    format!("{}?{}", location.path, location.query)
}

pub(super) struct BrowserHost {
    pub(super) window: Window,
}

impl Host for BrowserHost {
    fn location(&self) -> Location {
        read_location(&self.window)
    }

    fn offset_east_minutes(&self) -> i32 {
        // `getTimezoneOffset` is minutes west of UTC and a whole number.
        (-Date::new_0().get_timezone_offset()).round() as i32
    }

    fn replace_state(&mut self, path: &str) {
        let result = self
            .window
            .history()
            .and_then(|history| history.replace_state_with_url(&JsValue::NULL, "", Some(path)));
        if result.is_err() {
            refused("history");
        }
    }

    fn install_panic_hook(&mut self) {
        std::panic::set_hook(Box::new(|info| {
            console_error(Log::Panicked {
                message: &info.to_string(),
            });
        }));
    }

    fn stored_language(&self) -> Option<crate::copy::Lang> {
        self.window
            .session_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item(LANGUAGE_KEY).ok().flatten())
            .and_then(|code| crate::copy::Lang::from_code(&code))
    }

    fn remember_language(&mut self, language: crate::copy::Lang) {
        let kept = self
            .window
            .session_storage()
            .ok()
            .flatten()
            .is_some_and(|storage| storage.set_item(LANGUAGE_KEY, language.code()).is_ok());
        if !kept {
            refused("language");
        }
    }

    fn start_router(&mut self, started: Msg, language: crate::copy::Lang) {
        if let Msg::Started { route, .. } = &started {
            console::info_1(&JsValue::from_str(&diagnostics::line(Log::Booted {
                route: route.name(),
            })));
        }
        let mounted = self.window.document().and_then(|document| {
            document
                .get_element_by_id("app")
                .map(|mount| (document, mount))
        });
        let Some((document, mount)) = mounted else {
            refused("mount");
            return;
        };
        match App::start(self.window.clone(), document, mount) {
            Ok(app) => {
                APP.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&app)));
                app.dispatch(Msg::LanguageChosen(language));
                app.dispatch(started);
            }
            Err(_) => refused("listener"),
        }
    }
}

/// The browser's UTC offset (minutes east) for one instant, so daylight saving is right for every
/// date shown or asked for, not just for today.
pub(super) fn browser_offset_east_at(at_ms: u64) -> i32 {
    // `getTimezoneOffset` is minutes west of UTC and a whole number.
    (-Date::new(&JsValue::from_f64(at_ms as f64)).get_timezone_offset()).round() as i32
}
