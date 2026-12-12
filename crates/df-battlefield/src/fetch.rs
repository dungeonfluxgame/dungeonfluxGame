//! Reading the battle host's addresses from the page.
#[cfg(target_arch = "wasm32")]
use std::fmt;

#[cfg(target_arch = "wasm32")]
use js_sys::Uint8Array;
#[cfg(target_arch = "wasm32")]
use serde::de::DeserializeOwned;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;
#[cfg(target_arch = "wasm32")]
use web_sys::{RequestInit, Response};

/// Extracts `/s/<session_id>` from `pathname` when it begins with a valid session segment
/// (`16..=64` ASCII alphanumeric, `-`, or `_` characters); returns an empty string otherwise.
fn session_prefix_from_pathname(pathname: &str) -> String {
    let Some(rest) = pathname.strip_prefix("/s/") else {
        return String::new();
    };
    let sid = rest.split('/').next().unwrap_or("");
    if (16..=64).contains(&sid.len())
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        format!("/s/{sid}")
    } else {
        String::new()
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
    send(address, None).await
}

/// The bytes `address` answers to `init` (a GET without one).
#[cfg(target_arch = "wasm32")]
async fn send(address: &str, init: Option<&RequestInit>) -> Result<Vec<u8>, FetchError> {
    let address = scoped(address);
    let unreachable = || FetchError::Unreachable(address.clone());
    let window = web_sys::window().ok_or_else(unreachable)?;
    let request = match init {
        Some(init) => window.fetch_with_str_and_init(&address, init),
        None => window.fetch_with_str(&address),
    };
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
    let body = send(address, Some(&init)).await?;
    serde_json::from_slice(&body).map_err(|_| FetchError::InvalidJson(address.to_owned()))
}

/// POSTs `body` (JSON text) to `address`; the answer's body is not read.
#[cfg(target_arch = "wasm32")]
pub async fn post_text(address: &str, body: &str) -> Result<(), FetchError> {
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_body(&wasm_bindgen::JsValue::from_str(body));
    send(address, Some(&init)).await.map(|_| ())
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
