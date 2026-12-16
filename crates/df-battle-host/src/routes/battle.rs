//! Play-facing battle inspection, state snapshot, hero-state export, and host launch routes.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use df_battle_script::HeroBattleState;
use df_battlefield::wire::{CombatantVisual, DevReply};

use crate::arena::LaunchInit;
use crate::encounter::{DynamicEncounter, compile_encounter_for_lua, sanitize_visuals};
use crate::serve::log_party;
use crate::view::inspect_view;

use super::helpers::{
    authorize_level_read, parse_optional_json_body, record, refused, require_host_for_level,
    sanitize_log_token, trimmed_non_empty,
};
use super::host::{BattleHost, BattleHostError};
use super::views::WatchJsonError;

pub(super) async fn battle_state(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    let allow_spawn = match authorize_level_read(&host, &headers, &level).await {
        Ok(allow_spawn) => allow_spawn,
        Err(error) => return error.into_response(),
    };
    let (json, summary, etag) = match host.cached_battle_json_with_etag(&level, allow_spawn).await {
        Ok(cached) => cached,
        Err(WatchJsonError::Host(refusal)) => return refused(&level, refusal),
        Err(WatchJsonError::Serialize(error)) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("serialize battle view: {error}"),
            )
                .into_response();
        }
    };
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|tag| tag.trim() == etag)
    {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
    }
    if host.should_log_state_served(&level, &summary) {
        record(format!(
            "BATTLE state served level={} phase={} round={} active={} combatants={} feed={} \
script_error={} reload_error={}",
            sanitize_log_token(&level),
            summary.phase,
            summary.round,
            summary.active.as_deref().unwrap_or("none"),
            summary.combatants,
            summary.feed_seq,
            summary.script_error,
            summary.reload_error,
        ));
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (header::ETAG, etag),
        ],
        json.as_ref().clone(),
    )
        .into_response()
}

/// The square an inspect request asks about.
#[derive(Deserialize)]
pub(super) struct InspectQuery {
    col: u16,
    row: u16,
}

pub(super) async fn inspect(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    Query(query): Query<InspectQuery>,
    headers: HeaderMap,
) -> Response {
    let allow_spawn = match authorize_level_read(&host, &headers, &level).await {
        Ok(allow_spawn) => allow_spawn,
        Err(error) => return error.into_response(),
    };
    let arena = match host.arena_for_read(&level, allow_spawn).await {
        Ok(arena) => arena,
        Err(refusal) => return refused(&level, refusal),
    };
    let snapshot = match arena.snapshot().await {
        Ok(snapshot) => snapshot,
        Err(error) => return refused(&level, BattleHostError::Battle(error)),
    };
    let Some(floor) = host.floors.get(&level) else {
        return refused(&level, BattleHostError::UnknownLevel);
    };
    let view = inspect_view(&snapshot, floor, query.col, query.row);
    record(format!(
        "BATTLE inspect level={} col={} row={} height_m={} from={} cover={} distance_ft={}",
        sanitize_log_token(&level),
        view.col,
        view.row,
        view.height_m
            .map_or_else(|| "none".to_owned(), |height| format!("{height:.2}")),
        view.from.as_deref().unwrap_or("none"),
        view.cover.map_or("none", |cover| cover.key()),
        view.distance_ft
            .map_or_else(|| "none".to_owned(), |distance| distance.to_string()),
    ));
    Json(view).into_response()
}

pub(super) async fn battle_hero_states(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    let allow_spawn = match authorize_level_read(&host, &headers, &level).await {
        Ok(allow_spawn) => allow_spawn,
        Err(error) => return error.into_response(),
    };
    match host.hero_states_view(&level, allow_spawn).await {
        Ok(view) => Json(view).into_response(),
        Err(refusal) => refused(&level, refusal),
    }
}

/// Optional JSON body for `POST /dev/battle/reset` and `POST /battle/launch/{level}` to inject a
/// live tabletop party (1-6 heroes), encounter preset or dynamic SRD encounter roster, live
/// [`HeroBattleState`] resources, hero ids pre-claimed for human phone control, and/or custom
/// combatant portraits and standees without restarting `df-battle`.
#[derive(Default, Deserialize)]
pub struct ResetBody {
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub party: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    pub hero_states: Option<Vec<HeroBattleState>>,
    #[serde(default)]
    pub claimed_heroes: Option<Vec<String>>,
    #[serde(default)]
    pub encounter: Option<DynamicEncounter>,
    #[serde(default)]
    pub visuals: BTreeMap<String, CombatantVisual>,
}

pub(super) async fn launch_or_reset_level(
    host: &BattleHost,
    level: &str,
    parsed: ResetBody,
    live_launch: bool,
) -> Response {
    let action = if live_launch {
        "launch"
    } else {
        "dev action=reset"
    };
    let party = match parsed.party {
        Some(heroes) if !heroes.is_empty() => {
            log_party(&heroes);
            let mut guard = host
                .party
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = heroes.clone();
            heroes
        }
        _ => host.party(),
    };
    let hero_states = parsed.hero_states.unwrap_or_default();
    let synced_count = hero_states.len();
    let claimed_heroes = parsed.claimed_heroes.unwrap_or_default();
    let mut merged_visuals = BTreeMap::new();
    let compiled_encounter = if let Some(encounter) = parsed.encounter {
        merged_visuals.extend(encounter.visuals.clone());
        compile_encounter_for_lua(&encounter, host.srd_monsters(), level)
    } else {
        None
    };
    merged_visuals.extend(parsed.visuals);
    let visuals = sanitize_visuals(merged_visuals);
    let dynamic_encounter = compiled_encounter.is_some();
    let visual_count = visuals.len();
    let preset = trimmed_non_empty(parsed.preset.as_deref()).or_else(|| host.active_preset());
    let init = LaunchInit {
        fresh_seed: live_launch,
        hero_states,
        claimed_heroes,
        encounter: compiled_encounter,
        visuals,
        custom_models: Some(Arc::clone(&host.custom_models)),
    };
    let outcome = host
        .start_with_launch_init(level, preset, party, init)
        .await;
    let mut reply = DevReply {
        levels: vec![level.to_owned()],
        paused: host.toggles.is_enabled("paused"),
        errors: Vec::new(),
    };
    let claimed_count = match outcome {
        Ok(claimed) => claimed,
        Err(error) => {
            reply.errors.push(format!("{level}: {error}"));
            0
        }
    };
    record(format!(
        "BATTLE {action} level={} ok={} dynamic_party=true dynamic_encounter={dynamic_encounter} \
         hero_states={} claimed={} visuals={visual_count} paused={}",
        sanitize_log_token(level),
        reply.errors.is_empty(),
        synced_count,
        claimed_count,
        reply.paused
    ));
    Json(reply).into_response()
}

pub(super) async fn host_launch(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(error) = require_host_for_level(&host, &headers, &level).await {
        return error.into_response();
    }
    let parsed: ResetBody = match parse_optional_json_body(&body, "reset") {
        Ok(parsed) => parsed,
        Err(error) => return error.into_response(),
    };
    launch_or_reset_level(&host, &level, parsed, true).await
}
