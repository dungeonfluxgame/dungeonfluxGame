//! Lua-driven 3D battle scene view orchestration: default saved-replay loading, live phone
//! controller binding (`BattleSession` seat-to-hero mapping + auto-claim), live scene
//! reconfiguration, and smooth tabletop <-> 3D battle transitions.

use std::collections::BTreeMap;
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

#[derive(Deserialize)]
struct StateCombatantsPayload {
    #[serde(default)]
    phase: String,
    #[serde(default)]
    combatants: Vec<StateCombatant>,
}

#[derive(Deserialize)]
struct StateCombatant {
    id: String,
    #[serde(default)]
    side: String,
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

/// Clears the cached `(level, replay_id)` so the next battle activation reloads cleanly (e.g.
/// after `/dev/battle/reset` or a manual replay switch).
pub fn invalidate_loaded_replay_cache() {
    let mut guard = LAST_LOADED_REPLAY
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *guard = None;
}

/// Ensures a saved replay is loaded on `df-battle` for `level`. When `force` is false, skips
/// re-loading the exact same `(level, replay_id)` pair only while that arena is still live (not
/// ended) with active combatants so repeated Playground polls never clobber live reconfiguration
/// while finished or reset fights reload cleanly.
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
        let already_loaded = {
            let guard = LAST_LOADED_REPLAY
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.as_ref() == Some(&key)
        };
        if already_loaded {
            let (phase, heroes) = fetch_battle_state_summary(&battle_url, level).await;
            if !phase.eq_ignore_ascii_case("ended") && !heroes.is_empty() {
                return Ok(resolved);
            }
        }
    }
    let path = format!("/dev/battle/replays/load?level={level}&id={resolved}");
    let (status, body) = http_exchange(&battle_url, "POST", &path, None, None)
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

async fn fetch_battle_state_summary(battle_url: &str, level: &str) -> (String, Vec<String>) {
    let path = format!("/battle/state/{level}");
    let Ok((status, body)) = http_request(battle_url, "GET", &path).await else {
        return (String::new(), Vec::new());
    };
    if status != 200 {
        return (String::new(), Vec::new());
    }
    let Ok(payload) = serde_json::from_str::<StateCombatantsPayload>(&body) else {
        return (String::new(), Vec::new());
    };
    let heroes = payload
        .combatants
        .into_iter()
        .filter(|c| c.side.eq_ignore_ascii_case("heroes") && !c.id.is_empty())
        .map(|c| c.id)
        .collect();
    (payload.phase, heroes)
}

async fn fetch_battle_hero_ids(battle_url: &str, level: &str) -> Vec<String> {
    fetch_battle_state_summary(battle_url, level).await.1
}

/// Re-reads the live hero combatants on `df-battle` after a dev reset/config/replay change and
/// updates `BattleSession`'s seat-to-hero map so no phone stays bound to a stale hero id.
pub async fn resync_view_seat_actors(app: &Arc<AppState>) {
    let status = app.battle_session().status();
    let Some(battle) = status.battle else {
        return;
    };
    let battle_url = app.battle_session().upstream_url();
    let seat_actors =
        build_view_seat_actors(app, &battle_url, &battle.level, battle.actor_id.as_deref()).await;
    app.battle_session()
        .attach_view_session(battle.clone(), battle_url, seat_actors.clone());
    app.announce_change();
    app.record_line_and_echo(format!(
        "BATTLE seat_actors_resynced level={} seats={}",
        battle.level,
        seat_actors.len()
    ));
}

/// Maps seats `1..=6` deterministically to live hero combatant ids on `df-battle` so every seated
/// phone controller (and any player joining mid-scene) owns a real hero on the 3D battlefield.
async fn build_view_seat_actors(
    app: &Arc<AppState>,
    battle_url: &str,
    level: &str,
    preferred_seat1_actor: Option<&str>,
) -> BTreeMap<u64, String> {
    let mut grid_heroes = fetch_battle_hero_ids(battle_url, level).await;
    if grid_heroes.is_empty() {
        grid_heroes.push(
            preferred_seat1_actor
                .filter(|s| !s.is_empty())
                .unwrap_or("hero_fighter")
                .to_owned(),
        );
    }
    // Prefer placing `preferred_seat1_actor` first if it exists on the grid.
    if let Some(preferred) = preferred_seat1_actor.filter(|s| !s.is_empty())
        && let Some(pos) = grid_heroes.iter().position(|id| id == preferred)
    {
        let chosen = grid_heroes.remove(pos);
        grid_heroes.insert(0, chosen);
    }

    let mut seat_actors = BTreeMap::new();
    let mut used = Vec::new();

    // First pass: if a seated player's exact `hero-{id}` sheet is already on the battle grid,
    // bind them to their own hero.
    for seat in 1..=6_u64 {
        if let Ok(sheet) = crate::creation::sheet_file(app, seat).await
            && let Some(hero_id) = sheet.get("id").and_then(Value::as_str)
            && grid_heroes.iter().any(|id| id == hero_id)
            && !used.iter().any(|id| id == hero_id)
        {
            seat_actors.insert(seat, hero_id.to_owned());
            used.push(hero_id.to_owned());
        }
    }

    // Second pass: assign remaining seats `1..=6` to distinct live heroes on the grid (wrapping
    // only if there are fewer heroes than seats).
    let remaining: Vec<String> = grid_heroes
        .iter()
        .filter(|id| !used.iter().any(|u| u == *id))
        .cloned()
        .collect();
    let pool = if remaining.is_empty() {
        grid_heroes
    } else {
        remaining
    };
    let mut next_idx = 0usize;
    for seat in 1..=6_u64 {
        if let std::collections::btree_map::Entry::Vacant(slot) = seat_actors.entry(seat) {
            let chosen = pool[next_idx % pool.len()].clone();
            next_idx += 1;
            slot.insert(chosen);
        }
    }

    seat_actors
}

/// Connects a 3D battle scene (such as `battle_scene.json` or a Lua-spawned view) to the live
/// `BattleSession` and every seated player's phone controller:
/// 1. Loads the default saved replay on `df-battle` (when `battle.replay_id` is set),
/// 2. Resumes from the replay into live playable combat when `resume_live` is true (so phone
///    controllers are immediately interactive rather than locked in replay-review mode),
/// 3. Maps seats `1..=6` to real hero combatants on the 3D battlefield and attaches the live
///    `BattleSession` so `SeatView::active_battle` mounts `df-battle-hand` on every phone,
/// 4. Wakes all open phone streams while keeping heroes unclaimed so the battle plays live until
///    a player taps "Take control" on their phone.
pub async fn activate_battle_view_session(
    app: &Arc<AppState>,
    battle: &ActiveBattle,
    resume_live: bool,
    force_replay: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    let battle_url = app.battle_session().upstream_url();

    if let Some(replay_id) = battle.replay_id.as_deref()
        && !replay_id.is_empty()
    {
        match ensure_saved_replay_loaded(app, &battle.level, replay_id, force_replay).await {
            Ok(loaded) => notes.push(format!("replay_loaded:{loaded}")),
            Err(err) => notes.push(format!("replay_warning:{err}")),
        }
    }

    if resume_live {
        let path = format!("/dev/battle/timeline/resume?level={}", battle.level);
        match http_exchange(&battle_url, "POST", &path, None, None).await {
            Ok((s, _)) if (200..300).contains(&s) => notes.push("resumed_live".to_owned()),
            Ok((s, b)) => notes.push(format!("resume_http_{s}:{}", b.trim())),
            Err(err) => notes.push(format!("resume_warning:{err}")),
        }
    }

    let seat_actors =
        build_view_seat_actors(app, &battle_url, &battle.level, battle.actor_id.as_deref()).await;

    app.battle_session().attach_view_session(
        battle.clone(),
        battle_url.clone(),
        seat_actors.clone(),
    );

    // Keep heroes unclaimed on initial Playground view attach so the 10v10 fight plays live
    // immediately instead of freezing on turn 1 waiting for an idle phone; every connected phone
    // still mounts `df-battle-hand` with its mapped hero and one-tap "Take control" claim button.
    app.announce_change();
    app.record_line_and_echo(format!(
        "BATTLE controller_connected level={} seats={} claimed=0 notes={}",
        battle.level,
        seat_actors.len(),
        notes.join(",")
    ));
    notes
}

/// Detaches the active view-backed battle session and clears the TV battle overlay so every
/// connected phone immediately returns to tabletop controls.
pub async fn deactivate_battle_view_session(app: &Arc<AppState>) {
    let was_active = app.battle_session().detach_view_session();
    let _ =
        crate::playground::apply_scene_changes(app, vec![SceneChange::ClearActiveBattle {}]).await;
    #[cfg(feature = "dev-surfaces")]
    let released = crate::seat::routes::release_ephemeral_battle_seats(app).await;
    #[cfg(not(feature = "dev-surfaces"))]
    let released = 0usize;
    if was_active || released > 0 {
        app.announce_change();
        app.record_line_and_echo(format!(
            "BATTLE controller_disconnected reason=tabletop_return ephemeral_seats_released={released}"
        ));
    }
}

async fn apply_battle_host_configuration(
    app: &Arc<AppState>,
    spec: &BattleViewSpec,
    battle: &ActiveBattle,
    force_replay: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    let battle_url = app.battle_session().upstream_url();

    let should_resume_live = (spec.resume_live || !spec.review_only)
        && spec.paused != Some(true)
        && spec.seek_step.is_none();

    if spec.replay_id.is_some() {
        notes.extend(
            activate_battle_view_session(app, battle, should_resume_live, force_replay).await,
        );
    } else {
        if !spec.preset.is_empty() && is_safe_token(&spec.preset) {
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
        notes.extend(activate_battle_view_session(app, battle, false, false).await);
    }

    if let Some(step) = spec.seek_step {
        let path = format!("/dev/battle/timeline/seek?level={}&step={step}", spec.level);
        if let Ok((s, _)) = http_exchange(&battle_url, "POST", &path, None, None).await
            && (200..300).contains(&s)
        {
            notes.push(format!("seek_step:{step}"));
        }
        if spec.resume_live {
            let rpath = format!("/dev/battle/timeline/resume?level={}", spec.level);
            if let Ok((s, _)) = http_exchange(&battle_url, "POST", &rpath, None, None).await
                && (200..300).contains(&s)
            {
                notes.push("resumed_live".to_owned());
            }
        }
    }
    if let Some(paused) = spec.paused {
        let path = format!(
            "/dev/battle/pause?level={}&paused={}",
            spec.level,
            if paused { "true" } else { "false" }
        );
        if let Ok((s, _)) = http_exchange(&battle_url, "POST", &path, None, None).await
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
/// or `close`) across Playground controls, TV scene overlay, phone controllers (`BattleSession`),
/// and the live `df-battle` host.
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
            deactivate_battle_view_session(app).await;
            let target_fixture = input
                .fixture
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("painters_day.json");
            apply_studio_controls_for_spec(app, &spec, Some(target_fixture)).await;
            app.record_line_and_echo(format!(
                "ROLEPLAY_LUA battle_view action=close fixture={target_fixture} transition={} ms={}",
                spec.transition_style, spec.transition_ms
            ));
            Ok(json!({ "action": "close", "fixture": target_fixture, "spec": spec }))
        }
        "transition" if to.is_some_and(|t| t.eq_ignore_ascii_case("tabletop")) => {
            let target_fixture = input
                .fixture
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("painters_day.json");
            deactivate_battle_view_session(app).await;
            apply_studio_controls_for_spec(app, &spec, Some(target_fixture)).await;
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
            let battle = spec_to_active_battle(&spec);
            let host_notes =
                apply_battle_host_configuration(app, &spec, &battle, force_replay).await;
            crate::playground::apply_scene_changes(
                app,
                vec![SceneChange::ActiveBattle {
                    battle: battle.clone(),
                }],
            )
            .await
            .map_err(|err| format!("could not update active_battle scene overlay: {err:?}"))?;
            let status = app.battle_session().status();
            app.record_line_and_echo(format!(
                "ROLEPLAY_LUA battle_view action={normalized} level={} replay={} preset={} dev_tools={} seats={} transition={} ms={}",
                spec.level,
                spec.replay_id.as_deref().unwrap_or("none"),
                spec.preset,
                spec.dev_tools,
                status.seat_actors.len(),
                spec.transition_style,
                spec.transition_ms
            ));
            Ok(json!({
                "action": normalized,
                "active_battle": battle,
                "seat_actors": status.seat_actors,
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
        resume_live: Some(spec.resume_live),
        review_only: spec.review_only,
        round_cap: spec.round_cap,
        transition_style: Some(spec.transition_style.clone()),
        transition_ms: Some(spec.transition_ms),
        aspect_16_9: spec.aspect_16_9,
        resolution: spec.resolution.clone(),
    }
}
