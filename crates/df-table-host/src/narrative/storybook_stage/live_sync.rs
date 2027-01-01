//! Live Storybook Stage orchestration: executes Lua director [`RoleplayCommand`]s, constructs
//! host snapshots for `director.handle_event`, projects seated heroes + present NPCs onto the
//! live TV stage, and kicks off bounded background expression generation and 1-hop POV pre-warming.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use df_knowledge::memory::EmotionalTone;
use df_playground::look::wire::ControlValue;
use df_roleplay_script::{
    DirectorHookInput, DirectorHookKind, RoleplayActorView, RoleplayClockView, RoleplayCommand,
    RoleplayEvent, RoleplayHostSnapshot, RoleplayLocationView,
};

use super::canvas_sync::sync_storybook_stage_to_canvas;
use super::css_sync::{show_stage_nameplates_enabled, sync_scene_lighting_css};
use super::disguise::{
    is_actor_disguised, normalize_actor_key, visual_condition_indicates_disguise,
};
use super::layout::{
    filter_transparent_sprite_str, load_expression_manifests,
    resolve_storybook_stage_with_lua_and_manifests,
};
use super::types::{
    LISTENER_STAGE_Y, SINGLE_ACTOR_CENTER_X, StagedActorInput, StagedFigurePlacement,
    StorybookStagePlan, clamp_stage_percent, compute_character_scale_pct, normalize_facing,
    normalize_scale_pct, normalize_stage_layer, npc_actor_key, resolve_figure_scale,
};
use crate::creation::expressions::{
    EXPRESSION_TALKING_KEY, ExpressionManifest, ExpressionSetStatus, hero_actor_key,
};
use crate::media_library::media_directory;
use crate::narrative::MusicMood;
use crate::narrative::prewarm::{
    PrewarmPlateKey, lighting_band_for_location, lookahead_lighting_bands,
};
use crate::narrative::scene_plate::scene_visual_strategy_from_env;
use crate::narrative::story_spine::{LocationLightingMode, StorySpineState};
use crate::narrative::turn_loop::SceneNpc;
use crate::state::AppState;

/// Executes typed [`RoleplayCommand`] directives emitted by Lua's `director.handle_event`.
///
/// Collects all [`RoleplayCommand::StageFigure`] commands into a [`StorybookStagePlan`] and
/// projects them onto the live canvas via [`sync_storybook_stage_to_canvas`], while recording
/// concise `ROLEPLAY cmd ...` trace lines for backdrop, prewarm, clock, emotion, pacing, and
/// tempo directives.
pub(crate) async fn execute_roleplay_commands(
    app: &Arc<AppState>,
    location_id: &str,
    pov_id: &str,
    commands: &[RoleplayCommand],
) {
    let empty_disguised = BTreeSet::new();
    execute_roleplay_commands_with_actors(
        app,
        location_id,
        pov_id,
        commands,
        &[],
        &empty_disguised,
    )
    .await;
}

async fn execute_roleplay_commands_with_actors(
    app: &Arc<AppState>,
    location_id: &str,
    pov_id: &str,
    commands: &[RoleplayCommand],
    actors: &[StagedActorInput],
    disguised_actors: &BTreeSet<String>,
) {
    let media_dir = media_directory(app.playground().files());
    let actor_meta: BTreeMap<&str, (u16, Option<String>)> = actors
        .iter()
        .map(|actor| {
            (
                actor.actor_key.as_str(),
                (
                    normalize_scale_pct(actor.scale_pct),
                    actor.player_label.clone(),
                ),
            )
        })
        .collect();
    let allowed_actor_keys: BTreeSet<&str> = actors
        .iter()
        .map(|actor| actor.actor_key.as_str())
        .collect();
    let mut figures = Vec::new();
    let mut effective_location = location_id.to_owned();
    let mut effective_pov = pov_id.to_owned();
    let mut saw_clear_stale = false;
    let mut keep_actor_keys_filter: Option<BTreeSet<String>> = None;

    for command in commands {
        match command {
            RoleplayCommand::StageFigure {
                actor_key,
                display_name,
                picture,
                mood,
                speaking,
                facing,
                x_percent,
                y_percent,
                scale,
                z_index,
                layer,
            } => {
                // Never stage a departed NPC that is absent from the authoritative active cast
                // (`V-ART03`).
                if !allowed_actor_keys.is_empty()
                    && !allowed_actor_keys.contains(actor_key.as_str())
                {
                    continue;
                }
                let normalized_picture =
                    filter_transparent_sprite_str(&media_dir, picture.as_deref());
                let (scale_pct, player_label) = actor_meta
                    .get(actor_key.as_str())
                    .cloned()
                    .unwrap_or((100, None));
                let clamped_scale = resolve_figure_scale(*scale, *speaking, scale_pct);
                let disguised = disguised_actors.contains(&normalize_actor_key(actor_key))
                    || is_actor_disguised(actor_key);
                figures.push(StagedFigurePlacement {
                    actor_key: actor_key.clone(),
                    display_name: display_name.clone(),
                    picture: normalized_picture,
                    mood: mood.trim().to_ascii_lowercase(),
                    speaking: *speaking,
                    facing: normalize_facing(facing),
                    x_percent: clamp_stage_percent(*x_percent, SINGLE_ACTOR_CENTER_X),
                    y_percent: clamp_stage_percent(*y_percent, LISTENER_STAGE_Y),
                    scale: clamped_scale,
                    scale_pct,
                    z_index: *z_index,
                    layer: normalize_stage_layer(layer),
                    player_label,
                    disguised,
                });
            }
            RoleplayCommand::ClearStaleFigures { keep_actor_keys } => {
                saw_clear_stale = true;
                keep_actor_keys_filter = Some(keep_actor_keys.iter().cloned().collect());
            }
            RoleplayCommand::SetBackdrop {
                location_id: cmd_loc,
                pov_id: cmd_pov,
                lighting_band,
                render_if_missing,
                strategy,
            } => {
                if !cmd_loc.trim().is_empty() {
                    effective_location.clone_from(cmd_loc);
                }
                if !cmd_pov.trim().is_empty() {
                    effective_pov.clone_from(cmd_pov);
                }
                app.record_line(format!(
                    "ROLEPLAY cmd set_backdrop location={cmd_loc} pov={cmd_pov} \
                     lighting={lighting_band} render_if_missing={render_if_missing} \
                     strategy={strategy}"
                ));
            }
            RoleplayCommand::Prewarm {
                locations,
                actors,
                bosses,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd prewarm locations={} actors={} bosses={}",
                    locations.len(),
                    actors.len(),
                    bosses.len()
                ));
            }
            RoleplayCommand::AdvanceClock { minutes } => {
                app.record_line(format!("ROLEPLAY cmd advance_clock minutes={minutes}"));
            }
            RoleplayCommand::SetEmotion {
                actor_key,
                emotion,
                reason,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd set_emotion actor={actor_key} emotion={emotion} reason={reason}"
                ));
            }
            RoleplayCommand::EmitPacing {
                force_obstacle_resolution,
                inject_world_move,
                settle_emotions,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd emit_pacing force_obstacle={force_obstacle_resolution} \
                     world_move={inject_world_move} settle_emotions={settle_emotions}"
                ));
            }
            RoleplayCommand::CueTempo {
                intensity_hint,
                lighting_hint,
                note,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd cue_tempo intensity={} lighting={} note={}",
                    intensity_hint.as_deref().unwrap_or("none"),
                    lighting_hint.as_deref().unwrap_or("none"),
                    note.as_deref().unwrap_or("none"),
                ));
            }
            RoleplayCommand::SpawnBattleView(_)
            | RoleplayCommand::TransitionBattleView { .. }
            | RoleplayCommand::ConfigureBattleView(_) => {
                crate::battle_session::view_control::execute_lua_battle_commands(
                    app,
                    std::slice::from_ref(command),
                )
                .await;
            }
            RoleplayCommand::Log { .. } => {}
        }
    }

    if let Some(keep_set) = keep_actor_keys_filter {
        figures.retain(|fig| keep_set.contains(&fig.actor_key));
    }

    if !figures.is_empty() || saw_clear_stale || !actors.is_empty() {
        let plan = StorybookStagePlan {
            location_id: effective_location,
            pov_id: effective_pov,
            figures,
        };
        sync_storybook_stage_to_canvas(app, &plan).await;
    }
}

fn build_actor_view(
    media_dir: &Path,
    actor: &StagedActorInput,
    manifest: Option<&ExpressionManifest>,
    location_id: &str,
    spine: &StorySpineState,
) -> RoleplayActorView {
    let mut ready_emotions = Vec::new();
    let mut has_talking_frames = false;
    let mut pose_map = BTreeMap::new();

    if let Some(entry) = manifest {
        for (key, set) in &entry.sets {
            if set.status != ExpressionSetStatus::Ready || set.frames.is_empty() {
                continue;
            }
            let valid_frames: Vec<String> = set
                .frames
                .iter()
                .filter_map(|frame| filter_transparent_sprite_str(media_dir, Some(frame.as_str())))
                .collect();
            if valid_frames.is_empty() {
                continue;
            }
            if key.as_str() == EXPRESSION_TALKING_KEY {
                has_talking_frames = true;
            } else {
                ready_emotions.push(key.clone());
            }
            pose_map.insert(key.clone(), valid_frames);
        }
    }

    let role = if actor.is_party_hero {
        "hero".to_owned()
    } else {
        spine
            .cast_schedule
            .iter()
            .find(|entry| {
                entry.actor_id.eq_ignore_ascii_case(&actor.actor_key)
                    || entry.display_name.eq_ignore_ascii_case(&actor.display_name)
            })
            .map_or_else(|| "neutral".to_owned(), |entry| entry.role.key().to_owned())
    };

    RoleplayActorView {
        actor_key: actor.actor_key.clone(),
        display_name: actor.display_name.clone(),
        is_party_hero: actor.is_party_hero,
        location_id: location_id.to_owned(),
        role,
        dominant_emotion: actor.dominant_emotion.clone(),
        speaking: actor.speaking,
        speech_beat: actor.speech_beat,
        from_minute: None,
        until_minute: None,
        next_location_id: None,
        ready_emotions,
        has_talking_frames,
        fallback_picture: filter_transparent_sprite_str(
            media_dir,
            actor.fallback_picture.as_deref(),
        ),
        layer: if actor.layer.eq_ignore_ascii_case("background") && !actor.is_party_hero {
            "background".to_owned()
        } else {
            "foreground".to_owned()
        },
        damage_state: if actor.damage_state.trim().is_empty() {
            "none".to_owned()
        } else {
            actor.damage_state.clone()
        },
        pose_map,
    }
}

fn build_host_snapshot(
    app: &Arc<AppState>,
    spine: &StorySpineState,
    location_id: &str,
    pov_id: &str,
    actors: &[StagedActorInput],
    manifests: &BTreeMap<String, Option<ExpressionManifest>>,
) -> RoleplayHostSnapshot {
    let clock = &spine.world_clock;
    let timestamp = clock.timestamp();
    let total_minutes = u64::from(clock.day.saturating_sub(1))
        .saturating_mul(1_440)
        .saturating_add(u64::from(clock.hour % 24) * 60)
        .saturating_add(u64::from(clock.minute % 60));
    let clock_view = RoleplayClockView {
        day: clock.day.max(1),
        hour: clock.hour % 24,
        minute: clock.minute % 60,
        total_minutes,
        period: clock.period.key().to_owned(),
    };

    let locations: Vec<RoleplayLocationView> = spine
        .location_plans
        .iter()
        .map(|plan| {
            let first_pov = plan
                .povs
                .first()
                .map_or_else(|| pov_id.to_owned(), |pov| pov.pov_id.clone());
            RoleplayLocationView {
                location_id: plan.location_id.clone(),
                name: plan.name.clone(),
                pov_id: first_pov,
                lighting_mode: plan.lighting_mode.key().to_owned(),
                style_anchor: plan.style_anchor.clone(),
                adjacent_locations: plan.adjacent_locations.clone(),
                povs: plan.povs.iter().map(|pov| pov.pov_id.clone()).collect(),
            }
        })
        .collect();

    let current_location = locations
        .iter()
        .find(|loc| loc.location_id.eq_ignore_ascii_case(location_id))
        .cloned()
        .map_or_else(
            || RoleplayLocationView {
                location_id: location_id.to_owned(),
                name: location_id.to_owned(),
                pov_id: pov_id.to_owned(),
                lighting_mode: LocationLightingMode::OutdoorWindowed.key().to_owned(),
                style_anchor: String::new(),
                adjacent_locations: Vec::new(),
                povs: vec![pov_id.to_owned()],
            },
            |mut loc| {
                loc.location_id = location_id.to_owned();
                loc.pov_id = pov_id.to_owned();
                loc
            },
        );

    let media_dir = media_directory(app.playground().files());
    let mut party = Vec::new();
    let mut npcs = Vec::new();
    for actor in actors {
        let manifest = manifests
            .get(actor.actor_key.as_str())
            .and_then(Option::as_ref);
        let view = build_actor_view(&media_dir, actor, manifest, location_id, spine);
        if actor.is_party_hero {
            party.push(view);
        } else {
            npcs.push(view);
        }
    }

    let registry = app.narrative().prewarm_scheduler(app).registry_snapshot();
    let mut cached_povs_set = BTreeSet::new();
    for plan in &spine.location_plans {
        let bands = lookahead_lighting_bands(plan.lighting_mode, timestamp);
        for pov in &plan.povs {
            for band in &bands {
                let key = PrewarmPlateKey::with_band(&plan.location_id, &pov.pov_id, band);
                if registry.contains(&key) {
                    cached_povs_set.insert(format!("{}:{}:{band}", plan.location_id, pov.pov_id));
                }
            }
        }
    }
    let current_mode = spine
        .location_plan(location_id)
        .map_or(LocationLightingMode::OutdoorWindowed, |p| p.lighting_mode);
    let current_band = lighting_band_for_location(current_mode, timestamp);
    if registry.contains(&PrewarmPlateKey::with_band(
        location_id,
        pov_id,
        current_band,
    )) {
        cached_povs_set.insert(format!("{location_id}:{pov_id}:{current_band}"));
    }

    RoleplayHostSnapshot {
        clock: clock_view,
        current_location,
        locations,
        party,
        npcs,
        cached_povs: cached_povs_set.into_iter().collect(),
        configured_strategy: Some(scene_visual_strategy_from_env().key().to_owned()),
        turns_in_room: spine.pacing.turns_in_current_place,
        obstacle_checks: spine.pacing.checks_on_current_obstacle,
        obstacle_turns: spine.pacing.turns_on_current_obstacle,
        turns_since_world_move: 0,
        turns_since_emotion_shift: 0,
    }
}

#[must_use]
const fn emotional_tone_to_expression_key(tone: EmotionalTone) -> &'static str {
    match tone {
        EmotionalTone::Calm => "trust",
        EmotionalTone::Warm => "affection",
        EmotionalTone::Amused => "amusement",
        EmotionalTone::Hopeful => "joy",
        EmotionalTone::Guarded | EmotionalTone::Anxious | EmotionalTone::Frightened => "fear",
        EmotionalTone::Weary | EmotionalTone::Grieving | EmotionalTone::Remorseful => "sadness",
        EmotionalTone::Bitter | EmotionalTone::Angry | EmotionalTone::Furious => "irritation",
        EmotionalTone::Awestruck => "surprise",
        EmotionalTone::Conflicted => "embarrassment",
        EmotionalTone::Defiant => "pride",
    }
}

#[must_use]
const fn scene_mood_fallback_expression(
    base_tone: EmotionalTone,
    scene_mood: Option<MusicMood>,
    is_hero: bool,
) -> &'static str {
    if matches!(base_tone, EmotionalTone::Calm) {
        match scene_mood {
            Some(MusicMood::Danger | MusicMood::CombatStart | MusicMood::Tension) => return "fear",
            Some(MusicMood::Mystery) if is_hero => return "surprise",
            Some(MusicMood::Victory) if is_hero => return "joy",
            _ => {}
        }
    }
    emotional_tone_to_expression_key(base_tone)
}

/// Resolves and projects the live Storybook Stage (seated party heroes + present `scene_npcs`)
/// onto `app`'s live [`Canvas`] and triggers bounded 1-hop POV pre-warming when
/// `StorySpineState::location_plans` is populated.
///
/// Only active when [`crate::narrative::scene_plate::scene_visual_strategy_from_env`] selects
/// [`crate::narrative::scene_plate::SceneVisualStrategy::Composition`]. Under
/// `FullScreenReference`, returns immediately so B-tier full-screen scene plate behavior stays
/// completely unchanged.
pub(in crate::narrative) async fn sync_live_storybook_stage(
    app: &Arc<AppState>,
    location_id: &str,
    fallback_pov_id: &str,
    scene_npcs: &[SceneNpc],
    speaking_npc_name: Option<&str>,
    speech_beat: usize,
    scene_mood: Option<MusicMood>,
) {
    if !scene_visual_strategy_from_env().is_composition() {
        return;
    }

    struct SeatedHeroInfo {
        seat: u64,
        hero_id: u64,
        hero_name: String,
        player_name: String,
        scale_pct: u16,
    }

    let seated_heroes: Vec<SeatedHeroInfo> = {
        match app.seats().open().await {
            Ok(mut open) => {
                let books = open.books();
                let mut seated = books.records().to_vec();
                seated.sort_by_key(|record| record.seat);
                let mut rows = Vec::new();
                for record in seated {
                    let Some(hero_id) = record.hero else {
                        continue;
                    };
                    let Some(hero) = books.hero(hero_id) else {
                        continue;
                    };
                    let height_inches = hero
                        .look
                        .as_ref()
                        .and_then(|look| look.values.get("height"))
                        .and_then(|value| match value {
                            ControlValue::Number(inches) => Some(*inches),
                            ControlValue::Choice(text) => text.trim().parse::<u32>().ok(),
                        });
                    let scale_pct = compute_character_scale_pct(&hero.species, height_inches);
                    rows.push(SeatedHeroInfo {
                        seat: record.seat,
                        hero_id,
                        hero_name: hero.name.clone(),
                        player_name: record.name.clone(),
                        scale_pct,
                    });
                }
                rows
            }
            Err(_) => Vec::new(),
        }
    };

    let media_dir = media_directory(app.playground().files());
    let _atlas = app.narrative().atlas_snapshot();

    let (hero_states, npc_emotions): (Vec<(&'static str, bool)>, Vec<&'static str>) =
        app.narrative().with_v2_ref(app, |v2| {
            let graph = v2.memory.graph();
            let heroes = seated_heroes
                .iter()
                .map(|info| {
                    let seat_entity_id = format!("hero:seat_{}", info.seat);
                    let card = graph.entity(&seat_entity_id).or_else(|| {
                        graph
                            .resolve_entity_id(&info.hero_name)
                            .and_then(|id| graph.entity(id))
                    });
                    let base_tone = card.map_or(EmotionalTone::Calm, |entry| {
                        entry.emotional_state.primary_emotion
                    });
                    let emotion = scene_mood_fallback_expression(base_tone, scene_mood, true);
                    let actor_key = hero_actor_key(info.hero_id);
                    let disguised = is_actor_disguised(&actor_key)
                        || card
                            .and_then(|entry| entry.visual_condition.as_deref())
                            .is_some_and(visual_condition_indicates_disguise);
                    (emotion, disguised)
                })
                .collect();
            let npcs = scene_npcs
                .iter()
                .map(|npc| {
                    let card = graph
                        .resolve_entity_id(&npc.name)
                        .and_then(|id| graph.entity(id));
                    let base_tone = card.map_or(EmotionalTone::Calm, |entry| {
                        entry.emotional_state.primary_emotion
                    });
                    scene_mood_fallback_expression(base_tone, scene_mood, false)
                })
                .collect();
            (heroes, npcs)
        });

    let lua_runtime = app.narrative().lua_runtime();
    let show_nameplates = show_stage_nameplates_enabled(lua_runtime.as_ref());
    let mut actors = Vec::with_capacity(seated_heroes.len().saturating_add(scene_npcs.len()));
    let mut disguised_actors = BTreeSet::new();

    for (info, (emotion, disguised)) in seated_heroes.into_iter().zip(hero_states) {
        // Never stage opaque studio-backdrop `ready-*.png` / `portrait-*.png` rectangles as
        // full-body cutouts; only chroma-keyed transparent sprites from `ExpressionManifest`
        // render on the TV stage (otherwise the clean silhouette card renders while expressions
        // finish generating).
        let fallback_picture = None;
        let display_name = if info.hero_name.trim().is_empty() {
            format!("Hero {}", info.hero_id)
        } else {
            info.hero_name
        };
        let player_trim = info.player_name.trim();
        let player_label = if !show_nameplates {
            None
        } else if !player_trim.is_empty() && !player_trim.eq_ignore_ascii_case(display_name.trim())
        {
            Some(format!("{display_name} ({player_trim})"))
        } else {
            Some(display_name.clone())
        };
        let actor_key = hero_actor_key(info.hero_id);
        if disguised {
            disguised_actors.insert(normalize_actor_key(&actor_key));
        }
        actors.push(StagedActorInput {
            actor_key,
            display_name,
            dominant_emotion: emotion.to_owned(),
            speaking: false,
            speech_beat,
            fallback_picture,
            is_party_hero: true,
            layer: "foreground".to_owned(),
            damage_state: "none".to_owned(),
            scale_pct: info.scale_pct,
            player_label,
        });
    }

    let mut seen_npc_keys = BTreeSet::new();
    for (npc, emotion) in scene_npcs.iter().zip(npc_emotions) {
        if npc.name.trim().is_empty() {
            continue;
        }
        let actor_key = npc_actor_key(&npc.name);
        if !seen_npc_keys.insert(actor_key.clone()) {
            continue;
        }
        let speaking = speaking_npc_name
            .is_some_and(|speaker| speaker.trim().eq_ignore_ascii_case(npc.name.trim()));
        // Never stage opaque rectangular `npc-portrait-session-*` headshots as full-body cutouts;
        // only transparent green-screen full-body sprites from `ExpressionManifest` render as
        // figures (otherwise the clean silhouette card renders while `npc_conjure` builds).
        let fallback_picture = None;
        actors.push(StagedActorInput {
            actor_key,
            display_name: npc.name.clone(),
            dominant_emotion: emotion.to_owned(),
            speaking,
            speech_beat,
            fallback_picture,
            is_party_hero: false,
            layer: if speaking {
                "foreground".to_owned()
            } else {
                npc.stage_layer.as_str().to_owned()
            },
            damage_state: npc.damage_state.as_str().to_owned(),
            scale_pct: 100,
            player_label: None,
        });
    }

    let spine = app.narrative().spine_snapshot();
    let pov_id = spine
        .location_plan(location_id)
        .and_then(|plan| plan.povs.first())
        .map_or(fallback_pov_id, |pov| pov.pov_id.as_str());

    let manifests = load_expression_manifests(app.players_dir(), &actors);
    let snapshot = build_host_snapshot(app, &spine, location_id, pov_id, &actors, &manifests);
    let active_speaker = actors
        .iter()
        .find(|actor| actor.speaking)
        .map(|actor| actor.actor_key.clone());
    let event_kind = if spine.pacing.turns_in_current_place == 0 && speaking_npc_name.is_none() {
        "scene_open"
    } else {
        "turn"
    };
    let event = RoleplayEvent {
        kind: event_kind.to_owned(),
        turn_index: u64::from(spine.pacing.turns_in_current_place),
        location_id: location_id.to_owned(),
        pov_id: pov_id.to_owned(),
        room_changed: spine.pacing.turns_in_current_place == 0,
        pov_changed: false,
        lighting_changed: false,
        room_dirty: false,
        turn_render_requested: false,
        requested_time_advance_min: 0,
        active_speaker,
        payload: serde_json::json!({
            "actor_count": actors.len(),
            "speaking_npc": speaking_npc_name,
            "speech_beat": speech_beat,
        }),
    };

    let dispatched_stage = lua_runtime
        .dispatch_event(Some(app.as_ref()), &event, snapshot)
        .filter(|dispatch| {
            dispatch.commands.iter().any(|cmd| {
                matches!(
                    cmd,
                    RoleplayCommand::StageFigure { .. } | RoleplayCommand::ClearStaleFigures { .. }
                )
            })
        });

    sync_scene_lighting_css(lua_runtime.as_ref(), &spine, location_id);

    if let Some(dispatch) = dispatched_stage {
        execute_roleplay_commands_with_actors(
            app,
            location_id,
            pov_id,
            &dispatch.commands,
            &actors,
            &disguised_actors,
        )
        .await;
    } else {
        let world_minute = u64::from(spine.world_clock.day.saturating_sub(1))
            .saturating_mul(1_440)
            .saturating_add(u64::from(spine.world_clock.hour % 24) * 60)
            .saturating_add(u64::from(spine.world_clock.minute % 60));
        let hook_input = DirectorHookInput {
            location_id: location_id.to_owned(),
            pov_id: pov_id.to_owned(),
            turn_index: 0,
            world_minute,
            payload: serde_json::json!({
                "actor_count": actors.len(),
                "speaking_npc": speaking_npc_name,
                "speech_beat": speech_beat,
            }),
        };
        let hook_output = lua_runtime.run_director_hook(
            Some(app.as_ref()),
            DirectorHookKind::PostTurn,
            &hook_input,
        );
        let effective_pov = hook_output
            .as_ref()
            .and_then(|output| output.pov_override.as_deref())
            .map(str::trim)
            .filter(|pov| !pov.is_empty())
            .unwrap_or(pov_id);

        let mut plan = resolve_storybook_stage_with_lua_and_manifests(
            location_id,
            effective_pov,
            &actors,
            &manifests,
            lua_runtime.as_ref(),
            Some(app.as_ref()),
        );
        for fig in &mut plan.figures {
            if disguised_actors.contains(&normalize_actor_key(&fig.actor_key)) {
                fig.disguised = true;
            }
        }
        sync_storybook_stage_to_canvas(app, &plan).await;
    }

    // Kick off background expression generation for any seated hero or staged NPC that does not
    // yet have a ready transparent cutout manifest (strictly during active roleplay).
    if app.narrative().world_clock_phase().is_running()
        && let Some(look) = app.look()
    {
        let expressions = look.expressions_pipeline();
        if expressions.is_enabled() {
            for actor in &actors {
                let has_ready = manifests
                    .get(actor.actor_key.as_str())
                    .and_then(Option::as_ref)
                    .is_some_and(|m| {
                        m.sets.values().any(|s| {
                            s.status == ExpressionSetStatus::Ready
                                && s.frames.iter().any(|frame| {
                                    filter_transparent_sprite_str(&media_dir, Some(frame.as_str()))
                                        .is_some()
                                })
                        })
                    });
                if has_ready {
                    continue;
                }
                if actor.is_party_hero {
                    if let Some(hero_id) = actor
                        .actor_key
                        .strip_prefix("hero-")
                        .and_then(|raw| raw.parse::<u64>().ok())
                    {
                        let _ = expressions.trigger_for_hero(app, hero_id).await;
                    }
                    continue;
                }
                let visual_brief = spine
                    .cast_schedule
                    .iter()
                    .find(|e| {
                        e.actor_id.eq_ignore_ascii_case(&actor.actor_key)
                            || e.display_name.eq_ignore_ascii_case(&actor.display_name)
                    })
                    .map(|e| e.visual_brief.clone())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        scene_npcs
                            .iter()
                            .find(|n| n.name.eq_ignore_ascii_case(&actor.display_name))
                            .map(|n| n.look.clone())
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or_else(|| actor.display_name.clone());
                let _ = expressions
                    .trigger_for_npc_in_scene(
                        app,
                        actor.actor_key.clone(),
                        actor.display_name.clone(),
                        visual_brief,
                        actor.dominant_emotion.clone(),
                    )
                    .await;
            }
        }
    }

    if !spine.location_plans.is_empty() {
        let scheduler = app.narrative().prewarm_scheduler(app);
        scheduler.schedule_for_location(app, &spine, location_id, spine.world_clock.timestamp());
    }
}
