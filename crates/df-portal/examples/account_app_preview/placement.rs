//! The preview's table placement control and its stand-in table pages. Example only: none of this
//! is in the library router or the hosted service, and the example needs `test-fakes`.
//!
//! `GET /preview/placement` reports every table the fake placement holds; `POST /preview/placement`
//! takes exactly one verb (`set`, `advance`, `cohort`, `auto_ms`, `hold_max_ms`, `fail_reads`) and
//! answers the same report. Both answer only the loopback and only when `DF_PREVIEW_PLACEMENT` is
//! set. A request whose `Host` is `<32-hex session>.<table domain>[:port]` for `/tv` or `/play`
//! gets a plain "Preview table" page instead of the portal: it says which path it reached, whether
//! a credential came in the address (never its value) and whether any cookie came with the request.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, Request, StatusCode, header},
    middleware::Next,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;

use df_portal::app_api::fakes::{Advance, FakePorts, PlacementScenario};
use df_types::SessionId;

/// The control is always off unless the preview was started with `DF_PREVIEW_PLACEMENT`.
#[derive(Clone)]
pub struct Control {
    pub ports: Arc<FakePorts>,
    pub is_enabled: bool,
    pub table_domain: String,
    pub port: u16,
}

pub fn router(control: Control) -> Router {
    Router::new()
        .route("/preview/placement", get(report).post(command))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(control)
}

fn denied(peer: SocketAddr, control: &Control) -> Option<Response> {
    (!peer.ip().is_loopback() || !control.is_enabled).then(|| StatusCode::NOT_FOUND.into_response())
}

async fn report(
    State(control): State<Control>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(refusal) = denied(peer, &control) {
        return refusal;
    }
    Json(control.ports.placement.status()).into_response()
}

/// Exactly one verb per request.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    set: Option<String>,
    advance: Option<bool>,
    /// With `advance`: move on even when the cohort has not all been shown the step.
    force: Option<bool>,
    restore_funding: Option<bool>,
    change_in_progress: Option<bool>,
    cohort: Option<Vec<String>>,
    auto_ms: Option<u64>,
    hold_max_ms: Option<u64>,
    fail_reads: Option<u32>,
    session: Option<String>,
}

fn invalid(why: &str) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({"error": why})),
    )
        .into_response()
}

async fn command(
    State(control): State<Control>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Some(refusal) = denied(peer, &control) {
        return refusal;
    }
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if !is_json || headers.contains_key(header::ORIGIN) {
        // A browser page cannot drive the control: only a script that names its content.
        return invalid("json_without_origin_required");
    }
    let Ok(command) = serde_json::from_slice::<Command>(&body) else {
        return invalid("unreadable_command");
    };
    let placement = &control.ports.placement;
    let verbs = [
        command.set.is_some(),
        command.advance.is_some(),
        command.restore_funding.is_some(),
        command.change_in_progress.is_some(),
        command.cohort.is_some(),
        command.auto_ms.is_some(),
        command.hold_max_ms.is_some(),
        command.fail_reads.is_some(),
    ];
    if verbs.into_iter().filter(|present| *present).count() != 1 {
        return invalid("one_verb_per_command");
    }
    let session = match &command.session {
        Some(text) => SessionId::from_hex(text).ok(),
        None => placement.latest_session(),
    };
    if command.force.is_some() && command.advance.is_none() {
        return invalid("force_needs_advance");
    }
    let needs_session = command.set.is_some()
        || command.advance.is_some()
        || command.restore_funding.is_some()
        || command.change_in_progress.is_some()
        || command.fail_reads.is_some();
    if needs_session && session.is_none() {
        return invalid("no_such_session");
    }
    if let (Some(name), Some(session)) = (&command.set, session) {
        let Some(scenario) = PlacementScenario::from_key(name) else {
            return invalid("unknown_scenario");
        };
        placement.set_scenario(session, scenario);
    } else if let (Some(true), Some(session)) = (command.advance, session) {
        match placement.advance(session, command.force == Some(true)) {
            Advance::Moved => {}
            Advance::NoNextStep => return invalid("nothing_to_advance_to"),
            Advance::WaitingFor(missing) => {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({"error": "waiting_for_observers", "missing": missing})),
                )
                    .into_response();
            }
        }
    } else if let (Some(true), Some(session)) = (command.restore_funding, session) {
        placement.restore_funding(session);
    } else if let (Some(is_in_progress), Some(session)) = (command.change_in_progress, session) {
        placement.set_change_in_progress(session, is_in_progress);
    } else if let Some(labels) = &command.cohort {
        if labels.len() > 8 {
            return invalid("cohort_too_large");
        }
        placement.set_cohort(labels);
    } else if let Some(auto_ms) = command.auto_ms {
        if auto_ms != 0 && !(500..=60_000).contains(&auto_ms) {
            return invalid("auto_ms_out_of_range");
        }
        placement.set_auto_ms(auto_ms);
    } else if let Some(hold_max_ms) = command.hold_max_ms {
        if !(1_000..=120_000).contains(&hold_max_ms) {
            return invalid("hold_max_ms_out_of_range");
        }
        placement.set_hold_max_ms(hold_max_ms);
    } else if let (Some(count), Some(session)) = (command.fail_reads, session) {
        if count > 20 {
            return invalid("fail_reads_out_of_range");
        }
        placement.fail_reads(session, count);
    } else {
        return invalid("unusable_command");
    }
    Json(placement.status()).into_response()
}

/// Answers `/tv` and `/play` on a session's own table host with the stand-in page; every other
/// request goes on to the portal.
pub async fn table_pages(
    State(control): State<Control>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let is_table_host = host
        .as_deref()
        .is_some_and(|host| is_session_host(host, &control.table_domain, control.port));
    let path = request.uri().path();
    if is_table_host {
        let is_page = control.is_enabled
            && request.method() == axum::http::Method::GET
            && matches!(path, "/tv" | "/play");
        return if is_page {
            table_page(path, request.uri().query(), request.headers())
        } else {
            StatusCode::NOT_FOUND.into_response()
        };
    }
    next.run(request).await
}

fn is_session_host(host: &str, domain: &str, port: u16) -> bool {
    let Some(name) = host.strip_suffix(&format!(":{port}")) else {
        return false;
    };
    name.strip_suffix(&format!(".{domain}"))
        .is_some_and(|session| {
            session.len() == 32
                && session
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

fn table_page(path: &str, query: Option<&str>, headers: &HeaderMap) -> Response {
    let has_credential = query.unwrap_or_default().split('&').any(|pair| {
        pair.strip_prefix("k=")
            .is_some_and(|token| !token.is_empty())
    });
    let has_cookie = headers.contains_key(header::COOKIE);
    let mut response = Html(format!(
        "<!doctype html><html lang=en><meta charset=utf-8><title>Preview table</title>\
         <main><h1>Preview table</h1><p>Path reached: {path}</p>\
         <p>Credential in the address: {}</p>\
         <p>Cookies sent with this request: {}</p></main></html>",
        if has_credential { "yes" } else { "no" },
        if has_cookie { "yes" } else { "no" },
    ))
    .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn only_a_session_host_under_the_table_domain_and_port_is_a_table_host() {
        let host = |name: &str| is_session_host(name, "localtables.localhost", 8800);
        assert!(host(&format!("{SESSION}.localtables.localhost:8800")));
        for other in [
            format!("{SESSION}.localtables.localhost:8801"),
            format!("{SESSION}.localtables.localhost"),
            "127.0.0.1:8800".to_owned(),
            "localtables.localhost:8800".to_owned(),
            format!("{}.localtables.localhost:8800", &SESSION[1..]),
            format!("{}.localtables.localhost:8800", SESSION.to_uppercase()),
            format!("{SESSION}.other.localhost:8800"),
        ] {
            assert!(!host(&other), "{other}");
        }
    }

    fn json_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        headers
    }

    async fn body_of(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn the_table_page_says_what_arrived_and_never_prints_a_credential() {
        let mut headers = HeaderMap::new();
        let without = body_of(table_page("/tv", Some("k=secret-token"), &headers)).await;
        assert!(without.contains("Path reached: /tv"));
        assert!(without.contains("Credential in the address: yes"));
        assert!(without.contains("Cookies sent with this request: no"));
        assert!(!without.contains("secret-token"));
        headers.insert(header::COOKIE, "a=b".parse().unwrap());
        let with = body_of(table_page("/play", None, &headers)).await;
        assert!(with.contains("Credential in the address: no"));
        assert!(with.contains("Cookies sent with this request: yes"));
    }

    #[tokio::test]
    async fn the_control_answers_only_the_loopback_and_only_when_enabled() {
        let ports = Arc::new(FakePorts::new(
            "http://127.0.0.1:1",
            Arc::new(df_customer::SystemClock),
            df_portal::app_api::TableOrigin::none(),
        ));
        let control = |is_enabled| Control {
            ports: Arc::clone(&ports),
            is_enabled,
            table_domain: "localtables.localhost".to_owned(),
            port: 8800,
        };
        let loopback = SocketAddr::from(([127, 0, 0, 1], 50_000));
        let elsewhere = SocketAddr::from(([192, 0, 2, 7], 50_000));
        assert!(denied(loopback, &control(true)).is_none());
        assert!(denied(loopback, &control(false)).is_some());
        assert!(denied(elsewhere, &control(true)).is_some());
        let reply = command(
            State(control(true)),
            ConnectInfo(loopback),
            json_headers(),
            axum::body::Bytes::from_static(br#"{"auto_ms": 100}"#),
        )
        .await;
        assert_eq!(reply.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let reply = command(
            State(control(true)),
            ConnectInfo(loopback),
            json_headers(),
            axum::body::Bytes::from_static(br#"{"cohort": ["host", "player"]}"#),
        )
        .await;
        assert_eq!(reply.status(), StatusCode::OK);
        let reply = command(
            State(control(true)),
            ConnectInfo(loopback),
            json_headers(),
            axum::body::Bytes::from_static(br#"{"cohort": [], "auto_ms": 0}"#),
        )
        .await;
        assert_eq!(
            reply.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "one verb only"
        );
        let reply = command(
            State(control(true)),
            ConnectInfo(loopback),
            json_headers(),
            axum::body::Bytes::from_static(br#"{"surprise": 1}"#),
        )
        .await;
        assert_eq!(reply.status(), StatusCode::UNPROCESSABLE_ENTITY);
        // A page cannot drive it: no JSON content type, or an Origin, is refused.
        let mut with_origin = json_headers();
        with_origin.insert(header::ORIGIN, "http://elsewhere.example".parse().unwrap());
        for headers in [HeaderMap::new(), with_origin] {
            let reply = command(
                State(control(true)),
                ConnectInfo(loopback),
                headers,
                axum::body::Bytes::from_static(br#"{"auto_ms": 0}"#),
            )
            .await;
            assert_eq!(reply.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
    }
}
