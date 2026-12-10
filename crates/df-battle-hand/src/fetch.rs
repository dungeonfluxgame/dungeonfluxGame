//! Reading and posting the host's JSON addresses.
use serde::{Serialize, de::DeserializeOwned};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, RequestInit, Response};

/// Why an address could not be read.
#[derive(Debug)]
pub enum FetchError {
    /// No answer came (no window, the host is down, the network failed).
    Unreachable,
    /// The host answered with this HTTP status and no reply the page reads.
    Status(u16),
    /// The answer is not the expected JSON.
    InvalidJson,
}

/// The JSON at `address`, read as `T`.
pub async fn json<T: DeserializeOwned>(address: &str) -> Result<T, FetchError> {
    let (_, body) = send(address, None).await?;
    serde_json::from_slice(&body).map_err(|_| FetchError::InvalidJson)
}

/// POSTs `body` as JSON to `address` and reads the answer as `T`, whatever its status: the host
/// answers a refused request with a typed reply.
pub async fn post<B: Serialize, T: DeserializeOwned>(
    address: &str,
    body: &B,
) -> Result<T, FetchError> {
    let text = serde_json::to_string(body).map_err(|_| FetchError::InvalidJson)?;
    let headers = Headers::new().map_err(|_| FetchError::Unreachable)?;
    headers
        .set("content-type", "application/json")
        .map_err(|_| FetchError::Unreachable)?;
    // When embedded inside a seated phone on the same origin, forward the phone's seat key so the
    // table host can enforce per-seat hero ownership during 1-6 player battles.
    if let Some(window) = web_sys::window()
        && let Ok(Some(storage)) = window.local_storage()
        && let Ok(Some(seat_key)) = storage.get_item("df-phone-seat-key")
        && !seat_key.is_empty()
    {
        let _ = headers.set("x-df-seat-key", &seat_key);
    }
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&text));
    let (status, answer) = send(address, Some(&init)).await?;
    serde_json::from_slice(&answer).map_err(|_| match status {
        200 => FetchError::InvalidJson,
        other => FetchError::Status(other),
    })
}

async fn send(address: &str, init: Option<&RequestInit>) -> Result<(u16, Vec<u8>), FetchError> {
    let window = web_sys::window().ok_or(FetchError::Unreachable)?;
    let request = match init {
        Some(init) => window.fetch_with_str_and_init(address, init),
        None => window.fetch_with_str(address),
    };
    let answer = JsFuture::from(request)
        .await
        .map_err(|_| FetchError::Unreachable)?;
    let response: Response = answer.dyn_into().map_err(|_| FetchError::Unreachable)?;
    let status = response.status();
    if init.is_none() && !response.ok() {
        return Err(FetchError::Status(status));
    }
    let buffer = response
        .array_buffer()
        .map_err(|_| FetchError::Unreachable)?;
    let buffer = JsFuture::from(buffer)
        .await
        .map_err(|_| FetchError::Unreachable)?;
    Ok((status, js_sys::Uint8Array::new(&buffer).to_vec()))
}
