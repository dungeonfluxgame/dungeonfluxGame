//! Development battle-control routes: reset, step, pause, live config switching, combatant
//! injection/removal, and unauthenticated dev hero-state inspection.
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use df_battlefield::wire::DevReply;

use crate::arena::Arena;

use super::battle::{ResetBody, launch_or_reset_level};
use super::helpers::{
    apply_active_config, parse_json_body, parse_optional_json_body, record, refused,
};
use super::host::BattleHost;

/// The query of a dev action.
#[derive(Deserialize)]
pub(super) struct DevQuery {
    level: Option<String>,
    paused: Option<bool>,
}

/// Which dev action a request asks for.
#[derive(Clone, Copy)]
enum DevAction {
    Reset,
    Step,
    Pause,
}

impl DevAction {
    fn key(self) -> &'static str {
        match self {
            Self::Reset => "reset",
            Self::Step => "step",
            Self::Pause => "pause",
        }
    }
}

pub(super) async fn dev_battle_hero_states(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
) -> Response {
    match host.hero_states_view(&level, false).await {
        Ok(view) => Json(view).into_response(),
        Err(refusal) => refused(&level, refusal),
    }
}

pub(super) async fn dev_reset(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    body: axum::body::Bytes,
) -> Response {
    let parsed: ResetBody = match parse_optional_json_body(&body, "reset") {
        Ok(parsed) => parsed,
        Err(error) => return error.into_response(),
    };
    let body_level =
        match apply_active_config(&host, parsed.level.as_deref(), parsed.preset.as_deref()) {
            Ok(switched) => switched,
            Err(error) => return error.into_response(),
        };
    let target_level = query.level.as_deref().or(body_level.as_deref());
    if let Some(level) = target_level
        && (parsed.party.is_some()
            || parsed.preset.is_some()
            || parsed.level.is_some()
            || parsed.hero_states.is_some()
            || parsed.claimed_heroes.is_some()
            || parsed.encounter.is_some()
            || !parsed.visuals.is_empty())
    {
        return launch_or_reset_level(&host, level, parsed, false).await;
    }
    dev_action(State(host), Query(query), DevAction::Reset).await
}

#[derive(Serialize)]
struct DevConfigReply {
    level: Option<String>,
    preset: Option<String>,
}

#[derive(Default, Deserialize)]
struct DevConfigRequest {
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    preset: Option<String>,
}

pub(super) async fn dev_config_get(State(host): State<Arc<BattleHost>>) -> Response {
    Json(DevConfigReply {
        level: host.active_level(),
        preset: host.active_preset(),
    })
    .into_response()
}

pub(super) async fn dev_config_set(
    State(host): State<Arc<BattleHost>>,
    body: axum::body::Bytes,
) -> Response {
    let req: DevConfigRequest = match parse_optional_json_body(&body, "config") {
        Ok(req) => req,
        Err(error) => return error.into_response(),
    };
    let switched_level =
        match apply_active_config(&host, req.level.as_deref(), req.preset.as_deref()) {
            Ok(switched) => switched,
            Err(error) => return error.into_response(),
        };
    if let Some(level) = switched_level {
        let arena = host.arenas.lock().await.get(&level).cloned();
        if let Some(arena) = arena {
            let _ = host.restart(&arena).await;
        }
    } else if req.preset.is_some() {
        let running: Vec<Arc<Arena>> = host.arenas.lock().await.values().cloned().collect();
        for arena in running {
            let _ = host.restart(&arena).await;
        }
    }
    Json(DevConfigReply {
        level: host.active_level(),
        preset: host.active_preset(),
    })
    .into_response()
}

#[derive(Deserialize)]
struct DevCombatantAddRequest {
    #[serde(default = "default_hero_side")]
    side: String,
    #[serde(flatten)]
    entry: serde_json::Map<String, serde_json::Value>,
}

fn default_hero_side() -> String {
    "heroes".to_owned()
}

#[derive(Deserialize)]
struct DevCombatantRemoveRequest {
    id: String,
}

async fn ensure_dev_arena(
    host: &BattleHost,
    level: Option<&str>,
) -> Result<(String, Arc<Arena>), (StatusCode, String)> {
    host.ensure_level_arena(level)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error))
}

pub(super) async fn dev_combatant_add(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    body: axum::body::Bytes,
) -> Response {
    let req: DevCombatantAddRequest = match parse_json_body(&body, "combatant") {
        Ok(req) => req,
        Err(error) => return error.into_response(),
    };
    let (level, arena) = match ensure_dev_arena(&host, query.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => return error.into_response(),
    };
    match arena
        .add_combatant(serde_json::Value::Object(req.entry), req.side)
        .await
    {
        Ok(added) => {
            host.notify_state_changed();
            Json(serde_json::json!({ "level": level, "combatant": added })).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

pub(super) async fn dev_combatant_remove(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    body: axum::body::Bytes,
) -> Response {
    let req: DevCombatantRemoveRequest = match parse_json_body(&body, "combatant remove") {
        Ok(req) => req,
        Err(error) => return error.into_response(),
    };
    let (level, arena) = match ensure_dev_arena(&host, query.level.as_deref()).await {
        Ok(pair) => pair,
        Err(error) => return error.into_response(),
    };
    match arena.remove_combatant(req.id).await {
        Ok(removed) => {
            host.notify_state_changed();
            Json(serde_json::json!({ "level": level, "removed": removed })).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

pub(super) async fn dev_step(host: State<Arc<BattleHost>>, query: Query<DevQuery>) -> Response {
    dev_action(host, query, DevAction::Step).await
}

pub(super) async fn dev_pause(host: State<Arc<BattleHost>>, query: Query<DevQuery>) -> Response {
    dev_action(host, query, DevAction::Pause).await
}

async fn dev_action(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<DevQuery>,
    action: DevAction,
) -> Response {
    let level = query.level.as_deref();
    let arenas = match host.targets(level).await {
        Ok(arenas) => arenas,
        Err(refusal) => return refused(level.unwrap_or("all"), refusal),
    };
    let mut reply = DevReply {
        levels: Vec::new(),
        paused: false,
        errors: Vec::new(),
    };
    if matches!(action, DevAction::Reset)
        && let Err(error) = host.reread_party().await
    {
        record(format!("BATTLE party unreadable error={error}"));
        reply.errors.push(format!("party: {error}"));
    }
    for arena in arenas {
        let outcome = match action {
            DevAction::Reset => host.restart(&arena).await,
            DevAction::Step => arena.step().await.map_err(|error| error.to_string()),
            DevAction::Pause => {
                let now_paused = arena.set_paused(query.paused);
                if level.is_none() {
                    host.toggles.set_enabled_if_present("paused", now_paused);
                }
                Ok(())
            }
        };
        reply.paused = arena.paused();
        record(format!(
            "BATTLE dev action={} level={} ok={} paused={}",
            action.key(),
            arena.level(),
            outcome.is_ok(),
            reply.paused
        ));
        if let Err(error) = outcome {
            reply.errors.push(format!("{}: {error}", arena.level()));
        }
        reply.levels.push(arena.level().to_owned());
    }
    Json(reply).into_response()
}
