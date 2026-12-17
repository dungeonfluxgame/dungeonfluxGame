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

/// Dev-only routes mounted strictly on the loopback developer listener so `df-battlefield`'s
/// `?dev=1` scene-configuration panel (replay load, timeline seek/resume, pause, step, reset,
/// audio-mix, finisher, config, control) works same-origin inside `/playground`.
#[cfg(feature = "dev-surfaces")]
pub(crate) fn dev_control_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/dev/battle/replays/load", any(proxy_dev_battle_control))
        .route("/dev/battle/timeline/seek", any(proxy_dev_battle_control))
        .route("/dev/battle/timeline/resume", any(proxy_dev_battle_control))
        .route("/dev/battle/pause", any(proxy_dev_battle_control))
        .route("/dev/battle/step", any(proxy_dev_battle_control))
        .route("/dev/battle/reset", any(proxy_dev_battle_control))
        .route("/dev/battle/finisher", any(proxy_dev_battle_control))
        .route(
            "/dev/battle/audio-mix/{level}",
            any(proxy_dev_battle_control),
        )
        .route("/dev/battle/config", any(proxy_dev_battle_control))
        .route("/dev/battle/control", any(proxy_dev_battle_control))
        .with_state(state)
}

#[cfg(feature = "dev-surfaces")]
async fn proxy_dev_battle_control(
    State(state): State<Arc<AppState>>,
    request: Request,
) -> Response {
    let is_post = *request.method() == axum::http::Method::POST;
    let path = request.uri().path().to_owned();
    let target = rewrite_target(request.uri().path(), request.uri().query(), false);
    let response = http::forward_dev_control_http(&state, request, target).await;
    if is_post
        && response.status().is_success()
        && matches!(
            path.as_str(),
            "/dev/battle/reset" | "/dev/battle/replays/load" | "/dev/battle/config"
        )
    {
        crate::battle_session::view_control::invalidate_loaded_replay_cache();
        let app = Arc::clone(&state);
        tokio::spawn(async move {
            crate::battle_session::view_control::resync_view_seat_actors(&app).await;
        });
    }
    response
}

async fn proxy_battle_root(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let target = rewrite_target(request.uri().path(), request.uri().query(), true);
    let mut response = http::forward_http(&state, request, target).await;
    #[cfg(feature = "dev-surfaces")]
    if response.status().is_success() && dev_playground_battle_level(&state).is_some() {
        let display_cookie = format!(
            "{}={}; Path=/; HttpOnly; SameSite=Strict",
            crate::state::DISPLAY_TOKEN_COOKIE,
            state.display_token()
        );
        if let Ok(value) = axum::http::HeaderValue::from_str(&display_cookie) {
            response
                .headers_mut()
                .append(axum::http::header::SET_COOKIE, value);
        }
    }
    response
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

/// In dev builds (`dev-surfaces`), returns the battle level id declared by the Playground's
/// currently selected fixture (e.g. `battle_scene.json`) so the Studio TV preview can embed the
/// same-origin `/battle` view without launching a tabletop combat session. Always `None` in
/// production builds and whenever a non-battle fixture is selected.
#[cfg(feature = "dev-surfaces")]
pub(super) fn dev_playground_battle_level(state: &AppState) -> Option<String> {
    let snapshot = state.playground().snapshot();
    if let Some(battle) = snapshot.scene.active_battle.set_value()
        && !battle.level.is_empty()
    {
        return Some(battle.level.clone());
    }
    let fixture_name = snapshot.controls.fixture?;
    if !fixture_name.ends_with(".json")
        || fixture_name.starts_with('.')
        || fixture_name.contains("..")
        || !fixture_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return None;
    }
    let path = state
        .playground()
        .files()
        .assets()
        .join("fixtures")
        .join(fixture_name);
    let text = std::fs::read_to_string(path).ok()?;
    let fixture = df_playground::fixture::Fixture::parse(&text).ok()?;
    let battle = fixture.tv.active_battle?;
    (!battle.level.is_empty()).then_some(battle.level)
}

#[cfg(not(feature = "dev-surfaces"))]
pub(super) fn dev_playground_battle_level(_state: &AppState) -> Option<String> {
    None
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
