//! Automatic post-roll consequence narration, NPC reaction beat, and follow-up combat/state
//! application (`ALPHA-115`).

use crate::creation::{NarrativeMagicAction, execute_narrative_magic_action};
use crate::narrative::engine_v2::{
    Pass2NpcContextInput, WitnessedBeatInput, record_v2_witnessed_beat,
    resolve_narration_tts_expression, resolve_npc_tts_expression, sanitize_narration_for_npc,
};
use crate::narrative::scene_plate::PlateSlot;
use crate::narrative::story_spine::{
    NpcCanonStatus, PacingAdvance, apply_spine_turn_updates, bootstrap_campaign_spine,
    save_story_spine,
};
use crate::narrative::{NarrativeSignal, emit_tempo_signal};
use crate::seat::adventure::AdventureMode;
use crate::speech::{VoiceDelivery, VoiceProfile};
use crate::state::AppState;
use crate::world::atlas::{OccupantDelta, PartyStaging, RoomState};
use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::SceneChange;
use df_scene_layout::CueKind;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::asks::{ResolvedSeatAsks, resolve_seat_asks};
use super::card_history::{
    attach_previous_suggested_labels, collect_prior_npc_knows, record_granted_npc_knows,
};
use super::clues::{apply_lead_update, record_witnessed_beat};
use super::epistemic::{
    NpcEpistemicContext, apply_pass2_fallback_to_turn, apply_pass2_reply_to_turn,
    attach_proposed_clue_from_pass1, build_npc_epistemic_facts_with_spine,
    build_post_roll_action_text_with_breakthrough, finalize_npc_speech_line,
    generate_npc_dialogue_bounded, resolve_exchange_target, sanitize_post_roll_turn,
};
use super::facts::{PartyHeroSnapshot, TurnFactsContext, build_turn_facts_with_spine};
use super::inventory_spells::{
    apply_narrative_inventory_changes, attach_timed_spell_facts, expire_timed_spells_against_clock,
    record_active_timed_spell,
};
use super::npc_exchange::NpcExchangeSeed;
use super::plates::{TurnPlateContext, trigger_turn_plate_render};
use super::prompts::DEFAULT_SPEAKER;
use super::roll_flow::{record_recent_roll, resolve_battle_launch_fallback_roll};
use super::scene_npcs::{
    apply_visual_condition_updates, reconcile_npc_renames, remove_scene_npc,
    resolved_npc_voice_age, sync_and_refresh_scene_npcs,
};
use super::schema::{NpcSpeech, SceneNpc, TurnSceneNpc};
use super::speech_timing::{
    MAXIMUM_NPC_SEQUENCING_DELAY, MAXIMUM_SPEECH_QUEUE_WAIT_MS, cue_change, cue_change_with_name,
    effective_speech_window, observer_safe_private_speech, present_npc_speech,
    set_active_tv_speech_until, voice_speaker_for,
};
use super::v2_bridge::{
    TurnFailure, apply_spatial_update_resilient, ask_storyteller_turn_with_guard,
    attach_v2_context_to_turn_facts, commit_npc_emotion_shift, commit_v2_turn_effects_inner,
    enrich_pass2_facts_from_v2,
};
use super::{DmLoopState, IncomingAction};

pub(super) struct PostRollContext<'a> {
    pub(super) seat_ids: &'a [u64],
    pub(super) party: &'a [PartyHeroSnapshot],
    pub(super) action_seat: u64,
    pub(super) actor_name: &'a str,
    pub(super) roll_target: Option<&'a str>,
    pub(super) primary_addressed_npc: Option<&'a str>,
    pub(super) roll_summary: &'a str,
    pub(super) roll_outcome: &'static str,
    pub(super) decisive_breakthrough: bool,
    pub(super) active_place_id: &'a str,
    pub(super) plate_slot: &'a Arc<PlateSlot>,
    pub(super) npc_followup: &'a Arc<Mutex<Option<JoinHandle<()>>>>,
}

pub(super) struct PostRollOutcome {
    pub(super) resolved_asks: ResolvedSeatAsks,
    pub(super) battle_launched: bool,
    pub(super) exchange_seed: Option<NpcExchangeSeed>,
    pub(super) npc_voiced: bool,
}

/// Executes ONE bounded post-roll consequence & direct NPC reaction pass (`ALPHA-115`) after a
/// mechanical check/save/attack settles, hard-stripping `roll_request` so rolls never recurse.
/// Returns `None` on provider/pool error so the caller fails safely without losing the roll.
pub(super) async fn run_post_roll_resolution_beat(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    context: PostRollContext<'_>,
) -> Option<PostRollOutcome> {
    let PostRollContext {
        seat_ids,
        party,
        action_seat,
        actor_name,
        roll_target,
        primary_addressed_npc,
        roll_summary,
        roll_outcome,
        decisive_breakthrough,
        active_place_id,
        plate_slot,
        npc_followup,
    } = context;

    let spine_snapshot = app.narrative().spine_snapshot();
    let transcript = app.seats().talk().snapshot_heard();
    let constraints = app.narrative().constraints();
    let (atlas_context, current_room) = match app.narrative().atlas_snapshot() {
        Some(atlas) => (
            atlas.render_storyteller_context(),
            atlas.render_room_context_json(),
        ),
        None => (String::new(), Value::Null),
    };
    let injected_action = IncomingAction {
        seat: action_seat,
        kind: "roll_outcome",
        text: build_post_roll_action_text_with_breakthrough(roll_summary, decisive_breakthrough),
        target: roll_target.map(str::to_owned),
        travel_place_id: None,
    };
    let mut facts = build_turn_facts_with_spine(
        state,
        TurnFactsContext {
            constraints: &constraints,
            party,
            transcript: &transcript,
            action: &injected_action,
            actor_name,
            atlas_context: &atlas_context,
            current_room,
        },
        Some(&spine_snapshot),
        active_place_id,
    );
    attach_v2_context_to_turn_facts(
        app,
        &mut facts,
        state,
        party,
        active_place_id,
        &injected_action.text,
        roll_target,
    );

    let raw_followup = match ask_storyteller_turn_with_guard(
        app,
        facts,
        seat_ids,
        Some(&spine_snapshot),
        state.turn_number,
    )
    .await
    {
        Ok(turn) => turn,
        Err(failure) => {
            let reason = match failure {
                TurnFailure::InsufficientPool => "insufficient_pool",
                TurnFailure::Service(key) => key,
            };
            app.record_line_and_echo(format!(
                "NARRATIVE post_roll_reaction_failed turn={} outcome={roll_outcome} \
                 reason={reason}",
                state.turn_number
            ));
            return None;
        }
    };
    let mut followup = sanitize_post_roll_turn(raw_followup);
    reconcile_npc_renames(app, state, plate_slot, &followup.scene_npcs);

    let hero_names_by_seat: BTreeMap<u64, String> = party
        .iter()
        .map(|hero| (hero.seat, hero.name.clone()))
        .collect();
    let (post_roll_spine, post_roll_next_arc) = app.narrative().with_spine_mut(|spine| {
        if followup.time_advance_minutes > 0 || followup.weather_update.is_some() {
            let _ = spine.world_clock.advance(
                followup.time_advance_minutes,
                followup.weather_update.as_deref(),
            );
        }
        let report = followup
            .spine_delta
            .as_ref()
            .map(|delta| {
                apply_spine_turn_updates(
                    spine,
                    delta,
                    state.turn_number,
                    active_place_id,
                    &state.current_location,
                    &hero_names_by_seat,
                )
            })
            .unwrap_or_default();
        spine.pacing.advance(PacingAdvance {
            current_turn: state.turn_number,
            location_changed: false,
            milestone_advanced: report.milestones_changed > 0,
            world_move_injected: report.world_move_injected,
            obstacle_key: followup.active_obstacle_key.as_deref(),
            rolled_check: false,
        });
        if decisive_breakthrough || followup.active_obstacle_key.is_none() {
            spine.pacing.active_obstacle_key = None;
            spine.pacing.checks_on_current_obstacle = 0;
            spine.pacing.turns_on_current_obstacle = 0;
        }
        let rollover = (state.adventure_mode == AdventureMode::FreeRoam
            && spine.spine.ready_for_arc_rollover())
        .then(|| spine.archive_completed_arc(state.turn_number));
        (spine.clone(), rollover)
    });
    save_story_spine(app, &post_roll_spine);
    if let Some(next_arc) = post_roll_next_arc
        && app
            .text()
            .is_some_and(|text| !text.status().profile.starts_with("scripted"))
        && let Some(atlas_now) = app.narrative().atlas_snapshot()
    {
        let sequel_handoff = app.narrative().with_v2_mut(app, |v2| {
            let arc_title = post_roll_spine.spine.campaign_title.clone();
            let outcome = post_roll_spine.spine.central_mystery.clone();
            v2.with_graph_and_runtime_mut(|runtime, graph| {
                runtime.archive_arc_for_sequel(&arc_title, &outcome, graph, state.turn_number)
            })
            .ok()
        });
        let (ready_tx, ready_rx) = watch::channel(false);
        let rollover_app = Arc::clone(app);
        let rollover_heroes: Vec<String> = party
            .iter()
            .map(|h| format!("{} ({} {})", h.name, h.species, h.class))
            .collect();
        let rollover_constraints = app.narrative().constraints();
        let rollover_clock = post_roll_spine.world_clock.clone();
        let handle = tokio::spawn(async move {
            if let Ok(next_spine) = bootstrap_campaign_spine(
                &rollover_app,
                &rollover_heroes,
                &rollover_constraints,
                &atlas_now,
                Some(rollover_clock),
                next_arc,
                sequel_handoff.as_ref(),
            )
            .await
            {
                let merged = rollover_app.narrative().with_spine_mut(|current| {
                    current.spine = next_spine.spine;
                    let _ = current
                        .merge_town_dossier(next_spine.location_plans, next_spine.cast_schedule);
                    current.clone()
                });
                save_story_spine(&rollover_app, &merged);
            }
            let _ = ready_tx.send(true);
        });
        app.narrative().track_spine_bootstrap(handle, ready_rx);
    }

    // Apply post-roll spatial_update, resilient discoveries/place_mutations, room_blueprint, and
    // room_state_delta cleanly (unified with normal turn commit).
    let mut effective_place_id = active_place_id.to_owned();
    let mut post_roll_moved = false;
    let post_roll_rejected = app.narrative().with_atlas_mut(|atlas| {
        let (outcome, rejected) = apply_spatial_update_resilient(
            atlas,
            followup.spatial_update.clone(),
            &followup.discoveries,
            &followup.place_mutations,
        );
        if let Ok(spatial) = outcome {
            post_roll_moved = spatial.moved;
            effective_place_id = spatial.to_place_id;
        }
        if atlas.needs_room_blueprint(&effective_place_id)
            && let Some(blueprint) = followup.room_blueprint.clone()
        {
            let initial_state = RoomState {
                party_staging: PartyStaging::Threshold {
                    entrance: blueprint.entry_threshold.clone(),
                },
                occupants: Vec::new(),
                state_changes: Vec::new(),
            };
            let _ = atlas.install_room_blueprint(&effective_place_id, blueprint, initial_state);
        }
        if let Some(delta) = followup.room_state_delta.as_ref() {
            let _ = atlas.apply_room_state_delta(&effective_place_id, delta);
        }
        if let Some(node) = atlas.node(&effective_place_id) {
            state.current_location = node.name.clone();
        }
        rejected
    });
    for item in &post_roll_rejected {
        app.record_line(format!("NARRATIVE post_roll_spatial_rejected item={item}"));
    }

    // Mechanically resolve any post-roll `magic_action` (healing, spell slot, damage, or rest).
    expire_timed_spells_against_clock(app, state, post_roll_spine.world_clock.total_minutes());
    let post_roll_magic_summary = if let Some(action) = &followup.magic_action {
        let outcome = execute_narrative_magic_action(app, action).await;
        record_recent_roll(&mut state.recent_rolls, outcome.summary.clone());
        if outcome.applied
            && let NarrativeMagicAction::CastSpell {
                caster_seat,
                spell_id,
                ..
            } = action
        {
            let caster_name = party
                .iter()
                .find(|hero| hero.seat == *caster_seat)
                .map(|hero| hero.name.as_str())
                .unwrap_or(actor_name);
            record_active_timed_spell(
                app,
                state,
                *caster_seat,
                caster_name,
                spell_id,
                post_roll_spine.world_clock.total_minutes(),
            );
        }
        outcome.applied.then_some(outcome.summary)
    } else {
        None
    };
    apply_narrative_inventory_changes(app, party, &followup.inventory_changes).await;

    let (cached_plate, room_blueprint, room_state) = app
        .narrative()
        .atlas_snapshot()
        .and_then(|atlas| {
            atlas.node(active_place_id).map(|node| {
                (
                    node.cached_plate.clone(),
                    node.room_blueprint.clone(),
                    node.room_state.clone(),
                )
            })
        })
        .unwrap_or((None, None, None));

    apply_visual_condition_updates(
        app,
        state,
        party,
        &followup.visual_condition_updates,
        &followup.scene_npcs,
    );

    let mut followup_npc = followup.npc_speech.clone();
    if followup_npc.is_none()
        && let Some(challenged) = primary_addressed_npc
            .or(roll_target)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        && let Some(present) = state
            .scene_npcs
            .iter()
            .find(|npc| npc.name.eq_ignore_ascii_case(challenged))
    {
        let prior_knows = collect_prior_npc_knows(app, &state.adventure_title, &present.name);
        followup_npc = Some(NpcSpeech {
            speaker: present.name.clone(),
            line: String::new(),
            voice_gender: present.voice_gender,
            voice_age: present.voice_age,
            delivery: VoiceDelivery::Neutral,
            spoken_performance: None,
            emotion_shift: None,
            npc_knows: prior_knows,
            addressed_npc: None,
            private_to_acting_hero: false,
        });
    }
    if let Some(npc) = followup_npc.as_ref()
        && !npc.npc_knows.is_empty()
    {
        record_granted_npc_knows(&state.adventure_title, &npc.speaker, &npc.npc_knows);
    }
    let followup_renames = reconcile_npc_renames(app, state, plate_slot, &followup.scene_npcs);
    if let Some(npc) = followup_npc.as_mut()
        && let Some((_, new_name)) = followup_renames
            .iter()
            .find(|(old_name, _)| old_name.eq_ignore_ascii_case(&npc.speaker))
    {
        npc.speaker = new_name.clone();
    }
    let mut followup_scene_npcs: Vec<SceneNpc> = followup
        .scene_npcs
        .iter()
        .map(TurnSceneNpc::as_scene_npc)
        .collect();
    let mut followup_removed: Vec<&str> = followup
        .scene_npcs
        .iter()
        .filter_map(|npc| npc.replaces_name.as_deref())
        .collect();
    for (old_name, _) in &followup_renames {
        followup_removed.push(old_name.as_str());
    }
    if let Some(delta) = followup.room_state_delta.as_ref() {
        for update in &delta.occupant_updates {
            if let OccupantDelta::Remove { name } = update {
                followup_removed.push(name.as_str());
            }
        }
    }
    if let Some(spine_delta) = followup.spine_delta.as_ref() {
        for npc_update in &spine_delta.npc_updates {
            if matches!(
                npc_update.status,
                NpcCanonStatus::Fled | NpcCanonStatus::Missing | NpcCanonStatus::Dead
            ) {
                followup_removed.push(npc_update.name.as_str());
            }
        }
    }
    for removed in &followup_removed {
        remove_scene_npc(&mut followup_scene_npcs, removed);
    }
    sync_and_refresh_scene_npcs(
        app,
        state,
        plate_slot,
        &effective_place_id,
        false,
        false,
        &followup_scene_npcs,
        &followup_removed,
        followup_npc.as_ref(),
    )
    .await;

    let mut thinking_label = None;
    if let Some(npc) = followup_npc.as_ref()
        && let Some((label, _, _)) = plate_slot
            .find_speaker_region(&npc.speaker)
            .or_else(|| crate::narrative::scene_plate::find_speaker_in_backdrop(app, &npc.speaker))
    {
        let _ = crate::playground::apply_scene_change(
            app,
            cue_change_with_name(&label, Some(&npc.speaker), CueKind::Thinking),
        )
        .await;
        app.record_line(format!("NARRATIVE npc_thinking region={label}"));
        thinking_label = Some(label);
    }

    if let Some(npc) = followup_npc.as_mut()
        && app.text().is_some()
    {
        // Strip raw mechanical dice/DC numbers from `roll_summary` before Pass-2 NPC speech!
        let sanitized_roll = sanitize_narration_for_npc(roll_summary);
        let (mut npc_facts, witnessed_count) = build_npc_epistemic_facts_with_spine(
            &NpcEpistemicContext {
                npc,
                current_place_id: &effective_place_id,
                place_name: &state.current_location,
                room_blueprint: room_blueprint.as_ref(),
                room_state: room_state.as_ref(),
                scene_npcs: &state.scene_npcs,
                party,
                witnessed_beats: &state.witnessed_beats,
                current_action_actor: actor_name,
                current_action_kind: "roll_outcome",
                current_action_text: &sanitized_roll,
                current_action_target: Some(npc.speaker.as_str()),
            },
            Some(&post_roll_spine),
        );
        attach_previous_suggested_labels(
            &mut npc_facts,
            &state.adventure_title,
            &effective_place_id,
        );
        attach_timed_spell_facts(
            &mut npc_facts,
            &state.active_timed_spells,
            Some(post_roll_spine.world_clock.total_minutes()),
        );
        enrich_pass2_facts_from_v2(
            app,
            &mut npc_facts,
            &Pass2NpcContextInput {
                speaker_id_or_name: &npc.speaker,
                place_id: &effective_place_id,
                place_name: &state.current_location,
                pass1_narration: &followup.narration,
                beat_intent: followup.npc_beat_intent.as_ref(),
                room_blueprint: room_blueprint.as_ref(),
                room_state: room_state.as_ref(),
                current_action_actor: actor_name,
                current_action_kind: "roll_outcome",
                current_action_text: &sanitized_roll,
                extra_legitimate_knowledge: &npc.npc_knows,
            },
        );
        attach_proposed_clue_from_pass1(
            &mut npc_facts,
            followup.lead_update.as_ref(),
            followup.story_lead_update.as_deref(),
        );
        if let Some(reply) = generate_npc_dialogue_bounded(app, npc_facts).await {
            apply_pass2_reply_to_turn(
                app,
                &mut followup,
                npc,
                reply,
                party,
                action_seat,
                actor_name,
                &effective_place_id,
                witnessed_count,
            );
        } else {
            apply_pass2_fallback_to_turn(app, &mut followup, npc, None);
        }
    }
    if let Some(npc) = followup_npc.as_mut() {
        finalize_npc_speech_line(app, npc, followup.npc_beat_intent.as_ref());
    }

    let post_present_npcs: Vec<String> = state
        .scene_npcs
        .iter()
        .map(|npc| npc.name.clone())
        .collect();
    let post_turn_u32 = u32::try_from(state.turn_number).unwrap_or(u32::MAX);
    let followup_npc_emotional_state = followup_npc.as_ref().and_then(|npc| {
        commit_npc_emotion_shift(
            app,
            &npc.speaker,
            actor_name,
            Some(action_seat),
            &effective_place_id,
            npc.emotion_shift.as_ref(),
            post_turn_u32,
        )
    });
    let has_narration = !followup.narration.trim().is_empty();
    if has_narration {
        record_witnessed_beat(
            &mut state.witnessed_beats,
            &effective_place_id,
            state.turn_number,
            None,
            &followup.narration,
            &post_present_npcs,
        );
    }
    if let Some(npc) = &followup_npc {
        let safe_private = npc
            .private_to_acting_hero
            .then(|| observer_safe_private_speech(npc, actor_name));
        let recorded_line = safe_private
            .as_ref()
            .map_or(npc.line.as_str(), |safe| safe.line.as_str());
        record_witnessed_beat(
            &mut state.witnessed_beats,
            &effective_place_id,
            state.turn_number,
            Some(npc.speaker.clone()),
            recorded_line,
            &post_present_npcs,
        );
    }
    app.narrative().with_v2_mut(app, |v2| {
        let mut canonical_post_ids: Vec<String> = party
            .iter()
            .map(|h| format!("hero:seat_{}", h.seat))
            .collect();
        for npc_name in &post_present_npcs {
            let cid = crate::narrative::engine_v2::canonical_npc_id(v2.graph(), npc_name);
            if !cid.is_empty() && !canonical_post_ids.contains(&cid) {
                canonical_post_ids.push(cid);
            }
        }
        if has_narration {
            record_v2_witnessed_beat(
                v2,
                &WitnessedBeatInput {
                    place_id: &effective_place_id,
                    turn: post_turn_u32,
                    turn_seq: state.turn_number,
                    speaker_id: "storyteller",
                    speaker_name: DEFAULT_SPEAKER,
                    text: &followup.narration,
                    present_entity_ids: &canonical_post_ids,
                },
            );
        }
        if let Some(npc) = &followup_npc {
            let speaker_cid =
                crate::narrative::engine_v2::canonical_npc_id(v2.graph(), &npc.speaker);
            let private_present;
            let beat_witnesses: &[String] = if npc.private_to_acting_hero {
                private_present = vec![format!("hero:seat_{action_seat}"), speaker_cid.clone()];
                &private_present
            } else {
                &canonical_post_ids
            };
            record_v2_witnessed_beat(
                v2,
                &WitnessedBeatInput {
                    place_id: &effective_place_id,
                    turn: post_turn_u32,
                    turn_seq: state.turn_number,
                    speaker_id: &speaker_cid,
                    speaker_name: &npc.speaker,
                    text: &npc.line,
                    present_entity_ids: beat_witnesses,
                },
            );
        }
    });
    let post_story_completed = state.adventure_mode == AdventureMode::Story
        && post_roll_spine.spine.act_phase == crate::narrative::story_spine::ActPhase::Resolution;
    commit_v2_turn_effects_inner(
        app,
        state,
        &followup,
        party,
        &effective_place_id,
        followup.time_advance_minutes,
        followup_npc.as_ref(),
        &post_present_npcs,
        post_story_completed,
        Some(&post_roll_spine.world_clock),
        Some(action_seat),
    );
    let _ = post_roll_moved;

    let expressive_tts = app.narrative().v2_config().expressive_tts;
    let (narration_voiced, npc_voiced) = match app.speech_if_audible() {
        Some(speech) => {
            let narrate_fut = async {
                if has_narration {
                    let (_clean, tts_narration, expression) = resolve_narration_tts_expression(
                        &followup.narration,
                        followup.narration_performance.as_deref(),
                        followup.narration_delivery,
                        followup.music_mood,
                        expressive_tts,
                    );
                    speech
                        .narrate_with_expression(&tts_narration, expression)
                        .await
                } else {
                    None
                }
            };
            let npc_fut = async {
                match &followup_npc {
                    Some(npc) if !npc.private_to_acting_hero => {
                        let age = resolved_npc_voice_age(npc, &state.scene_npcs);
                        let (_clean, tts_line, expression) = resolve_npc_tts_expression(
                            &npc.line,
                            npc.spoken_performance.as_deref(),
                            npc.delivery,
                            followup_npc_emotional_state.as_ref(),
                            expressive_tts,
                        );
                        let mut profile = VoiceProfile::new(npc.voice_gender, age)
                            .with_delivery(expression.delivery);
                        if let Some(intensity) = expression.intensity {
                            profile = profile.with_intensity(intensity);
                        }
                        let voice_key = voice_speaker_for(&state.npc_voice_aliases, &npc.speaker);
                        speech.speak_as(voice_key, profile, &tts_line).await
                    }
                    _ => None,
                }
            };
            tokio::join!(narrate_fut, npc_fut)
        }
        None => (None, None),
    };
    let (narration_clip, narration_bytes) = match &narration_voiced {
        Some(crate::speech::Voiced::Played { clip, bytes, .. }) => {
            (Some(clip.clone()), Some(*bytes))
        }
        _ => (None, None),
    };
    let (npc_clip, npc_bytes) = match &npc_voiced {
        Some(crate::speech::Voiced::Played { clip, bytes, .. }) => {
            (Some(clip.clone()), Some(*bytes))
        }
        _ => (None, None),
    };

    let region_match = followup_npc.as_ref().and_then(|npc| {
        plate_slot
            .find_speaker_region(&npc.speaker)
            .or_else(|| crate::narrative::scene_plate::find_speaker_in_backdrop(app, &npc.speaker))
    });
    let mut changes = Vec::new();
    if has_narration {
        changes.push(SceneChange::Narration {
            text: Some(followup.narration.clone()),
            speaker: Edit::Set(DEFAULT_SPEAKER.to_owned()),
            badge: Edit::Set(Glyph::Star),
            continue_label: Edit::Keep,
            voice: None,
            placement: None,
            progress: Edit::Keep,
        });
    }
    if let Some(thought_label) = &thinking_label {
        let same_speaker = region_match
            .as_ref()
            .is_some_and(|(label, _, _)| label == thought_label);
        if !same_speaker {
            changes.push(cue_change(thought_label, CueKind::Quiet));
        }
    }
    if let Some(clip) = &narration_clip {
        changes.push(crate::speech::sound_change(clip));
    }
    if !changes.is_empty() {
        // Queue post-roll TTS cleanly behind any still-playing pre-roll clip (synthesized in
        // parallel while the previous clip played so transitions stay seamless and fast).
        if narration_clip.is_some()
            && let Some(until) = state.active_tv_speech_until
        {
            let remaining = until.saturating_duration_since(tokio::time::Instant::now());
            if !remaining.is_zero() {
                tokio::time::sleep(
                    remaining.min(Duration::from_millis(MAXIMUM_SPEECH_QUEUE_WAIT_MS)),
                )
                .await;
            }
        }
        let _ = crate::playground::apply_scene_changes(app, changes).await;
    }
    if has_narration {
        app.schedule_dm_narration_clear_with_bytes(
            narration_clip.clone(),
            narration_bytes,
            crate::persona::routes::rest_of_narration(&followup.narration),
        );
        if narration_bytes.is_some_and(|bytes| bytes > 0) {
            set_active_tv_speech_until(
                state,
                plate_slot,
                Some(tokio::time::Instant::now() + effective_speech_window(narration_bytes)),
            );
        }
    }

    {
        let mut talk = app.seats().talk();
        if has_narration {
            talk.hear(None, &followup.narration);
        }
        if let Some(npc) = &followup_npc {
            if npc.private_to_acting_hero {
                talk.hear_private(action_seat, Some(npc.speaker.as_str()), &npc.line);
            } else {
                talk.hear(Some(npc.speaker.as_str()), &npc.line);
            }
        }
        if let Some(summary) = post_roll_magic_summary.as_deref() {
            talk.hear(None, summary);
        }
    }

    state.last_music_mood = followup.music_mood;
    emit_tempo_signal(app, NarrativeSignal::Mood(followup.music_mood)).await;

    let mut battle_launched = app.battle_session().status().active;
    let mut post_roll_fallback_summary: Option<String> = None;
    if let Some(trigger) = followup.combat_trigger.as_ref()
        && !battle_launched
    {
        let level = trigger.scene.level_id().to_owned();
        let preset = trigger.preset.key().to_owned();
        match crate::battle_session::launch_battle(
            app,
            crate::battle_session::LaunchBattleRequest {
                level: level.clone(),
                title: Some(trigger.title.clone()),
                encounter_id: Some(format!("narrative_turn_{}_post_roll", state.turn_number)),
                battle_url: None,
                preset: Some(preset.clone()),
            },
        )
        .await
        {
            Ok(_) => {
                battle_launched = true;
                app.record_line_and_echo(format!(
                    "NARRATIVE battle_launched level={level} preset={preset}"
                ));
            }
            Err(err) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE battle_launch_failed level={level} preset={preset} cause={err}"
                ));
                let fallback_target = roll_target
                    .or(primary_addressed_npc)
                    .or_else(|| followup_npc.as_ref().map(|npc| npc.speaker.as_str()))
                    .or_else(|| state.scene_npcs.first().map(|npc| npc.name.as_str()))
                    .map(str::to_owned);
                if let Some((summary, _, _)) = resolve_battle_launch_fallback_roll(
                    app,
                    state,
                    action_seat,
                    &trigger.title,
                    fallback_target.as_deref(),
                )
                .await
                {
                    post_roll_fallback_summary = Some(summary);
                }
            }
        }
    }

    if followup.render_scene_plate {
        if battle_launched || app.battle_session().status().active {
            app.record_line_and_echo("NARRATIVE plate_skipped reason=battle_active".to_owned());
        } else if app.image_generator().generates()
            && !plate_slot.is_rendering_location(&state.current_location)
        {
            trigger_turn_plate_render(
                app,
                state,
                plate_slot,
                TurnPlateContext {
                    active_place_id,
                    turn: &followup,
                    location_changed: false,
                    cached_plate: cached_plate.as_ref(),
                    room_blueprint: room_blueprint.as_ref(),
                    room_state: room_state.as_ref(),
                },
            )
            .await;
        }
    }

    let _ = apply_lead_update(
        app,
        state,
        active_place_id,
        followup.lead_update.as_ref(),
        followup.story_lead_update.as_deref(),
    )
    .await;

    let max_exchange_beats = usize::from(app.narrative().v2_config().max_exchange_beats).min(
        usize::from(df_narrative::engine::config::MAXIMUM_EXCHANGE_BEATS),
    );
    let followup_has_exchange = !battle_launched
        && followup_npc.as_ref().is_some_and(|npc| {
            !npc.private_to_acting_hero
                && resolve_exchange_target(
                    npc.addressed_npc.as_deref(),
                    &npc.speaker,
                    &state.scene_npcs,
                    party,
                    max_exchange_beats,
                )
                .is_some()
        });
    let exchange_seed = if let Some(npc) = followup_npc {
        let tv_npc = if npc.private_to_acting_hero {
            observer_safe_private_speech(&npc, actor_name)
        } else {
            npc.clone()
        };
        if narration_clip.is_some() && npc_clip.is_some() {
            let delay = AppState::estimated_audio_duration(narration_bytes.unwrap_or(0))
                .min(MAXIMUM_NPC_SEQUENCING_DELAY);
            if followup_has_exchange {
                Some(NpcExchangeSeed {
                    npc,
                    clip_name: npc_clip,
                    clip_bytes: npc_bytes,
                    region_match,
                    pending_narration_delay: Some(delay),
                    already_presented: false,
                })
            } else {
                let total_window = delay
                    .saturating_add(effective_speech_window(npc_bytes))
                    .min(Duration::from_millis(MAXIMUM_SPEECH_QUEUE_WAIT_MS));
                set_active_tv_speech_until(
                    state,
                    plate_slot,
                    Some(tokio::time::Instant::now() + total_window),
                );
                let follow_app = Arc::clone(app);
                let follow_handle = tokio::spawn(async move {
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    present_npc_speech(&follow_app, &tv_npc, npc_clip, npc_bytes, region_match)
                        .await;
                });
                *npc_followup.lock().unwrap_or_else(PoisonError::into_inner) = Some(follow_handle);
                None
            }
        } else {
            present_npc_speech(app, &tv_npc, npc_clip, npc_bytes, region_match).await;
            set_active_tv_speech_until(
                state,
                plate_slot,
                Some(tokio::time::Instant::now() + effective_speech_window(npc_bytes)),
            );
            followup_has_exchange.then_some(NpcExchangeSeed {
                npc,
                clip_name: None,
                clip_bytes: npc_bytes,
                region_match: None,
                pending_narration_delay: None,
                already_presented: true,
            })
        }
    } else {
        None
    };

    let npc_voiced_played = matches!(npc_voiced, Some(crate::speech::Voiced::Played { .. }));
    app.record_line_and_echo(format!(
        "NARRATIVE post_roll_reaction_done turn={} outcome={roll_outcome} \
         npc_voiced={npc_voiced_played}",
        state.turn_number
    ));

    Some(PostRollOutcome {
        resolved_asks: resolve_seat_asks(
            seat_ids,
            party,
            &followup,
            post_roll_fallback_summary.as_deref().or(Some(roll_summary)),
        ),
        battle_launched,
        exchange_seed,
        npc_voiced: npc_voiced_played,
    })
}
