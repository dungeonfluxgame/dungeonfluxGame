//! Multi-wave gauntlet lifecycle routes: start, status inspection, and guarded wave advancement.
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use df_battle_script::{BattleSnapshot, extract_hero_states};

use crate::gauntlet::AdvanceBeginError;

use super::helpers::{refused, require_host_for_level, require_telemetry_for_level};
use super::host::{BattleHost, BattleHostError, BattleOutcome};

async fn gauntlet_running_snapshot(
    host: &BattleHost,
    level: &str,
) -> Result<BattleSnapshot, (StatusCode, String)> {
    let Some(arena) = host.running(level).await else {
        return Err((
            StatusCode::NOT_FOUND,
            "no battle running for this gauntlet".to_owned(),
        ));
    };
    arena
        .snapshot()
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

pub(super) async fn gauntlet_start(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
) -> Response {
    if !host.floors.contains_key(&level) {
        return refused(&level, BattleHostError::UnknownLevel);
    }
    let session = crate::gauntlet::GauntletSession::start_ashen_crown();
    let preset = session.wave().preset_id.clone();
    if let Err(error) = host
        .start_preset(&level, preset.clone(), host.party())
        .await
    {
        return refused(&level, error);
    }
    host.gauntlets.lock().await.insert(&level, session);
    host.notify_state_changed();
    let mut fields = serde_json::Map::new();
    fields.insert("level".to_owned(), serde_json::json!(level));
    fields.insert("wave".to_owned(), serde_json::json!(1));
    fields.insert("preset".to_owned(), serde_json::json!(preset));
    host.log_structured(
        "gauntlet",
        "info",
        "gauntlet_start",
        format!("gauntlet started on {level} wave 1"),
        fields,
    );
    gauntlet_status_reply(host, level).await
}

pub(super) async fn gauntlet_status(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(error) = require_telemetry_for_level(&host, &headers, &level).await {
        return error.into_response();
    }
    gauntlet_status_reply(host, level).await
}

async fn gauntlet_status_reply(host: Arc<BattleHost>, level: String) -> Response {
    if !host.gauntlets.lock().await.contains(&level) {
        return (StatusCode::NOT_FOUND, "no gauntlet active on this level").into_response();
    }
    let snapshot = match gauntlet_running_snapshot(&host, &level).await {
        Ok(snap) => snap,
        Err(error) => return error.into_response(),
    };
    let mut book = host.gauntlets.lock().await;
    let Some(session) = book.get_mut(&level) else {
        return (StatusCode::NOT_FOUND, "no gauntlet active on this level").into_response();
    };
    Json(session.observe(&snapshot)).into_response()
}

/// RAII guard clearing `GauntletSession::advancing` if an advance request is cancelled mid-flight.
struct AdvanceGuard {
    host: Arc<BattleHost>,
    level: String,
    armed: bool,
}

impl Drop for AdvanceGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut book) = self.host.gauntlets.try_lock() {
            if let Some(session) = book.get_mut(&self.level) {
                session.cancel_advance();
            }
            return;
        }
        let host = Arc::clone(&self.host);
        let level = std::mem::take(&mut self.level);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut book = host.gauntlets.lock().await;
                if let Some(session) = book.get_mut(&level) {
                    session.cancel_advance();
                }
            });
        }
    }
}

/// Player-facing wave advance: only allows advancing once the current wave has ended with a
/// hero victory (`winner == "heroes"`), preventing mid-fight skips.
pub(super) async fn gauntlet_play_next(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(error) = require_host_for_level(&host, &headers, &level).await {
        return error.into_response();
    }
    gauntlet_advance(host, level, true).await
}

pub(super) async fn gauntlet_next(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
) -> Response {
    gauntlet_advance(host, level, false).await
}

async fn gauntlet_advance(
    host: Arc<BattleHost>,
    level: String,
    require_hero_victory: bool,
) -> Response {
    let pre_snapshot = if require_hero_victory {
        let snapshot = match gauntlet_running_snapshot(&host, &level).await {
            Ok(snap) => snap,
            Err(error) => return error.into_response(),
        };
        let won = BattleOutcome::of(&snapshot).is_some_and(|outcome| outcome.winner == "heroes");
        if !won {
            return (
                StatusCode::CONFLICT,
                "the current wave must be won before advancing",
            )
                .into_response();
        }
        Some(snapshot)
    } else {
        match host.running(&level).await {
            Some(arena) => arena.snapshot().await.ok(),
            None => None,
        }
    };
    let (expected_wave, preset, short_rest_after) = {
        let mut book = host.gauntlets.lock().await;
        let Some(session) = book.get_mut(&level) else {
            return (StatusCode::NOT_FOUND, "no gauntlet active on this level").into_response();
        };
        if let Some(snapshot) = &pre_snapshot {
            let _ = session.observe(snapshot);
        }
        let short_rest = session.wave().short_rest_after;
        match session.begin_advance() {
            Ok((expected_wave, preset)) => (expected_wave, preset, short_rest),
            Err(AdvanceBeginError::AlreadyAdvancing) => {
                return (
                    StatusCode::CONFLICT,
                    "gauntlet wave advance already in progress",
                )
                    .into_response();
            }
            Err(AdvanceBeginError::NoNextWave) => {
                return (StatusCode::CONFLICT, "no further gauntlet waves remain").into_response();
            }
        }
    };
    // Carry surviving hero HP, spell slots, ammo, Exhaustion, Concentration, and materials from
    // the finished wave into the next wave; apply SRD Short Rest recovery ONLY when the finished
    // wave grants `short_rest_after` (never a free Long Rest between waves).
    let mut carried_states = pre_snapshot
        .as_ref()
        .map(extract_hero_states)
        .unwrap_or_default();
    if short_rest_after {
        for hero_state in &mut carried_states {
            hero_state.apply_short_rest();
        }
    }
    let mut guard = AdvanceGuard {
        host: Arc::clone(&host),
        level: level.clone(),
        armed: true,
    };
    if let Err(error) = host
        .start_preset_with_states(&level, preset.clone(), host.party(), carried_states)
        .await
    {
        if let Some(session) = host.gauntlets.lock().await.get_mut(&level) {
            session.cancel_advance();
        }
        guard.armed = false;
        return refused(&level, error);
    }
    let wave_number = {
        let mut book = host.gauntlets.lock().await;
        book.get_mut(&level)
            .and_then(|session| session.complete_advance(expected_wave))
            .unwrap_or(0)
    };
    guard.armed = false;
    host.notify_state_changed();
    let mut fields = serde_json::Map::new();
    fields.insert("level".to_owned(), serde_json::json!(level));
    fields.insert("wave".to_owned(), serde_json::json!(wave_number));
    fields.insert("preset".to_owned(), serde_json::json!(preset));
    host.log_structured(
        "gauntlet",
        "info",
        "gauntlet_advance",
        format!("gauntlet advanced on {level} to wave {wave_number}"),
        fields,
    );
    gauntlet_status_reply(host, level).await
}
