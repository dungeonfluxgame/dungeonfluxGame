//! Continuity-aware scene plate, clock refresh, and beat-inset rendering triggers.

use crate::narrative::scene_plate::{
    BackgroundPlateOptions, BackgroundPlatePromptInput, BeatInsetPromptInput, BeatInsetRenderSpec,
    CameraShot, ContinuityMode, PlateRenderSpec, PlateSlot, RoomPlatePromptInput,
    TurnPlatePromptInput, UPDATING_SCENE_TITLE, attach_hero_visual_conditions,
    background_plate_cache_key, build_beat_inset_prompt,
    build_composition_background_prompt_with_direction, build_room_plate_prompt_with_context,
    build_turn_plate_prompt_with_context, choose_continuity_base, clock_refresh_continuity_mode,
    collect_seated_hero_visuals, concise_inset_caption, lighting_band_from_clock,
    moving_to_scene_title, next_clock_camera_shot, resolve_cast_sheet_tags,
    resolve_lua_scene_plate_direction, scene_visual_strategy_from_env, select_beat_inset_refs,
    should_break_continuity_for_action, spawn_beat_inset_render, spawn_scene_plate_render,
    spawn_scene_plate_render_for_strategy, spawn_scene_plate_render_with_title,
};
use crate::state::AppState;
use crate::world::atlas::{RoomBlueprint, RoomState};
use std::sync::Arc;
use std::time::Instant;

use super::DmLoopState;
use super::schema::StorytellerTurn;

pub(in crate::narrative) async fn trigger_clock_plate_refresh(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    plate_slot: &Arc<PlateSlot>,
) {
    if app.narrative().visual_mode().is_collage() {
        state.last_clock_refresh_at = Some(Instant::now());
        app.record_line("NARRATIVE plate_skipped reason=collage_mode".to_owned());
        return;
    }
    if app.battle_session().status().active {
        state.last_clock_refresh_at = Some(Instant::now());
        app.record_line_and_echo("NARRATIVE plate_skipped reason=battle_active".to_owned());
        return;
    }
    if scene_visual_strategy_from_env().is_composition() {
        state.last_clock_refresh_at = Some(Instant::now());
        app.record_line("NARRATIVE plate_skipped reason=composition_mode".to_owned());
        return;
    }
    let elapsed_secs = plate_slot
        .elapsed_since_last_plate()
        .map_or(0, |elapsed| elapsed.as_secs());
    state.last_clock_refresh_at = Some(Instant::now());

    let (place_id, place_name, blueprint, room_state, cached_plate) =
        match app.narrative().atlas_snapshot() {
            Some(atlas) => {
                let id = atlas.party_location.clone();
                let node = atlas.current_node();
                (
                    id,
                    node.map_or_else(|| state.current_location.clone(), |n| n.name.clone()),
                    node.and_then(|n| n.room_blueprint.clone()),
                    node.and_then(|n| n.room_state.clone()),
                    node.and_then(|n| n.cached_plate.clone()),
                )
            }
            None => (
                String::new(),
                state.current_location.clone(),
                None,
                None,
                None,
            ),
        };

    let continuity_mode = clock_refresh_continuity_mode(
        room_state.as_ref(),
        !state.scene_npcs.is_empty(),
        !state.hero_visual_conditions.is_empty() || !state.npc_visual_conditions.is_empty(),
    );
    let continuity_base = choose_continuity_base(
        app,
        plate_slot,
        &place_id,
        &place_name,
        cached_plate.as_ref(),
        false,
        continuity_mode,
    );
    let clock_shot = next_clock_camera_shot(state.last_camera_shot, !state.scene_npcs.is_empty());
    let mut heroes = collect_seated_hero_visuals(app).await;
    attach_hero_visual_conditions(&mut heroes, &state.hero_visual_conditions);
    let world_clock = app.narrative().spine_snapshot().world_clock;
    let cast_sheet_tags =
        resolve_cast_sheet_tags(app, &heroes, &state.scene_npcs, continuity_base.is_some());
    let tags_ref = (!cast_sheet_tags.is_empty()).then_some(&cast_sheet_tags);
    let ambient_beat =
        "Subtle ambient continuation of the current scene preserving all room details and people.";
    let prompt = match (&blueprint, &room_state) {
        (Some(bp), Some(rs)) => build_room_plate_prompt_with_context(
            RoomPlatePromptInput {
                place_name: &place_name,
                blueprint: bp,
                room_state: rs,
                visual_beat: ambient_beat,
                heroes: &heroes,
                npc_conditions: &state.npc_visual_conditions,
                editing_base: continuity_base.is_some(),
                camera_shot: clock_shot,
            },
            Some(&world_clock),
            tags_ref,
        ),
        _ => build_turn_plate_prompt_with_context(TurnPlatePromptInput {
            location: &place_name,
            visual_prompt: ambient_beat,
            heroes: &heroes,
            scene_npcs: &state.scene_npcs,
            npc_conditions: &state.npc_visual_conditions,
            editing_base: continuity_base.is_some(),
            camera_shot: clock_shot,
            world_clock: Some(&world_clock),
            cast_sheet_tags: tags_ref,
        }),
    };
    spawn_scene_plate_render(
        Arc::clone(app),
        Arc::clone(plate_slot),
        PlateRenderSpec {
            kind: "clock",
            title_indicator: UPDATING_SCENE_TITLE,
            place_id,
            turn_number: state.turn_number,
            location: place_name,
            prompt,
            heroes,
            scene_npcs: state.scene_npcs.clone(),
            continuity_base,
        },
    );
    state.turns_since_last_plate = 0;
    state.last_camera_shot = Some(clock_shot);
    app.record_line_and_echo(format!(
        "NARRATIVE clock_plate_refresh location={:?} elapsed_secs={elapsed_secs} shot={}",
        state.current_location,
        clock_shot.key()
    ));
}

pub(super) struct TurnPlateContext<'a> {
    pub(super) active_place_id: &'a str,
    pub(super) turn: &'a StorytellerTurn,
    pub(super) location_changed: bool,
    pub(super) cached_plate: Option<&'a crate::world::atlas::CachedPlate>,
    pub(super) room_blueprint: Option<&'a RoomBlueprint>,
    pub(super) room_state: Option<&'a RoomState>,
}

pub(super) async fn trigger_turn_plate_render(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    plate_slot: &Arc<PlateSlot>,
    ctx: TurnPlateContext<'_>,
) {
    let TurnPlateContext {
        active_place_id,
        turn,
        location_changed,
        cached_plate,
        room_blueprint,
        room_state,
    } = ctx;
    let visual_detail = if turn.scene_visual_prompt.is_empty() {
        turn.narration.clone()
    } else {
        turn.scene_visual_prompt.clone()
    };
    let world_clock = app.narrative().spine_snapshot().world_clock;
    let transition_title = location_changed.then(|| moving_to_scene_title(&state.current_location));
    let visual_strategy = scene_visual_strategy_from_env();
    if visual_strategy.is_composition() {
        let lighting_band = lighting_band_from_clock(Some(&world_clock));
        let location_key = if active_place_id.is_empty() {
            state.current_location.as_str()
        } else {
            active_place_id
        };
        let cache_key = background_plate_cache_key(location_key, None, Some(&lighting_band));
        let continuity_base = if location_changed {
            None
        } else {
            choose_continuity_base(
                app,
                plate_slot,
                active_place_id,
                &state.current_location,
                cached_plate,
                false,
                ContinuityMode::PreferAnchor,
            )
        };
        let lua_plate_direction = resolve_lua_scene_plate_direction(
            app,
            location_key,
            &state.current_location,
            Some(&world_clock),
            false,
        );
        // Lock Composition background plates to a stable eye-level establishing tripod shot so
        // staged foreground character cutouts stay spatially planted across turns (`BL-38`).
        let mut prompt = build_composition_background_prompt_with_direction(
            BackgroundPlatePromptInput {
                location: &state.current_location,
                atmosphere: &visual_detail,
                blueprint: room_blueprint,
                room_state,
                camera_shot: CameraShot::EstablishingWide,
                world_clock: Some(&world_clock),
                pov_id: None,
                style_anchor: None,
            },
            lua_plate_direction.as_deref(),
        );
        if continuity_base.is_some() {
            prompt = format!(
                "LOCKED TRIPOD CAMERA CONTINUITY: Keep the exact same camera position, eye-level \
                 perspective, horizon line, floor/ground plane, and architecture from the base \
                 image; update ONLY the lighting, weather, or physical room state so foreground \
                 characters remain firmly planted in place. {prompt}"
            );
        }
        spawn_scene_plate_render_for_strategy(
            Arc::clone(app),
            Arc::clone(plate_slot),
            PlateRenderSpec {
                kind: "turn",
                title_indicator: UPDATING_SCENE_TITLE,
                place_id: active_place_id.to_owned(),
                turn_number: state.turn_number,
                location: state.current_location.clone(),
                prompt,
                heroes: Vec::new(),
                scene_npcs: Vec::new(),
                continuity_base,
            },
            transition_title,
            visual_strategy,
            Some(BackgroundPlateOptions {
                pov_id: None,
                style_anchor: None,
                cache_key,
            }),
        );
        state.turns_since_last_plate = 0;
        state.last_camera_shot = Some(CameraShot::EstablishingWide);
        return;
    }

    let dramatic_state_change = turn
        .room_state_delta
        .as_ref()
        .is_some_and(|delta| !delta.state_changes_added.is_empty());
    let continuity_mode = if should_break_continuity_for_action(
        turn.music_mood,
        turn.camera_shot,
        dramatic_state_change,
    ) {
        ContinuityMode::FreshAction
    } else if dramatic_state_change {
        ContinuityMode::PreferLatest
    } else {
        ContinuityMode::PreferAnchor
    };
    let continuity_base = choose_continuity_base(
        app,
        plate_slot,
        active_place_id,
        &state.current_location,
        cached_plate,
        location_changed,
        continuity_mode,
    );
    let mut heroes = collect_seated_hero_visuals(app).await;
    attach_hero_visual_conditions(&mut heroes, &state.hero_visual_conditions);
    let cast_sheet_tags =
        resolve_cast_sheet_tags(app, &heroes, &state.scene_npcs, continuity_base.is_some());
    let tags_ref = (!cast_sheet_tags.is_empty()).then_some(&cast_sheet_tags);
    let prompt = match (room_blueprint, room_state) {
        (Some(bp), Some(rs)) => build_room_plate_prompt_with_context(
            RoomPlatePromptInput {
                place_name: &state.current_location,
                blueprint: bp,
                room_state: rs,
                visual_beat: &visual_detail,
                heroes: &heroes,
                npc_conditions: &state.npc_visual_conditions,
                editing_base: continuity_base.is_some(),
                camera_shot: turn.camera_shot,
            },
            Some(&world_clock),
            tags_ref,
        ),
        _ => build_turn_plate_prompt_with_context(TurnPlatePromptInput {
            location: &state.current_location,
            visual_prompt: &visual_detail,
            heroes: &heroes,
            scene_npcs: &state.scene_npcs,
            npc_conditions: &state.npc_visual_conditions,
            editing_base: continuity_base.is_some(),
            camera_shot: turn.camera_shot,
            world_clock: Some(&world_clock),
            cast_sheet_tags: tags_ref,
        }),
    };
    spawn_scene_plate_render_with_title(
        Arc::clone(app),
        Arc::clone(plate_slot),
        PlateRenderSpec {
            kind: "turn",
            title_indicator: UPDATING_SCENE_TITLE,
            place_id: active_place_id.to_owned(),
            turn_number: state.turn_number,
            location: state.current_location.clone(),
            prompt,
            heroes,
            scene_npcs: state.scene_npcs.clone(),
            continuity_base,
        },
        transition_title,
    );
    state.turns_since_last_plate = 0;
    state.last_camera_shot = Some(turn.camera_shot);
}

pub(super) struct BeatInsetContext<'a> {
    pub(super) active_place_id: &'a str,
    pub(super) turn: &'a StorytellerTurn,
    pub(super) actor_seat: u64,
    pub(super) speaker_name: Option<&'a str>,
    pub(super) room_blueprint: Option<&'a RoomBlueprint>,
}

pub(super) async fn trigger_beat_inset_render(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    plate_slot: &Arc<PlateSlot>,
    ctx: BeatInsetContext<'_>,
) {
    let BeatInsetContext {
        active_place_id,
        turn,
        actor_seat,
        speaker_name,
        room_blueprint,
    } = ctx;
    let visual_detail = if turn.scene_visual_prompt.trim().is_empty() {
        turn.narration.as_str()
    } else {
        turn.scene_visual_prompt.as_str()
    };
    let mut heroes = collect_seated_hero_visuals(app).await;
    attach_hero_visual_conditions(&mut heroes, &state.hero_visual_conditions);
    let media_dir = crate::media_library::media_directory(app.playground().files());
    let atlas = app.narrative().atlas_snapshot();
    let attached_refs = select_beat_inset_refs(
        &media_dir,
        atlas.as_ref(),
        turn.camera_shot,
        &heroes,
        &state.scene_npcs,
        Some(actor_seat),
        speaker_name,
    );
    let focal_npc = speaker_name.and_then(|speaker| {
        state
            .scene_npcs
            .iter()
            .find(|npc| npc.name.eq_ignore_ascii_case(speaker.trim()))
    });
    let focal_hero = if turn.camera_shot == CameraShot::DetailInsert && speaker_name.is_none() {
        None
    } else {
        heroes
            .iter()
            .find(|hero| hero.seat == Some(actor_seat))
            .or_else(|| heroes.first())
    };
    let world_clock = app.narrative().spine_snapshot().world_clock;
    let prompt = build_beat_inset_prompt(BeatInsetPromptInput {
        location: &state.current_location,
        visual_beat: visual_detail,
        camera_shot: turn.camera_shot,
        blueprint: room_blueprint,
        world_clock: Some(&world_clock),
        focal_hero,
        focal_npc,
    });
    let caption = concise_inset_caption(&turn.scene_visual_prompt, &turn.narration);
    spawn_beat_inset_render(
        Arc::clone(app),
        Arc::clone(plate_slot),
        BeatInsetRenderSpec {
            place_id: active_place_id.to_owned(),
            location: state.current_location.clone(),
            camera_shot: turn.camera_shot,
            prompt,
            caption,
            speaker: speaker_name.map(str::to_owned),
            attached_refs,
        },
    );
    state.last_camera_shot = Some(turn.camera_shot);
}
