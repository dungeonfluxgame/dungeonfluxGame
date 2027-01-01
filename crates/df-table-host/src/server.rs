//! The developer API and the live viewer, served on the loopback address only.
//!
//! It owns the sockets, the routes and the lock around the canvas. A request locks the canvas
//! briefly and never across an `.await`; the lock stays held from converting a request to
//! applying it, so a reload cannot change the kinds in between. Every request passes the guard
//! first (`guard.rs`), every change goes through `Canvas::apply`, and every rejection, including
//! the ones that happen before a request becomes an effect, is recorded as an event. The audit
//! lines a request records are echoed to the terminal once, after it is answered, by the guard
//! middleware, so no route echoes on its own.
//!
//! Every answer of a `/dev/` route that changes something or refuses is one `HTTP served` line
//! with its route template, status and duration (`record_served`); a successful read is not, and
//! neither is a page's report. The clock records when it wakes, idles, stalls and stops.

#[cfg(feature = "dev-surfaces")]
mod dev_api;
pub mod request;
// The loopback listener's entry points: `bind` the loopback address, `router` of the developer API,
// and `serve_listener` on a bound listener. They exist only with `dev-surfaces`.
#[cfg(feature = "dev-surfaces")]
pub use self::dev_api::{
    bind, router, router_with_playground, serve_listener, serve_listener_with_playground,
};

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use df_table::event::RejectionCause;
use df_types::saturating_millis;

use self::request::{HostError, QueriedRoute, RequestMethod};
use crate::dev_http::{self, QueryError};
use crate::limits::{FRAME_WAIT, TICK_INTERVAL, TRAVEL_TICK_CUT};
use crate::state::{AppState, FrameAudience};
use crate::view::ViewError;
use crate::wire::{FRAME_IDLE_NO_CONTENT, route};
use crate::{guard, playground};

/// The addresses of the host's own dev routes.
pub mod path {
    /// What the host's log, event sink and clock are doing (GET, a `HostReply<HostStatus>`).
    pub const HOST_STATUS: &str = "/dev/host/status";
}

/// What a listener's guard needs: the state to record a refusal in, and who the listener answers
/// (the dev API's loopback audience, or the player listener's).
#[derive(Clone)]
pub(crate) struct ListenerGuard {
    state: Arc<AppState>,
    audience: Arc<guard::Audience>,
}

impl ListenerGuard {
    pub(crate) fn new(state: Arc<AppState>, audience: guard::Audience) -> Self {
        Self {
            state,
            audience: Arc::new(audience),
        }
    }
}

/// Runs the listener's guard before every route and records what it refuses, then echoes the
/// audit lines the request recorded to the terminal: the one echo of every route, on either
/// listener.
pub(crate) async fn guard_requests(
    State(guarded): State<ListenerGuard>,
    request: Request,
    next: Next,
) -> Response {
    let peer_ip = request
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0.ip());
    let checked = guard::check_for_peer(
        &guarded.audience,
        request.method(),
        request.uri().path(),
        request.headers(),
        peer_ip,
    );
    let response = match checked {
        Ok(()) => next.run(request).await,
        Err(error) => refuse_guarded(&guarded.state, request.method(), error),
    };
    guarded.state.echo_new_lines();
    response
}

/// Records and answers a request a listener's guard refused: the dev API's and the player
/// listener's refusals are written alike.
fn refuse_guarded(state: &AppState, method: &Method, error: guard::GuardError) -> Response {
    state.record_rejection(None, None, RejectionCause::ForbiddenRequest);
    // The guard runs before routing, so there is no route template; the raw path is never
    // written (it carries names a caller chose).
    state.record_line(format!(
        "HTTP refused method={} route=unmatched cause={}",
        RequestMethod::of(method).key(),
        RejectionCause::ForbiddenRequest.key()
    ));
    dev_http::reply::<(), guard::GuardError>(Err(error))
}

/// Records and answers a query a host route cannot read.
fn refuse_query(state: &AppState, route: QueriedRoute, rejection: &QueryRejection) -> Response {
    let error = HostError::InvalidQuery(QueryError {
        detail: rejection.body_text(),
    });
    state.record_line(format!(
        "HOST refused route={} error={}",
        route.key(),
        error.key()
    ));
    dev_http::reply::<(), HostError>(Err(error))
}

/// Tells readers waiting for news that a change was made. Every POST is a change attempt, so
/// the announcement is made after the answer is built, whether the change was accepted or not:
/// a reader that looks again and finds nothing new costs one request.
pub(crate) async fn announce_changes(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    // A page's report of what it shows is a reading, not a change, and must not wake pages.
    let is_change =
        request.method() == Method::POST && request.uri().path() != route::DEV_CLIENT_REPORT;
    let response = next.run(request).await;
    if is_change {
        state.announce_change();
    }
    response
}

fn view_failed(state: &AppState, error: &ViewError) -> Response {
    state.record_line(format!("HOST view_failed reason={error}"));
    dev_http::reply::<(), ViewError>(Err(error.clone()))
}

/// The query of `route::PLAYGROUND_FRAME`; the fields are named like `wire::FRAME_AFTER_PARAMETER`,
/// `wire::FRAME_BOOT_PARAMETER` and `wire::FRAME_IDLE_PARAMETER`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FrameQuery {
    after: Option<u64>,
    /// The run of the host the frame `after` came from. A page that names another run kept a frame
    /// from before a restart, so it is answered at once even when this run's count is the same.
    boot: Option<String>,
    /// `idle=204`: answer a wait that ran out with nothing changed by an empty 204 (the page
    /// asks again with the same count) instead of a frame it would only throw away.
    idle: Option<u16>,
}

/// `frame_json` for a phone on the player listener: the same stream, with what a phone draws
/// (`FrameAudience::Player`).
pub(crate) async fn player_frame_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    query: Result<Query<FrameQuery>, QueryRejection>,
) -> Response {
    frame_route(&state, &headers, query, FrameAudience::Player).await
}

/// `frame_json` for the shared TV screen at `/tv/frame` on the loopback developer listener: the
/// shared display stream (`FrameAudience::Shared`).
#[cfg(feature = "dev-surfaces")]
pub(crate) async fn display_frame_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    query: Result<Query<FrameQuery>, QueryRejection>,
) -> Response {
    frame_route(&state, &headers, query, FrameAudience::Shared).await
}

/// `frame_json` for the shared TV screen at `/tv/frame` (or `/s/<session_id>/tv/frame`) on the
/// public/LAN player listener: refuses bare `/tv/frame` in multi-session/production mode and
/// requires a valid display token (`X-DungeonFlux-Display-Token`, `x-df-display`, or
/// `df_display_token` cookie) or the seated host's seat key so unauthenticated callers cannot
/// scrape room join codes/links.
pub(crate) async fn player_display_frame_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    query: Result<Query<FrameQuery>, QueryRejection>,
) -> Response {
    if state.session_id().is_none() && state.refuses_bare_tv() {
        state.record_line("HOST display_frame_refused reason=session_required".to_owned());
        return (
            StatusCode::FORBIDDEN,
            "session-scoped TV path /s/<session_id>/tv/frame required; start a session from \
             /app/dashboard",
        )
            .into_response();
    }
    if !state.is_shared_display_authorized(&headers).await {
        state.record_line("HOST display_frame_refused reason=unauthorized".to_owned());
        return (
            StatusCode::FORBIDDEN,
            "display token or host seat authorization required",
        )
            .into_response();
    }
    frame_route(&state, &headers, query, FrameAudience::Shared).await
}

/// `POST /tv/auth` (scoped to `/s/<session_id>/tv/auth` in multi-session mode): verifies the
/// `x-df-display` / `X-DungeonFlux-Display-Token` header for this session and sets an `HttpOnly`,
/// `SameSite=Strict`, path-scoped `df_display_token` cookie so WebSocket gRPC upgrades on
/// `/s/<session_id>/playground/grpc` carry display authorization automatically.
pub(crate) async fn player_display_auth(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if state.session_id().is_none() && state.refuses_bare_tv() {
        state.record_line("HOST display_auth_refused reason=session_required".to_owned());
        return (
            StatusCode::FORBIDDEN,
            "session-scoped TV path /s/<session_id>/tv required",
        )
            .into_response();
    }
    if !state.is_shared_display_authorized(&headers).await {
        state.record_line("HOST display_auth_refused reason=unauthorized".to_owned());
        return (
            StatusCode::FORBIDDEN,
            "display token or host seat authorization required",
        )
            .into_response();
    }
    if let Some(claims) = state.verified_display_grant(&headers)
        && let (Some(host_account_id), Some(balance_micro_usd)) = (
            claims.host_account_id.as_deref(),
            claims.host_account_balance_micro_usd,
        )
    {
        crate::seat::routes::auto_open_host_pool_from_grant(
            &state,
            host_account_id,
            balance_micro_usd,
            "tv_auth",
        );
    }
    let mut response = (
        StatusCode::OK,
        axum::Json(serde_json::json!({ "ok": true })),
    )
        .into_response();
    if let Some(token) = crate::state::display_token_from_headers(&headers)
        && !token.chars().any(|ch| ch.is_control() || ch == ';')
    {
        let path = match state.session_id() {
            Some(sid) => format!("{}{sid}", df_playground::path::SESSION_ROUTE_PREFIX),
            None => "/".to_owned(),
        };
        let secure = state.audience_is_https()
            || matches!(
                crate::guard::rightmost_forwarded_proto_https(&headers),
                Ok(Some(true))
            );
        let mut cookie = format!(
            "{}={token}; Path={path}; HttpOnly; SameSite=Strict",
            crate::state::DISPLAY_TOKEN_COOKIE
        );
        if secure {
            cookie.push_str("; Secure");
        }
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().insert(header::SET_COOKIE, value);
        }
    }
    response
}

/// Refuses bare `GET /tv` in production/multi-session mode so `/tv` can never serve as a global
/// shared screen for all visitors.
pub(crate) fn refuse_bare_tv_page() -> Response {
    let html = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
        <title>DungeonFlux — Session Required</title>\
        <body style=\"margin:0;background:#09131d;color:#f2e8d5;\
        font:16px/1.6 system-ui,sans-serif;padding:40px\">\
        <h1>Session-scoped TV link required</h1>\
        <p>Every DungeonFlux table has its own isolated TV link \
        (<code>/s/&lt;session_id&gt;/tv</code>).</p>\
        <p><a href=\"/app/dashboard\" style=\"color:#f0c46c\">\
        Start or open your session from your dashboard</a>.</p>\
        </body></html>";
    let mut response = (StatusCode::FORBIDDEN, html).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn frame_route(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    query: Result<Query<FrameQuery>, QueryRejection>,
    audience: FrameAudience,
) -> Response {
    let origin = playground::ChangeOrigin::from_headers(headers);
    match query {
        Ok(Query(query)) => frame_answer(state, &query, &origin, FRAME_WAIT, audience).await,
        Err(rejection) => refuse_query(state, QueriedRoute::Frame, &rejection),
    }
}

/// `frame_json` with the wait as a parameter, so a test need not wait twenty-five seconds. The
/// first answer to a page (any reader but the dev command line) of a frame that holds a change
/// not yet logged writes `FRAME served frame= after= bytes= waited_ms= source= client=`, so the
/// line says when a page got the change. The clock's steps of a travel, an idle 204, later
/// answers of the same change and the command line's reads write nothing.
async fn frame_answer(
    state: &Arc<AppState>,
    query: &FrameQuery,
    origin: &playground::ChangeOrigin,
    patience: Duration,
    audience: FrameAudience,
) -> Response {
    let started = tokio::time::Instant::now();
    let same_run = query
        .boot
        .as_deref()
        .is_none_or(|boot| state.playground().is_boot(boot));
    if let Some(after) = query.after.filter(|_| same_run) {
        let mut changes = state.watch_changes();
        // A timeout is not an error: the page asks again with the same count.
        let timed_out = tokio::time::timeout(patience, changes.wait_for(|count| *count != after))
            .await
            .is_err();
        if timed_out && query.idle == Some(FRAME_IDLE_NO_CONTENT) {
            return StatusCode::NO_CONTENT.into_response();
        }
    }
    match state.frame_for(audience).await {
        Ok(built) => {
            let chunks = built.chunks();
            let length: usize = chunks.iter().map(Bytes::len).sum();
            if !origin.is_cli() && state.first_to_serve_frame(built.count()) {
                let after = query
                    .after
                    .map_or_else(|| "-".to_owned(), |after| after.to_string());
                let [(_, source), (_, client)] = origin.pairs();
                state.record_line(format!(
                    "FRAME served frame={} after={after} bytes={length} waited_ms={} \
                     source={source} client={client}",
                    built.count(),
                    saturating_millis(started.elapsed())
                ));
            }
            let pieces = futures_util::stream::iter(
                chunks
                    .into_iter()
                    .map(Ok::<Bytes, std::convert::Infallible>),
            );
            let mut response = Response::new(axum::body::Body::from_stream(pieces));
            let headers = response.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
            response
        }
        Err(error) => {
            let error = match error {
                crate::state::FrameError::View(error) => error,
                other => ViewError::NotBuilt {
                    detail: other.to_string(),
                },
            };
            view_failed(state, &error)
        }
    }
}

/// Writes `HOST clock_stopped` when the clock's task ends (it is aborted, or its runtime stops).
struct ClockStopped(Arc<AppState>);

impl Drop for ClockStopped {
    fn drop(&mut self) {
        self.0.record_line_and_echo("HOST clock_stopped".to_owned());
    }
}

/// Starts the host's clock: every `TICK_INTERVAL` while something travels it advances travelling
/// elements by the time that really passed, which the canvas cuts to a sane length if the host
/// stalled. With nothing travelling it sleeps until an effect wakes it, so an idle host has no
/// timer running. It reads tokio's clock, so a test with paused time drives it. Abort the handle
/// to stop it.
///
/// It records `HOST clock_woken moving=` when it wakes to move something, `HOST clock_idle ticks=
/// ran_ms=` when everything has stopped, `HOST clock_stall gap_ms= cut_to_ms=` for a gap between
/// ticks longer than the canvas travels in one step, and `HOST clock_stopped` when it ends.
pub fn spawn_clock(state: Arc<AppState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let _stopped = ClockStopped(Arc::clone(&state));
        let mut interval = tokio::time::interval(TICK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last = tokio::time::Instant::now();
        let mut woken_at = last;
        let mut ticks_since_woken = 0_u64;
        loop {
            if !state.is_moving() {
                if ticks_since_woken > 0 {
                    state.record_line_and_echo(format!(
                        "HOST clock_idle ticks={ticks_since_woken} ran_ms={}",
                        saturating_millis(woken_at.elapsed())
                    ));
                    ticks_since_woken = 0;
                }
                state.clock_woken().await;
                // Time spent asleep is not travel: start counting again from the wake-up.
                interval.reset();
                last = tokio::time::Instant::now();
                woken_at = last;
                // A signal kept from an effect that has already stopped moving wakes the clock
                // for nothing; that is not recorded.
                let moving = state.moving_count();
                if moving > 0 {
                    state.record_line_and_echo(format!("HOST clock_woken moving={moving}"));
                }
                continue;
            }
            interval.tick().await;
            let now = tokio::time::Instant::now();
            let gap = now.duration_since(last);
            if gap > TRAVEL_TICK_CUT {
                state.record_line_and_echo(format!(
                    "HOST clock_stall gap_ms={} cut_to_ms={}",
                    saturating_millis(gap),
                    saturating_millis(TRAVEL_TICK_CUT)
                ));
            }
            last = now;
            state.tick(gap.as_secs_f32());
            ticks_since_woken = ticks_since_woken.saturating_add(1);
        }
    })
}

#[cfg(all(test, feature = "dev-surfaces"))]
impl FrameQuery {
    pub(crate) fn for_test(after: Option<u64>, idle: Option<u16>) -> Self {
        Self {
            after,
            boot: None,
            idle,
        }
    }

    pub(crate) fn with_boot(self, boot: &str) -> Self {
        Self {
            boot: Some(boot.to_owned()),
            ..self
        }
    }
}

#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) async fn frame_answer_for_test(
    state: &Arc<AppState>,
    query: &FrameQuery,
    patience: Duration,
) -> Response {
    frame_answer(
        state,
        query,
        &playground::ChangeOrigin::default(),
        patience,
        FrameAudience::Shared,
    )
    .await
}
