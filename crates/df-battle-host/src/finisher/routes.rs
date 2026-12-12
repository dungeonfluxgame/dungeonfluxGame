//! The finisher's routes (`df_battlefield::finisher::path`): the page's list of a level's clips,
//! each clip as `video/mp4`, the page's report of what it played, and the dev view and its
//! on-demand finisher. Without a finisher the list says so and the rest answer 404.
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use df_battlefield::finisher::{FinisherList, FinisherLogReport};

use crate::routes::{BattleHost, CachePolicy, send_file_cached};
use crate::spend::BattlePoolBudget;
use crate::view::{combatant_view, number_shared_names};

/// Host-authorized route returning completed battle spend records (video, narration LLM/TTS,
/// battle music) and pending in-flight counts for one level.
pub const SPEND_PATH: &str = "/battle/spend/{level}";

/// Host-authorized route synchronizing the customer's session pool budget and enforcement state
/// from `df-table-host` so `df-battle-host` enforces pre-call admission.
pub const POOL_PATH: &str = "/battle/pool/{level}";

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// GET `finisher::path::LIST`: `level`'s newest finishers.
pub async fn list(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    match host.finisher() {
        Some(finisher) => Json(finisher.list(&level)).into_response(),
        None => Json(FinisherList::default()).into_response(),
    }
}

/// GET `finisher::path::CLIP`: a cached clip.
pub async fn clip(
    State(host): State<Arc<BattleHost>>,
    Path(clip): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some((root, path)) = host.finisher().and_then(|finisher| {
        let path = finisher.clip_path(&clip)?;
        Some((finisher.clips_directory().to_path_buf(), path))
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    send_file_cached(root, path, "clip.mp4", CachePolicy::StaticAsset, &headers).await
}

/// POST `finisher::path::LOG`: records what the page did with `level`'s clips.
pub async fn log(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    let Some(finisher) = host.finisher() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if host.catalog().level(&level).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match serde_json::from_str::<FinisherLogReport>(&body) {
        Ok(report) => {
            finisher.record_page(&level, &report);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(error) => {
            record(format!(
                "BATTLE finisher log_refused level={} error={:?}",
                crate::routes::sanitize_log_token(&level),
                error.to_string()
            ));
            StatusCode::BAD_REQUEST.into_response()
        }
    }
}

/// Optional cursor query for `GET /battle/spend/{level}` returning only records with
/// `id > after_id`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpendQuery {
    #[serde(default)]
    after_id: Option<u64>,
}

/// GET [`SPEND_PATH`]: completed battle spend records (finisher video, narration LLM & TTS,
/// battle music) and pending in-flight job count for `level`, for `df-table-host` customer
/// session pool billing. Requires host authorization.
pub async fn spend(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    Query(query): Query<SpendQuery>,
    headers: HeaderMap,
) -> Response {
    if host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (StatusCode::FORBIDDEN, "host authorization required").into_response();
    }
    Json(host.spend_for_level_after(&level, query.after_id)).into_response()
}

/// POST [`POOL_PATH`]: synchronizes the customer's session pool balance, enforcement state, and
/// live profit margin for `level` from `df-table-host`. Requires host authorization.
pub async fn update_pool(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    Json(budget): Json<BattlePoolBudget>,
) -> Response {
    if host
        .seats()
        .check_host_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (StatusCode::FORBIDDEN, "host authorization required").into_response();
    }
    host.update_pool_budget(&level, budget);
    StatusCode::NO_CONTENT.into_response()
}

/// GET `finisher::path::DEV`: the dev view.
pub async fn dev_view(State(host): State<Arc<BattleHost>>) -> Response {
    match host.finisher() {
        Some(finisher) => Json(finisher.dev_view()).into_response(),
        None => (StatusCode::NOT_FOUND, "the finisher is off").into_response(),
    }
}

/// The battle and combatants an on-demand finisher is staged with.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskQuery {
    level: String,
    attacker: Option<String>,
    target: Option<String>,
}

/// POST `finisher::path::DEV`: one finisher now on the level's running battle (started if need
/// be), under the same caps; answers its entry.
pub async fn ask(State(host): State<Arc<BattleHost>>, Query(query): Query<AskQuery>) -> Response {
    let Some(finisher) = host.finisher() else {
        return (StatusCode::NOT_FOUND, "the finisher is off").into_response();
    };
    let Ok(arena) = host.arena(&query.level).await else {
        return (StatusCode::NOT_FOUND, "no such level").into_response();
    };
    let snapshot = match arena.snapshot().await {
        Ok(snapshot) => snapshot,
        Err(error) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    let mut combatants: Vec<_> = snapshot
        .combatants
        .iter()
        .filter_map(|combatant| combatant_view(combatant).ok())
        .collect();
    number_shared_names(&mut combatants);
    let Some(kill) = super::staged_kill(
        &combatants,
        query.attacker.as_deref(),
        query.target.as_deref(),
    ) else {
        return (StatusCode::BAD_REQUEST, "no such hero and foe").into_response();
    };
    let place = host
        .catalog()
        .level(&query.level)
        .map_or_else(|| query.level.clone(), |level| level.entry.name.clone());
    let scene = host.scene(&query.level).await.0;
    record(format!(
        "BATTLE finisher asked level={} attacker={} target={}",
        crate::routes::sanitize_log_token(&query.level),
        crate::routes::sanitize_log_token(&kill.attacker.id),
        crate::routes::sanitize_log_token(&kill.target.id),
    ));
    Json(finisher.ask_now(&query.level, kill, &place, scene)).into_response()
}
