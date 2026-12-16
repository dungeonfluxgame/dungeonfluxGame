//! Battle timeline inspection and replay seek/resume/list/load routes.
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use df_battlefield::timeline::SeekTarget;

use crate::arena::ArenaError;
use crate::replay::list_replays;

use super::helpers::{authorize_level_read, record, replay_refused, sanitize_log_token};
use super::host::{BattleHost, BattleHostError};

fn timeline_json_or_refused<T: Serialize>(
    action: &str,
    level: &str,
    result: Result<T, ArenaError>,
) -> Response {
    match result {
        Ok(view) => Json(view).into_response(),
        Err(error) => replay_refused(action, level, BattleHostError::Battle(error)),
    }
}

pub(super) async fn timeline_view(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    let allow_spawn = match authorize_level_read(&host, &headers, &level).await {
        Ok(allow_spawn) => allow_spawn,
        Err(error) => return error.into_response(),
    };
    let arena = match host.arena_for_read(&level, allow_spawn).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("timeline", &level, refusal),
    };
    timeline_json_or_refused("timeline", &level, arena.timeline().await)
}

/// Where a seek request goes: exactly one of the fields.
#[derive(Deserialize)]
pub(super) struct SeekQuery {
    level: String,
    step: Option<u32>,
    event: Option<u64>,
    steps: Option<i32>,
    turns: Option<i32>,
    end: Option<bool>,
}

impl SeekQuery {
    fn target(&self) -> Option<SeekTarget> {
        let targets = [
            self.step.map(SeekTarget::Step),
            self.event.map(SeekTarget::Event),
            self.steps.map(SeekTarget::Steps),
            self.turns.map(SeekTarget::Turns),
            self.end.filter(|end| *end).map(|_| SeekTarget::End),
        ];
        let mut given = targets.into_iter().flatten();
        match (given.next(), given.next()) {
            (Some(target), None) => Some(target),
            _ => None,
        }
    }
}

pub(super) async fn timeline_seek(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<SeekQuery>,
) -> Response {
    let Some(target) = query.target() else {
        record(format!(
            "BATTLE replay refused action=seek level={} status=400 reason=\"one target needed\"",
            sanitize_log_token(&query.level)
        ));
        return (
            StatusCode::BAD_REQUEST,
            "give one of step, event, steps, turns or end=true",
        )
            .into_response();
    };
    let arena = match host.arena(&query.level).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("seek", &query.level, refusal),
    };
    timeline_json_or_refused("seek", &query.level, arena.seek(target).await)
}

/// The level a timeline request is about.
#[derive(Deserialize)]
pub(super) struct LevelQuery {
    level: String,
}

pub(super) async fn timeline_resume(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<LevelQuery>,
) -> Response {
    let arena = match host.arena(&query.level).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("resume", &query.level, refusal),
    };
    timeline_json_or_refused("resume", &query.level, arena.resume().await)
}

/// The level whose saved replays are listed; every level's without one.
#[derive(Deserialize)]
pub(super) struct ReplaysQuery {
    level: Option<String>,
}

pub(super) async fn replays(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<ReplaysQuery>,
) -> Response {
    let directory = host.settings.replays_directory.clone();
    let listed =
        tokio::task::spawn_blocking(move || list_replays(&directory, query.level.as_deref())).await;
    match listed {
        Ok(list) => Json(list).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The replay to load and the level it is shown on.
#[derive(Deserialize)]
pub(super) struct LoadQuery {
    level: String,
    id: String,
}

pub(super) async fn replay_load(
    State(host): State<Arc<BattleHost>>,
    Query(query): Query<LoadQuery>,
) -> Response {
    let arena = match host.load_replay(&query.level, &query.id).await {
        Ok(arena) => arena,
        Err(refusal) => return replay_refused("load", &query.level, refusal),
    };
    timeline_json_or_refused("load", &query.level, arena.timeline().await)
}
