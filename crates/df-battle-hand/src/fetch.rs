//! Reading and posting the host's JSON addresses.
#[cfg(target_arch = "wasm32")]
use serde::{Serialize, de::DeserializeOwned};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;
#[cfg(target_arch = "wasm32")]
use web_sys::{Headers, RequestInit, Response};

/// Extracts the session ID from `/s/<session_id>` when `pathname` begins with a valid session
/// segment (`16..=64` ASCII alphanumeric, `-`, or `_` characters).
fn session_id_from_pathname(pathname: &str) -> Option<&str> {
    let rest = pathname.strip_prefix("/s/")?;
    let sid = rest.split('/').next().unwrap_or("");
    if (16..=64).contains(&sid.len())
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        Some(sid)
    } else {
        None
    }
}

/// Extracts `/s/<session_id>` from `pathname` when it begins with a valid session segment
/// (`16..=64` ASCII alphanumeric, `-`, or `_` characters); returns an empty string otherwise.
fn session_prefix_from_pathname(pathname: &str) -> String {
    match session_id_from_pathname(pathname) {
        Some(sid) => format!("/s/{sid}"),
        None => String::new(),
    }
}

/// Returns the `localStorage` key storing the active phone seat key for `pathname` (`BL-14`):
/// `"df-phone-seat-key:<sid>"` under `/s/<sid>/...` and `"df-phone-seat-key"` only at root.
pub(crate) fn seat_key_storage_name(pathname: &str) -> String {
    match session_id_from_pathname(pathname) {
        Some(sid) => format!("df-phone-seat-key:{sid}"),
        None => "df-phone-seat-key".to_owned(),
    }
}

/// Prefixes `/battle`, `/battle/...`, `/dev/battle/...`, and `/playground/media/...` addresses
/// with `/s/<session_id>` extracted from `pathname`, unless `address` is already session-scoped.
pub(crate) fn scope_with_pathname(pathname: &str, address: &str) -> String {
    if !address.starts_with("/s/")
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

/// The current browser page's `/s/<session_id>` prefix, or empty when served at the root.
#[cfg(target_arch = "wasm32")]
pub(crate) fn session_prefix() -> String {
    web_sys::window()
        .and_then(|window| window.location().pathname().ok())
        .map(|pathname| session_prefix_from_pathname(&pathname))
        .unwrap_or_default()
}

/// Prefixes battle addresses with the current browser session prefix when hosted under
/// `/s/<session_id>/...`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn scoped(address: &str) -> String {
    scope_with_pathname(&session_prefix(), address)
}

/// Retry schedule for idempotent combat turn submissions on transient mobile dropouts, in ms.
pub(crate) const RETRY_DELAYS_MS: [u32; 5] = [300, 700, 1500, 3000, 5000];

/// Whether an HTTP status represents a transient dropout or rolling deploy worth retrying with
/// the same `client_request_id`.
pub(crate) fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 502 | 503 | 504)
}

/// Why an address could not be read.
#[cfg(target_arch = "wasm32")]
#[derive(Debug)]
pub enum FetchError {
    /// No answer came (no window, the host is down, the network failed).
    Unreachable,
    /// The host answered with this HTTP status and optional server rejection message.
    Status(u16, Option<String>),
    /// The answer is not the expected JSON.
    InvalidJson,
}

#[cfg(target_arch = "wasm32")]
impl FetchError {
    /// Whether retrying with the same idempotency key may succeed after a transient network blip.
    pub(crate) fn is_transient(&self) -> bool {
        match self {
            Self::Unreachable => true,
            Self::Status(code, _) => is_retryable_status(*code),
            Self::InvalidJson => false,
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn attach_seat_key(headers: &Headers) {
    // Forward ONLY the current session's seat key (`df-phone-seat-key:<sid>` under `/s/<sid>`).
    // Never fall back to unscoped `df-phone-seat-key` in a scoped session, or a stale root key
    // overrides the valid session-scoped `df_seat_key` cookie (`BL-14`).
    if let Some(window) = web_sys::window()
        && let Ok(pathname) = window.location().pathname()
        && let Ok(Some(storage)) = window.local_storage()
        && let Ok(Some(seat_key)) = storage.get_item(&seat_key_storage_name(&pathname))
        && !seat_key.is_empty()
    {
        let _ = headers.set("x-df-seat-key", &seat_key);
    }
}

#[cfg(target_arch = "wasm32")]
fn extract_error_message(answer: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(answer).ok()?;
    value
        .get("message")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|msg| !msg.is_empty())
        .map(ToOwned::to_owned)
}

/// The JSON at `address`, read as `T`.
#[cfg(target_arch = "wasm32")]
pub async fn json<T: DeserializeOwned>(address: &str) -> Result<T, FetchError> {
    let headers = Headers::new().map_err(|_| FetchError::Unreachable)?;
    attach_seat_key(&headers);
    let init = RequestInit::new();
    init.set_method("GET");
    init.set_headers(&headers);
    let (_, body) = send(address, &init, true).await?;
    serde_json::from_slice(&body).map_err(|_| FetchError::InvalidJson)
}

/// POSTs `body` as JSON to `address` and reads the answer as `T`, whatever its status: the host
/// answers a refused request with a typed reply.
#[cfg(target_arch = "wasm32")]
pub async fn post<B: Serialize, T: DeserializeOwned>(
    address: &str,
    body: &B,
) -> Result<T, FetchError> {
    let text = serde_json::to_string(body).map_err(|_| FetchError::InvalidJson)?;
    let headers = Headers::new().map_err(|_| FetchError::Unreachable)?;
    headers
        .set("content-type", "application/json")
        .map_err(|_| FetchError::Unreachable)?;
    attach_seat_key(&headers);
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&text));
    let (status, answer) = send(address, &init, false).await?;
    serde_json::from_slice(&answer).map_err(|_| match status {
        200 => FetchError::InvalidJson,
        other => FetchError::Status(other, extract_error_message(&answer)),
    })
}

#[cfg(target_arch = "wasm32")]
async fn send(
    address: &str,
    init: &RequestInit,
    require_ok: bool,
) -> Result<(u16, Vec<u8>), FetchError> {
    let address = scoped(address);
    let window = web_sys::window().ok_or(FetchError::Unreachable)?;
    let _ = js_sys::Reflect::set(
        init,
        &JsValue::from_str("credentials"),
        &JsValue::from_str("same-origin"),
    );
    let request = window.fetch_with_str_and_init(&address, init);
    let answer = JsFuture::from(request)
        .await
        .map_err(|_| FetchError::Unreachable)?;
    let response: Response = answer.dyn_into().map_err(|_| FetchError::Unreachable)?;
    let status = response.status();
    if require_ok && !response.ok() {
        return Err(FetchError::Status(status, None));
    }
    let buffer = response
        .array_buffer()
        .map_err(|_| FetchError::Unreachable)?;
    let buffer = JsFuture::from(buffer)
        .await
        .map_err(|_| FetchError::Unreachable)?;
    Ok((status, js_sys::Uint8Array::new(&buffer).to_vec()))
}

#[cfg(test)]
mod tests {
    use super::{RETRY_DELAYS_MS, is_retryable_status, scope_with_pathname, seat_key_storage_name};

    #[test]
    fn seat_key_storage_name_is_session_scoped() {
        assert_eq!(
            seat_key_storage_name("/s/0b15b9746e77c77514a61c9c0194eb36/hand"),
            "df-phone-seat-key:0b15b9746e77c77514a61c9c0194eb36"
        );
        assert_eq!(seat_key_storage_name("/hand"), "df-phone-seat-key");
    }

    #[test]
    fn retryable_status_codes_cover_mobile_dropouts_and_rolling_deploys_only() {
        for code in [408, 429, 502, 503, 504] {
            assert!(is_retryable_status(code), "status {code} should retry");
        }
        for code in [200, 400, 401, 403, 404, 409, 422, 500] {
            assert!(!is_retryable_status(code), "status {code} must not retry");
        }
        assert_eq!(RETRY_DELAYS_MS, [300, 700, 1500, 3000, 5000]);
    }

    #[test]
    fn scope_with_pathname_prefixes_hand_and_battle_routes_for_valid_session() {
        let pathname = "/s/sess_01234567-abcd/hand";
        assert_eq!(
            scope_with_pathname(pathname, "/battle/hand/church?hero=hero_1"),
            "/s/sess_01234567-abcd/battle/hand/church?hero=hero_1"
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
    }

    #[test]
    fn scope_with_pathname_leaves_root_already_scoped_invalid_and_non_battle_unchanged() {
        let pathname = "/s/sess_01234567-abcd/hand";
        assert_eq!(
            scope_with_pathname(pathname, "/s/sess_01234567-abcd/battle/levels.json"),
            "/s/sess_01234567-abcd/battle/levels.json"
        );
        assert_eq!(
            scope_with_pathname(pathname, "/pkg/hand.css"),
            "/pkg/hand.css"
        );
        assert_eq!(
            scope_with_pathname("/hand", "/battle/levels.json"),
            "/battle/levels.json"
        );
        assert_eq!(
            scope_with_pathname("/s/short/hand", "/battle/levels.json"),
            "/battle/levels.json"
        );
        assert_eq!(
            scope_with_pathname("/s/bad$id_1234567890/hand", "/battle/levels.json"),
            "/battle/levels.json"
        );
        let too_long = format!("/s/{}/hand", "x".repeat(65));
        assert_eq!(
            scope_with_pathname(&too_long, "/battle/levels.json"),
            "/battle/levels.json"
        );
        let max_valid = format!("/s/{}/hand", "x".repeat(64));
        assert_eq!(
            scope_with_pathname(&max_valid, "/battle/levels.json"),
            format!("/s/{}/battle/levels.json", "x".repeat(64))
        );
    }
}
