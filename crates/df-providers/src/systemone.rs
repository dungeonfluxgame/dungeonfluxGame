//! Bounded System One choice calls using the shared native HTTP transport.
//! Wire contract: SchemaFlux `systemone.go` and `decision_wire_contract_test.go`.

use std::{collections::BTreeMap, fmt, sync::Arc, time::Duration};

use serde_json::{Value, json};

use crate::metering::{
    AnsweredUsage, CallMeter, MeterSlot, MeteredClient, SentCall, settle_refusal, settle_status,
};
use crate::native_http::{NativeHttp, is_valid_credential};
use crate::{HttpRequest, NativeHttpCause, NativeHttpLimits, ProviderName};

// 800 ms and 32 KiB failed every free-roam judgement (larger generated-place context) as a
// transport error, which silenced every stranger (2026-10-24, owner: remove the limits).
// The deadline is how long a judgement may hold the table, so it stays a gameplay value.
const DEADLINE: Duration = Duration::from_secs(4);
/// The largest judgement request sent, in bytes; the state of a large place fits with room.
const MAXIMUM_REQUEST_BYTES: usize = 16 * 1024 * 1024;
/// The largest answer kept, in bytes.
const MAXIMUM_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// The largest response header block, in bytes.
const MAXIMUM_HEADER_BYTES: usize = 16 * 1024;
/// The most body chunks of one answer (the old 64 could refuse a small answer sent in frames).
const MAXIMUM_CHUNKS: usize = 65_536;
/// The model every call asks for.
const MODEL: &str = "jev-latest";

/// A closed failure vocabulary that never includes credentials, URLs or payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemOneError {
    Timeout,
    InvalidAnswer,
    UnknownOption,
    /// The service answered this HTTP status instead of 200.
    Provider(u16),
    /// The configuration or the exchange failed; the cause says which.
    Transport(NativeHttpCause),
}

impl fmt::Display for SystemOneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => formatter.write_str("the choice call ran out of time"),
            Self::InvalidAnswer => formatter.write_str("the choice answer was not usable"),
            Self::UnknownOption => formatter.write_str("the choice answer named no offered option"),
            Self::Provider(status) => write!(formatter, "the choice service answered {status}"),
            Self::Transport(cause) => write!(formatter, "the choice call failed: {cause}"),
        }
    }
}

impl std::error::Error for SystemOneError {}

/// One-attempt Jev choice client. The credential is retained privately and never formatted.
pub struct SystemOneChoiceProvider {
    http: NativeHttp,
    endpoint: String,
    credential: String,
    meter: MeterSlot,
}

impl SystemOneChoiceProvider {
    /// Configures HTTPS, or an explicitly selected literal loopback HTTP test endpoint.
    /// The fixed `/v1/systemone` path is appended to the base URL.
    /// A meter is required at construction so aliases cannot create an unmetered client.
    ///
    /// ```compile_fail
    /// use df_providers::SystemOneChoiceProvider as Choice;
    /// let _client = Choice::new("key", "https://example.com");
    /// ```
    pub fn new(
        credential: &str,
        base_url: &str,
        meter: Arc<dyn CallMeter>,
    ) -> Result<Self, SystemOneError> {
        if !is_valid_credential(credential) {
            return Err(SystemOneError::Transport(
                NativeHttpCause::InvalidCredential,
            ));
        }
        let (canonical_base, allow_http) = validate_base_url(base_url)?;
        let http = NativeHttp::new(
            NativeHttpLimits {
                connect_timeout: DEADLINE,
                read_timeout: DEADLINE,
                total_timeout: DEADLINE,
                maximum_request_bytes: MAXIMUM_REQUEST_BYTES,
                maximum_response_bytes: MAXIMUM_RESPONSE_BYTES,
                maximum_header_bytes: MAXIMUM_HEADER_BYTES,
                maximum_chunks: MAXIMUM_CHUNKS,
            },
            allow_http,
        )
        .map_err(|failure| SystemOneError::Transport(failure.cause))?;
        Ok(Self {
            http,
            endpoint: format!("{canonical_base}/v1/systemone"),
            credential: credential.to_owned(),
            meter: MeterSlot::new(meter),
        })
    }

    /// Asks one choice question and returns its zero-based option position.
    /// The caller's state is data; instructions and one-sentence criteria are separate.
    /// No retry, redirect or detached task survives the bounded call or caller drop.
    pub async fn choose(
        &self,
        state: &Value,
        instructions: &str,
        criteria: &[String],
    ) -> Result<usize, SystemOneError> {
        if !(2..=255).contains(&criteria.len()) {
            return Err(SystemOneError::InvalidAnswer);
        }
        let options: BTreeMap<String, &String> = criteria
            .iter()
            .enumerate()
            .map(|(index, criterion)| (format!("o{}", index + 1), criterion))
            .collect();
        let question = json!({"type": "choice", "instructions": instructions, "criteria": options});
        let body = serde_json::to_vec(&json!({
            "model": MODEL,
            "questions": {"q1": question},
            "state": state,
        }))
        .map_err(|_| SystemOneError::InvalidAnswer)?;
        let body_bytes = body.len();
        let request = HttpRequest::bearer_native(
            &self.endpoint,
            &self.credential,
            "application/json".to_owned(),
            body,
        )
        .with_provider(ProviderName::SystemOne)
        .with_operation("choice");
        let ticket = self.meter.sent(SentCall {
            client: MeteredClient::Choice,
            model: MODEL,
            text_bytes: body_bytes,
            pictures: 0,
            maximum_output_tokens: 0,
        });
        let response = match self
            .http
            .execute(request, DEADLINE, std::future::pending())
            .await
        {
            Ok(response) => response,
            Err(failure) => {
                settle_refusal(ticket, failure.cause);
                return Err(match failure.cause {
                    NativeHttpCause::Deadline => SystemOneError::Timeout,
                    cause => SystemOneError::Transport(cause),
                });
            }
        };
        if response.status != 200 {
            settle_status(ticket, response.status);
            return Err(SystemOneError::Provider(response.status));
        }
        let response: Result<Value, _> = serde_json::from_slice(&response.body);
        // An answer that does not parse reports no usage; it is still settled below as unusable.
        let usage = response.as_ref().map(reported_usage).unwrap_or_default();
        let choice = response
            .map_err(|_| SystemOneError::InvalidAnswer)
            .and_then(|response| choice_of(&response, criteria));
        // A 200 is a billed call, whatever the answer's shape; an answer that is no choice is
        // billed and of no use.
        if let Some(ticket) = ticket {
            if choice.is_ok() {
                ticket.answered(usage);
            } else {
                ticket.unusable(usage);
            }
        }
        choice
    }
}

/// Validates the SystemOne base URL: allows verified loopback (`http`/`https`) for local tests,
/// or HTTPS public non-IP domain names; rejects userinfo, query, fragment, and private/link-local
/// or non-loopback IP literals.
fn validate_base_url(base_url: &str) -> Result<(String, bool), SystemOneError> {
    let invalid = || SystemOneError::Transport(NativeHttpCause::InvalidEndpoint);
    let trimmed = base_url.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|byte| !(0x21..=0x7e).contains(&byte))
        || has_raw_userinfo(trimmed)
    {
        return Err(invalid());
    }
    let url = reqwest::Url::parse(trimmed).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.cannot_be_a_base()
    {
        return Err(invalid());
    }
    let host = url.host_str().ok_or_else(invalid)?;
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    let allow_http = if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        if !ip.is_loopback() {
            return Err(invalid());
        }
        url.scheme() == "http"
    } else if host.eq_ignore_ascii_case("localhost") {
        url.scheme() == "http"
    } else {
        if url.scheme() != "https" || !is_public_domain(host) {
            return Err(invalid());
        }
        false
    };
    Ok((url.as_str().trim_end_matches('/').to_owned(), allow_http))
}

fn has_raw_userinfo(raw_url: &str) -> bool {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

fn is_public_domain(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || !host.contains('.') {
        return false;
    }
    let lower = host.to_ascii_lowercase();
    if lower.ends_with(".local")
        || lower.ends_with(".localhost")
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
    {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

/// The zero-based option a Jev answer names, if it names one of `criteria` and nothing else.
fn choice_of(response: &Value, criteria: &[String]) -> Result<usize, SystemOneError> {
    let answers = response
        .get("answers")
        .and_then(Value::as_object)
        .ok_or(SystemOneError::InvalidAnswer)?;
    let answer = answers.get("q1").ok_or(SystemOneError::InvalidAnswer)?;
    let choice = answer
        .get("choice")
        .and_then(Value::as_str)
        .ok_or(SystemOneError::InvalidAnswer)?;
    if answers.len() != 1 || answer.get("type").and_then(Value::as_str) != Some("choice") {
        return Err(SystemOneError::InvalidAnswer);
    }
    if let Some(confidence) = answer.get("confidence").filter(|value| !value.is_null()) {
        let confidence = confidence.as_f64().ok_or(SystemOneError::InvalidAnswer)?;
        if !(0.0..=1.0).contains(&confidence) {
            return Err(SystemOneError::InvalidAnswer);
        }
    }
    (0..criteria.len())
        .find(|index| choice == format!("o{}", index + 1))
        .ok_or(SystemOneError::UnknownOption)
}

/// The token counts a Jev answer reports, if it carries a `usage` object (`input_tokens` or
/// `prompt_tokens`, and `output_tokens` or `completion_tokens`).
fn reported_usage(response: &Value) -> AnsweredUsage {
    let usage = response.get("usage");
    let count = |names: [&str; 2]| names.iter().find_map(|name| usage?.get(*name)?.as_u64());
    AnsweredUsage {
        input_tokens: count(["input_tokens", "prompt_tokens"]),
        output_tokens: count(["output_tokens", "completion_tokens"]),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_reply_without_a_usage_object_reports_nothing() {
        assert_eq!(
            reported_usage(&json!({"answers": {}})),
            AnsweredUsage::default()
        );
    }

    #[test]
    fn either_naming_of_the_token_counts_is_read() {
        assert_eq!(
            reported_usage(&json!({"usage": {"input_tokens": 12, "output_tokens": 3}})),
            AnsweredUsage {
                input_tokens: Some(12),
                output_tokens: Some(3)
            }
        );
        assert_eq!(
            reported_usage(&json!({"usage": {"prompt_tokens": 7}})),
            AnsweredUsage {
                input_tokens: Some(7),
                output_tokens: None
            }
        );
    }

    #[test]
    fn constructor_rejects_ssrf_ips_userinfo_and_internal_domains() {
        for allowed in [
            "https://api.schemaflux.com",
            "https://api.example.com/prefix/",
            "http://127.0.0.1:8080",
            "https://127.0.0.1:8443",
            "http://[::1]:8080",
            "http://localhost:8080",
        ] {
            assert!(
                validate_base_url(allowed).is_ok(),
                "expected allowed base_url: {allowed}"
            );
        }
        for rejected in [
            "https://169.254.169.254",
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.1",
            "https://192.168.1.10",
            "https://172.16.0.1",
            "https://[fc00::1]",
            "https://[fe80::1]",
            "https://[::ffff:169.254.169.254]",
            "https://8.8.8.8",
            "https://user:pass@api.schemaflux.com",
            "https://@api.schemaflux.com",
            "https://api.schemaflux.com?x=1",
            "https://api.schemaflux.com#frag",
            "http://api.schemaflux.com",
            "https://metadata.google.internal",
            "https://redis.local",
            "https://internal",
        ] {
            assert_eq!(
                validate_base_url(rejected).err(),
                Some(SystemOneError::Transport(NativeHttpCause::InvalidEndpoint)),
                "expected rejected base_url: {rejected}"
            );
        }
    }
}
