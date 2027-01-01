//! Multi-session registry and `/s/<session_id>/...` router for isolated concurrent game tables.
//!
//! Each live session owns an isolated [`AppState`] (its own canvas, `PlaygroundState`,
//! `SeatDesk`, room code, host key, display token, `MediaLinks` signing secret, `EngineHandle`,
//! `WorldBook`, and `<assets>/sessions/<session_id>/players/` storage directory) while sharing
//! read-only static assets, verified release packages, and the host event sink.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use df_campaign::account_grant::{is_valid_session_id, verify, verify_display};
use df_playground::path::{
    DISPLAY_FRAME, LINK_HEADER, PLAY, PLAY_ROOM, SESSION_ROUTE_PREFIX, TV, TV_AUTH,
};
use df_playground::seat::wire::{RoomReply, RoomState};
use df_table::ports::Clock as _;
use hyper::service::Service as _;
use hyper_util::service::TowerToHyperService;
use tokio::sync::{OnceCell, RwLock};

use crate::observe::WallClock;
use crate::player::PlayerTraffic;
use crate::seat::PLAYERS_DIRECTORY;
use crate::state::{AppState, display_token_from_headers};

/// Environment variable opting into standalone multi-session engine startup (`true` / `1`).
pub const STANDALONE_SESSIONS_ENV: &str = "DF_TABLE_STANDALONE_SESSIONS";
/// Optional environment variable configuring the maximum concurrent isolated sessions.
pub const MAX_SESSIONS_ENV: &str = "DF_MAX_SESSIONS";
/// Default cap on concurrent isolated sessions in one host process.
pub const DEFAULT_MAX_SESSIONS: usize = 32;
/// Hard ceiling on concurrent isolated sessions to bound memory and engine threads.
pub const HARD_MAX_SESSIONS: usize = 64;
/// Sessions idle longer than 4 hours are eligible for eviction when capacity is needed.
const IDLE_SESSION_TTL_MS: u64 = 4 * 60 * 60 * 1_000;
/// Minimum inactivity window (15 minutes) before an LRU session can be evicted at capacity.
const LRU_EVICTION_GRACE_MS: u64 = 15 * 60 * 1_000;

/// Whether `DF_TABLE_STANDALONE_SESSIONS` is enabled in the environment (`true` or `1`).
pub fn standalone_sessions_from_env() -> bool {
    matches!(
        crate::environment::text(STANDALONE_SESSIONS_ENV).as_deref(),
        Some("true" | "1")
    )
}

/// Resolves the bounded maximum active sessions from `DF_MAX_SESSIONS` (default 32, max 64).
pub fn max_sessions_from_env() -> usize {
    crate::environment::text(MAX_SESSIONS_ENV)
        .and_then(|raw| raw.parse::<usize>().ok())
        .map_or(DEFAULT_MAX_SESSIONS, |n| n.clamp(1, HARD_MAX_SESSIONS))
}

fn now_ms() -> u64 {
    WallClock.now_ms()
}

async fn call_router(router: Router, request: Request) -> Response {
    match TowerToHyperService::new(router).call(request).await {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    }
}

#[derive(Clone)]
struct SessionEntry {
    state: Arc<AppState>,
    router: Router,
    last_active_ms: Arc<AtomicU64>,
    lobby_opened: Arc<OnceCell<()>>,
}

/// Bounded registry of isolated per-session `AppState` and Axum `Router` instances.
#[derive(Clone)]
pub struct SessionRegistry {
    base: Arc<AppState>,
    traffic: Arc<PlayerTraffic>,
    max_sessions: usize,
    sessions: Arc<RwLock<HashMap<String, SessionEntry>>>,
}

impl SessionRegistry {
    /// Creates a registry backed by `base`'s shared assets, package, and event sink.
    pub(crate) fn new(
        base: Arc<AppState>,
        traffic: Arc<PlayerTraffic>,
        max_sessions: usize,
    ) -> Self {
        Self {
            base,
            traffic,
            max_sessions: max_sessions.clamp(1, HARD_MAX_SESSIONS),
            sessions: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Returns an existing session's `AppState`, if currently active.
    pub async fn get_state(&self, session_id: &str) -> Option<Arc<AppState>> {
        let guard = self.sessions.read().await;
        guard.get(session_id).map(|entry| Arc::clone(&entry.state))
    }

    /// Creates (if needed) and initializes an isolated session for `session_id` with its own
    /// engine, world owner, look studio, and open TV lobby.
    pub async fn ensure_session(&self, session_id: &str) -> Result<Arc<AppState>, StatusCode> {
        if !is_valid_session_id(session_id) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let entry = self.get_or_create_entry(session_id, None).await?;
        let Some(entry) = entry else {
            return Err(StatusCode::FORBIDDEN);
        };
        Ok(entry.state)
    }

    /// Checks whether `headers` authorize creating a new session for `session_id` when
    /// `DF_TABLE_ACCOUNT_SECRET` (or an explicit test secret) is configured.
    fn has_creation_grant(&self, session_id: &str, headers: &HeaderMap) -> bool {
        let Some(secret) = self.base.account_secret() else {
            return true;
        };
        let now = now_ms();
        if let Some(display_token) = display_token_from_headers(headers)
            && verify_display(&secret, display_token, session_id, now).is_ok()
        {
            return true;
        }
        if let Some(link_token) = headers.get(LINK_HEADER).and_then(|v| v.to_str().ok())
            && let Ok(claims) = verify(&secret, link_token, now)
            && claims.table_id.as_deref().is_some_and(|tid| {
                crate::state::constant_time_eq(tid.as_bytes(), session_id.as_bytes())
            })
        {
            return true;
        }
        false
    }

    async fn get_or_create_entry(
        &self,
        session_id: &str,
        creation_headers: Option<&HeaderMap>,
    ) -> Result<Option<SessionEntry>, StatusCode> {
        let now = now_ms();
        {
            let guard = self.sessions.read().await;
            if let Some(entry) = guard.get(session_id) {
                entry.last_active_ms.store(now, Ordering::Relaxed);
                let cloned = entry.clone();
                drop(guard);
                ensure_lobby_open(&cloned).await;
                return Ok(Some(cloned));
            }
        }
        if let Some(headers) = creation_headers
            && !self.has_creation_grant(session_id, headers)
        {
            return Ok(None);
        }

        let entry = {
            let mut guard = self.sessions.write().await;
            if let Some(existing) = guard.get(session_id) {
                existing.last_active_ms.store(now, Ordering::Relaxed);
                existing.clone()
            } else {
                // Evict stale sessions before enforcing capacity, stopping their DM loops cleanly.
                let stale_keys: Vec<String> = guard
                    .iter()
                    .filter(|(_, entry)| {
                        now.saturating_sub(entry.last_active_ms.load(Ordering::Relaxed))
                            >= IDLE_SESSION_TTL_MS
                    })
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in stale_keys {
                    if let Some(evicted) = guard.remove(&key) {
                        evicted.state.narrative().stop_dm_session();
                    }
                }
                if guard.len() >= self.max_sessions {
                    let evict_key = guard
                        .iter()
                        .filter(|(_, entry)| {
                            now.saturating_sub(entry.last_active_ms.load(Ordering::Relaxed))
                                >= LRU_EVICTION_GRACE_MS
                        })
                        .min_by_key(|(_, entry)| entry.last_active_ms.load(Ordering::Relaxed))
                        .map(|(key, _)| key.clone());
                    let Some(key) = evict_key else {
                        return Err(StatusCode::SERVICE_UNAVAILABLE);
                    };
                    if let Some(evicted) = guard.remove(&key) {
                        evicted.state.narrative().stop_dm_session();
                    }
                }

                let players_dir = self
                    .base
                    .playground()
                    .files()
                    .assets()
                    .join("sessions")
                    .join(session_id)
                    .join(PLAYERS_DIRECTORY);
                let state = Arc::new(AppState::new_for_session(
                    &self.base,
                    session_id.to_owned(),
                    players_dir,
                ));
                let short_id: String = session_id.chars().take(8).collect();
                state.set_session_tag(short_id);
                let links = self.base.player_links();
                if !links.is_empty() {
                    state.set_player_links(links.to_vec());
                }
                if let Err(error) = crate::engine::routes::start_standalone_engine(&state) {
                    state.record_line(format!(
                        "SESSION engine_start_failed session={session_id} cause={}",
                        error.cause().key()
                    ));
                }
                crate::look::routes::start_studio(&state);
                let _ = crate::playground::reconcile_fixtures(&state);
                let router =
                    crate::player::session_routes(Arc::clone(&state), Arc::clone(&self.traffic));
                let created = SessionEntry {
                    state,
                    router,
                    last_active_ms: Arc::new(AtomicU64::new(now)),
                    lobby_opened: Arc::new(OnceCell::new()),
                };
                guard.insert(session_id.to_owned(), created.clone());
                self.base.record_line(format!(
                    "SESSION created id={session_id} active={}",
                    guard.len()
                ));
                created
            }
        };

        ensure_lobby_open(&entry).await;
        Ok(Some(entry))
    }

    /// Cleanly terminates an active session (`ALPHA-031`), stopping its autonomous DM loop and
    /// freeing its slot in the registry. Returns `true` if the session existed and was closed.
    pub(crate) async fn close_session(&self, session_id: &str) -> bool {
        let removed = {
            let mut guard = self.sessions.write().await;
            let entry = guard.remove(session_id);
            let remaining = guard.len();
            entry.map(|e| (e, remaining))
        };
        let Some((entry, remaining)) = removed else {
            return false;
        };
        entry.state.narrative().stop_dm_session();
        crate::seat::live_state::clear_checkpoint(&entry.state);
        crate::tempo::state_store::clear_in_dir(entry.state.players_dir());
        self.base
            .record_line(format!("SESSION closed id={session_id} active={remaining}"));
        true
    }

    /// Returns whether `headers` authorize closing `session_id` as Host (either holding the Host
    /// seat in `entry.state` or presenting a valid Host `DFACCT1:` grant bound to `session_id`).
    async fn can_close_session(
        &self,
        session_id: &str,
        entry: &SessionEntry,
        headers: &HeaderMap,
    ) -> bool {
        if let Some(seat) = entry.state.seat_of_headers(headers).await
            && entry.state.seats().host_seat() == Some(seat)
        {
            return true;
        }
        if let Some(secret) = self.base.account_secret()
            && let Some(link_token) = headers.get(LINK_HEADER).and_then(|v| v.to_str().ok())
            && let Ok(claims) = verify(&secret, link_token, now_ms())
            && claims.role == df_campaign::account_grant::AccountRole::Host
            && claims.table_id.as_deref().is_some_and(|tid| {
                crate::state::constant_time_eq(tid.as_bytes(), session_id.as_bytes())
            })
        {
            return true;
        }
        false
    }
}

async fn ensure_lobby_open(entry: &SessionEntry) {
    let state = Arc::clone(&entry.state);
    entry
        .lobby_opened
        .get_or_init(|| async move {
            // Load seat-book.json on boot so persisted `host_seat` is restored immediately
            // (`ALPHA-049`) before any lobby render or phone request.
            let _ = state.seats().open().await;
            if let Some(checkpoint) = crate::seat::live_state::load_checkpoint(&state)
                && checkpoint.in_play
                && crate::seat::live_state::restore_and_resume_live_session(&state, &checkpoint)
                    .await
            {
                return;
            }
            crate::creation::reconcile_lobby(&state).await;
            crate::seat::room::open_lobby(&state).await;
        })
        .await;
}

/// Splits `/s/<session_id>/<tail>` into `(session_id, inner_path)` where `inner_path` begins
/// with `/`.
fn split_session_path(path: &str) -> Option<(&str, String)> {
    let rest = path.strip_prefix(SESSION_ROUTE_PREFIX)?;
    let (session_id, tail) = rest.split_once('/')?;
    if !is_valid_session_id(session_id) {
        return None;
    }
    let inner = if tail.is_empty() {
        "/".to_owned()
    } else {
        format!("/{tail}")
    };
    Some((session_id, inner))
}

/// Builds a clean inner [`Request`] for `entry.router` with `inner_path` and the original query,
/// method, version, headers, body, and connection/upgrade extensions (`ConnectInfo<SocketAddr>`,
/// `hyper::upgrade::OnUpgrade`), while stripping outer Axum routing extensions (`UrlParams`,
/// `MatchedPath`) so inner `Path<T>` extractors see only their own route parameters.
fn build_inner_request(request: Request, inner_path: &str) -> Result<Request, StatusCode> {
    let (mut parts, body) = request.into_parts();
    let rewritten = match parts.uri.query() {
        Some(query) => format!("{inner_path}?{query}"),
        None => inner_path.to_owned(),
    };
    let uri: Uri = rewritten.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut builder = axum::http::Request::builder()
        .method(parts.method)
        .uri(uri)
        .version(parts.version);
    if let Some(headers) = builder.headers_mut() {
        *headers = parts.headers;
    }
    let mut inner = builder.body(body).map_err(|_| StatusCode::BAD_REQUEST)?;
    if let Some(connect_info) = parts.extensions.remove::<ConnectInfo<SocketAddr>>() {
        inner.extensions_mut().insert(connect_info);
    }
    if let Some(on_upgrade) = parts.extensions.remove::<hyper::upgrade::OnUpgrade>() {
        inner.extensions_mut().insert(on_upgrade);
    }
    Ok(inner)
}

/// Axum handler mounted at `/s/{session_id}/{*tail}` on the player listener.
pub(crate) async fn dispatch_session(
    State(registry): State<SessionRegistry>,
    request: Request,
) -> Response {
    let raw_path = request.uri().path().to_owned();
    let Some((session_id, inner_path)) = split_session_path(&raw_path) else {
        return (StatusCode::BAD_REQUEST, "invalid session id").into_response();
    };
    let session_id = session_id.to_owned();

    // Static page loads (`GET /s/<sid>/tv`, `GET /s/<sid>/play`) never allocate a session entry
    // before the browser presents its signed `#display_token` or `#account_token` grant.
    if request.method() == Method::GET
        && matches!(inner_path.as_str(), TV | "/tv/" | PLAY | "/play/")
    {
        return crate::playground::serve_page(
            Arc::clone(&registry.base),
            request.headers().clone(),
        )
        .await;
    }

    // Host-authenticated session kill-switch (`POST /s/<sid>/play/session/end`, `ALPHA-031`).
    if request.method() == Method::POST && inner_path == "/play/session/end" {
        let existing = {
            let guard = registry.sessions.read().await;
            guard.get(&session_id).cloned()
        };
        let Some(entry) = existing else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if !registry
            .can_close_session(&session_id, &entry, request.headers())
            .await
        {
            return (
                StatusCode::FORBIDDEN,
                "host authorization required to end session",
            )
                .into_response();
        }
        registry.close_session(&session_id).await;
        return (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "closed": true,
                "session_id": session_id,
            })),
        )
            .into_response();
    }

    let entry = match registry
        .get_or_create_entry(&session_id, Some(request.headers()))
        .await
    {
        Ok(Some(entry)) => entry,
        Ok(None) => {
            if inner_path == PLAY_ROOM {
                return crate::dev_http::reply::<RoomReply, crate::seat::request::SeatError>(Ok(
                    RoomReply {
                        adventure: None,
                        picture: None,
                        players: Vec::new(),
                        state: RoomState::Closed,
                    },
                ));
            }
            if matches!(inner_path.as_str(), DISPLAY_FRAME | TV_AUTH) {
                return (
                    StatusCode::FORBIDDEN,
                    "display token or host seat authorization required",
                )
                    .into_response();
            }
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(status) => {
            return (status, "maximum active sessions reached").into_response();
        }
    };

    let inner_request = match build_inner_request(request, &inner_path) {
        Ok(inner) => inner,
        Err(status) => return (status, "invalid session route").into_response(),
    };
    call_router(entry.router, inner_request).await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{HeaderValue, Method, Request, StatusCode, header};
    use df_campaign::account_grant::{
        AccountGrantClaims, AccountRole, DisplayGrantClaims, mint, mint_display, mint_session_id,
    };
    use df_playground::path::{DISPLAY_HEADER, LINK_HEADER, SEAT_KEY_HEADER, TV_AUTH};
    use df_playground::seat::wire::{JoinRequest, JoinStatus, RoomReply, RoomState, hex_digits};
    use df_table::ports::Clock as _;
    use serde_json::Value;

    use super::call_router;
    use crate::guard::Audience;
    use crate::observe::{HostEventSink, WallClock};
    use crate::playground::PlaygroundFiles;
    use crate::state::{AppState, DISPLAY_TOKEN_COOKIE};

    const SECRET: &[u8] = b"session-isolation-test-secret-0123456789";

    fn test_host(refuse_bare_tv: bool) -> (tempfile::TempDir, Arc<AppState>, axum::Router) {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let fixtures = assets.join("fixtures");
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&fixtures).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(assets.join("index.html"), "<!doctype html><html>ok</html>").unwrap();
        std::fs::write(
            fixtures.join("painters_day.json"),
            r#"{
                "name": "Lobby",
                "description": "Test lobby fixture",
                "tv": {
                    "place": "",
                    "status": {"kind": "ok"},
                    "caption": null,
                    "backdrop": null,
                    "card": null,
                    "pills": {"logo": "inline"},
                    "party": [],
                    "seats": null,
                    "roleplay": {"title": null, "bubbles": [], "caption": null},
                    "elements": []
                },
                "phone": {
                    "hero": "The painter",
                    "goal": null,
                    "status": {"kind": "ok"},
                    "narration": [],
                    "suggested": [],
                    "groups": [],
                    "unavailable": [],
                    "note": null,
                    "image": null
                }
            }"#,
        )
        .unwrap();
        let files = PlaygroundFiles::new(assets, pkg);
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            HostEventSink::new(log, Arc::new(WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        state.set_public_origin("https://dungeonflux.com");
        state.set_account_secret(SECRET.to_vec());
        state.set_refuse_bare_tv(refuse_bare_tv);
        let router = crate::player::router(
            Arc::clone(&state),
            Audience::Players {
                addresses: Vec::new(),
                port: 63309,
            },
        );
        (dir, state, router)
    }

    async fn read_body(response: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[tokio::test]
    async fn bare_tv_and_bare_tv_frame_are_refused_in_multi_session_mode() {
        let (_dir, state, app) = test_host(true);

        let tv_req = Request::builder()
            .method(Method::GET)
            .uri("/tv")
            .header(header::HOST, "127.0.0.1:63309")
            .body(Body::empty())
            .unwrap();
        let tv_resp = call_router(app.clone(), tv_req).await;
        assert_eq!(tv_resp.status(), StatusCode::FORBIDDEN);
        let tv_body = read_body(tv_resp).await;
        assert!(tv_body.contains("/app/dashboard"), "{tv_body}");

        let frame_req = Request::builder()
            .method(Method::GET)
            .uri("/tv/frame")
            .header(header::HOST, "127.0.0.1:63309")
            .header(DISPLAY_HEADER, state.display_token())
            .body(Body::empty())
            .unwrap();
        let frame_resp = call_router(app, frame_req).await;
        assert_eq!(frame_resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn two_sessions_are_strictly_isolated_for_tv_frames_tokens_room_and_qr_links() {
        let (_dir, _state, app) = test_host(true);
        let now = WallClock.now_ms();
        let session_a = mint_session_id().unwrap();
        let session_b = mint_session_id().unwrap();

        let disp_a = mint_display(
            SECRET,
            &DisplayGrantClaims {
                session_id: session_a.clone(),
                host_account_id: None,
                host_account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();
        let disp_b = mint_display(
            SECRET,
            &DisplayGrantClaims {
                session_id: session_b.clone(),
                host_account_id: None,
                host_account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();

        let acct_a = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_alice".to_owned(),
                display_name: "Alice".to_owned(),
                role: AccountRole::Host,
                table_id: Some(session_a.clone()),
                account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();
        let acct_b = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_bob".to_owned(),
                display_name: "Bob".to_owned(),
                role: AccountRole::Host,
                table_id: Some(session_b.clone()),
                account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();

        // 1. Opening Session A's TV authorizes its display token, sets Path=/s/<session_a> cookie,
        //    and renders a lobby QR/join link for https://dungeonflux.com/s/<session_a>/play.
        let auth_a = Request::builder()
            .method(Method::POST)
            .uri(format!("/s/{session_a}{TV_AUTH}"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(DISPLAY_HEADER, &disp_a)
            .body(Body::from("{}"))
            .unwrap();
        let auth_a_resp = call_router(app.clone(), auth_a).await;
        assert_eq!(auth_a_resp.status(), StatusCode::OK);
        let cookie_header = auth_a_resp
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("Set-Cookie present");
        assert!(
            cookie_header.contains(&format!("{DISPLAY_TOKEN_COOKIE}={disp_a}")),
            "{cookie_header}"
        );
        assert!(
            cookie_header.contains(&format!("Path=/s/{session_a}")),
            "{cookie_header}"
        );

        let frame_a_req = Request::builder()
            .method(Method::GET)
            .uri(format!("/s/{session_a}/tv/frame"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(DISPLAY_HEADER, &disp_a)
            .body(Body::empty())
            .unwrap();
        let frame_a_resp = call_router(app.clone(), frame_a_req).await;
        assert_eq!(frame_a_resp.status(), StatusCode::OK);
        let frame_a_body = read_body(frame_a_resp).await;
        assert!(
            frame_a_body.contains(&format!("https://dungeonflux.com/s/{session_a}/play?code=")),
            "TV frame must carry session-scoped public join link: {frame_a_body}"
        );

        // 2. Session A's room is immediately open (gathering) and Alice joins seamlessly with her
        //    session-bound DFACCT1 token (no room code required).
        let room_a_req = Request::builder()
            .method(Method::GET)
            .uri(format!("/s/{session_a}/play/room"))
            .header(header::HOST, "127.0.0.1:63309")
            .body(Body::empty())
            .unwrap();
        let room_a_resp = call_router(app.clone(), room_a_req).await;
        assert_eq!(room_a_resp.status(), StatusCode::OK);
        let room_a_json: Value = serde_json::from_str(&read_body(room_a_resp).await).unwrap();
        let room_a: RoomReply = serde_json::from_value(room_a_json["value"].clone()).unwrap();
        assert_eq!(room_a.state, RoomState::Gathering);

        let alice_seat_key = hex_digits(&[0x11; 32]);
        let join_a_body = serde_json::to_string(&JoinRequest::Account {
            code: String::new(),
            token: Some(acct_a.clone()),
        })
        .unwrap();
        let join_a_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/s/{session_a}/play/join"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, &alice_seat_key)
            .header(LINK_HEADER, &acct_a)
            .body(Body::from(join_a_body))
            .unwrap();
        let join_a_resp = call_router(app.clone(), join_a_req).await;
        assert_eq!(join_a_resp.status(), StatusCode::OK);
        let join_a_json: Value = serde_json::from_str(&read_body(join_a_resp).await).unwrap();
        let join_a_status: JoinStatus =
            serde_json::from_value(join_a_json["value"].clone()).unwrap();
        assert!(matches!(join_a_status, JoinStatus::Seated { .. }));

        // 3. Open Session B via Bob's TV display token.
        let frame_b_req = Request::builder()
            .method(Method::GET)
            .uri(format!("/s/{session_b}/tv/frame"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(DISPLAY_HEADER, &disp_b)
            .body(Body::empty())
            .unwrap();
        let frame_b_resp = call_router(app.clone(), frame_b_req).await;
        assert_eq!(frame_b_resp.status(), StatusCode::OK);
        let frame_b_body = read_body(frame_b_resp).await;
        assert!(
            frame_b_body.contains(&format!("https://dungeonflux.com/s/{session_b}/play?code=")),
            "Session B TV frame must carry Session B's own join link: {frame_b_body}"
        );
        assert!(
            !frame_b_body.contains("Alice"),
            "Session B TV frame must never leak Session A players: {frame_b_body}"
        );

        // 4. Cross-session isolation checks:
        //    a) Session A's display token is refused on Session B's TV frame (403).
        let cross_disp = Request::builder()
            .method(Method::GET)
            .uri(format!("/s/{session_b}/tv/frame"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(DISPLAY_HEADER, &disp_a)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            call_router(app.clone(), cross_disp).await.status(),
            StatusCode::FORBIDDEN
        );

        //    b) Session A's DFACCT1 token is refused on Session B's join endpoint.
        let cross_join_body = serde_json::to_string(&JoinRequest::Account {
            code: String::new(),
            token: Some(acct_a.clone()),
        })
        .unwrap();
        let cross_join = Request::builder()
            .method(Method::POST)
            .uri(format!("/s/{session_b}/play/join"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, hex_digits(&[0x22; 32]))
            .header(LINK_HEADER, &acct_a)
            .body(Body::from(cross_join_body))
            .unwrap();
        let cross_join_resp = call_router(app.clone(), cross_join).await;
        assert_ne!(cross_join_resp.status(), StatusCode::OK);

        //    c) Session B's room roster does NOT contain Alice, while Session A's DOES.
        let room_b_req = Request::builder()
            .method(Method::GET)
            .uri(format!("/s/{session_b}/play/room"))
            .header(header::HOST, "127.0.0.1:63309")
            .body(Body::empty())
            .unwrap();
        let room_b_json: Value =
            serde_json::from_str(&read_body(call_router(app.clone(), room_b_req).await).await)
                .unwrap();
        let room_b: RoomReply = serde_json::from_value(room_b_json["value"].clone()).unwrap();
        assert_eq!(room_b.state, RoomState::Gathering);
        assert!(room_b.players.is_empty(), "Bob's room must not show Alice");

        //    d) Bob can join Session B cleanly with his own DFACCT1 token.
        let bob_seat_key = hex_digits(&[0x33; 32]);
        let join_b_body = serde_json::to_string(&JoinRequest::Account {
            code: String::new(),
            token: Some(acct_b.clone()),
        })
        .unwrap();
        let join_b_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/s/{session_b}/play/join"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, &bob_seat_key)
            .header(LINK_HEADER, HeaderValue::from_str(&acct_b).unwrap())
            .body(Body::from(join_b_body))
            .unwrap();
        let join_b_resp = call_router(app, join_b_req).await;
        assert_eq!(join_b_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn session_scoped_media_and_nested_path_routes_return_200_never_500() {
        use df_playground::path::MEDIA_LINKS_HEADER;

        let (dir, _state, app) = test_host(true);
        let assets = dir.path().join("assets");
        let media = assets.join("media");
        std::fs::create_dir_all(&media).unwrap();
        // Minimal valid 1x1 PNG header/bytes and stub MP3 bytes.
        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde,
        ];
        let mp3_bytes = b"\xff\xfb\x90\x00lobby-music-bytes";
        std::fs::write(media.join("tv-lobby-hall.png"), png_bytes).unwrap();
        std::fs::write(media.join("lobby-gathering-ef5979ae.mp3"), mp3_bytes).unwrap();
        let lobby_music_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/playground/lobby.music.json");
        std::fs::copy(&lobby_music_src, assets.join("lobby.music.json")).unwrap();

        let now = WallClock.now_ms();
        let session_id = mint_session_id().unwrap();
        let disp = mint_display(
            SECRET,
            &DisplayGrantClaims {
                session_id: session_id.clone(),
                host_account_id: None,
                host_account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();

        // Poll TV frame briefly until the lobby backdrop and lobby music cue are applied so
        // `x-df-media-links` carries signed links for both `tv-lobby-hall.png` and the lobby MP3.
        let mut links_map = std::collections::HashMap::<String, String>::new();
        for _ in 0..40 {
            let frame_req = Request::builder()
                .method(Method::GET)
                .uri(format!("/s/{session_id}/tv/frame"))
                .header(header::HOST, "127.0.0.1:63309")
                .header(DISPLAY_HEADER, &disp)
                .body(Body::empty())
                .unwrap();
            let frame_resp = call_router(app.clone(), frame_req).await;
            assert_eq!(frame_resp.status(), StatusCode::OK);
            if let Some(raw) = frame_resp
                .headers()
                .get(MEDIA_LINKS_HEADER)
                .and_then(|v| v.to_str().ok())
            {
                for pair in raw.split(';') {
                    if let Some((name, sig)) = pair.split_once('=') {
                        links_map.insert(name.to_owned(), sig.to_owned());
                    }
                }
            }
            if links_map.contains_key("tv-lobby-hall.png")
                && links_map.contains_key("lobby-gathering-ef5979ae.mp3")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        let png_sig = links_map
            .get("tv-lobby-hall.png")
            .expect("tv/frame must sign tv-lobby-hall.png");
        let mp3_sig = links_map
            .get("lobby-gathering-ef5979ae.mp3")
            .expect("lobby music must activate and sign lobby-gathering-ef5979ae.mp3");

        // Signed PNG media request under `/s/<sid>/playground/media/<name>?ml=<sig>` must return
        // 200 OK (never 500 from leaked outer Axum path params).
        let png_req = Request::builder()
            .method(Method::GET)
            .uri(format!(
                "/s/{session_id}/playground/media/tv-lobby-hall.png?ml={png_sig}"
            ))
            .header(header::HOST, "127.0.0.1:63309")
            .body(Body::empty())
            .unwrap();
        let png_resp = call_router(app.clone(), png_req).await;
        assert_eq!(png_resp.status(), StatusCode::OK);
        let got_png = axum::body::to_bytes(png_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(got_png.as_ref(), png_bytes);

        // Signed MP3 audio request under `/s/<sid>/playground/media/<name>?ml=<sig>` must return
        // 200 OK.
        let mp3_req = Request::builder()
            .method(Method::GET)
            .uri(format!(
                "/s/{session_id}/playground/media/lobby-gathering-ef5979ae.mp3?ml={mp3_sig}"
            ))
            .header(header::HOST, "127.0.0.1:63309")
            .body(Body::empty())
            .unwrap();
        let mp3_resp = call_router(app.clone(), mp3_req).await;
        assert_eq!(mp3_resp.status(), StatusCode::OK);
        let got_mp3 = axum::body::to_bytes(mp3_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(got_mp3.as_ref(), mp3_bytes);

        // Nested fixture route (`/s/<sid>/playground/fixtures/<name>`) also uses `Path<String>`
        // and must return 200 OK.
        let fixture_req = Request::builder()
            .method(Method::GET)
            .uri(format!(
                "/s/{session_id}/playground/fixtures/painters_day.json"
            ))
            .header(header::HOST, "127.0.0.1:63309")
            .body(Body::empty())
            .unwrap();
        let fixture_resp = call_router(app, fixture_req).await;
        assert_eq!(fixture_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn session_audit_lines_carry_short_session_tag_prefix() {
        let (_dir, base, _app) = test_host(false);
        let session_id = mint_session_id().unwrap();
        let players_dir = base
            .playground()
            .files()
            .assets()
            .join("sessions")
            .join(&session_id)
            .join(crate::seat::PLAYERS_DIRECTORY);
        let state = AppState::new_for_session(&base, session_id.clone(), players_dir);
        let short_id: String = session_id.chars().take(8).collect();
        state.set_session_tag(short_id.clone());

        base.record_line("SINGLE_TABLE_EVENT ok=true".to_owned());
        state.record_line("SCOPED_SESSION_EVENT ok=true".to_owned());

        let entries = base.log().after_sequence(0, 64);
        assert!(
            entries
                .iter()
                .any(|entry| entry.text == "SINGLE_TABLE_EVENT ok=true"),
            "single-table host must not prefix lines"
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.text
                    == format!("session={short_id} SCOPED_SESSION_EVENT ok=true")),
            "session state must prefix lines with session=<short_id>"
        );
    }

    #[tokio::test]
    async fn session_transcribe_accepts_audio_over_one_mib_without_413_and_defaults_seat_stt_on() {
        use df_playground::path::{PLAY_SEAT_TRANSCRIBE, SPEECH_CONTENT_TYPE};

        let (_dir, _base, app) = test_host(false);
        let now = WallClock.now_ms();
        let session_id = mint_session_id().unwrap();
        let acct = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct-stt-test".to_owned(),
                display_name: "VoiceTester".to_owned(),
                role: AccountRole::Host,
                table_id: Some(session_id.clone()),
                account_balance_micro_usd: Some(5_000_000),
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();

        let seat_key = hex_digits(&[0x55; 32]);
        let join_body = serde_json::to_string(&JoinRequest::Account {
            code: String::new(),
            token: Some(acct.clone()),
        })
        .unwrap();
        let join_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/s/{session_id}/play/join"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, &seat_key)
            .header(LINK_HEADER, HeaderValue::from_str(&acct).unwrap())
            .body(Body::from(join_body))
            .unwrap();
        let join_resp = call_router(app.clone(), join_req).await;
        assert_eq!(join_resp.status(), StatusCode::OK);

        // Send a 1.2 MiB PCM audio payload (> 1 MiB MAXIMUM_PLAYER_REQUEST_BYTES, <= 2 MB
        // MAXIMUM_ADMITTED_AUDIO_BYTES) through `/s/<sid>/play/seat/transcribe` and verify it is
        // routed to `seat_transcribe` rather than rejected with 413 Payload Too Large.
        let large_pcm = vec![0_u8; 1_200_000];
        let transcribe_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/s/{session_id}{PLAY_SEAT_TRANSCRIBE}"))
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, SPEECH_CONTENT_TYPE)
            .header(SEAT_KEY_HEADER, &seat_key)
            .body(Body::from(large_pcm))
            .unwrap();
        let transcribe_resp = call_router(app, transcribe_req).await;
        assert_ne!(
            transcribe_resp.status(),
            StatusCode::PAYLOAD_TOO_LARGE,
            "outer /s/<sid> router must allow up to 2 MB audio payloads for transcribe"
        );
    }

    #[tokio::test]
    async fn seating_defaults_per_seat_stt_on_only_when_host_stt_enabled() {
        use df_playground::controls::ControlsChange;

        let (_dir, base, _app) = test_host(false);
        let registry = super::SessionRegistry::new(
            Arc::clone(&base),
            Arc::new(crate::player::PlayerTraffic::default()),
            4,
        );
        let session_id = mint_session_id().unwrap();
        let session_state = registry.ensure_session(&session_id).await.unwrap();
        // Enable host STT on this session.
        session_state
            .playground()
            .change_all(vec![ControlsChange::Stt(true)], &[], 0, |_| {})
            .expect("enable stt");

        let router = crate::player::session_routes(
            Arc::clone(&session_state),
            Arc::new(crate::player::PlayerTraffic::default()),
        );
        let seat_key = hex_digits(&[0x66; 32]);
        let join_body = serde_json::to_string(&JoinRequest::Guest {
            name: "MicGuest".to_owned(),
            code: session_state.seats().room_code(),
        })
        .unwrap();
        let join_req = Request::builder()
            .method(Method::POST)
            .uri("/play/join")
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, &seat_key)
            .body(Body::from(join_body))
            .unwrap();
        let resp = call_router(router, join_req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(
            session_state.seats().talk().stt_on(1),
            "guest seated while host controls.stt_on is true must default per-seat STT ON"
        );

        // When host controls.stt_on is false (dev default), per-seat STT stays OFF.
        let session_off_id = mint_session_id().unwrap();
        let state_off = registry.ensure_session(&session_off_id).await.unwrap();
        state_off
            .playground()
            .change_all(vec![ControlsChange::Stt(false)], &[], 0, |_| {})
            .expect("disable stt");
        let router_off = crate::player::session_routes(
            Arc::clone(&state_off),
            Arc::new(crate::player::PlayerTraffic::default()),
        );
        let seat_key_off = hex_digits(&[0x67; 32]);
        let join_off_body = serde_json::to_string(&JoinRequest::Guest {
            name: "QuietGuest".to_owned(),
            code: state_off.seats().room_code(),
        })
        .unwrap();
        let join_off_req = Request::builder()
            .method(Method::POST)
            .uri("/play/join")
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, &seat_key_off)
            .body(Body::from(join_off_body))
            .unwrap();
        let resp_off = call_router(router_off, join_off_req).await;
        assert_eq!(resp_off.status(), StatusCode::OK);
        assert!(
            !state_off.seats().talk().stt_on(1),
            "guest seated while host controls.stt_on is false must keep per-seat STT OFF"
        );
    }

    #[tokio::test]
    async fn host_seat_and_live_state_restore_across_session_restart() {
        use crate::seat::live_state::{LiveSessionCheckpoint, PersistedHeardLine, save_checkpoint};
        use df_playground::seat::wire::{HeroesReply, SeatView, TableStage};

        let (dir, base_state, _app) = test_host(true);
        let media = dir.path().join("assets").join("media");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(media.join("scene-restart.png"), b"\x89PNG\r\n\x1a\nplate").unwrap();

        let now = WallClock.now_ms();
        let session_id = mint_session_id().unwrap();
        let alice_key = hex_digits(&[0x51; 32]);
        let alice_grant = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_alice".to_owned(),
                display_name: "Alice".to_owned(),
                role: AccountRole::Host,
                table_id: Some(session_id.clone()),
                account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();

        // First run: Alice joins as Host, creates & locks a hero, and a live checkpoint is saved.
        let registry_1 = super::SessionRegistry::new(
            Arc::clone(&base_state),
            Arc::new(crate::player::PlayerTraffic::default()),
            8,
        );
        let state_1 = registry_1.ensure_session(&session_id).await.unwrap();
        let router_1 = crate::player::session_routes(
            Arc::clone(&state_1),
            Arc::new(crate::player::PlayerTraffic::default()),
        );
        let join_body = serde_json::to_string(&JoinRequest::Account {
            code: String::new(),
            token: Some(alice_grant.clone()),
        })
        .unwrap();
        let join_req = Request::builder()
            .method(Method::POST)
            .uri("/play/join")
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, &alice_key)
            .header(LINK_HEADER, &alice_grant)
            .body(Body::from(join_body))
            .unwrap();
        assert_eq!(
            call_router(router_1, join_req).await.status(),
            StatusCode::OK
        );
        assert_eq!(state_1.seats().host_seat(), Some(1));

        {
            let mut open = state_1.seats().open().await.unwrap();
            let hero = open.books().add_hero(1, "Bram", "Dwarf", "Cleric").unwrap();
            open.books().lock_hero(hero.id, None, None).unwrap();
            open.books()
                .choose_hero(&crate::seat::key::KeyHash::of(&alice_key), hero.id)
                .unwrap();
            open.save(crate::seat::book::Book::Seats).await.unwrap();
            open.save(crate::seat::book::Book::Heroes).await.unwrap();
        }
        save_checkpoint(
            &state_1,
            &LiveSessionCheckpoint {
                in_play: true,
                adventure_title: "Lantern Crossroads".to_owned(),
                adventure_mode: "free_roam".to_owned(),
                current_location: "Market Square".to_owned(),
                turn_number: 2,
                turns_since_last_plate: 0,
                active_plate_media: Some("scene-restart.png".to_owned()),
                scene_npcs: Vec::new(),
                recent_rolls: Vec::new(),
                heard: vec![PersistedHeardLine {
                    speaker: None,
                    text: "Rain taps against the market awnings.".to_owned(),
                }],
                active_ask_prompt: Some("Where do you go next?".to_owned()),
                active_ask_note: None,
                active_cards: Vec::new(),
                world_atlas: None,
                witnessed_beats: Vec::new(),
                story_leads: Vec::new(),
                last_camera_shot: None,
                ..LiveSessionCheckpoint::default()
            },
        );
        drop(registry_1);

        // Simulated restart: brand-new SessionRegistry over the same storage directory.
        let registry_2 = super::SessionRegistry::new(
            Arc::clone(&base_state),
            Arc::new(crate::player::PlayerTraffic::default()),
            8,
        );
        let state_2 = registry_2.ensure_session(&session_id).await.unwrap();
        assert_eq!(
            state_2.seats().host_seat(),
            Some(1),
            "persisted host_seat must be restored immediately on session boot"
        );
        assert!(
            !crate::seat::lobby::gathering(&state_2).await,
            "live checkpoint must restore session directly into active play"
        );

        let router_2 = crate::player::session_routes(
            Arc::clone(&state_2),
            Arc::new(crate::player::PlayerTraffic::default()),
        );
        let view_req = Request::builder()
            .method(Method::GET)
            .uri("/play/seat/view")
            .header(header::HOST, "127.0.0.1:63309")
            .header(SEAT_KEY_HEADER, &alice_key)
            .body(Body::empty())
            .unwrap();
        let view_resp = call_router(router_2, view_req).await;
        assert_eq!(view_resp.status(), StatusCode::OK);
        let view_json: Value = serde_json::from_str(&read_body(view_resp).await).unwrap();
        let view: SeatView = serde_json::from_value(view_json["value"].clone()).unwrap();
        assert!(view.is_host);
        assert_eq!(view.stage, TableStage::Playing);
        assert_eq!(
            view.ask.as_ref().map(|a| a.prompt.as_str()),
            Some("Where do you go next?")
        );
        assert_eq!(
            view.story
                .as_ref()
                .and_then(|s| s.lines.first())
                .map(|line| line.text.as_str()),
            Some("Rain taps against the market awnings.")
        );

        // Cross-session saved heroes: Alice joins a brand-new Session B and sees Bram right away!
        let session_b = mint_session_id().unwrap();
        let alice_grant_b = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_alice".to_owned(),
                display_name: "Alice".to_owned(),
                role: AccountRole::Host,
                table_id: Some(session_b.clone()),
                account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();
        let state_b = registry_2.ensure_session(&session_b).await.unwrap();
        let router_b = crate::player::session_routes(
            Arc::clone(&state_b),
            Arc::new(crate::player::PlayerTraffic::default()),
        );
        let alice_key_b = hex_digits(&[0x52; 32]);
        let join_b_body = serde_json::to_string(&JoinRequest::Account {
            code: String::new(),
            token: Some(alice_grant_b.clone()),
        })
        .unwrap();
        let join_b_req = Request::builder()
            .method(Method::POST)
            .uri("/play/join")
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(SEAT_KEY_HEADER, &alice_key_b)
            .header(LINK_HEADER, &alice_grant_b)
            .body(Body::from(join_b_body))
            .unwrap();
        assert_eq!(
            call_router(router_b.clone(), join_b_req).await.status(),
            StatusCode::OK
        );

        let heroes_req = Request::builder()
            .method(Method::GET)
            .uri("/play/heroes")
            .header(header::HOST, "127.0.0.1:63309")
            .header(SEAT_KEY_HEADER, &alice_key_b)
            .body(Body::empty())
            .unwrap();
        let heroes_resp = call_router(router_b, heroes_req).await;
        assert_eq!(heroes_resp.status(), StatusCode::OK);
        let heroes_json: Value = serde_json::from_str(&read_body(heroes_resp).await).unwrap();
        let heroes: HeroesReply = serde_json::from_value(heroes_json["value"].clone()).unwrap();
        assert!(
            heroes.heroes.iter().any(|hero| hero.name == "Bram"),
            "saved account hero from Session A must appear in Session B: {:?}",
            heroes.heroes
        );
    }

    #[tokio::test]
    async fn tv_auth_seeds_host_pool_once_and_never_double_charges_on_reload() {
        let (_dir, base_state, _app) = test_host(true);
        let registry = super::SessionRegistry::new(
            Arc::clone(&base_state),
            Arc::new(crate::player::PlayerTraffic::default()),
            8,
        );
        let now = WallClock.now_ms();

        // 1. Funded host opens TV (`POST /tv/auth` with `DFDISP1:` carrying host funding).
        let session_id = mint_session_id().unwrap();
        let state = registry.ensure_session(&session_id).await.unwrap();
        state.spend().set_enforced(true);
        assert_eq!(state.spend().pool_balance_micro_usd(), 0);

        let funded_disp = mint_display(
            SECRET,
            &DisplayGrantClaims {
                session_id: session_id.clone(),
                host_account_id: Some("acct_host_funded".to_owned()),
                host_account_balance_micro_usd: Some(10_000_000),
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();
        let router = crate::player::session_routes(
            Arc::clone(&state),
            Arc::new(crate::player::PlayerTraffic::default()),
        );

        let auth_req = || {
            Request::builder()
                .method(Method::POST)
                .uri(TV_AUTH)
                .header(header::HOST, "127.0.0.1:63309")
                .header(header::CONTENT_TYPE, "application/json")
                .header(DISPLAY_HEADER, &funded_disp)
                .body(Body::from("{}"))
                .unwrap()
        };

        let resp_1 = call_router(router.clone(), auth_req()).await;
        assert_eq!(resp_1.status(), StatusCode::OK);
        let summary_1 = state.spend().summary();
        assert_eq!(
            summary_1.pool_balance_micro_usd, 5_000_000,
            "TV auth must auto-authorize initial $5.00 Shared Session Compute Authorization"
        );
        assert_eq!(summary_1.total_contributed_micro_usd, 5_000_000);
        assert_eq!(
            state.spend().account_balance("acct_host_funded"),
            Some(5_000_000),
            "remaining host account balance must reflect $5.00 deduction"
        );

        // 2. Refreshing the TV must be strictly idempotent (never double-charges).
        let resp_2 = call_router(router.clone(), auth_req()).await;
        assert_eq!(resp_2.status(), StatusCode::OK);
        let summary_2 = state.spend().summary();
        assert_eq!(summary_2.pool_balance_micro_usd, 5_000_000);
        assert_eq!(summary_2.total_contributed_micro_usd, 5_000_000);
        assert_eq!(
            state.spend().account_balance("acct_host_funded"),
            Some(5_000_000)
        );

        // 3. Even after the initial $5.00 pool is completely drained to $0, refreshing the TV
        //    must NOT auto-charge again (`total_contributed_micro_usd > 0` + idempotency op key).
        let _ = state.spend().record_call(crate::spend::SpendCharge {
            kind: df_commerce::margin::ModelKind::Text,
            provider: "test".to_owned(),
            model: "test-model".to_owned(),
            supplier_micro_usd: 5_000_000,
            seat: Some("1".to_owned()),
        });
        assert_eq!(state.spend().pool_balance_micro_usd(), 0);
        let resp_3 = call_router(router, auth_req()).await;
        assert_eq!(resp_3.status(), StatusCode::OK);
        let summary_3 = state.spend().summary();
        assert_eq!(summary_3.pool_balance_micro_usd, 0);
        assert_eq!(summary_3.total_contributed_micro_usd, 5_000_000);
        assert_eq!(
            state.spend().account_balance("acct_host_funded"),
            Some(5_000_000)
        );

        // 4. Legacy DFDISP1 token without host funding succeeds and leaves pool at $0.
        let legacy_sid = mint_session_id().unwrap();
        let legacy_state = registry.ensure_session(&legacy_sid).await.unwrap();
        let legacy_disp = mint_display(
            SECRET,
            &DisplayGrantClaims {
                session_id: legacy_sid,
                host_account_id: None,
                host_account_balance_micro_usd: None,
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();
        let legacy_router = crate::player::session_routes(
            Arc::clone(&legacy_state),
            Arc::new(crate::player::PlayerTraffic::default()),
        );
        let legacy_req = Request::builder()
            .method(Method::POST)
            .uri(TV_AUTH)
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(DISPLAY_HEADER, &legacy_disp)
            .body(Body::from("{}"))
            .unwrap();
        assert_eq!(
            call_router(legacy_router, legacy_req).await.status(),
            StatusCode::OK
        );
        assert_eq!(legacy_state.spend().pool_balance_micro_usd(), 0);

        // 5. Over-cap balance in DFDISP1 is clamped strictly to MAX_SESSION_POOL_MICRO_USD.
        let capped_sid = mint_session_id().unwrap();
        let capped_state = registry.ensure_session(&capped_sid).await.unwrap();
        let capped_disp = mint_display(
            SECRET,
            &DisplayGrantClaims {
                session_id: capped_sid,
                host_account_id: Some("acct_host_capped".to_owned()),
                host_account_balance_micro_usd: Some(u64::MAX),
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();
        let capped_router = crate::player::session_routes(
            Arc::clone(&capped_state),
            Arc::new(crate::player::PlayerTraffic::default()),
        );
        let capped_req = Request::builder()
            .method(Method::POST)
            .uri(TV_AUTH)
            .header(header::HOST, "127.0.0.1:63309")
            .header(header::CONTENT_TYPE, "application/json")
            .header(DISPLAY_HEADER, &capped_disp)
            .body(Body::from("{}"))
            .unwrap();
        assert_eq!(
            call_router(capped_router, capped_req).await.status(),
            StatusCode::OK
        );
        assert_eq!(capped_state.spend().pool_balance_micro_usd(), 5_000_000);
        assert_eq!(
            capped_state.spend().account_balance("acct_host_capped"),
            Some(crate::spend::MAX_SESSION_POOL_MICRO_USD - 5_000_000)
        );
    }
}
