//! Bounded System One choice calls using the shared native HTTP transport.
//! Wire contract: SchemaFlux `systemone.go` and `decision_wire_contract_test.go`.

use std::{
    collections::BTreeMap,
    fmt,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::metering::{
    AnsweredUsage, CallMeter, MeterSlot, MeteredClient, SentCall, settle_refusal, settle_status,
};
use crate::native_http::{
    ExchangeRecord, ExchangeTrace, NativeHttp, SendState, answered_cause, classify_transport_error,
    exchange_host, hardened_client_builder, header_block_bytes, is_valid_credential,
    read_bounded_body,
};
use crate::{HttpRequest, NativeHttpCause, NativeHttpLimits, ProviderName, ProviderRequestId};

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
/// Longest supplier request id retained from `x-request-id`.
const MAXIMUM_SUPPLIER_ID_BYTES: usize = 256;
/// Closed allowlist of remote HTTPS hosts permitted for SystemOne requests.
const ALLOWED_PUBLIC_HOSTS: [&str; 2] = ["api.systemone.ai", "api.schemaflux.com"];

fn transport_limits() -> NativeHttpLimits {
    NativeHttpLimits {
        connect_timeout: DEADLINE,
        read_timeout: DEADLINE,
        total_timeout: DEADLINE,
        maximum_request_bytes: MAXIMUM_REQUEST_BYTES,
        maximum_response_bytes: MAXIMUM_RESPONSE_BYTES,
        maximum_header_bytes: MAXIMUM_HEADER_BYTES,
        maximum_chunks: MAXIMUM_CHUNKS,
    }
}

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
    remote_host: Option<String>,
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
        let (canonical_base, allow_http, remote_host) = validate_base_url(base_url)?;
        let http = NativeHttp::new(transport_limits(), allow_http)
            .map_err(|failure| SystemOneError::Transport(failure.cause))?;
        Ok(Self {
            http,
            endpoint: format!("{canonical_base}/v1/systemone"),
            remote_host,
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
        let pinned_client = if let Some(host) = &self.remote_host {
            let resolved = verify_public_dns(host, 443).await?;
            Some(pinned_remote_client(host, &resolved)?)
        } else {
            None
        };
        let body_bytes = body.len();
        let ticket = self.meter.sent(SentCall {
            client: MeteredClient::Choice,
            model: MODEL,
            text_bytes: body_bytes,
            pictures: 0,
            maximum_output_tokens: 0,
        });
        let exchange_result = if let Some(client) = pinned_client {
            self.execute_pinned(&client, body).await
        } else {
            let request = HttpRequest::bearer_native(
                &self.endpoint,
                &self.credential,
                "application/json".to_owned(),
                body,
            )
            .with_provider(ProviderName::SystemOne)
            .with_operation("choice");
            self.http
                .execute(request, DEADLINE, std::future::pending())
                .await
                .map(|response| (response.status, response.body))
                .map_err(|failure| failure.cause)
        };
        let (status, response_body) = match exchange_result {
            Ok(pair) => pair,
            Err(cause) => {
                settle_refusal(ticket, cause);
                return Err(match cause {
                    NativeHttpCause::Deadline => SystemOneError::Timeout,
                    cause => SystemOneError::Transport(cause),
                });
            }
        };
        if status != 200 {
            settle_status(ticket, status);
            return Err(SystemOneError::Provider(status));
        }
        let response: Result<Value, _> = serde_json::from_slice(&response_body);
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

    async fn execute_pinned(
        &self,
        client: &reqwest::Client,
        body: Vec<u8>,
    ) -> Result<(u16, Vec<u8>), NativeHttpCause> {
        let started = Instant::now();
        let host = exchange_host(&self.endpoint);
        let request_bytes = body.len();
        let mut trace = ExchangeTrace::default();
        let mut request_id: Option<ProviderRequestId> = None;
        let result = self
            .execute_pinned_owned(client, body, &mut trace, &mut request_id)
            .await;
        let (cause, response_bytes) = match &result {
            Ok((status, response_body)) => (answered_cause(*status), response_body.len()),
            Err(cause) => (cause.key(), 0),
        };
        ExchangeRecord {
            provider: ProviderName::SystemOne,
            operation: Some("choice"),
            host: &host,
            status: trace.status,
            cause,
            sent: trace.sent,
            request_bytes,
            response_bytes,
            duration: started.elapsed(),
            request_id: request_id.as_ref().map(ProviderRequestId::as_str),
        }
        .record();
        result
    }

    async fn execute_pinned_owned(
        &self,
        client: &reqwest::Client,
        body: Vec<u8>,
        trace: &mut ExchangeTrace,
        request_id: &mut Option<ProviderRequestId>,
    ) -> Result<(u16, Vec<u8>), NativeHttpCause> {
        if body.len() > MAXIMUM_REQUEST_BYTES {
            return Err(NativeHttpCause::RequestTooLarge);
        }
        let exchange = async {
            let auth = format!("Bearer {}", self.credential);
            trace.sent = SendState::PossiblySent;
            let mut response = client
                .post(&self.endpoint)
                .header(reqwest::header::AUTHORIZATION, auth)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body)
                .send()
                .await
                .map_err(classify_transport_error)?;
            trace.sent = SendState::KnownSent;
            let status = response.status().as_u16();
            trace.status = Some(status);
            if let Some(value) = response.headers().get("x-request-id") {
                let value = value.to_str().map_err(|_| NativeHttpCause::Unknown)?;
                if value.len() > MAXIMUM_SUPPLIER_ID_BYTES {
                    return Err(NativeHttpCause::HeadersTooLarge);
                }
                *request_id =
                    Some(ProviderRequestId::new(value).map_err(|_| NativeHttpCause::Unknown)?);
            }
            if response.status().is_redirection() {
                return Err(NativeHttpCause::Redirect);
            }
            if header_block_bytes(response.headers())
                .is_none_or(|bytes| bytes > MAXIMUM_HEADER_BYTES)
            {
                return Err(NativeHttpCause::HeadersTooLarge);
            }
            if !(500..=599).contains(&status) {
                let mut content_types = response
                    .headers()
                    .get_all(reqwest::header::CONTENT_TYPE)
                    .iter();
                let content_type = content_types
                    .next()
                    .and_then(|value| value.to_str().ok())
                    .ok_or(NativeHttpCause::ContentType)?;
                if content_types.next().is_some()
                    || !content_type
                        .split(';')
                        .next()
                        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
                {
                    return Err(NativeHttpCause::ContentType);
                }
            }
            if response
                .content_length()
                .is_some_and(|length| length > MAXIMUM_RESPONSE_BYTES as u64)
            {
                return Err(NativeHttpCause::ResponseTooLarge);
            }
            let response_body =
                read_bounded_body(&mut response, MAXIMUM_RESPONSE_BYTES, MAXIMUM_CHUNKS).await?;
            Ok((status, response_body))
        };
        tokio::time::timeout(DEADLINE, exchange)
            .await
            .map_err(|_| NativeHttpCause::Deadline)?
    }
}

/// Validates that resolved DNS answers are non-empty and contain only public IP addresses.
fn validate_public_addrs(addrs: &[SocketAddr]) -> Result<(), SystemOneError> {
    if addrs.is_empty()
        || addrs
            .iter()
            .any(|addr| !crate::output_fetch::is_public(addr.ip()))
    {
        return Err(SystemOneError::Transport(NativeHttpCause::InvalidEndpoint));
    }
    Ok(())
}

/// Resolves a remote allowlisted host and verifies that every DNS answer is a public IP address.
async fn verify_public_dns(host: &str, port: u16) -> Result<Vec<SocketAddr>, SystemOneError> {
    let resolved: Vec<SocketAddr> =
        tokio::time::timeout(DEADLINE, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| SystemOneError::Timeout)?
            .map_err(|_| SystemOneError::Transport(NativeHttpCause::Unknown))?
            .collect();
    validate_public_addrs(&resolved)?;
    Ok(resolved)
}

/// Builds a hardened HTTPS-only client pinned to pre-validated public socket addresses so
/// `reqwest` never re-resolves DNS (preventing DNS rebinding TOCTOU).
fn pinned_remote_client(
    host: &str,
    addrs: &[SocketAddr],
) -> Result<reqwest::Client, SystemOneError> {
    validate_public_addrs(addrs)?;
    hardened_client_builder(&transport_limits(), true)
        .no_proxy()
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(|_| SystemOneError::Transport(NativeHttpCause::Unknown))
}

/// Validates the SystemOne base URL: allows verified loopback (`http`/`https`) for local tests,
/// or HTTPS default-port (`443`) hosts in [`ALLOWED_PUBLIC_HOSTS`]; rejects arbitrary public
/// domains, non-443 remote ports, userinfo, query, fragment, and non-loopback IP literals.
fn validate_base_url(base_url: &str) -> Result<(String, bool, Option<String>), SystemOneError> {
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
    let (allow_http, remote_host) = if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        if !ip.is_loopback() {
            return Err(invalid());
        }
        (url.scheme() == "http", None)
    } else if host.eq_ignore_ascii_case("localhost") {
        (url.scheme() == "http", None)
    } else {
        if url.scheme() != "https"
            || !matches!(url.port(), None | Some(443))
            || !is_allowed_public_host(host)
        {
            return Err(invalid());
        }
        (false, Some(host.to_ascii_lowercase()))
    };
    Ok((
        url.as_str().trim_end_matches('/').to_owned(),
        allow_http,
        remote_host,
    ))
}

fn has_raw_userinfo(raw_url: &str) -> bool {
    let Some((_, rest)) = raw_url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

fn is_allowed_public_host(host: &str) -> bool {
    ALLOWED_PUBLIC_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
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
    fn constructor_rejects_ssrf_ips_userinfo_non_allowlisted_domains_and_ports() {
        for allowed in [
            "https://api.schemaflux.com",
            "https://api.schemaflux.com:443",
            "https://API.SCHEMAFLUX.COM/prefix/",
            "https://api.systemone.ai",
            "https://api.systemone.ai:443",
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
            "https://api.example.com",
            "https://api.example.com/prefix/",
            "https://api.schemaflux.com:8443",
            "https://api.systemone.ai:8443",
            "https://evil.api.schemaflux.com",
            "https://api.schemaflux.com.evil.com",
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
            "http://api.systemone.ai",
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

    #[test]
    fn pinned_remote_client_rejects_empty_and_private_addrs_and_accepts_public_addrs() {
        let public_v4: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let public_v6: SocketAddr = "[2606:2800:220:1:248:1893:25c8:1946]:443".parse().unwrap();
        assert!(pinned_remote_client("api.systemone.ai", &[public_v4, public_v6]).is_ok());

        for denied in [
            vec![],
            vec!["127.0.0.1:443".parse().unwrap()],
            vec!["10.0.0.1:443".parse().unwrap()],
            vec!["169.254.169.254:443".parse().unwrap()],
            vec!["[::1]:443".parse().unwrap()],
            vec!["[::ffff:127.0.0.1]:443".parse().unwrap()],
            vec![public_v4, "192.168.1.1:443".parse().unwrap()],
        ] {
            assert_eq!(
                pinned_remote_client("api.systemone.ai", &denied).err(),
                Some(SystemOneError::Transport(NativeHttpCause::InvalidEndpoint)),
                "expected pinned client refusal for {denied:?}"
            );
        }
    }
}
