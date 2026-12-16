//! Battle launch orchestration, party gathering, quick-battle resolution, and seat-actor mapping.

use std::collections::BTreeMap;
use std::sync::Arc;

use df_battle_script::HeroBattleState;
use df_playground::overlay::ActiveBattle;
use df_playground::scene::SceneChange;

use crate::state::AppState;

use super::aftermath::watch_battle_until_end;
use super::encounter::{
    PlannedEncounter, compile_planned_encounter, fallback_encounter_from_atlas,
    judge_encounter_spec,
};
use super::http::{
    BattleSnapshot, LevelsCatalog, ensure_http_ok, http_exchange, http_request,
    parse_http_host_port,
};
use super::lifecycle::{
    ActiveSession, BattleSession, BattleSessionError, BattleStatusReply, LaunchBattleRequest,
    host_grant_header, resolve_battle_url,
};
use super::sync::{
    TrackedHeroSync, hydrate_hero_sync, load_spend_watermarks_once, push_battle_pool_budget,
};
use super::visuals::{
    collect_hero_and_npc_visuals, upload_models_to_battle_host, upload_standees_to_battle_host,
};
use super::{
    BARN_LEVEL_ID, BATTLE_SEAT_GRANT_HEADER, CHURCH_LEVEL_ID, DEFAULT_BATTLE_PRESET,
    DEFAULT_BATTLE_TITLE, GHOST_TOWN_LEVEL_ID,
};

/// Launches a live 3D battle on `df-battle`, switches TV and all seated phones into battle mode,
/// and spawns a bounded watcher that returns the party to the tabletop when combat ends.
pub async fn launch_battle(
    app: &Arc<AppState>,
    request: LaunchBattleRequest,
) -> Result<BattleStatusReply, BattleSessionError> {
    launch_battle_with_plan(app, request, None).await
}

async fn gather_seated_party(
    app: &AppState,
) -> (
    Vec<serde_json::Value>,
    BTreeMap<u64, String>,
    Vec<HeroBattleState>,
    Vec<TrackedHeroSync>,
) {
    let mut party_sheets: Vec<serde_json::Value> = Vec::new();
    let mut seated_hero_ids: BTreeMap<u64, String> = BTreeMap::new();
    let mut initial_hero_states: Vec<HeroBattleState> = Vec::new();
    let mut tracked_heroes: Vec<TrackedHeroSync> = Vec::new();
    for seat in 1..=6_u64 {
        if let Ok(sheet) = crate::creation::sheet_file(app, seat).await {
            if let Some(hero_id) = sheet.get("id").and_then(serde_json::Value::as_str) {
                seated_hero_ids.insert(seat, hero_id.to_owned());
                if let Some((battle_state, tracked)) = hydrate_hero_sync(app, hero_id).await {
                    initial_hero_states.push(battle_state);
                    tracked_heroes.push(tracked);
                }
            }
            party_sheets.push(sheet);
        }
    }
    (
        party_sheets,
        seated_hero_ids,
        initial_hero_states,
        tracked_heroes,
    )
}

async fn launch_battle_with_plan(
    app: &Arc<AppState>,
    request: LaunchBattleRequest,
    planned: Option<PlannedEncounter>,
) -> Result<BattleStatusReply, BattleSessionError> {
    let level = request.level.trim().to_owned();
    if level.is_empty() {
        return Err(BattleSessionError::EmptyLevel);
    }
    let battle_url = match request.battle_url.as_deref() {
        Some(override_url) if !override_url.is_empty() => {
            parse_http_host_port(override_url)?;
            override_url.trim_end_matches('/').to_owned()
        }
        _ => {
            #[cfg(test)]
            let test_override = app.battle_session().test_upstream_url();
            #[cfg(not(test))]
            let test_override: Option<String> = None;
            let resolved = resolve_battle_url(test_override.as_deref());
            parse_http_host_port(&resolved)?;
            resolved
        }
    };
    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| planned.as_ref().map(|p| p.title.clone()))
        .unwrap_or_else(|| humanize_level(&level));

    // Resolve a CounterSplat level id on df-battle (either an exact level id or a bundled
    // fallback level if the preferred arena is not loaded on this host).
    let (levels_status, levels_body) =
        http_request(&battle_url, "GET", "/battle/levels.json").await?;
    let levels_body = ensure_http_ok(levels_status, levels_body)?;
    let catalog: LevelsCatalog = serde_json::from_str(&levels_body)
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;
    let resolved_level = if catalog.levels.iter().any(|entry| entry.id == level) {
        level.clone()
    } else if catalog.levels.iter().any(|entry| entry.id == BARN_LEVEL_ID)
        && level == GHOST_TOWN_LEVEL_ID
    {
        BARN_LEVEL_ID.to_owned()
    } else {
        catalog
            .levels
            .first()
            .map(|entry| entry.id.clone())
            .ok_or_else(|| BattleSessionError::BadPayload("df-battle has no levels".to_owned()))?
    };

    // Gather live seated tabletop heroes (1-6) so df-battle spawns the real party with exact
    // stats, classes, weapons, spells, and live tabletop vitals/inventory resources.
    let (party_sheets, seated_hero_ids, initial_hero_states, tracked_heroes) =
        gather_seated_party(app).await;
    let mut claimed_heroes: Vec<String> = Vec::new();
    for hero_id in seated_hero_ids.values() {
        if !claimed_heroes.contains(hero_id) {
            claimed_heroes.push(hero_id.clone());
        }
    }

    // Collect real Look Studio portraits/sheets, animation profiles, custom rigged hero `.glb`
    // models, and cached portraits for active scene NPCs, uploading standees and ready 3D models
    // to df-battle-host before launching the arena.
    let atlas = app.narrative().atlas_snapshot();
    let npc_combatants: &[(String, String, String)] = planned
        .as_ref()
        .map_or(&[], |plan| plan.npc_combatants.as_slice());
    let (mut visuals, standee_uploads, model_uploads) = collect_hero_and_npc_visuals(
        app,
        &party_sheets,
        &seated_hero_ids,
        npc_combatants,
        atlas.as_ref(),
    )
    .await;
    upload_standees_to_battle_host(
        app,
        &battle_url,
        &resolved_level,
        &standee_uploads,
        &mut visuals,
    )
    .await;
    upload_models_to_battle_host(
        app,
        &battle_url,
        &resolved_level,
        &model_uploads,
        &mut visuals,
    )
    .await;

    let preset_override = if planned.is_some() {
        None
    } else {
        request
            .preset
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| (resolved_level != level).then(|| level.clone()))
    };

    // Launch/reset the level on df-battle with a signed `*host` grant so combat always starts
    // fresh at Round 1 with the live party, dynamic scene-matched encounter (when planned),
    // hydrated HeroBattleState resources, custom hero/NPC visuals, and pre-claimed seated heroes.
    // Falls back to legacy `/dev/battle/reset` when talking to an older dev host or mock server.
    let reset_payload = if !party_sheets.is_empty()
        || preset_override.is_some()
        || !initial_hero_states.is_empty()
        || !claimed_heroes.is_empty()
        || planned.is_some()
        || !visuals.is_empty()
    {
        let mut body = serde_json::Map::new();
        if let Some(preset) = preset_override {
            body.insert("preset".to_owned(), serde_json::Value::String(preset));
        }
        if !party_sheets.is_empty() {
            body.insert("party".to_owned(), serde_json::Value::Array(party_sheets));
        }
        if !initial_hero_states.is_empty()
            && let Ok(states_val) = serde_json::to_value(&initial_hero_states)
        {
            body.insert("hero_states".to_owned(), states_val);
        }
        if !claimed_heroes.is_empty() {
            body.insert(
                "claimed_heroes".to_owned(),
                serde_json::Value::Array(
                    claimed_heroes
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
        }
        if let Some(plan) = &planned {
            body.insert("encounter".to_owned(), plan.wire_encounter.clone());
        }
        if !visuals.is_empty()
            && let Ok(visuals_val) = serde_json::to_value(&visuals)
        {
            body.insert("visuals".to_owned(), visuals_val);
        }
        Some(serde_json::to_vec(&serde_json::Value::Object(body)).unwrap_or_default())
    } else {
        None
    };
    let host_grant = host_grant_header(app, &resolved_level);
    let grant_header = host_grant
        .as_deref()
        .map(|token| (BATTLE_SEAT_GRANT_HEADER, token));
    let launch_path = format!("/battle/launch/{resolved_level}");
    let (mut launch_status, mut launch_body) = http_exchange(
        &battle_url,
        "POST",
        &launch_path,
        reset_payload.as_deref(),
        grant_header,
    )
    .await?;
    if matches!(launch_status, 404 | 405) {
        let reset_path = format!("/dev/battle/reset?level={resolved_level}");
        (launch_status, launch_body) = http_exchange(
            &battle_url,
            "POST",
            &reset_path,
            reset_payload.as_deref(),
            grant_header,
        )
        .await?;
    }
    let _ = ensure_http_ok(launch_status, launch_body)?;

    // Fetch initial BattleView to discover hero actor ids for seated players.
    let state_path = format!("/battle/state/{resolved_level}");
    let (state_status, state_body) =
        http_exchange(&battle_url, "GET", &state_path, None, grant_header).await?;
    let state_body = ensure_http_ok(state_status, state_body)?;
    let snapshot: BattleSnapshot = serde_json::from_str(&state_body)
        .map_err(|error| BattleSessionError::BadPayload(error.to_string()))?;

    let hero_actors: Vec<String> = snapshot
        .combatants
        .iter()
        .filter(|c| c.side == "heroes")
        .map(|c| c.id.clone())
        .collect();
    let seat_actors = if !seated_hero_ids.is_empty() {
        let mut mapped = BTreeMap::new();
        for (seat, hero_id) in &seated_hero_ids {
            if hero_actors.iter().any(|actor| actor == hero_id) {
                mapped.insert(*seat, hero_id.clone());
            }
        }
        if mapped.is_empty() {
            let seat_numbers: Vec<u64> = seated_hero_ids.keys().copied().collect();
            assign_seat_actors(&seat_numbers, &hero_actors)
        } else {
            mapped
        }
    } else {
        let seat_numbers: Vec<u64> = (1..=6).collect();
        assign_seat_actors(&seat_numbers, &hero_actors)
    };

    let tv_battle = ActiveBattle {
        level: resolved_level.clone(),
        title: title.clone(),
        // Empty URL instructs TV and phones to use same-origin proxied `/battle` and `/hand`
        // routes on `df-table`, so real LAN and HTTPS tunnel phones never reach `127.0.0.1:7892`.
        battle_url: String::new(),
        actor_id: None,
        encounter_id: request.encounter_id.clone(),
        preset: request.preset.clone(),
        ..ActiveBattle::default()
    };

    crate::playground::apply_scene_changes(
        app,
        vec![SceneChange::ActiveBattle {
            battle: tv_battle.clone(),
        }],
    )
    .await
    .map_err(|error| BattleSessionError::Scene(format!("{error:?}")))?;

    // Load persisted per-level spend high-water marks so repeated battles and host restarts
    // never re-bill earlier spend records (`ALPHA-159`).
    load_spend_watermarks_once(app).await;
    let (billed_spend_ids, last_billed_id) =
        app.battle_session().spend_cursor_for_level(&resolved_level);

    // Push the live session pool budget, enforcement state, and dynamic profit margin to
    // df-battle-host before combat starts so paid finisher/narration/music calls enforce the pool.
    push_battle_pool_budget(
        app,
        &battle_url,
        &resolved_level,
        (last_billed_id > 0).then_some(last_billed_id),
    )
    .await;

    let app_for_watch = Arc::clone(app);
    let level_for_watch = resolved_level.clone();
    let url_for_watch = battle_url.clone();
    let encounter_for_watch = request.encounter_id.clone();
    let billed_for_watch = Arc::clone(&billed_spend_ids);
    let watch_handle = tokio::spawn(async move {
        watch_battle_until_end(
            app_for_watch,
            url_for_watch,
            level_for_watch,
            encounter_for_watch,
            tracked_heroes,
            billed_for_watch,
        )
        .await;
    })
    .abort_handle();

    {
        let mut guard = app.battle_session().lock_inner();
        if let Some(previous) = guard.watcher.take() {
            previous.abort();
        }
        guard.active = Some(ActiveSession {
            battle: tv_battle,
            upstream_url: battle_url.clone(),
            seat_actors: seat_actors.clone(),
            billed_spend_ids,
        });
        guard.watcher = Some(watch_handle);
    }

    app.announce_change();
    let claimed_label = if claimed_heroes.is_empty() {
        "-".to_owned()
    } else {
        claimed_heroes.join(",")
    };
    app.record_line_and_echo(format!(
        "BATTLE launched level={level} encounter={} url={battle_url} seats={} \
         claimed={claimed_label}",
        request.encounter_id.as_deref().unwrap_or("-"),
        seat_actors.len()
    ));

    Ok(app.battle_session().status())
}

/// Resolves an optional caller-supplied scene alias (`"church"`, `"barn"`, or a concrete level
/// id), encounter preset key, and banner title into a [`LaunchBattleRequest`].
///
/// Uses clean explicit defaults ([`CHURCH_LEVEL_ID`], [`DEFAULT_BATTLE_PRESET`],
/// [`DEFAULT_BATTLE_TITLE`]) with zero keyword/word-list matching on room prose.
pub fn resolve_quick_battle_request(
    scene: Option<&str>,
    preset: Option<&str>,
    title: Option<&str>,
) -> LaunchBattleRequest {
    let level = match scene.map(str::trim).filter(|s| !s.is_empty()) {
        Some("barn") => BARN_LEVEL_ID.to_owned(),
        Some("church") | None => CHURCH_LEVEL_ID.to_owned(),
        Some(other) => other.to_owned(),
    };
    let preset = preset
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BATTLE_PRESET)
        .to_owned();
    let title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BATTLE_TITLE)
        .to_owned();
    LaunchBattleRequest {
        level,
        title: Some(title),
        encounter_id: None,
        battle_url: None,
        preset: Some(preset),
    }
}

struct LaunchSlot<'a>(&'a BattleSession);

impl Drop for LaunchSlot<'_> {
    fn drop(&mut self) {
        self.0.lock_inner().launching = false;
    }
}

/// Launches a live 3D battle via [`resolve_quick_battle_request`] and [`launch_battle`],
/// refusing duplicate launches with [`BattleSessionError::AlreadyActive`] and optionally recording
/// an opening narration/transcript beat once the battle activates.
///
/// When `preset` is omitted, plans a scene-matched SRD 5.2.1 encounter via the bounded Storyteller
/// judge (`judge_encounter_spec`) or deterministic `WorldAtlas` room-occupant fallback so the 3D
/// battlefield spawns the actual foes and allies in the room.
pub async fn launch_quick_battle(
    app: &Arc<AppState>,
    scene: Option<&str>,
    preset: Option<&str>,
    title: Option<&str>,
    opening_beat: Option<&str>,
) -> Result<BattleStatusReply, BattleSessionError> {
    {
        let mut guard = app.battle_session().lock_inner();
        if guard.active.is_some() || guard.launching {
            return Err(BattleSessionError::AlreadyActive);
        }
        guard.launching = true;
    }
    let _slot = LaunchSlot(app.battle_session());

    let explicit_scene = scene.map(str::trim).filter(|s| !s.is_empty());
    let explicit_preset = preset.map(str::trim).filter(|s| !s.is_empty());
    let explicit_title = title.map(str::trim).filter(|s| !s.is_empty());

    let planned = if explicit_preset.is_none() {
        let atlas = app.narrative().atlas_snapshot();
        let (party_sheets, _, _, _) = gather_seated_party(app).await;
        let spec = match judge_encounter_spec(app, &party_sheets, atlas.as_ref()).await {
            Some(judged) => Some(judged),
            None => fallback_encounter_from_atlas(atlas.as_ref()),
        };
        spec.map(|s| compile_planned_encounter(&s))
    } else {
        None
    };

    let mut request = resolve_quick_battle_request(explicit_scene, explicit_preset, explicit_title);
    if let Some(plan) = &planned {
        if explicit_scene.is_none() {
            request.level = plan.preferred_level.clone();
        }
        if explicit_title.is_none() {
            request.title = Some(plan.title.clone());
        }
        request.preset = None;
    }

    let reply = launch_battle_with_plan(app, request, planned).await?;
    if let Some(beat) = opening_beat.map(str::trim).filter(|s| !s.is_empty()) {
        app.seats().hear(None, beat);
        app.announce_change();
    }
    Ok(reply)
}

pub(super) fn assign_seat_actors(seats: &[u64], hero_actors: &[String]) -> BTreeMap<u64, String> {
    let mut map = BTreeMap::new();
    for (index, &seat) in seats.iter().enumerate() {
        if let Some(actor) = hero_actors.get(index).or_else(|| hero_actors.first()) {
            map.insert(seat, actor.clone());
        }
    }
    map
}

pub(super) fn humanize_level(level: &str) -> String {
    let mut out = String::with_capacity(level.len());
    for (index, word) in level
        .split(['_', '-'])
        .filter(|w| !w.is_empty())
        .enumerate()
    {
        if index > 0 {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        "Tactical Battle".to_owned()
    } else {
        out
    }
}
