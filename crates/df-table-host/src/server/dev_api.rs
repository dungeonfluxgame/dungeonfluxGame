//! The developer API's routes, the viewer and the loopback listener (`dev-surfaces`).
//!
//! Everything here is mounted only on the loopback listener and has no password; the production
//! host is built without this module. `server` keeps what the player listener shares.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, MatchedPath, Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

use df_table::canvas::{Canvas, CanvasEffect};
use df_table::element::{Degrees, ElementId};
use df_table::event::{EffectKind, RejectionCause, TableEvent};
use df_table::ports::EventSink;
use df_types::saturating_millis;

use super::request::{EventsQuery, HostError, QueriedRoute, RequestMethod};
use super::{
    FrameQuery, ListenerGuard, announce_changes, frame_route, guard_requests, path, refuse_query,
    view_failed,
};
use crate::kind_files::load_kind_files_async;
use crate::limits::{MAXIMUM_EVENTS_PER_ANSWER, MAXIMUM_REQUEST_BYTES};
use crate::request::RequestError;
use crate::state::{AppState, FrameAudience};
use crate::view::{CanvasView, ViewError};
use crate::wire::{Changed, EffectRequest, EventsReply, capped, route};
use crate::{dev_http, guard, media_library, playground, render};

/// Whether an answer of `route` gets an `HTTP served` line: a `/dev/` route (except a page's
/// report) or `/mcp`, unless it is a read that succeeded.
fn logs_served(route: &str, method: RequestMethod, status: StatusCode) -> bool {
    let quiet_read = method.reads() && !status.is_client_error() && !status.is_server_error();
    let tracked = (route.starts_with("/dev/") && route != route::DEV_CLIENT_REPORT)
        || route == crate::mcp::MCP_PATH;
    tracked && !quiet_read
}

/// Records `HTTP served method= route= status= duration_ms=` for a `/dev/` or `/mcp` route's
/// answer, including the 400 and 413 answers of the body and query readers. It runs as a route
/// layer, so the route is the matched template, never the raw path.
async fn record_served(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let method = RequestMethod::of(request.method());
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned());
    let started = tokio::time::Instant::now();
    let response = next.run(request).await;
    let status = response.status();
    if let Some(route) = route.filter(|route| logs_served(route, method, status)) {
        let duration_ms = saturating_millis(started.elapsed());
        if route == crate::mcp::MCP_PATH {
            let level = if status.is_server_error() {
                "error"
            } else if status.is_client_error() {
                "warn"
            } else {
                "info"
            };
            state.emit_structured_log(
                level,
                "HTTP",
                "mcp_served",
                std::collections::BTreeMap::from([
                    ("method".to_owned(), method.key().to_owned()),
                    ("route".to_owned(), route),
                    ("status".to_owned(), status.as_u16().to_string()),
                    ("duration_ms".to_owned(), duration_ms.to_string()),
                ]),
            );
        } else {
            state.record_line(format!(
                "HTTP served method={} route={route} status={} duration_ms={duration_ms}",
                method.key(),
                status.as_u16(),
            ));
        }
    }
    response
}

/// A copy of the canvas for the viewer or `canvas.json`, or a 500 that says why and is logged: a
/// value that cannot be written must not become a quiet `null`.
fn canvas_view(state: &AppState) -> Result<CanvasView, ViewError> {
    CanvasView::from_canvas(&state.canvas())
}

async fn index(State(state): State<Arc<AppState>>) -> Response {
    match canvas_view(&state) {
        Ok(view) => Html(render::page(
            &view,
            &state.log().newest(MAXIMUM_EVENTS_PER_ANSWER),
        ))
        .into_response(),
        Err(error) => view_failed(&state, &error),
    }
}

async fn canvas_json(State(state): State<Arc<AppState>>) -> Response {
    match canvas_view(&state) {
        Ok(view) => Json(view).into_response(),
        Err(error) => view_failed(&state, &error),
    }
}

/// The current frame. With `after=N`, a request made while the host is still at frame N is held
/// until the next change (or `FRAME_WAIT`), so a page learns of a change as it happens instead of
/// by asking again and again. A different count, or a `boot` that names another run of the host
/// (after a restart), answers at once.
/// The frame is built once for each change count and every page is sent the same bytes.
pub(crate) async fn frame_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    query: Result<Query<FrameQuery>, QueryRejection>,
) -> Response {
    frame_route(&state, &headers, query, FrameAudience::Shared).await
}

/// Events newer than `after`, or the newest page when `after` is absent or beyond the newest
/// sequence (which means the host restarted since the reader last looked); only the lines of
/// `area` when it is given, and at most `limit` (never more than `MAXIMUM_EVENTS_PER_ANSWER`). A
/// query that does not read is refused and recorded.
async fn events_json(
    State(state): State<Arc<AppState>>,
    query: Result<Query<EventsQuery>, QueryRejection>,
) -> Response {
    let query = match query {
        Ok(Query(query)) => query,
        Err(rejection) => return refuse_query(&state, QueriedRoute::Events, &rejection),
    };
    let log = state.log();
    let latest = log.latest_sequence();
    let limit = query.limit.map_or(MAXIMUM_EVENTS_PER_ANSWER, |limit| {
        limit.min(MAXIMUM_EVENTS_PER_ANSWER)
    });
    let after = query.after.filter(|after| *after <= latest);
    let events = match (after, &query.area) {
        (Some(after), None) => log.after_sequence(after, limit),
        (Some(after), Some(area)) => log.after_sequence_in(after, limit, area.as_str()),
        (None, None) => log.newest(limit),
        (None, Some(area)) => log.newest_in(limit, area.as_str()),
    };
    Json(EventsReply {
        events,
        latest,
        forgotten: log.forgotten(),
    })
    .into_response()
}

/// What the host's log, event sink and clock are doing.
async fn host_status(State(state): State<Arc<AppState>>) -> Response {
    dev_http::reply::<_, HostError>(Ok(state.host_status()))
}

const ROLEPLAY_LUA_STATUS_PATH: &str = "/dev/roleplay/lua/status";
const ROLEPLAY_LUA_RELOAD_PATH: &str = "/dev/roleplay/lua/reload";
const ROLEPLAY_LUA_UI_PATH: &str = "/dev/roleplay/lua/ui";
const ROLEPLAY_LUA_UI_CRUD_PATH: &str = "/dev/roleplay/lua/ui/crud";
const ROLEPLAY_LUA_SCRIPTS_PATH: &str = "/dev/roleplay/lua/scripts";
const ROLEPLAY_LUA_SCRIPT_ITEM_PATH: &str = "/dev/roleplay/lua/scripts/{name}";
const ROLEPLAY_LUA_BATTLE_VIEW_PATH: &str = "/dev/roleplay/lua/battle-view";
const NARRATIVE_TOWN_PATH: &str = "/dev/narrative/town";
const NARRATIVE_TOWN_GENERATE_PATH: &str = "/dev/narrative/town/generate";
const PLAYGROUND_TOGGLES_PATH: &str = "/dev/playground/toggles";
const PLAYGROUND_TOGGLES_SET_PATH: &str = "/dev/playground/toggles/set";

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaygroundToggleSetBody {
    key: String,
    enabled: bool,
}

#[derive(Debug, serde::Deserialize)]
struct RoleplayLuaBattleViewBody {
    action: String,
    #[serde(default)]
    to: Option<String>,
    #[serde(flatten)]
    input: df_roleplay_script::BattleViewInput,
}

/// Spawns, transitions, configures, closes, or resolves the 3D battle scene view via the
/// hot-reloadable `assets/roleplay/scripts/battle_view.lua` policy.
async fn roleplay_lua_battle_view(
    State(state): State<Arc<AppState>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let payload: RoleplayLuaBattleViewBody = match dev_http::read_body(body) {
        Ok(payload) => payload,
        Err(error) => {
            return (
                error.status(),
                Json(serde_json::json!({
                    "error": "invalid_body",
                    "message": error.to_string(),
                })),
            )
                .into_response();
        }
    };
    match crate::battle_session::view_control::apply_battle_view_action(
        &state,
        &payload.action,
        payload.to.as_deref(),
        payload.input,
    )
    .await
    {
        Ok(result) => Json(result).into_response(),
        Err(message) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "battle_view_failed",
                "message": message,
            })),
        )
            .into_response(),
    }
}

/// Lists all built-in and custom toggles synced with current live controls and event level.
async fn playground_toggles_list(State(state): State<Arc<AppState>>) -> Response {
    crate::mcp::sync_registry_from_state(state.as_ref());
    let toggles = state.toggles().list(None);
    Json(serde_json::json!({ "toggles": toggles })).into_response()
}

/// Updates one toggle by `key`, syncs it to live runtime subsystems via the shared MCP wiring
/// path, and emits a uniform `TOGGLE set` structured audit line.
async fn playground_toggles_set(
    State(state): State<Arc<AppState>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let payload: PlaygroundToggleSetBody = match dev_http::read_body(body) {
        Ok(payload) => payload,
        Err(error) => {
            return (
                error.status(),
                Json(serde_json::json!({
                    "error": "invalid_body",
                    "message": error.to_string(),
                })),
            )
                .into_response();
        }
    };
    let key = payload.key.trim();
    if key.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_toggle_key",
                "message": "toggle key must not be empty",
            })),
        )
            .into_response();
    }
    match state.toggles().update(key, Some(payload.enabled), None) {
        Ok(record) => {
            crate::mcp::sync_toggle_to_live_state(state.as_ref(), &record.key, payload.enabled);
            state.record_line(format!(
                "TOGGLE set key={} enabled={} source=playground",
                record.key, payload.enabled
            ));
            Json(serde_json::json!({ "toggle": record })).into_response()
        }
        Err(crate::mcp::ToggleError::NotFound { key: missing }) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "toggle_not_found",
                "message": format!("toggle '{missing}' was not found"),
            })),
        )
            .into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": error.code(),
                "message": error.to_string(),
            })),
        )
            .into_response(),
    }
}

/// Returns the live DM-only town roster (locations, NPCs, activities, stay windows, and ticking
/// 1h-per-10m world clock). The clock only ticks when `world_clock_phase == "running"`.
async fn narrative_town_roster(State(state): State<Arc<AppState>>) -> Response {
    let _ = state.narrative().tick_world_clock_realtime();
    let phase = state.narrative().world_clock_phase().key();
    let mut roster = state
        .narrative()
        .spine_snapshot()
        .build_town_roster_dm_only_json();
    if let Some(obj) = roster.as_object_mut() {
        obj.insert(
            "world_clock_phase".to_owned(),
            serde_json::Value::String(phase.to_owned()),
        );
    }
    Json(roster).into_response()
}

/// Generates (or refreshes) the living town dossier (sub-locations + temporal NPC schedules with
/// activities and dwell durations) for the active location — strictly gated to active roleplay
/// (`world_clock_phase == Running`), never on the Start screen or Session Lobby.
async fn narrative_town_generate(State(state): State<Arc<AppState>>) -> Response {
    if !state.narrative().world_clock_phase().is_running() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "adventure_not_started",
                "world_clock_phase": state.narrative().world_clock_phase().key(),
            })),
        )
            .into_response();
    }
    let _ = state.narrative().tick_world_clock_realtime();
    let (place_id, place_name) = state
        .narrative()
        .atlas_snapshot()
        .and_then(|atlas| {
            atlas
                .current_node()
                .map(|node| (node.id.clone(), node.name.clone()))
        })
        .unwrap_or_else(|| {
            let spine = state.narrative().spine_snapshot();
            let fallback_name = spine
                .action_chronicle
                .last()
                .map(|a| a.place_name.clone())
                .filter(|n| !n.trim().is_empty())
                .or_else(|| {
                    spine
                        .characters
                        .npcs
                        .first()
                        .map(|n| n.last_seen_place_name.clone())
                        .filter(|n| !n.trim().is_empty())
                })
                .unwrap_or_else(|| "Current Town".to_owned());
            let fallback_id = fallback_name
                .to_ascii_lowercase()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "_");
            (fallback_id, fallback_name)
        });
    match crate::narrative::generate_location_town_dossier(&state, &place_id, &place_name).await {
        Ok(roster) => Json(roster).into_response(),
        Err(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": error })),
        )
            .into_response(),
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleplayLuaScriptWriteBody {
    content: String,
}

fn roleplay_lua_error_response(error: &df_roleplay_script::RoleplayLuaError) -> Response {
    use df_roleplay_script::RoleplayLuaError;

    match error {
        RoleplayLuaError::InvalidScript(_) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid_script",
                "message": error.to_string(),
            })),
        )
            .into_response(),
        RoleplayLuaError::PathEscape(_) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "path_escape",
                "message": error.to_string(),
            })),
        )
            .into_response(),
        RoleplayLuaError::ScriptNotFound(_) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "script_not_found",
                "message": error.to_string(),
            })),
        )
            .into_response(),
        RoleplayLuaError::ScriptReloadRejected {
            name,
            error: lua_error,
            rolled_back,
        } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({
                "error": "script_reload_rejected",
                "name": name,
                "rolled_back": rolled_back,
                "lua_error": lua_error,
                "message": error.to_string(),
            })),
        )
            .into_response(),
        RoleplayLuaError::Lua(_)
        | RoleplayLuaError::InvalidOutput(_)
        | RoleplayLuaError::MissingEntrypoint(_) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({
                "error": "lua_error",
                "message": error.to_string(),
            })),
        )
            .into_response(),
        RoleplayLuaError::Io(_) | RoleplayLuaError::Sandbox(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "error": "runtime_unavailable",
                "message": error.to_string(),
            })),
        )
            .into_response(),
    }
}

/// Live health and hot-reload status of the server-side roleplay Lua director runtime.
async fn roleplay_lua_status(State(state): State<Arc<AppState>>) -> Response {
    let status = state.narrative().lua_runtime().status();
    state.record_line(format!(
        "ROLEPLAY_LUA route_status enabled={} reload_count={}",
        status.enabled, status.reload_count
    ));
    Json(status).into_response()
}

/// Forces an immediate hot-reload of the roleplay Lua director scripts and returns its status.
async fn roleplay_lua_reload(State(state): State<Arc<AppState>>) -> Response {
    let status = state
        .narrative()
        .lua_runtime()
        .force_reload(Some(state.as_ref()));
    Json(status).into_response()
}

/// Lists all top-level `.lua` scripts in the root-jailed roleplay scripts directory.
async fn roleplay_lua_scripts_list(State(state): State<Arc<AppState>>) -> Response {
    match state.narrative().lua_runtime().list_scripts() {
        Ok(scripts) => {
            state.record_line(format!(
                "ROLEPLAY_LUA route_script_list ok=true count={}",
                scripts.len()
            ));
            Json(serde_json::json!({
                "count": scripts.len(),
                "scripts": scripts,
            }))
            .into_response()
        }
        Err(error) => {
            state.record_line(format!(
                "ROLEPLAY_LUA route_script_list ok=false error={error}"
            ));
            roleplay_lua_error_response(&error)
        }
    }
}

/// Reads one validated top-level `.lua` script from the roleplay scripts directory.
async fn roleplay_lua_script_read(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
) -> Response {
    match state.narrative().lua_runtime().read_script(&name) {
        Ok(doc) => {
            state.record_line(format!(
                "ROLEPLAY_LUA route_script_read name={} ok=true bytes={}",
                doc.name, doc.bytes
            ));
            Json(doc).into_response()
        }
        Err(error) => {
            state.record_line(format!(
                "ROLEPLAY_LUA route_script_read name={name} ok=false error={error}"
            ));
            roleplay_lua_error_response(&error)
        }
    }
}

/// Atomically writes and hot-reloads one `.lua` script, rolling back on any syntax or load error.
async fn roleplay_lua_script_write(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let payload: RoleplayLuaScriptWriteBody = match dev_http::read_body(body) {
        Ok(payload) => payload,
        Err(error) => {
            state.record_line(format!(
                "ROLEPLAY_LUA route_script_write name={name} ok=false error=invalid_body"
            ));
            return (
                error.status(),
                Json(serde_json::json!({
                    "error": "invalid_body",
                    "message": error.to_string(),
                })),
            )
                .into_response();
        }
    };
    match state.narrative().lua_runtime().write_script_and_reload(
        &name,
        &payload.content,
        Some(state.as_ref()),
    ) {
        Ok(result) => Json(result).into_response(),
        Err(error) => roleplay_lua_error_response(&error),
    }
}

/// Deletes one non-core `.lua` script and hot-reloads, rolling back if reload fails.
async fn roleplay_lua_script_delete(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
) -> Response {
    match state
        .narrative()
        .lua_runtime()
        .delete_script_and_reload(&name, Some(state.as_ref()))
    {
        Ok(result) => Json(result).into_response(),
        Err(error) => roleplay_lua_error_response(&error),
    }
}

/// Applies a live runtime UI CRUD mutation on top of the Lua UI layer and returns the updated
/// [`df_roleplay_script::UiPatchDocument`].
async fn roleplay_lua_ui_crud(
    State(state): State<Arc<AppState>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let op: crate::narrative::lua_runtime::UiCrudRequest = match dev_http::read_body(body) {
        Ok(op) => op,
        Err(error) => {
            state.record_line("ROLEPLAY_LUA route_ui_crud ok=false error=invalid_body".to_owned());
            return dev_http::reply::<(), HostError>(Err(HostError::InvalidBody(error)));
        }
    };
    let doc = state.narrative().lua_runtime().apply_ui_crud(op);
    state.record_line(format!(
        "ROLEPLAY_LUA route_ui_crud ok=true revision={}",
        doc.revision
    ));
    Json(doc).into_response()
}

async fn apply_effect(
    State(state): State<Arc<AppState>>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    dev_http::reply(apply_effect_body(state.as_ref(), body))
}

/// Reads an effect and applies it to the canvas: the revision after it, or why it was refused
/// (recorded as a rejection event).
fn apply_effect_body(
    state: &AppState,
    body: Result<Bytes, BytesRejection>,
) -> Result<Changed, HostError> {
    let request: EffectRequest = dev_http::read_body(body).map_err(|error| {
        state.record_rejection(None, None, RejectionCause::MalformedRequest);
        HostError::InvalidBody(error)
    })?;
    let effect_kind = request.effect_kind();
    let element = request.element();
    let mut canvas = state.canvas();
    let effect = match request.into_effect(&canvas) {
        Ok(effect) => effect,
        Err(error) => return Err(reject_conversion(state, effect_kind, element, &error)),
    };
    if let Err(error) = pivot_has_settled(state, &canvas, &effect) {
        return Err(reject_conversion(state, effect_kind, element, &error));
    }
    let follow = Follow::of(&canvas, &effect);
    let applied = canvas.apply(effect, state.sink());
    if canvas.is_moving() {
        state.wake_clock();
    }
    let revision = canvas.revision();
    drop(canvas);
    applied.map_err(|error| HostError::InvalidEffect {
        cause: error.cause(),
        detail: error.to_string(),
    })?;
    follow.apply(state);
    Ok(Changed {
        revision,
        notices: Vec::new(),
    })
}

/// Refuses a new pivot for an element whose turn the page is still gliding. The canvas judges the
/// stored rotation, which is 0 the moment `rotate ID 0` is applied, but `transform-origin` does
/// not glide, so a pivot that changes during the glide makes the figure jump.
fn pivot_has_settled(
    state: &AppState,
    canvas: &Canvas,
    effect: &CanvasEffect,
) -> Result<(), RequestError> {
    let CanvasEffect::Transform {
        id,
        pivot: Some(new_pivot),
        ..
    } = effect
    else {
        return Ok(());
    };
    // While the element is still turned the canvas refuses a new pivot itself, with its own
    // message; this is about the turn that has just ended.
    let changes_it = canvas.element(id).is_some_and(|element| {
        element.appearance.pivot != *new_pivot && element.appearance.rotation == Degrees::default()
    });
    match state.turn_settling(id) {
        Some(remaining) if changes_it => Err(RequestError::PivotDuringTurn {
            element: id.to_string(),
            wait_ms: saturating_millis(remaining).saturating_add(1),
        }),
        _ => Ok(()),
    }
}

/// What the playground must follow once an effect has been applied.
enum Follow {
    Nothing,
    /// The element's rotation changed, so the page glides it.
    Turned(ElementId),
    /// These elements are gone (despawned or cleared): a camera on one goes back to the stage.
    Gone(Vec<String>),
}

impl Follow {
    /// Reads what `effect` is about to change, before it is applied.
    fn of(canvas: &Canvas, effect: &CanvasEffect) -> Self {
        match effect {
            CanvasEffect::Transform { id, rotation, .. } => canvas
                .element(id)
                .filter(|element| element.appearance.rotation != *rotation)
                .map_or(Self::Nothing, |_| Self::Turned(id.clone())),
            CanvasEffect::Despawn { id } => Self::Gone(vec![id.to_string()]),
            CanvasEffect::Clear => Self::Gone(
                canvas
                    .elements()
                    .map(|element| element.id.to_string())
                    .collect(),
            ),
            _ => Self::Nothing,
        }
    }

    /// Acts on it after the canvas lock is released.
    fn apply(self, state: &AppState) {
        match self {
            Self::Nothing => {}
            Self::Turned(id) => state.note_turn(id),
            Self::Gone(ids) => {
                state.forget_turns(&ids);
                playground::release_camera_from(state, &ids);
            }
        }
    }
}

/// Records a request that did not become an effect and gives its refusal.
fn reject_conversion(
    state: &AppState,
    effect: EffectKind,
    element: Option<ElementId>,
    error: &RequestError,
) -> HostError {
    state.record_rejection(Some(effect), element, error.cause());
    HostError::InvalidEffect {
        cause: error.cause(),
        detail: error.to_string(),
    }
}

async fn reload(State(state): State<Arc<AppState>>) -> Response {
    let loaded = load_kind_files_async(state.kind_directory().to_path_buf()).await;
    let result = match loaded {
        Ok(registry) => {
            let mut canvas = state.canvas();
            let report = canvas.replace_registry(registry, state.sink());
            let notices = report
                .problems
                .iter()
                .map(|problem| format!("element '{}': {}", problem.element, problem.problem))
                .collect();
            Ok(Changed {
                revision: canvas.revision(),
                notices: capped(notices),
            })
        }
        Err(problems) => {
            state.sink().record(&TableEvent::KindsRejected {
                errors: problems.len(),
            });
            Err(HostError::InvalidKinds {
                problems: capped(problems.messages()),
            })
        }
    };
    dev_http::reply(result)
}

/// The routes of the developer API, the viewer and the playground.
pub fn router(state: Arc<AppState>) -> Router {
    router_with_playground(state, true)
}

/// Like [`router`], with the `/playground` dev studio page toggled by `dev_playground`.
pub fn router_with_playground(state: Arc<AppState>, dev_playground: bool) -> Router {
    let api = Router::new()
        .route("/", get(index))
        .route(route::CANVAS, get(canvas_json))
        .route(route::EVENTS, get(events_json))
        .route(route::PLAYGROUND_FRAME, get(frame_json))
        .route(
            df_playground::path::DISPLAY_FRAME,
            get(super::display_frame_json),
        )
        .route(crate::grpc::GRPC_PATH, get(crate::grpc::dev_ws_upgrade))
        .route(route::EFFECT, post(apply_effect))
        .route(route::RELOAD, post(reload))
        .route(path::HOST_STATUS, get(host_status))
        .route(ROLEPLAY_LUA_STATUS_PATH, get(roleplay_lua_status))
        .route(ROLEPLAY_LUA_RELOAD_PATH, post(roleplay_lua_reload))
        .route(ROLEPLAY_LUA_SCRIPTS_PATH, get(roleplay_lua_scripts_list))
        .route(
            ROLEPLAY_LUA_SCRIPT_ITEM_PATH,
            get(roleplay_lua_script_read)
                .put(roleplay_lua_script_write)
                .delete(roleplay_lua_script_delete),
        )
        .route(ROLEPLAY_LUA_UI_PATH, get(crate::player::play_ui_lua))
        .route(ROLEPLAY_LUA_UI_CRUD_PATH, post(roleplay_lua_ui_crud))
        .route(
            ROLEPLAY_LUA_BATTLE_VIEW_PATH,
            post(roleplay_lua_battle_view),
        )
        .route(NARRATIVE_TOWN_PATH, get(narrative_town_roster))
        .route(NARRATIVE_TOWN_GENERATE_PATH, post(narrative_town_generate))
        .route(PLAYGROUND_TOGGLES_PATH, get(playground_toggles_list))
        .route(PLAYGROUND_TOGGLES_SET_PATH, post(playground_toggles_set))
        .route(
            crate::player::PLAY_UI_LUA_PATH,
            get(crate::player::play_ui_lua),
        )
        .with_state(state.clone());
    // One music service, so the scene route and the tempo director share a composer and its turns.
    let music = crate::music::MusicService::from_environment();
    api.merge(playground::router_with_playground(
        state.clone(),
        dev_playground,
    ))
    .merge(media_library::router(state.clone()))
    .merge(crate::engine::router(state.clone()))
    .merge(crate::scene_builder::router(state.clone()))
    .merge(crate::director::router(state.clone()))
    // The services router holds the imagegen and locate routes over one text runtime and one
    // picture generator.
    .merge(crate::services::routes::router(state.clone()))
    .merge(crate::cast::routes::router(state.clone()))
    .merge(crate::music::routes::router_over(
        state.clone(),
        music.clone(),
    ))
    .merge(crate::tempo::routes::router(state.clone(), music))
    .merge(crate::player::dev_router(state.clone()))
    .merge(crate::fixture_host::routes::router())
    .merge(crate::battle_session::routes(state.clone()))
    .merge(crate::battle_proxy::router(state.clone()))
    .merge(crate::battle_proxy::dev_control_router(state.clone()))
    .merge(crate::mcp::router(state.clone()))
    // A route layer sees the matched route, and the answers of the body and query readers.
    .route_layer(middleware::from_fn_with_state(state.clone(), record_served))
    .layer(DefaultBodyLimit::max(MAXIMUM_REQUEST_BYTES))
    .layer(middleware::from_fn_with_state(
        state.clone(),
        announce_changes,
    ))
    .layer(middleware::from_fn_with_state(
        ListenerGuard::new(state, guard::Audience::Developer),
        guard_requests,
    ))
}

/// Binds the loopback address only (port zero picks a free port), so the caller can report the
/// real port.
pub async fn bind(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(("127.0.0.1", port)).await
}

/// Serves on a bound listener until `shutdown` completes.
pub async fn serve_listener(
    listener: tokio::net::TcpListener,
    state: Arc<AppState>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    serve_listener_with_playground(listener, state, true, shutdown).await
}

/// Serves on a bound listener with `/playground` toggled by `dev_playground`.
pub async fn serve_listener_with_playground(
    listener: tokio::net::TcpListener,
    state: Arc<AppState>,
    dev_playground: bool,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router_with_playground(state, dev_playground))
        .with_graceful_shutdown(shutdown)
        .await
}
