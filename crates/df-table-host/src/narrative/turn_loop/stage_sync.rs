//! Scene NPC roster reconciliation, backtrack/near-miss plate cache evaluation, plate render
//! scheduling, and Lua turn dialogue policy enforcement (`ALPHA-055`, `ALPHA-062`, `ALPHA-094`,
//! `ALPHA-107`, `ALPHA-137`, `V88`).

use crate::narrative::clean_phrase;
use crate::narrative::scene_plate::{
    PlateSlot, SceneVisualStrategy, background_plate_cache_key, cached_plate_covers_npcs,
    is_beat_inset_shot, lighting_band_from_clock, restore_cached_plate,
    scene_visual_strategy_for_state, should_render_beat_inset, should_render_composition_plate,
    should_render_turn_plate_for_slot,
};
use crate::narrative::story_spine::{NpcCanonStatus, StorySpineState};
use crate::speech::{Speech, VoiceAge, VoiceGender};
use crate::state::AppState;
use crate::world::atlas::{CachedPlate, OccupantDelta, RoomState};
use df_playground::scene::SceneChange;
use std::sync::Arc;

use super::DmLoopState;
use super::card_history::record_granted_npc_knows;
use super::epistemic::GmAdjudicationNeeded;
use super::lua_policy::eval_turn_policy;
use super::scene_npcs::{
    remove_scene_npc, should_defer_arrival_npc, sync_and_refresh_scene_npcs, upsert_scene_npc,
};
use super::schema::{
    ArrivalMode, DamageState, NpcSpeech, SceneNpc, SpeakerKind, StageLayer, StorytellerTurn,
    TurnSceneNpc,
};

pub(super) struct StageSyncContext<'a> {
    pub(super) active_place_id: &'a str,
    pub(super) location_changed: bool,
    pub(super) period_changed: bool,
    pub(super) is_admin_override: bool,
    pub(super) action_target: Option<&'a str>,
    pub(super) gm_escalation: GmAdjudicationNeeded,
    pub(super) cached_plate: Option<&'a CachedPlate>,
    pub(super) room_state: Option<&'a RoomState>,
    pub(super) updated_spine: &'a StorySpineState,
    pub(super) reconciled_renames: &'a [(String, String)],
    pub(super) plate_slot: &'a Arc<PlateSlot>,
}

pub(super) struct StageSyncOutcome {
    pub(super) visual_strategy: SceneVisualStrategy,
    pub(super) render_plate: bool,
    pub(super) render_beat_inset: bool,
    pub(super) has_narration: bool,
    pub(super) effective_npc_speech: Option<NpcSpeech>,
}

pub(super) async fn sync_stage_plates_and_npcs(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    turn: &mut StorytellerTurn,
    ctx: StageSyncContext<'_>,
) -> StageSyncOutcome {
    let StageSyncContext {
        active_place_id,
        location_changed,
        period_changed,
        is_admin_override,
        action_target,
        gm_escalation,
        cached_plate,
        room_state,
        updated_spine,
        reconciled_renames,
        plate_slot,
    } = ctx;

    // Sync currently present NPCs from canonical `room_state.occupants` plus any reported
    // `turn.scene_npcs` BEFORE backtrack cache evaluation so a cached plate missing a newly
    // present NPC is never blindly restored (`ALPHA-094`).
    let reported_scene_npcs: Vec<SceneNpc> = turn
        .scene_npcs
        .iter()
        .map(TurnSceneNpc::as_scene_npc)
        .collect();
    let authoritative_room_sync = room_state.is_some_and(|rs| !rs.occupants.is_empty());
    let mut synced_npcs: Vec<SceneNpc> = room_state
        .filter(|rs| !rs.occupants.is_empty())
        .map(|rs| {
            rs.occupants
                .iter()
                .map(|occ| SceneNpc {
                    name: occ.name.clone(),
                    look: occ.look.clone(),
                    voice_gender: occ
                        .voice_gender
                        .as_deref()
                        .and_then(VoiceGender::from_key)
                        .unwrap_or_default(),
                    voice_age: occ
                        .voice_age
                        .as_deref()
                        .and_then(VoiceAge::from_key)
                        .unwrap_or_default(),
                    stage_layer: StageLayer::Foreground,
                    damage_state: state
                        .scene_npcs
                        .iter()
                        .find(|existing| existing.name.eq_ignore_ascii_case(&occ.name))
                        .map_or(DamageState::None, |existing| existing.damage_state),
                })
                .collect()
        })
        .unwrap_or_else(|| reported_scene_npcs.clone());
    for npc in &reported_scene_npcs {
        upsert_scene_npc(&mut synced_npcs, npc);
    }
    let mut removed_npc_names: Vec<&str> = turn
        .scene_npcs
        .iter()
        .filter_map(|npc| npc.replaces_name.as_deref())
        .collect();
    for (old_name, _) in reconciled_renames {
        removed_npc_names.push(old_name.as_str());
    }
    if let Some(delta) = turn.room_state_delta.as_ref() {
        for update in &delta.occupant_updates {
            if let OccupantDelta::Remove { name } = update {
                removed_npc_names.push(name.as_str());
            }
        }
    }
    if let Some(spine_delta) = turn.spine_delta.as_ref() {
        for npc_update in &spine_delta.npc_updates {
            if matches!(
                npc_update.status,
                NpcCanonStatus::Fled | NpcCanonStatus::Missing | NpcCanonStatus::Dead
            ) {
                removed_npc_names.push(npc_update.name.as_str());
            }
        }
    }
    for removed in &removed_npc_names {
        remove_scene_npc(&mut synced_npcs, removed);
    }

    let mut present_npc_names: Vec<String> =
        synced_npcs.iter().map(|npc| npc.name.clone()).collect();
    if let Some(speech) = &turn.npc_speech
        && !present_npc_names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&speech.speaker))
    {
        present_npc_names.push(speech.speaker.clone());
    }
    let has_new_occupant_updates = turn.room_state_delta.as_ref().is_some_and(|delta| {
        delta
            .occupant_updates
            .iter()
            .any(|update| matches!(update, OccupantDelta::Upsert { .. }))
    });
    let explicit_new_occupant_beat = turn.render_scene_plate && has_new_occupant_updates;

    // Clean backtrack (`<100ms`, `$0`): when moving back to a Visited place with an undamaged
    // cached plate present on disk whose SAM3 layout covers every currently present NPC (and no
    // explicit new-occupant render beat was requested), restore it immediately instead of
    // rendering (`ALPHA-094`).
    let restored_backtrack = if location_changed
        && !explicit_new_occupant_beat
        && let Some(plate) = cached_plate.filter(|plate| !plate.dirty)
    {
        if cached_plate_covers_npcs(app, &plate.media, &present_npc_names).await {
            restore_cached_plate(
                app,
                plate_slot,
                active_place_id,
                &state.current_location,
                &plate.media,
            )
            .await
        } else {
            app.record_line_and_echo(format!(
                "NARRATIVE backtrack_cache_bypassed place_id={active_place_id} media={} \
                 reason=missing_npc npcs={}",
                plate.media,
                present_npc_names.len()
            ));
            false
        }
    } else {
        if location_changed
            && explicit_new_occupant_beat
            && let Some(plate) = cached_plate.filter(|plate| !plate.dirty)
        {
            app.record_line_and_echo(format!(
                "NARRATIVE backtrack_cache_bypassed place_id={active_place_id} media={} \
                 reason=new_occupant_beat npcs={}",
                plate.media,
                present_npc_names.len()
            ));
        }
        false
    };

    let visual_mode = app.narrative().visual_mode();
    if location_changed {
        plate_slot.stop_beat_tasks();
        let had_insets = !app.narrative().storyboard_insets_snapshot().is_empty();
        app.narrative().clear_storyboard_insets();
        if visual_mode.is_collage() || had_insets {
            let _ = crate::narrative::sync_storyboard_to_tv(app).await;
        }
        // On a location change without an exact backtrack cache hit, immediately show the newest
        // cached plate for the target location (ignoring lighting/weather) while the exact plate
        // renders in the background, so the previous location never lingers for 48s (R5 P1-6).
        if !restored_backtrack {
            let media_dir = crate::media_library::media_directory(app.playground().files());
            let loc_token = format!("-{active_place_id}-");
            if let Ok(Some(nearest)) = tokio::task::spawn_blocking(move || {
                let mut best: Option<(std::time::SystemTime, String)> = None;
                if let Ok(entries) = std::fs::read_dir(&media_dir) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.starts_with("plate-")
                            && name.ends_with(".png")
                            && name.to_ascii_lowercase().contains(&loc_token)
                        {
                            let mtime = entry
                                .metadata()
                                .and_then(|m| m.modified())
                                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                            if best.as_ref().is_none_or(|(prev, _)| mtime > *prev) {
                                best = Some((mtime, name));
                            }
                        }
                    }
                }
                best.map(|(_, name)| name)
            })
            .await
            {
                // Supersede any stale previous-location / opening plate render BEFORE showing
                // the near-miss cached backdrop so a late opening plate can NEVER overwrite the
                // new location (R6 P0-1).
                plate_slot.stop();
                let near_gen = plate_slot.current_generation();
                plate_slot.record_ready_with_key(
                    near_gen,
                    state.current_location.clone(),
                    nearest.clone(),
                    None,
                );
                let _ = crate::playground::apply_scene_change(
                    app,
                    SceneChange::Image {
                        slot: df_playground::scene::ImageSlot::TvBackdrop,
                        media: nearest.clone(),
                        caption: None,
                        rotation_degrees: 0,
                        slide: None,
                        layout: None,
                        plate: df_playground::fixture::PlateKind::Room,
                    },
                )
                .await;
                app.record_line(format!(
                    "NARRATIVE near_miss_plate_shown place_id={active_place_id} media={nearest} gen={near_gen}"
                ));
            }
        }
    }

    // Decide plate refresh early so arrival enforcement knows whether a new plate is rendering.
    // Hard invariant check (`ALPHA-107`): whenever the party moved to a new location OR the
    // currently displayed TV plate belongs to a different location than `state.current_location`
    // (and no clean cached backtrack plate was restored), ALWAYS force a fresh plate render
    // regardless of cooldown or `turn.render_scene_plate`.
    state.turns_since_last_plate = state.turns_since_last_plate.saturating_add(1);
    let room_plate_dirty = cached_plate.is_some_and(|plate| plate.dirty);
    let active_plate_location = plate_slot.active_location();
    let plate_location_mismatch = active_plate_location.as_deref().is_some_and(|shown| {
        !clean_phrase(shown).eq_ignore_ascii_case(&clean_phrase(&state.current_location))
    });
    let must_update_location_plate = location_changed || plate_location_mismatch;
    let has_room_anchor = restored_backtrack
        || (!plate_location_mismatch
            && (plate_slot.active_media().is_some()
                || plate_slot.is_rendering_location(&state.current_location)));
    let render_beat_inset = should_render_beat_inset(
        visual_mode,
        location_changed,
        has_room_anchor,
        turn.camera_shot,
        turn.render_scene_plate,
    );
    let visual_strategy = scene_visual_strategy_for_state(app);
    let render_plate = if restored_backtrack {
        state.turns_since_last_plate = 0;
        false
    } else if !location_changed && plate_slot.is_rendering_location(&state.current_location) {
        // Never abort or starve an in-flight scene plate already rendering for the current room
        // (`ALPHA-137`). Only moving to a DIFFERENT location (`location_changed == true`) may
        // supersede an in-flight render.
        app.record_line_and_echo(format!(
            "NARRATIVE plate_render_in_flight_kept location={:?}",
            state.current_location
        ));
        false
    } else if visual_strategy.is_composition() {
        let lighting_band = lighting_band_from_clock(Some(&updated_spine.world_clock));
        let location_key = if active_place_id.is_empty() {
            state.current_location.as_str()
        } else {
            active_place_id
        };
        let cache_key = background_plate_cache_key(location_key, None, Some(&lighting_band));
        let key_matches = plate_slot.has_background_key_active_or_in_flight(&cache_key);
        should_render_composition_plate(
            location_changed,
            plate_location_mismatch,
            has_room_anchor,
            room_plate_dirty || period_changed || turn.weather_update.is_some(),
            key_matches,
        )
    } else if must_update_location_plate || (visual_mode.is_collage() && !has_room_anchor) {
        let policy_would_render = should_render_turn_plate_for_slot(
            plate_slot,
            location_changed,
            turn.render_scene_plate || room_plate_dirty,
            state.turns_since_last_plate,
        );
        if !policy_would_render || plate_location_mismatch {
            app.record_line_and_echo(format!(
                "NARRATIVE plate_hard_check_forced location={:?} active_plate_location={:?} \
                 location_changed={location_changed} mismatch={plate_location_mismatch}",
                state.current_location, active_plate_location
            ));
        }
        true
    } else if visual_mode.is_collage() {
        !render_beat_inset && room_plate_dirty && !is_beat_inset_shot(turn.camera_shot)
    } else {
        should_render_turn_plate_for_slot(
            plate_slot,
            location_changed,
            turn.render_scene_plate || room_plate_dirty,
            state.turns_since_last_plate,
        )
    };
    let plate_will_render = render_plate && app.image_generator().generates();
    let introduced_new_npc = synced_npcs.iter().any(|npc| {
        !state
            .scene_npcs
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&npc.name))
    });
    let has_world_move = turn
        .spine_delta
        .as_ref()
        .is_some_and(|delta| delta.world_move_injected);
    let has_room_changes = turn
        .room_state_delta
        .as_ref()
        .is_some_and(|delta| !delta.state_changes_added.is_empty());
    let npc_accompanied_party = turn.npc_speech.as_ref().is_some_and(|npc| {
        let speaker_slug = Speech::npc_voice_slug(&npc.speaker);
        state.scene_npcs.iter().any(|existing| {
            existing.name.eq_ignore_ascii_case(&npc.speaker)
                || speaker_slug.as_deref().is_some_and(|slug| {
                    Speech::npc_voice_slug(&existing.name)
                        .as_deref()
                        .is_some_and(|existing_slug| existing_slug.eq_ignore_ascii_case(slug))
                })
        })
    });
    let npc_carries_story_beat = turn.npc_speech.as_ref().is_some_and(|npc| {
        !npc.line.trim().is_empty()
            && (turn.npc_beat_intent.is_some()
                || !npc.npc_knows.is_empty()
                || turn.lead_update.is_some()
                || !turn.fact_deltas.is_empty())
    });
    let lua_turn_policy = eval_turn_policy(
        app.as_ref(),
        &df_roleplay_script::TurnPolicyInput {
            has_roll: turn.roll_request.is_some(),
            music_mood: turn.music_mood.key().to_owned(),
            speech_playing: app.speech_if_audible().is_some(),
            is_admin: is_admin_override,
            is_escalated: gm_escalation != GmAdjudicationNeeded::None,
            has_world_move,
            has_fact_deltas: !turn.fact_deltas.is_empty(),
            has_lead_update: turn.lead_update.is_some(),
            has_room_changes,
            location_changed,
            is_composition: visual_strategy.is_composition(),
            speaker_was_in_departure_scene: npc_accompanied_party,
            has_substantive_beat: npc_carries_story_beat,
            card_history_window: None,
        },
    );
    let allow_suppress_dm_narration = lua_turn_policy
        .as_ref()
        .map_or(true, |policy| policy.allow_suppress_dm_narration);
    let is_pure_direct_npc_dialogue = allow_suppress_dm_narration
        && action_target.is_some()
        && gm_escalation == GmAdjudicationNeeded::None
        && !location_changed
        && !introduced_new_npc
        && turn.roll_request.is_none()
        && turn.combat_trigger.is_none()
        && turn.speaker_kind == SpeakerKind::Npc
        && turn.npc_speech.is_some()
        && turn.arrival_mode != ArrivalMode::Forced
        && !has_world_move
        && turn.fact_deltas.is_empty()
        && turn.lead_update.is_none()
        && !has_room_changes;
    if is_pure_direct_npc_dialogue && !turn.narration.trim().is_empty() {
        app.record_line(format!(
            "NARRATIVE dm_narration_suppressed_for_direct_dialogue target={:?} chars={}",
            action_target,
            turn.narration.len(),
        ));
        turn.narration.clear();
        turn.narration_performance = None;
    }
    let has_narration = !turn.narration.trim().is_empty();

    // Enforce distinct location-arrival beat (ALPHA-055, ALPHA-062) without dropping live
    // travel-turn NPC speech (`V88`), governed live by `turn_policy.lua` (`preserve_travel_speech`).
    let preserve_travel_npc_speech = lua_turn_policy.as_ref().map_or_else(
        || visual_strategy.is_composition() || npc_accompanied_party || npc_carries_story_beat,
        |policy| policy.preserve_travel_speech,
    );

    let mut effective_npc_speech = if !is_admin_override
        && has_narration
        && !preserve_travel_npc_speech
        && should_defer_arrival_npc(
            location_changed,
            turn.arrival_mode,
            plate_will_render,
            action_target,
            turn.npc_speech.as_ref(),
            plate_slot,
        ) {
        if let Some(npc) = &turn.npc_speech {
            app.record_line_and_echo(format!(
                "NARRATIVE arrival_npc_deferred speaker={:?} location={:?} gender={}",
                npc.speaker,
                state.current_location,
                npc.voice_gender.key()
            ));
        }
        None
    } else {
        if location_changed
            && preserve_travel_npc_speech
            && let Some(npc) = &turn.npc_speech
        {
            app.record_line(format!(
                "NARRATIVE travel_npc_speech_preserved speaker={:?} location={:?} \
                 composition={} accompanied={} story_beat={}",
                npc.speaker,
                state.current_location,
                visual_strategy.is_composition(),
                npc_accompanied_party,
                npc_carries_story_beat,
            ));
        }
        turn.npc_speech.clone()
    };
    if let Some(npc) = effective_npc_speech.as_mut()
        && let Some((_, new_name)) = reconciled_renames
            .iter()
            .find(|(old_name, _)| old_name.eq_ignore_ascii_case(&npc.speaker))
    {
        npc.speaker = new_name.clone();
    }

    if let Some(npc) = effective_npc_speech.as_ref()
        && !npc.npc_knows.is_empty()
    {
        record_granted_npc_knows(&state.adventure_title, &npc.speaker, &npc.npc_knows);
    }

    sync_and_refresh_scene_npcs(
        app,
        state,
        plate_slot,
        active_place_id,
        location_changed,
        authoritative_room_sync,
        &synced_npcs,
        &removed_npc_names,
        effective_npc_speech.as_ref(),
    )
    .await;

    StageSyncOutcome {
        visual_strategy,
        render_plate,
        render_beat_inset,
        has_narration,
        effective_npc_speech,
    }
}
