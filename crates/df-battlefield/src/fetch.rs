//! Reading the battle host's addresses from the page.
#[cfg(target_arch = "wasm32")]
use std::fmt;

#[cfg(target_arch = "wasm32")]
use js_sys::{Function, Object, Reflect, Uint8Array};
#[cfg(target_arch = "wasm32")]
use serde::de::DeserializeOwned;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;
#[cfg(target_arch = "wasm32")]
use web_sys::{RequestInit, Response};

fn is_valid_session_segment(sid: &str) -> bool {
    (16..=64).contains(&sid.len())
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Extracts `(prefix, session_id)` from `pathname` when hosted under `/s/<sid>`,
/// `/gameplay/s/<sid>`, or `/sessions/<sid>`.
fn session_route_from_pathname(pathname: &str) -> Option<(String, &str)> {
    for mount in ["/s/", "/gameplay/s/", "/sessions/"] {
        if let Some(rest) = pathname.strip_prefix(mount) {
            let sid = rest.split('/').next().unwrap_or("");
            if is_valid_session_segment(sid) {
                return Some((format!("{mount}{sid}"), sid));
            }
        }
    }
    None
}

/// Extracts the session route prefix (`/s/<session_id>`, `/gameplay/s/<session_id>`, or
/// `/sessions/<session_id>`) from `pathname`, or an empty string otherwise.
fn session_prefix_from_pathname(pathname: &str) -> String {
    session_route_from_pathname(pathname)
        .map(|(prefix, _)| prefix)
        .unwrap_or_default()
}

/// Prefixes `/battle`, `/battle/...`, `/dev/battle/...`, and `/playground/media/...` addresses
/// with the session route prefix extracted from `pathname`, unless `address` is already scoped.
pub(crate) fn scope_with_pathname(pathname: &str, address: &str) -> String {
    let already_scoped = address.starts_with("/s/")
        || address.starts_with("/gameplay/s/")
        || address.starts_with("/sessions/");
    if !already_scoped
        && (address.starts_with("/battle/")
            || address == "/battle"
            || address.starts_with("/dev/battle/")
            || address.starts_with("/playground/media/"))
    {
        let prefix = session_prefix_from_pathname(pathname);
        if !prefix.is_empty() {
            return format!("{prefix}{address}");
        }
    }
    address.to_owned()
}

/// The current browser page's session prefix, or empty when served at the root.
#[cfg(target_arch = "wasm32")]
pub(crate) fn session_prefix() -> String {
    web_sys::window()
        .and_then(|window| window.location().pathname().ok())
        .map(|pathname| session_prefix_from_pathname(&pathname))
        .unwrap_or_default()
}

/// Prefixes battle addresses with the current browser session prefix when hosted under
/// `/s/<session_id>/...`, `/gameplay/s/<session_id>/...`, or `/sessions/<session_id>/...`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn scoped(address: &str) -> String {
    scope_with_pathname(&session_prefix(), address)
}

/// Reads the TV display bearer token stored in `sessionStorage` by `df-playground` when running
/// inside the TV iframe so `POST /battle/vfx-log/*` authenticates even if cookies are absent.
#[cfg(target_arch = "wasm32")]
fn tv_display_token(window: &web_sys::Window) -> Option<String> {
    let storage = Reflect::get(window, &JsValue::from_str("sessionStorage")).ok()?;
    if storage.is_undefined() || storage.is_null() {
        return None;
    }
    let get_item: Function = Reflect::get(&storage, &JsValue::from_str("getItem"))
        .ok()?
        .dyn_into()
        .ok()?;
    let pathname = window.location().pathname().unwrap_or_default();
    let key = match session_route_from_pathname(&pathname) {
        Some((_, sid)) => format!("df-tv-display-token:{sid}"),
        None => "df-tv-display-token".to_owned(),
    };
    get_item
        .call1(&storage, &JsValue::from_str(&key))
        .ok()
        .and_then(|value| value.as_string())
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
}

/// Reads the session-scoped phone seat key from `localStorage` so telemetry POSTs
/// (`/battle/audio-log/*`, `/battle/vfx-log/*`) also authenticate when the TV or battle iframe is
/// opened via a seated host without `#display_token=...` (`BL-14`).
#[cfg(target_arch = "wasm32")]
fn session_seat_key(window: &web_sys::Window) -> Option<String> {
    let storage = Reflect::get(window, &JsValue::from_str("localStorage")).ok()?;
    if storage.is_undefined() || storage.is_null() {
        return None;
    }
    let get_item: Function = Reflect::get(&storage, &JsValue::from_str("getItem"))
        .ok()?
        .dyn_into()
        .ok()?;
    let pathname = window.location().pathname().unwrap_or_default();
    let key = match session_route_from_pathname(&pathname) {
        Some((_, sid)) => format!("df-phone-seat-key:{sid}"),
        None => "df-phone-seat-key".to_owned(),
    };
    get_item
        .call1(&storage, &JsValue::from_str(&key))
        .ok()
        .and_then(|value| value.as_string())
        .map(|seat_key| seat_key.trim().to_owned())
        .filter(|seat_key| !seat_key.is_empty())
}

/// Why an address could not be read.
#[cfg(target_arch = "wasm32")]
#[derive(Debug)]
pub enum FetchError {
    /// The request failed before an answer (no window, network error).
    Unreachable(String),
    /// The host answered with this HTTP status.
    Status(String, u16),
    /// The answer is not the expected JSON.
    InvalidJson(String),
}

#[cfg(target_arch = "wasm32")]
impl FetchError {
    /// Whether this failure is transient (network drop, `408`/`429`, or `5xx`) and safe to retry.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Unreachable(_) => true,
            Self::Status(_, status) => {
                crate::audio_loader::classify_http_status(*status)
                    == crate::audio_loader::FetchFailure::Transient
            }
            Self::InvalidJson(_) => false,
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl fmt::Display for FetchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(address) => write!(formatter, "could not reach {address}"),
            Self::Status(address, status) => write!(formatter, "{address} answered {status}"),
            Self::InvalidJson(address) => write!(formatter, "{address} sent unreadable JSON"),
        }
    }
}

/// The bytes at `address`.
#[cfg(target_arch = "wasm32")]
pub async fn bytes(address: &str) -> Result<Vec<u8>, FetchError> {
    send(address, None, None).await
}

/// The bytes `address` answers to `init` (a GET without one).
#[cfg(target_arch = "wasm32")]
async fn send(
    address: &str,
    init: Option<RequestInit>,
    content_type: Option<&str>,
) -> Result<Vec<u8>, FetchError> {
    let address = scoped(address);
    let unreachable = || FetchError::Unreachable(address.clone());
    let window = web_sys::window().ok_or_else(unreachable)?;
    let init = init.unwrap_or_default();
    let _ = Reflect::set(
        &init,
        &JsValue::from_str("credentials"),
        &JsValue::from_str("same-origin"),
    );
    let display_token = tv_display_token(&window);
    let seat_key = if display_token.is_none() {
        session_seat_key(&window)
    } else {
        None
    };
    if content_type.is_some() || display_token.is_some() || seat_key.is_some() {
        let headers = Object::new();
        if let Some(content_type) = content_type {
            let _ = Reflect::set(
                &headers,
                &JsValue::from_str("Content-Type"),
                &JsValue::from_str(content_type),
            );
        }
        if let Some(token) = display_token {
            let _ = Reflect::set(
                &headers,
                &JsValue::from_str("x-df-display"),
                &JsValue::from_str(&token),
            );
        }
        if let Some(seat_key) = seat_key {
            let _ = Reflect::set(
                &headers,
                &JsValue::from_str("x-df-seat-key"),
                &JsValue::from_str(&seat_key),
            );
        }
        let _ = Reflect::set(&init, &JsValue::from_str("headers"), &headers);
    }
    let request = window.fetch_with_str_and_init(&address, &init);
    let answer = JsFuture::from(request).await.map_err(|_| unreachable())?;
    let response: Response = answer.dyn_into().map_err(|_| unreachable())?;
    if !response.ok() {
        return Err(FetchError::Status(address, response.status()));
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(|_| unreachable())?)
        .await
        .map_err(|_| unreachable())?;
    Ok(Uint8Array::new(&buffer).to_vec())
}

/// The JSON `address` answers to an empty POST, read as `T`.
#[cfg(target_arch = "wasm32")]
pub async fn post_json<T: DeserializeOwned>(address: &str) -> Result<T, FetchError> {
    let init = RequestInit::new();
    init.set_method("POST");
    let body = send(address, Some(init), Some("application/json")).await?;
    serde_json::from_slice(&body).map_err(|_| FetchError::InvalidJson(address.to_owned()))
}

/// POSTs `body` (JSON text sent as `text/plain`) to `address`; the answer's body is not read.
#[cfg(target_arch = "wasm32")]
pub async fn post_text(address: &str, body: &str) -> Result<(), FetchError> {
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_body(&JsValue::from_str(body));
    send(address, Some(init), Some("text/plain;charset=UTF-8"))
        .await
        .map(|_| ())
}

/// The JSON at `address`, read as `T`.
#[cfg(target_arch = "wasm32")]
pub async fn json<T: DeserializeOwned>(address: &str) -> Result<T, FetchError> {
    let body = bytes(address).await?;
    serde_json::from_slice(&body).map_err(|_| FetchError::InvalidJson(address.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::scope_with_pathname;

    #[test]
    fn scope_with_pathname_prefixes_battle_and_dev_routes_for_valid_session() {
        let pathname = "/s/sess_01234567-abcd/battle";
        assert_eq!(
            scope_with_pathname(pathname, "/battle/levels.json"),
            "/s/sess_01234567-abcd/battle/levels.json"
        );
        assert_eq!(
            scope_with_pathname(pathname, "/battle/grpc"),
            "/s/sess_01234567-abcd/battle/grpc"
        );
        assert_eq!(
            scope_with_pathname(pathname, "/battle"),
            "/s/sess_01234567-abcd/battle"
        );
        assert_eq!(
            scope_with_pathname(pathname, "/dev/battle/reset?level=church"),
            "/s/sess_01234567-abcd/dev/battle/reset?level=church"
        );
        assert_eq!(
            scope_with_pathname(
                "/gameplay/s/sess_01234567-abcd/battle",
                "/battle/vfx-log/church"
            ),
            "/gameplay/s/sess_01234567-abcd/battle/vfx-log/church"
        );
        assert_eq!(
            scope_with_pathname(
                "/sessions/sess_01234567-abcd/battle",
                "/battle/vfx-log/church"
            ),
            "/sessions/sess_01234567-abcd/battle/vfx-log/church"
        );
    }

    #[test]
    fn scope_with_pathname_leaves_root_already_scoped_invalid_and_non_battle_unchanged() {
        let pathname = "/s/sess_01234567-abcd/battle";
        assert_eq!(
            scope_with_pathname(pathname, "/s/sess_01234567-abcd/battle/levels.json"),
            "/s/sess_01234567-abcd/battle/levels.json"
        );
        assert_eq!(
            scope_with_pathname(pathname, "/pkg/battle-theme.css"),
            "/pkg/battle-theme.css"
        );
        assert_eq!(
            scope_with_pathname(pathname, "/battlefield/other"),
            "/battlefield/other"
        );
        assert_eq!(
            scope_with_pathname("/battle", "/battle/levels.json"),
            "/battle/levels.json"
        );
        assert_eq!(
            scope_with_pathname("/s/too-short/battle", "/battle/levels.json"),
            "/battle/levels.json"
        );
        assert_eq!(
            scope_with_pathname("/s/invalid!char123456/battle", "/battle/levels.json"),
            "/battle/levels.json"
        );
        let too_long = format!("/s/{}/battle", "a".repeat(65));
        assert_eq!(
            scope_with_pathname(&too_long, "/battle/levels.json"),
            "/battle/levels.json"
        );
        let max_valid = format!("/s/{}/battle", "a".repeat(64));
        assert_eq!(
            scope_with_pathname(&max_valid, "/battle/levels.json"),
            format!("/s/{}/battle/levels.json", "a".repeat(64))
        );
    }
}
