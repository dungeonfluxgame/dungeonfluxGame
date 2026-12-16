//! Lua-driven 3D battle scene view orchestration: default saved-replay loading, live scene
//! reconfiguration, and smooth tabletop <-> 3D battle transitions.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use df_playground::controls::{ControlsChange, StageResolution, TransitionStyle};
use df_playground::overlay::ActiveBattle;
use df_playground::scene::SceneChange;
use df_roleplay_script::{BattleViewInput, BattleViewSpec, RoleplayCommand};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::AppState;

use super::http::{http_exchange, http_request};

static LAST_LOADED_REPLAY: OnceLock<Mutex<Option<(String, String)>>> = OnceLock::new();

#[derive(Deserialize)]
struct ReplayCatalog {
    #[serde(default)]
    replays: Vec<ReplaySummary>,
}

#[derive(Deserialize)]
struct ReplaySummary {
    id: String,
}

fn is_safe_token(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 96
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

async fn resolve_replay_id(
    battle_url: &str,
    level: &str,
    requested: &str,
) -> Result<String, String> {
    if !requested.eq_ignore_ascii_case("latest") {
        if !is_safe_token(requested) {
            return Err(format!("invalid replay id '{requested}'"));
        }
        return Ok(requested.to_owned());
    }
    let path = format!("/battle/replays?level={level}");
    let (status, body) = http_request(battle_url, "GET", &path)
        .await
        .map_err(|e| e.to_string())?;
    if status != 200 {
        return Err(format!("GET {path} answered HTTP {status}"));
    }
    let catalog: ReplayCatalog =
        serde_json::from_str(&body).map_err(|e| format!("invalid replay catalog: {e}"))?;
    catalog
        .replays
        .into_iter()
        .next()
        .map(|entry| entry.id)
        .ok_or_else(|| format!("no saved replays exist for level '{level}'"))
}

/// Ensures a saved replay is loaded on `df-battle` for `level`. When `force` is false, skips
/// re-loading the exact same `(level, replay_id)` pair so repeated Playground polls never clobber
/// live scene reconfiguration.
pub async fn ensure_saved_replay_loaded(
    app: &Arc<AppState>,
    level: &str,
    replay_id: &str,
    force: bool,
) -> Result<String, String> {
    if !is_safe_token(level) {
        return Err(format!("invalid level id '{level}'"));
    }
    let battle_url = app.battle_session().upstream_url();
    let resolved = resolve_replay_id(&battle_url, level, replay_id).await?;
    let key = (level.to_owned(), resolved.clone());
    if !force {
        let guard = LAST_LOADED_REPLAY
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.as_ref() == Some(&key) {
            return Ok(resolved);
        }
    }
    let path = format!("/dev/battle/replays/load?level={level}&id={resolved}");
    let (status, body) = http_request(&battle_url, "POST", &path)
        .await
        .map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "POST {path} answered HTTP {status}: {}",
            body.trim()
        ));
    }
    {
        let mut guard = LAST_LOADED_REPLAY
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Some(key);
    }
    app.record_line_and_echo(format!(
        "BATTLE replay_loaded level={level} replay_id={resolved} force={force}"
    ));
    Ok(resolved)
}

async fn apply_battle_host_configuration(
    app: &Arc<AppState>,
    spec: &BattleViewSpec,
    force_replay: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    let battle_url = app.battle_session().upstream_url();

    if let Some(replay_id) = spec.replay_id.as_deref()
        && !replay_id.is_empty()
    {
        match ensure_saved_replay_loaded(app, &spec.level, replay_id, force_replay).await {
            Ok(loaded) => notes.push(format!("replay_loaded:{loaded}")),
            Err(err) => notes.push(format!("replay_warning:{err}")),
        }
    } else if !spec.preset.is_empty() && is_safe_token(&spec.preset) {
        let payload = json!({
            "level": spec.level,
            "preset": spec.preset,
            "round_cap": spec.round_cap,
        });
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            match http_exchange(
                &battle_url,
                "POST",
                "/dev/battle/config",
                Some(&bytes),
                None,
            )
            .await
            {
                Ok((s, _)) if (200..300).contains(&s) => {
                    notes.push(format!("preset_configured:{}", spec.preset));
                }
                Ok((s, b)) => notes.push(format!("config_http_{s}:{}", b.trim())),
                Err(err) => notes.push(format!("config_warning:{err}")),
            }
        }
    }

    if let Some(step) = spec.seek_step {
        let path = format!("/dev/battle/timeline/seek?level={}&step={step}", spec.level);
        if let Ok((s, _)) = http_request(&battle_url, "POST", &path).await
            && (200..300).contains(&s)
        {
            notes.push(format!("seek_step:{step}"));
        }
    }
    if spec.resume_live {
        let path = format!("/dev/battle/timeline/resume?level={}", spec.level);
        if let Ok((s, _)) = http_request(&battle_url, "POST", &path).await
            && (200..300).contains(&s)
        {
            notes.push("resumed_live".to_owned());
        }
    }
    if let Some(paused) = spec.paused {
        let path = format!(
            "/dev/battle/pause?level={}&paused={}",
            spec.level,
            if paused { "true" } else { "false" }
        );
        if let Ok((s, _)) = http_request(&battle_url, "POST", &path).await
            && (200..300).contains(&s)
        {
            notes.push(format!("paused:{paused}"));
        }
    }
    notes
}

async fn apply_studio_controls_for_spec(
    app: &Arc<AppState>,
    spec: &BattleViewSpec,
    switch_fixture: Option<&str>,
) {
    let mut changes = Vec::new();
    if let Some(style) = TransitionStyle::from_key(&spec.transition_style) {
        changes.push(ControlsChange::TransitionStyle(style));
    }
    changes.push(ControlsChange::TransitionMs(spec.transition_ms));
    if let Some(res) = spec
        .resolution
        .as_deref()
        .and_then(StageResolution::from_key)
    {
        changes.push(ControlsChange::StageResolution(res));
    }
    if let Some(lock) = spec.aspect_16_9 {
        changes.push(ControlsChange::MaintainAspect16x9(lock));
    }
    if let Some(fixture) = switch_fixture
        && !fixture.is_empty()
    {
        changes.push(ControlsChange::Fixture(fixture.to_owned()));
    }
    if !changes.is_empty() {
        let _ = crate::playground::apply_controls_internal(app, changes).await;
    }
}

fn spec_to_active_battle(spec: &BattleViewSpec) -> ActiveBattle {
    ActiveBattle {
        level: spec.level.clone(),
        title: spec.title.clone(),
        battle_url: String::new(),
        actor_id: spec.actor_id.clone(),
        encounter_id: spec.encounter_id.clone(),
        replay_id: spec.replay_id.clone(),
        preset: Some(spec.preset.clone()).filter(|s| !s.is_empty()),
        dev_tools: spec.dev_tools,
    }
}

/// Executes a Lua-resolved 3D battle view action (`resolve`, `spawn`, `transition`, `configure`,
/// or `close`) across Playground controls, TV scene overlay, and the live `df-battle` host.
pub async fn apply_battle_view_action(
    app: &Arc<AppState>,
    action: &str,
    to: Option<&str>,
    input: BattleViewInput,
) -> Result<Value, String> {
    let spec = app
        .narrative()
        .lua_runtime()
        .resolve_battle_view(&input)
        .unwrap_or_default();
    let normalized = action.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "resolve" => Ok(json!({ "action": "resolve", "spec": spec })),
        "close" => {
            apply_studio_controls_for_spec(app, &spec, Some(&spec.fixture)).await;
            let _ = crate::playground::apply_scene_changes(
                app,
                vec![SceneChange::ClearActiveBattle {}],
            )
            .await;
            app.record_line_and_echo(format!(
                "ROLEPLAY_LUA battle_view action=close fixture={} transition={} ms={}",
                spec.fixture, spec.transition_style, spec.transition_ms
            ));
            Ok(json!({ "action": "close", "spec": spec }))
        }
        "transition" if to.is_some_and(|t| t.eq_ignore_ascii_case("tabletop")) => {
            let target_fixture = input
                .fixture
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("painters_day.json");
            apply_studio_controls_for_spec(app, &spec, Some(target_fixture)).await;
            let _ = crate::playground::apply_scene_changes(
                app,
                vec![SceneChange::ClearActiveBattle {}],
            )
            .await;
            app.record_line_and_echo(format!(
                "ROLEPLAY_LUA battle_view action=transition to=tabletop fixture={target_fixture} transition={} ms={}",
                spec.transition_style, spec.transition_ms
            ));
            Ok(json!({
                "action": "transition",
                "to": "tabletop",
                "fixture": target_fixture,
                "spec": spec,
            }))
        }
        "spawn" | "transition" | "configure" => {
            let force_replay = normalized == "configure" && input.replay_id.is_some();
            let switch_fixture = (normalized == "transition" && input.fixture.is_some())
                .then_some(spec.fixture.as_str());
            apply_studio_controls_for_spec(app, &spec, switch_fixture).await;
            let host_notes = apply_battle_host_configuration(app, &spec, force_replay).await;
            let battle = spec_to_active_battle(&spec);
            crate::playground::apply_scene_changes(
                app,
                vec![SceneChange::ActiveBattle {
                    battle: battle.clone(),
                }],
            )
            .await
            .map_err(|err| format!("could not update active_battle scene overlay: {err:?}"))?;
            app.record_line_and_echo(format!(
                "ROLEPLAY_LUA battle_view action={normalized} level={} replay={} preset={} dev_tools={} transition={} ms={}",
                spec.level,
                spec.replay_id.as_deref().unwrap_or("none"),
                spec.preset,
                spec.dev_tools,
                spec.transition_style,
                spec.transition_ms
            ));
            Ok(json!({
                "action": normalized,
                "active_battle": battle,
                "spec": spec,
                "host_notes": host_notes,
            }))
        }
        other => Err(format!(
            "unknown battle view action '{other}' (expected spawn, transition, configure, close, or resolve)"
        )),
    }
}

/// Executes any battle-view [`RoleplayCommand`]s emitted by a Lua `director.handle_event` dispatch.
pub async fn execute_lua_battle_commands(app: &Arc<AppState>, commands: &[RoleplayCommand]) {
    for cmd in commands {
        match cmd {
            RoleplayCommand::SpawnBattleView(spec) => {
                let _ = apply_battle_view_action(app, "spawn", None, input_from_spec(spec)).await;
            }
            RoleplayCommand::TransitionBattleView { to, spec } => {
                let _ = apply_battle_view_action(
                    app,
                    "transition",
                    Some(to.as_str()),
                    input_from_spec(spec),
                )
                .await;
            }
            RoleplayCommand::ConfigureBattleView(spec) => {
                let _ =
                    apply_battle_view_action(app, "configure", None, input_from_spec(spec)).await;
            }
            _ => {}
        }
    }
}

fn input_from_spec(spec: &BattleViewSpec) -> BattleViewInput {
    BattleViewInput {
        arena: None,
        level: Some(spec.level.clone()),
        title: Some(spec.title.clone()),
        replay_id: spec.replay_id.clone(),
        live_only: spec.replay_id.is_none(),
        preset: Some(spec.preset.clone()),
        actor_id: spec.actor_id.clone(),
        encounter_id: spec.encounter_id.clone(),
        fixture: Some(spec.fixture.clone()),
        dev_tools: Some(spec.dev_tools),
        paused: spec.paused,
        seek_step: spec.seek_step,
        resume_live: spec.resume_live,
        round_cap: spec.round_cap,
        transition_style: Some(spec.transition_style.clone()),
        transition_ms: Some(spec.transition_ms),
        aspect_16_9: spec.aspect_16_9,
        resolution: spec.resolution.clone(),
    }
}
