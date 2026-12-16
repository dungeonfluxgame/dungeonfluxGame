//! ElevenLabs HTTP error classification, sanitization, and audit recording.

use serde_json::Value;

use crate::ProviderFailureClass;

use super::config::{MAXIMUM_CLIENT_ERROR_CODE_CHARS, MAXIMUM_CLIENT_ERROR_MESSAGE_CHARS};
use super::types::{
    NativeSpeechObservation, SpeechAdapterCause, SpeechAdapterError, SpeechResponseMetadata,
};
use super::wire::optional_id;

/// The failure class of a supplier's non-200 answer, from its status and its `detail` type,
/// code, or status.
pub(super) fn failure_class(status: u16, json: &Value) -> ProviderFailureClass {
    let detail = json.get("detail").and_then(Value::as_object);
    let kind = detail.and_then(|d| d.get("type")).and_then(Value::as_str);
    let code = detail.and_then(|d| d.get("code")).and_then(Value::as_str);
    let detail_status = detail.and_then(|d| d.get("status")).and_then(Value::as_str);
    match (status, kind, code) {
        (400 | 422, Some("validation_error" | "invalid_request"), Some(_)) => {
            ProviderFailureClass::InvalidRequest
        }
        (401, Some("authentication_error"), Some(_))
        | (402, Some("payment_required"), Some(_))
        | (403, Some("authorization_error"), Some(_)) => ProviderFailureClass::Denied,
        (401..=403, None, None) if detail_status.is_some() => ProviderFailureClass::Denied,
        (
            429,
            Some("rate_limit_error"),
            Some("rate_limit_exceeded" | "concurrent_limit_exceeded"),
        ) => ProviderFailureClass::Capacity,
        (503, Some("service_unavailable"), Some("service_unavailable" | "maintenance")) => {
            ProviderFailureClass::Unavailable
        }
        _ => ProviderFailureClass::Unknown,
    }
}

fn sanitize_code(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(MAXIMUM_CLIENT_ERROR_CODE_CHARS)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn sanitize_message(raw: &str) -> Option<String> {
    let mut clean = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_graphic() {
            ch
        } else if ch.is_whitespace() || ch.is_control() {
            ' '
        } else {
            continue;
        };
        if mapped == ' ' {
            if prev_space || clean.is_empty() {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if clean.chars().count() >= MAXIMUM_CLIENT_ERROR_MESSAGE_CHARS {
            break;
        }
        clean.push(mapped);
    }
    let trimmed = clean.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn extract_supplier_status(json: &Value) -> Option<String> {
    let detail = json.get("detail").and_then(Value::as_object)?;
    detail
        .get("status")
        .or_else(|| detail.get("code"))
        .and_then(Value::as_str)
        .and_then(sanitize_code)
}

pub(super) fn format_client_error_line(
    operation: &'static str,
    status: u16,
    json: &Value,
) -> Option<String> {
    if !(400..=499).contains(&status) {
        return None;
    }
    let detail = json.get("detail").and_then(Value::as_object);
    let detail_status = extract_supplier_status(json).unwrap_or_else(|| "-".to_owned());
    let detail_type = detail
        .and_then(|d| d.get("type"))
        .and_then(Value::as_str)
        .and_then(sanitize_code)
        .unwrap_or_else(|| "-".to_owned());
    let message = detail
        .and_then(|d| d.get("message"))
        .and_then(Value::as_str)
        .and_then(sanitize_message)
        .unwrap_or_else(|| "-".to_owned());
    Some(format!(
        "PROVIDER elevenlabs_error operation={operation} status={status} \
         detail_status={detail_status} detail_type={detail_type} message={message:?}"
    ))
}

fn record_client_error(operation: &'static str, status: u16, json: &Value) {
    if let Some(line) = format_client_error_line(operation, status, json) {
        df_observe::record_audit_line("PROVIDER", line);
    }
}

pub(super) fn supplier_error(
    operation: &'static str,
    status: u16,
    json: &Value,
    observation: &NativeSpeechObservation,
) -> SpeechAdapterError {
    record_client_error(operation, status, json);
    let detail = json.get("detail").and_then(Value::as_object);
    let class = failure_class(status, json);
    // The error's request id is a diagnostic extra: a malformed one is dropped, the failure stands.
    let error_request_id = optional_id(detail.and_then(|d| d.get("request_id")))
        .ok()
        .flatten();
    observation
        .refused(SpeechAdapterCause::Supplier(class))
        .with_supplier_details(error_request_id, extract_supplier_status(json))
}

pub(super) fn supplier_error_with_metadata(
    operation: &'static str,
    status: u16,
    json: &Value,
    metadata: SpeechResponseMetadata,
) -> SpeechAdapterError {
    record_client_error(operation, status, json);
    let class = failure_class(status, json);
    SpeechAdapterError::with_metadata(SpeechAdapterCause::Supplier(class), metadata)
        .with_supplier_details(None, extract_supplier_status(json))
}
