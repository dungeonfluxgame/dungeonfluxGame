//! Browser Screen Wake Lock API wrapper so TVs and player phones stay awake during live sessions.
//!
//! Uses `js_sys::Reflect` on `window.navigator.wakeLock.request("screen")` so no extra `web-sys`
//! features or crates are needed. Re-acquires automatically when the tab becomes visible again
//! (per W3C Screen Wake Lock spec, browsers release wake locks on hide), releases cleanly on
//! `pagehide` / `beforeunload`, and degrades silently if unsupported or rejected by policy.

use std::cell::RefCell;

use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Document, Event};

#[derive(Default)]
struct WakeLockState {
    enabled: bool,
    requesting: bool,
    listeners_bound: bool,
    retried_on_gesture: bool,
    sentinel: Option<JsValue>,
}

thread_local! {
    static WAKE_LOCK: RefCell<WakeLockState> = RefCell::new(WakeLockState::default());
}

fn is_document_visible(document: &Document) -> bool {
    js_sys::Reflect::get(document, &JsValue::from_str("visibilityState"))
        .ok()
        .and_then(|value| value.as_string())
        .map_or_else(|| !document.hidden(), |state| state == "visible")
}

fn is_visible() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .is_some_and(|document| is_document_visible(&document))
}

fn is_sentinel_active(sentinel: &JsValue) -> bool {
    !js_sys::Reflect::get(sentinel, &JsValue::from_str("released"))
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

fn release_sentinel(sentinel: JsValue) {
    if !is_sentinel_active(&sentinel) {
        return;
    }
    let Ok(release_val) = js_sys::Reflect::get(&sentinel, &JsValue::from_str("release")) else {
        return;
    };
    let Ok(release_fn) = release_val.dyn_into::<js_sys::Function>() else {
        return;
    };
    if let Ok(result) = release_fn.call0(&sentinel)
        && let Ok(promise) = result.dyn_into::<js_sys::Promise>()
    {
        spawn_local(async move {
            let _ = JsFuture::from(promise).await;
        });
    }
}

fn bind_unload_listeners() {
    let already_bound = WAKE_LOCK.with(|state| {
        let mut state = state.borrow_mut();
        if state.listeners_bound {
            true
        } else {
            state.listeners_bound = true;
            false
        }
    });
    if already_bound {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    for event_name in ["pagehide", "beforeunload"] {
        let on_leave = Closure::<dyn FnMut(Event)>::new(|_: Event| release());
        if window
            .add_event_listener_with_callback(event_name, on_leave.as_ref().unchecked_ref())
            .is_ok()
        {
            on_leave.forget();
        }
    }
}

fn acquire() {
    if !is_visible() {
        return;
    }
    let should_request = WAKE_LOCK.with(|state| {
        let mut state = state.borrow_mut();
        if !state.enabled || state.requesting {
            return false;
        }
        if let Some(sentinel) = &state.sentinel {
            if is_sentinel_active(sentinel) {
                return false;
            }
            state.sentinel = None;
        }
        true
    });
    if !should_request {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let navigator = window.navigator();
    let Ok(wake_lock) = js_sys::Reflect::get(&navigator, &JsValue::from_str("wakeLock")) else {
        return;
    };
    if wake_lock.is_undefined() || wake_lock.is_null() {
        return;
    }
    let Ok(request_val) = js_sys::Reflect::get(&wake_lock, &JsValue::from_str("request")) else {
        return;
    };
    let Ok(request_fn) = request_val.dyn_into::<js_sys::Function>() else {
        return;
    };
    let Ok(result) = request_fn.call1(&wake_lock, &JsValue::from_str("screen")) else {
        return;
    };
    let Ok(promise) = result.dyn_into::<js_sys::Promise>() else {
        return;
    };
    WAKE_LOCK.with(|state| {
        state.borrow_mut().requesting = true;
    });
    spawn_local(async move {
        let outcome = JsFuture::from(promise).await;
        let stale = WAKE_LOCK.with(|state| {
            let mut state = state.borrow_mut();
            state.requesting = false;
            match outcome {
                Ok(sentinel) if state.enabled && is_visible() => state.sentinel.replace(sentinel),
                Ok(sentinel) => Some(sentinel),
                Err(_) => None,
            }
        });
        if let Some(sentinel) = stale {
            release_sentinel(sentinel);
        }
    });
}

/// Enables automatic Screen Wake Lock management for this page and requests a lock immediately.
pub fn enable() {
    WAKE_LOCK.with(|state| {
        state.borrow_mut().enabled = true;
    });
    bind_unload_listeners();
    acquire();
}

/// Re-acquires the Screen Wake Lock when the document becomes visible again.
pub fn on_visibility_change() {
    if is_visible() {
        acquire();
    }
}

/// Retries acquiring the Screen Wake Lock once on the first user gesture if an earlier automatic
/// request was blocked by browser policy before user activation.
pub fn on_user_gesture() {
    let should_retry = WAKE_LOCK.with(|state| {
        let mut state = state.borrow_mut();
        if !state.enabled || state.requesting || state.retried_on_gesture {
            return false;
        }
        if state.sentinel.as_ref().is_some_and(is_sentinel_active) {
            return false;
        }
        state.retried_on_gesture = true;
        true
    });
    if should_retry {
        acquire();
    }
}

/// Releases any held Screen Wake Lock sentinel cleanly.
pub fn release() {
    let held = WAKE_LOCK.with(|state| state.borrow_mut().sentinel.take());
    if let Some(sentinel) = held {
        release_sentinel(sentinel);
    }
}
