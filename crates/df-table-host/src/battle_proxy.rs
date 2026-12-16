//! Same-origin reverse proxy for `df-battle` HTTP and WebSocket (`/battle/grpc`) traffic.
//!
//! Real phones on LAN or behind an HTTPS tunnel connect to `df-table`'s player listener (one
//! origin, one port). Mounting this proxy on both the dev and player listeners lets the TV
//! (`/battle?level=...`) and every player phone (`/hand?level=...&hero=...`) load the 3D
//! battlefield, its WASM package (`/pkg/*`), assets (`/battle/*`), and live gRPC-over-WebSocket
//! stream (`/battle/grpc`) without ever reaching out to `127.0.0.1:7892`.

mod auth;
mod http;
#[cfg(test)]
mod tests;
mod ws;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};

use crate::battle_session::{BATTLE_SEAT_GRANT_HEADER, parse_http_host_port};
use crate::state::AppState;

#[cfg(test)]
pub(crate) use auth::ws_origin_allowed;
pub(crate) use auth::ws_origin_allowed_for;

const PROXY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_UPGRADE_HEAD_BYTES: usize = 16 * 1024;
pub(crate) const MAX_WS_PROXY_CONNECTIONS: usize = 64;
pub(crate) const MAX_BATTLE_WS_PER_PRINCIPAL: usize = 4;

/// Routes mounted on both the dev and player listeners to proxy `df-battle` on the same origin.
pub(crate) fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/battle", get(proxy_battle_root))
        .route("/battle/", get(proxy_battle_root))
        .route("/hand", get(proxy_passthrough))
        .route("/pkg/{*file}", get(proxy_passthrough))
        .route("/battle/grpc", get(ws::proxy_grpc_websocket))
        .route("/battle/{*rest}", any(proxy_passthrough))
        .with_state(state)
}

async fn proxy_battle_root(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let target = rewrite_target(request.uri().path(), request.uri().query(), true);
    http::forward_http(&state, request, target).await
}

async fn proxy_passthrough(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let target = rewrite_target(request.uri().path(), request.uri().query(), false);
    http::forward_http(&state, request, target).await
}

pub(crate) fn rewrite_target(path: &str, query: Option<&str>, map_root: bool) -> String {
    let mapped = if map_root { "/" } else { path };
    match query {
        Some(q) if !q.is_empty() => format!("{mapped}?{q}"),
        _ => mapped.to_owned(),
    }
}

fn bad_gateway_response() -> Response {
    (StatusCode::BAD_GATEWAY, "battle service unavailable").into_response()
}

fn gateway_timeout_response() -> Response {
    (StatusCode::GATEWAY_TIMEOUT, "battle service timed out").into_response()
}

fn inactive_battle_response() -> Response {
    (StatusCode::CONFLICT, "no active battle session is running").into_response()
}

fn resolve_upstream_addr(state: &AppState, route: &str) -> Result<String, Response> {
    let upstream_url = state.battle_session().upstream_url();
    let Ok((host, port)) = parse_http_host_port(&upstream_url) else {
        state.record_line(format!(
            "BATTLE proxy_error route={route} cause=invalid_upstream_url"
        ));
        return Err(bad_gateway_response());
    };
    Ok(format!("{host}:{port}"))
}

fn append_forwarded_headers(
    head: &mut String,
    headers: &HeaderMap,
    names: &[HeaderName],
    seat_grant: Option<&str>,
) {
    for name in names {
        if let Some(value) = headers.get(name)
            && let Ok(text) = value.to_str()
        {
            head.push_str(name.as_str());
            head.push_str(": ");
            head.push_str(text);
            head.push_str("\r\n");
        }
    }
    // Never forward raw seat keys, display tokens, cookies, or client-supplied battle grants
    // upstream; inject only the freshly server-minted short-lived battle seat grant.
    if let Some(grant) = seat_grant {
        head.push_str(BATTLE_SEAT_GRANT_HEADER);
        head.push_str(": ");
        head.push_str(grant);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
}
