//! Reading the battle host's addresses from the page.
use std::fmt;

use js_sys::Uint8Array;
use serde::de::DeserializeOwned;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::Response;

/// Why an address could not be read.
#[derive(Debug)]
pub enum FetchError {
    /// The request failed before an answer (no window, network error).
    Unreachable(String),
    /// The host answered with this HTTP status.
    Status(String, u16),
    /// The answer is not the expected JSON.
    InvalidJson(String),
}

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
pub async fn bytes(address: &str) -> Result<Vec<u8>, FetchError> {
    let unreachable = || FetchError::Unreachable(address.to_owned());
    let window = web_sys::window().ok_or_else(unreachable)?;
    let answer = JsFuture::from(window.fetch_with_str(address))
        .await
        .map_err(|_| unreachable())?;
    let response: Response = answer.dyn_into().map_err(|_| unreachable())?;
    if !response.ok() {
        return Err(FetchError::Status(address.to_owned(), response.status()));
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(|_| unreachable())?)
        .await
        .map_err(|_| unreachable())?;
    Ok(Uint8Array::new(&buffer).to_vec())
}

/// The JSON at `address`, read as `T`.
pub async fn json<T: DeserializeOwned>(address: &str) -> Result<T, FetchError> {
    let body = bytes(address).await?;
    serde_json::from_slice(&body).map_err(|_| FetchError::InvalidJson(address.to_owned()))
}
