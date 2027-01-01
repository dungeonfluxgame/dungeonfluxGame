//! Turn application orchestrator: coordinates world/spine sync, stage/plate decisions, epistemic
//! Pass-2 NPC dialogue, mechanical rolls/magic/inventory, voice/TV presentation, combat launch,
//! post-roll resolution, NPC-to-NPC exchanges, seat asks, and turn telemetry (`ALPHA-036`,
//! `ALPHA-037`, `ALPHA-040`, `ALPHA-045`, `ALPHA-086`, `ALPHA-111`, `ALPHA-114`, `ALPHA-115`).

use crate::narrative::engine_v2::{resolve_narration_tts_expression, resolve_npc_tts_expression};
use crate::narrative::scene_plate::{PlateSlot, SceneVisualStrategy, find_speaker_in_backdrop};
use crate::narrative::storybook_stage::sync_live_storybook_stage;
use crate::narrative::{MusicMood, NarrativeSignal, emit_tempo_signal};
use crate::speech::VoiceProfile;
use crate::state::AppState;
use crate::world::atlas::{CachedPlate, RoomBlueprint, RoomState};
use df_knowledge::memory::EmotionalState;
use df_playground::overlay::{Edit, Glyph, Progress, StoryMark};
use df_playground::scene::SceneChange;
use df_providers::{has_v3_audio_tags, strip_v3_audio_tags};
use df_scene_layout::CueKind;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::DmLoopState;
use super::asks::{post_seat_asks, resolve_seat_asks};
use super::card_history::{MAXIMUM_ROLLING_SUGGESTED_LABELS, record_previous_suggested_cards};
use super::clues::apply_lead_update;
use super::epistemic::{
    GmAdjudicationNeeded, NpcDialogueReply, apply_pass2_grounded_asks, resolve_exchange_target,
};
use super::epistemic_turn::{
    EpistemicTurnContext, EpistemicTurnOutcome, resolve_confirmed_npc_pass2_and_beats,
};
use super::facts::PartyHeroSnapshot;
use super::lua_policy::{eval_turn_policy, post_roll_settle_delay_with_lua_policy};
use super::npc_exchange::{
    NpcExchangeContext, NpcExchangeSeed, exchange_interruption_reason, run_npc_exchange_loop,
};
use super::plates::{
    BeatInsetContext, TurnPlateContext, trigger_beat_inset_render, trigger_turn_plate_render,
};
use super::post_roll::{PostRollContext, run_post_roll_resolution_beat};
use super::prompts::DEFAULT_SPEAKER;
use super::recovery::save_loop_checkpoint;
use super::roll_flow::{
    CombatLaunchContext, TurnMechanicsOutcome, maybe_launch_turn_combat, resolve_turn_mechanics,
};
use super::scene_npcs::{
    apply_visual_condition_updates, reconcile_npc_renames, resolved_npc_voice_age,
};
use super::schema::{NpcSpeech, StorytellerTurn};
use super::speech_timing::{
    MAXIMUM_NPC_SEQUENCING_DELAY, MAXIMUM_SPEECH_QUEUE_WAIT_MS, cue_change,
    effective_speech_window, observer_safe_private_speech, present_npc_speech,
    set_active_tv_speech_until, speech_queue_remaining, voice_speaker_for,
    wait_for_active_tv_speech, wait_for_roll_settle,
};
use super::stage_sync::{StageSyncContext, StageSyncOutcome, sync_stage_plates_and_npcs};
use super::world_sync::{
    AtlasTurnStep, SpineTurnStep, SpineUpdateContext, apply_atlas_and_room_updates,
    apply_spine_and_clock_updates,
};

pub(in crate::narrative) struct TurnDelivery<'a> {
    pub(in crate::narrative) seat_ids: &'a [u64],
    pub(in crate::narrative) party: &'a [PartyHeroSnapshot],
    pub(in crate::narrative) action_seat: u64,
    pub(in crate::narrative) actor_name: &'a str,
    pub(in crate::narrative) action_kind: &'a str,
    pub(in crate::narrative) action_text: &'a str,
    pub(in crate::narrative) action_target: Option<&'a str>,
    pub(in crate::narrative) thinking_region: Option<String>,
    pub(in crate::narrative) player_speaking_region: Option<String>,
    pub(in crate::narrative) plate_slot: &'a Arc<PlateSlot>,
    pub(in crate::narrative) npc_followup: &'a Arc<Mutex<Option<JoinHandle<()>>>>,
    pub(in crate::narrative) speculative_npc_reply: Vec<(String, NpcDialogueReply)>,
    pub(in crate::narrative) turn_started: Instant,
    pub(in crate::narrative) fast_path: bool,
    pub(in crate::narrative) gm_escalation: GmAdjudicationNeeded,
    pub(in crate::narrative) cancel_rx: &'a mut watch::Receiver<bool>,
}

struct PrimaryVoiceContext<'a> {
    turn: &'a StorytellerTurn,
    has_narration: bool,
    action_seat: u64,
    location_changed: bool,
    active_place_id: &'a str,
    effective_npc_speech: Option<&'a NpcSpeech>,
    npc_emotional_state: Option<&'a EmotionalState>,
    resolved_roll_summary: Option<&'a str>,
    magic_applied_summary: Option<&'a str>,
    player_speaking_region: Option<&'a str>,
    thinking_region: Option<&'a str>,
    plate_slot: &'a Arc<PlateSlot>,
}

struct PrimaryVoiceOutcome {
    narration_played: bool,
    npc_played: bool,
    narration_clip: Option<String>,
    narration_bytes: Option<u64>,
    npc_clip: Option<String>,
    npc_bytes: Option<u64>,
    region_match: Option<(String, Vec<String>, String)>,
}

struct VisualsAndLeadsContext<'a> {
    active_place_id: &'a str,
    turn: &'a StorytellerTurn,
    location_changed: bool,
    render_plate: bool,
    render_beat_inset: bool,
    battle_launched: bool,
    action_seat: u64,
    effective_npc_speech: Option<&'a NpcSpeech>,
    cached_plate: Option<&'a CachedPlate>,
    room_blueprint: Option<&'a RoomBlueprint>,
    room_state: Option<&'a RoomState>,
    plate_slot: &'a Arc<PlateSlot>,
}

struct FollowupDeliveryContext<'a> {
    seat_ids: &'a [u64],
    party: &'a [PartyHeroSnapshot],
    action_seat: u64,
    actor_name: &'a str,
    action_text: &'a str,
    action_target: Option<&'a str>,
    active_place_id: &'a str,
    room_blueprint: Option<RoomBlueprint>,
    room_state: Option<RoomState>,
    plate_slot: &'a Arc<PlateSlot>,
    npc_followup: &'a Arc<Mutex<Option<JoinHandle<()>>>>,
    effective_npc_speech: Option<NpcSpeech>,
    primary_addressed_npc: Option<String>,
    resolved_roll: Option<(String, &'static str, bool)>,
    battle_launched: bool,
    plate_rendered: bool,
    visual_strategy: SceneVisualStrategy,
    voice: PrimaryVoiceOutcome,
    turn_started: Instant,
    fast_path: bool,
}

pub(in crate::narrative) async fn apply_storyteller_turn(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    mut turn: StorytellerTurn,
    delivery: TurnDelivery<'_>,
) {
    if turn.narration_performance.is_none() && has_v3_audio_tags(&turn.narration) {
        turn.narration_performance = Some(turn.narration.trim().to_owned());
    }
    turn.narration = strip_v3_audio_tags(&turn.narration);
    let TurnDelivery {
        seat_ids,
        party,
        action_seat,
        actor_name,
        action_kind,
        action_text,
        action_target,
        mut thinking_region,
        player_speaking_region,
        plate_slot,
        npc_followup,
        speculative_npc_reply,
        turn_started,
        fast_path,
        gm_escalation,
        cancel_rx,
    } = delivery;

    // Cancel any earlier turn's delayed NPC follow-up clip/callout.
    if let Some(earlier) = npc_followup
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        earlier.abort();
    }

    let is_clarification = super::lua_policy::decide_dialogue_routing_for_turn(
        app.as_ref(),
        super::card_history::parse_admin_directive(action_text).is_some(),
        action_kind,
        action_text,
        action_target,
        action_target.is_some(),
        state.scene_npcs.len(),
        "normal",
    )
    .is_storyteller_clarification;
    if is_clarification {
        // Fail-closed Storyteller clarification guard (`BL-27`): never hijack into NPC speech,
        // never advance clocks or world danger, and ensure the Storyteller answers clearly.
        turn.speaker = DEFAULT_SPEAKER.to_owned();
        turn.speaker_kind = super::schema::SpeakerKind::Storyteller;
        turn.npc_speech = None;
        turn.time_advance_minutes = 0;
        turn.roll_request = None;
        turn.combat_trigger = None;
        turn.clock_deltas.clear();
        turn.spine_delta = None;
        turn.render_scene_plate = false;
        if turn.narration.trim().is_empty() {
            turn.narration = format!("You pause to take stock of {}.", state.current_location);
        }
    }

    // Reconcile any placeholder NPC renames (`replaces_name` or inferred role/descriptor match)
    // across `WorldAtlas`, `PlateSlot` SAM3/portrait aliases, voice aliases, and `state.scene_npcs`
    // BEFORE applying room-state deltas so the renamed NPC never duplicates their placeholder entry
    // (`ALPHA-144`, `ALPHA-145`, `V-UI02`).
    let reconciled_renames = reconcile_npc_renames(app, state, plate_slot, &turn.scene_npcs);

    let AtlasTurnStep {
        location_changed,
        edge_travel_minutes,
        active_place_id,
        canonical_place_name,
        mut cached_plate,
        room_blueprint,
        room_state,
    } = apply_atlas_and_room_updates(app, &turn);

    state.last_music_mood = turn.music_mood;
    state.current_location = canonical_place_name;
    // Dynamic world-clock time dilation (`BL-33`): heavy NPC interactions slow time to
    // 30 real mins / in-game hour; high-pace action/travel/tension runs at 15 real mins / hour.
    let pace_mode = match turn.music_mood {
        MusicMood::Danger
        | MusicMood::CombatStart
        | MusicMood::Tension
        | MusicMood::Exploration => "high_pace",
        _ if !state.scene_npcs.is_empty() || turn.npc_speech.is_some() => "heavy_interaction",
        _ => "high_pace",
    };
    app.narrative().set_clock_pace_mode(pace_mode);

    let SpineTurnStep {
        is_admin_override,
        period_changed,
        actual_delta_mins,
        updated_spine,
    } = apply_spine_and_clock_updates(
        app,
        state,
        &turn,
        SpineUpdateContext {
            party,
            action_text,
            active_place_id: &active_place_id,
            location_changed,
            edge_travel_minutes,
            is_clarification,
            cached_plate: &mut cached_plate,
        },
    );
    apply_visual_condition_updates(
        app,
        state,
        party,
        &turn.visual_condition_updates,
        &turn.scene_npcs,
    );

    let StageSyncOutcome {
        visual_strategy,
        render_plate,
        render_beat_inset,
        has_narration,
        mut effective_npc_speech,
    } = sync_stage_plates_and_npcs(
        app,
        state,
        &mut turn,
        StageSyncContext {
            active_place_id: &active_place_id,
            location_changed,
            period_changed,
            is_admin_override,
            action_target,
            gm_escalation,
            cached_plate: cached_plate.as_ref(),
            room_state: room_state.as_ref(),
            updated_spine: &updated_spine,
            reconciled_renames: &reconciled_renames,
            plate_slot,
        },
    )
    .await;

    let EpistemicTurnOutcome {
        primary_addressed_npc,
        npc_emotional_state,
    } = resolve_confirmed_npc_pass2_and_beats(
        app,
        state,
        &mut turn,
        &mut effective_npc_speech,
        &mut thinking_region,
        EpistemicTurnContext {
            party,
            action_seat,
            actor_name,
            action_kind,
            action_text,
            action_target,
            active_place_id: &active_place_id,
            room_blueprint: room_blueprint.as_ref(),
            room_state: room_state.as_ref(),
            updated_spine: &updated_spine,
            actual_delta_mins,
            is_admin_override,
            is_clarification,
            has_narration,
            plate_slot,
            speculative_npc_reply,
        },
    )
    .await;

    let TurnMechanicsOutcome {
        mut resolved_roll,
        magic_applied_summary,
    } = resolve_turn_mechanics(
        app,
        state,
        &turn,
        party,
        actor_name,
        updated_spine.world_clock.total_minutes(),
    )
    .await;

    let Some(voice) = voice_and_present_primary_turn(
        app,
        state,
        cancel_rx,
        PrimaryVoiceContext {
            turn: &turn,
            has_narration,
            action_seat,
            location_changed,
            active_place_id: &active_place_id,
            effective_npc_speech: effective_npc_speech.as_ref(),
            npc_emotional_state: npc_emotional_state.as_ref(),
            resolved_roll_summary: resolved_roll
                .as_ref()
                .map(|(summary, _, _)| summary.as_str()),
            magic_applied_summary: magic_applied_summary.as_deref(),
            player_speaking_region: player_speaking_region.as_deref(),
            thinking_region: thinking_region.as_deref(),
            plate_slot,
        },
    )
    .await
    else {
        return;
    };

    let battle_launched = maybe_launch_turn_combat(
        app,
        state,
        &mut resolved_roll,
        CombatLaunchContext {
            turn: &turn,
            action_seat,
            action_target,
            primary_addressed_npc: primary_addressed_npc.as_deref(),
            effective_npc_speech: effective_npc_speech.as_ref(),
        },
    )
    .await;

    let plate_rendered = trigger_turn_visuals_and_leads(
        app,
        state,
        VisualsAndLeadsContext {
            active_place_id: &active_place_id,
            turn: &turn,
            location_changed,
            render_plate,
            render_beat_inset,
            battle_launched,
            action_seat,
            effective_npc_speech: effective_npc_speech.as_ref(),
            cached_plate: cached_plate.as_ref(),
            room_blueprint: room_blueprint.as_ref(),
            room_state: room_state.as_ref(),
            plate_slot,
        },
    )
    .await;

    deliver_primary_npc_and_followups(
        app,
        state,
        &mut turn,
        cancel_rx,
        FollowupDeliveryContext {
            seat_ids,
            party,
            action_seat,
            actor_name,
            action_text,
            action_target,
            active_place_id: &active_place_id,
            room_blueprint,
            room_state,
            plate_slot,
            npc_followup,
            effective_npc_speech,
            primary_addressed_npc,
            resolved_roll,
            battle_launched,
            plate_rendered,
            visual_strategy,
            voice,
            turn_started,
            fast_path,
        },
    )
    .await;
}

async fn voice_and_present_primary_turn(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    cancel_rx: &mut watch::Receiver<bool>,
    ctx: PrimaryVoiceContext<'_>,
) -> Option<PrimaryVoiceOutcome> {
    let PrimaryVoiceContext {
        turn,
        has_narration,
        action_seat,
        location_changed,
        active_place_id,
        effective_npc_speech,
        npc_emotional_state,
        resolved_roll_summary,
        magic_applied_summary,
        player_speaking_region,
        thinking_region,
        plate_slot,
    } = ctx;

    // 2. Voice Storyteller 3rd-person narration (when non-empty) and optional 1st-person NPC
    //    dialogue concurrently in distinct voices (`ALPHA-040`, `ALPHA-045`, `ALPHA-057`,
    //    `ALPHA-086`). When `narration` is empty for a direct NPC reply, skip DM TTS completely.
    let expressive_tts = crate::narrative::engine_v2::is_expressive_tts_enabled(app);
    let (narration_voiced, npc_voiced) = match app.speech_if_audible() {
        Some(speech) => {
            let narrate_fut = async {
                if has_narration {
                    let (_clean, tts_narration, expression) = resolve_narration_tts_expression(
                        &turn.narration,
                        turn.narration_performance.as_deref(),
                        turn.narration_delivery,
                        turn.music_mood,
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
                match effective_npc_speech {
                    Some(npc) if !npc.private_to_acting_hero => {
                        let age = resolved_npc_voice_age(npc, &state.scene_npcs);
                        let (_clean, tts_line, expression) = resolve_npc_tts_expression(
                            &npc.line,
                            npc.spoken_performance.as_deref(),
                            npc.delivery,
                            npc_emotional_state,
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

    // Wait for the player's own minimum bubble dwell before quieting their bubble for Storyteller
    // narration or NPC dialogue (`ALPHA-136`).
    let player_dwell_wait =
        speech_queue_remaining(state.active_tv_speech_until, tokio::time::Instant::now());
    if !player_dwell_wait.is_zero() {
        app.record_line(format!(
            "NARRATIVE speech_queue_wait reason=player_bubble_dwell wait_ms={}",
            player_dwell_wait.as_millis()
        ));
        if !wait_for_active_tv_speech(state.active_tv_speech_until, cancel_rx).await {
            return None;
        }
    }

    let region_match = effective_npc_speech.and_then(|npc| {
        plate_slot
            .find_speaker_region(&npc.speaker)
            .or_else(|| find_speaker_in_backdrop(app, &npc.speaker))
    });

    let mut changes = vec![SceneChange::Story {
        mark: StoryMark {
            title: state.adventure_title.clone(),
            progress: Some(Progress {
                index: state.scene_index,
                total: state.total_scenes,
                title: Some(state.current_location.clone()),
            }),
        },
    }];
    if has_narration {
        changes.push(SceneChange::Narration {
            text: Some(turn.narration.clone()),
            speaker: Edit::Set(DEFAULT_SPEAKER.to_owned()),
            badge: Edit::Set(Glyph::Star),
            continue_label: Edit::Keep,
            voice: None,
            placement: None,
            progress: Edit::Keep,
        });
    }
    if let Some(player_label) = player_speaking_region {
        let same_speaker = region_match
            .as_ref()
            .is_some_and(|(label, _, _)| label == player_label);
        if !same_speaker {
            changes.push(cue_change(player_label, CueKind::Quiet));
        }
    }
    if let Some(thought_label) = thinking_region {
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
    let _ = crate::playground::apply_scene_changes(app, changes).await;

    crate::seat::routes::show_player_action_indicator(app, None).await;
    if has_narration {
        app.schedule_dm_narration_clear_with_bytes(
            narration_clip.clone(),
            narration_bytes,
            crate::persona::routes::rest_of_narration(&turn.narration),
        );
        let until = narration_bytes
            .is_some_and(|bytes| bytes > 0)
            .then(|| tokio::time::Instant::now() + effective_speech_window(narration_bytes));
        if let Some(next_until) = until {
            let preserved = state
                .active_tv_speech_until
                .map_or(next_until, |prev| prev.max(next_until));
            set_active_tv_speech_until(state, plate_slot, Some(preserved));
        }
    } else if state
        .active_tv_speech_until
        .is_none_or(|prev| prev <= tokio::time::Instant::now())
    {
        set_active_tv_speech_until(state, plate_slot, None);
    }

    // 3. Record primary narration, NPC dialogue, and mechanical roll outcome in Story before any
    //    post-roll reaction beat so follow-up passes see the exact chronological transcript.
    {
        let mut talk = app.seats().talk();
        if has_narration {
            talk.hear(None, &turn.narration);
        }
        if let Some(npc) = effective_npc_speech {
            if npc.private_to_acting_hero {
                talk.hear_private(action_seat, Some(npc.speaker.as_str()), &npc.line);
            } else {
                talk.hear(Some(npc.speaker.as_str()), &npc.line);
            }
        }
        if let Some(summary) = resolved_roll_summary {
            talk.hear(None, summary);
        }
        if let Some(summary) = magic_applied_summary {
            talk.hear(None, summary);
        }
    }

    // 4. Emit Tempo impulses for location change and musical mood (ALPHA-037).
    if location_changed {
        emit_tempo_signal(app, NarrativeSignal::SceneAdvance).await;
        let current_spine = app.narrative().spine_snapshot();
        if !current_spine.has_schedule_for_location(active_place_id) {
            let dossier_app = Arc::clone(app);
            let dossier_place_id = active_place_id.to_owned();
            let dossier_place_name = state.current_location.clone();
            tokio::spawn(async move {
                if let Err(err) = crate::narrative::generate_location_town_dossier(
                    &dossier_app,
                    &dossier_place_id,
                    &dossier_place_name,
                )
                .await
                {
                    dossier_app.record_line(format!(
                        "NARRATIVE town_dossier_failed place={dossier_place_id:?} error={err}"
                    ));
                }
            });
        }
    }
    emit_tempo_signal(app, NarrativeSignal::Mood(turn.music_mood)).await;

    Some(PrimaryVoiceOutcome {
        narration_played: matches!(narration_voiced, Some(crate::speech::Voiced::Played { .. })),
        npc_played: matches!(npc_voiced, Some(crate::speech::Voiced::Played { .. })),
        narration_clip,
        narration_bytes,
        npc_clip,
        npc_bytes,
        region_match,
    })
}

async fn trigger_turn_visuals_and_leads(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    ctx: VisualsAndLeadsContext<'_>,
) -> bool {
    let VisualsAndLeadsContext {
        active_place_id,
        turn,
        location_changed,
        render_plate,
        render_beat_inset,
        battle_launched,
        action_seat,
        effective_npc_speech,
        cached_plate,
        room_blueprint,
        room_state,
        plate_slot,
    } = ctx;

    // 6. Scene-plate update schedule with 1-turn same-location cooldown, 60s refresh interval,
    //    room blueprint consistency, hero refs, Free Roam NPCs for SAM3, continuity, action-first
    //    fresh combat plates, and superseded-job cancellation (`ALPHA-036`, `ALPHA-043`,
    //    `ALPHA-045`, `ALPHA-057`, `ALPHA-059`, `ALPHA-062`, `ALPHA-063`, `ALPHA-091`,
    //    `ALPHA-163`).
    let mut plate_rendered = false;
    if render_plate {
        if battle_launched || app.battle_session().status().active {
            app.record_line_and_echo("NARRATIVE plate_skipped reason=battle_active".to_owned());
        } else {
            trigger_turn_plate_render(
                app,
                state,
                plate_slot,
                TurnPlateContext {
                    active_place_id,
                    turn,
                    location_changed,
                    cached_plate,
                    room_blueprint,
                    room_state,
                },
            )
            .await;
            plate_rendered = true;
        }
    } else if render_beat_inset {
        if battle_launched || app.battle_session().status().active {
            app.record_line_and_echo("NARRATIVE plate_skipped reason=battle_active".to_owned());
        } else {
            trigger_beat_inset_render(
                app,
                state,
                plate_slot,
                BeatInsetContext {
                    active_place_id,
                    turn,
                    actor_seat: action_seat,
                    speaker_name: effective_npc_speech.map(|npc| npc.speaker.as_str()),
                    room_blueprint,
                },
            )
            .await;
        }
    }

    let _ = apply_lead_update(
        app,
        state,
        active_place_id,
        turn.lead_update.as_ref(),
        turn.story_lead_update.as_deref(),
    )
    .await;

    plate_rendered
}

async fn deliver_primary_npc_and_followups(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    turn: &mut StorytellerTurn,
    cancel_rx: &mut watch::Receiver<bool>,
    ctx: FollowupDeliveryContext<'_>,
) {
    let FollowupDeliveryContext {
        seat_ids,
        party,
        action_seat,
        actor_name,
        action_text,
        action_target,
        active_place_id,
        room_blueprint,
        room_state,
        plate_slot,
        npc_followup,
        effective_npc_speech,
        primary_addressed_npc,
        resolved_roll,
        mut battle_launched,
        plate_rendered,
        visual_strategy,
        voice,
        turn_started,
        fast_path,
    } = ctx;

    // 7. Deliver 1st-person primary NPC voice + TV highlight callout (SAM3 region match when
    //    available). Quiet-Storyteller direct NPC turns have `narration_clip == None`, delivering
    //    immediately with zero sequencing delay (`ALPHA-086`). When an NPC-to-NPC exchange will
    //    follow (and no post-roll resolution beat is pending), hand any narration-sequencing delay
    //    to `run_npc_exchange_loop` so the exchange stays cleanly ordered and interruptible.
    let max_exchange_beats = usize::from(app.narrative().v2_config().max_exchange_beats).min(
        usize::from(df_narrative::engine::config::MAXIMUM_EXCHANGE_BEATS),
    );
    let will_run_post_roll = resolved_roll.is_some() && !battle_launched && !*cancel_rx.borrow();
    let primary_has_exchange = !will_run_post_roll
        && !battle_launched
        && effective_npc_speech.as_ref().is_some_and(|npc| {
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
    let primary_exchange_seed = if let Some(npc) = effective_npc_speech.clone() {
        let tv_npc = if npc.private_to_acting_hero {
            observer_safe_private_speech(&npc, actor_name)
        } else {
            npc.clone()
        };
        if voice.narration_clip.is_some() && voice.npc_clip.is_some() {
            let delay = AppState::estimated_audio_duration(voice.narration_bytes.unwrap_or(0))
                .min(MAXIMUM_NPC_SEQUENCING_DELAY);
            if primary_has_exchange {
                Some(NpcExchangeSeed {
                    npc,
                    clip_name: voice.npc_clip,
                    clip_bytes: voice.npc_bytes,
                    region_match: voice.region_match,
                    pending_narration_delay: Some(delay),
                    already_presented: false,
                })
            } else {
                let total_window = delay
                    .saturating_add(effective_speech_window(voice.npc_bytes))
                    .min(Duration::from_millis(MAXIMUM_SPEECH_QUEUE_WAIT_MS));
                set_active_tv_speech_until(
                    state,
                    plate_slot,
                    Some(tokio::time::Instant::now() + total_window),
                );
                let follow_app = Arc::clone(app);
                let follow_clip = voice.npc_clip;
                let follow_bytes = voice.npc_bytes;
                let follow_region = voice.region_match;
                let follow_handle = tokio::spawn(async move {
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    present_npc_speech(
                        &follow_app,
                        &tv_npc,
                        follow_clip,
                        follow_bytes,
                        follow_region,
                    )
                    .await;
                });
                *npc_followup.lock().unwrap_or_else(PoisonError::into_inner) = Some(follow_handle);
                None
            }
        } else {
            present_npc_speech(
                app,
                &tv_npc,
                voice.npc_clip,
                voice.npc_bytes,
                voice.region_match,
            )
            .await;
            set_active_tv_speech_until(
                state,
                plate_slot,
                Some(tokio::time::Instant::now() + effective_speech_window(voice.npc_bytes)),
            );
            primary_has_exchange.then_some(NpcExchangeSeed {
                npc,
                clip_name: None,
                clip_bytes: voice.npc_bytes,
                region_match: None,
                pending_narration_delay: None,
                already_presented: true,
            })
        }
    } else {
        None
    };

    // 8. Automatic post-roll consequence & direct NPC reaction beat (`ALPHA-115`): whenever a
    //    mechanical roll executed without launching combat, wait cleanly for the dice to settle
    //    and run ONE bounded resolution pass (with `roll_request` hard-cleared so rolls never
    //    recurse) before opening the next party Ask.
    let resolved_roll_summary = resolved_roll
        .as_ref()
        .map(|(summary, _, _)| summary.as_str());
    let mut final_resolved_asks = resolve_seat_asks(seat_ids, party, turn, resolved_roll_summary);
    let mut exchange_seed = primary_exchange_seed;
    let mut post_roll_npc_voiced = false;
    if let Some((roll_summary, roll_outcome, decisive_breakthrough)) = &resolved_roll
        && !battle_launched
        && !*cancel_rx.borrow()
    {
        let speech_playing =
            app.speech_if_audible().is_some() && (voice.narration_played || voice.npc_played);
        let settle_delay =
            post_roll_settle_delay_with_lua_policy(app.as_ref(), turn.music_mood, speech_playing);
        if !wait_for_roll_settle(cancel_rx, settle_delay).await {
            return;
        }
        if !app.battle_session().status().active {
            let roll_target = turn
                .roll_request
                .as_ref()
                .and_then(|roll| roll.target_name.as_deref())
                .or(primary_addressed_npc.as_deref())
                .or(action_target);
            if let Some(outcome) = run_post_roll_resolution_beat(
                app,
                state,
                PostRollContext {
                    seat_ids,
                    party,
                    action_seat,
                    actor_name,
                    roll_target,
                    primary_addressed_npc: primary_addressed_npc.as_deref(),
                    roll_summary,
                    roll_outcome,
                    decisive_breakthrough: *decisive_breakthrough,
                    active_place_id,
                    plate_slot,
                    npc_followup,
                },
            )
            .await
            {
                final_resolved_asks = outcome.resolved_asks;
                battle_launched |= outcome.battle_launched;
                post_roll_npc_voiced = outcome.npc_voiced;
                exchange_seed = if battle_launched {
                    None
                } else {
                    outcome.exchange_seed
                };
            }
        }
    }

    if *cancel_rx.borrow() {
        return;
    }

    // 9 & 10. Direct NPC-to-NPC exchange + party Ask (`ALPHA-111`, `ALPHA-114`, `X10`, `V-UX01`):
    // when an explicit `addressed_npc` exchange is queued, deliver all follow-up beats before
    // unlocking `post_seat_asks` whenever audio is not playing OR it is a fast 1-2 beat exchange
    // (and always deliver at least Beat 1 pre-unlock on longer voiced exchanges), so controls
    // never unlock prematurely while follow-up NPC beats are still landing and stale Beat-1 cards
    // cannot linger after being answered.
    let mut asking_cards = final_resolved_asks.fallback_cards();
    // Cap follow-up cross-talk at 1 beat whenever this turn already resolved a roll or escalated
    // into violence/danger, saving latency and preventing circular banter loops.
    let effective_mood = if matches!(turn.music_mood, MusicMood::Danger | MusicMood::CombatStart) {
        turn.music_mood
    } else {
        state.last_music_mood
    };
    let lua_exchange_policy = eval_turn_policy(
        app.as_ref(),
        &df_roleplay_script::TurnPolicyInput {
            has_roll: resolved_roll_summary.is_some(),
            music_mood: effective_mood.key().to_owned(),
            speech_playing: app.speech_if_audible().is_some(),
            ..df_roleplay_script::TurnPolicyInput::default()
        },
    );
    let violence_or_roll = resolved_roll_summary.is_some()
        || matches!(turn.music_mood, MusicMood::Danger | MusicMood::CombatStart)
        || matches!(
            state.last_music_mood,
            MusicMood::Danger | MusicMood::CombatStart
        );
    let effective_max_exchange_beats = lua_exchange_policy.as_ref().map_or_else(
        || {
            if violence_or_roll {
                max_exchange_beats.min(1)
            } else {
                max_exchange_beats
            }
        },
        |policy| max_exchange_beats.min(policy.max_exchange_beats),
    );
    let pre_unlock_beats = if lua_exchange_policy.as_ref().map_or_else(
        || app.speech_if_audible().is_none() || effective_max_exchange_beats <= 2,
        |policy| policy.pre_unlock_exchange_beats,
    ) {
        effective_max_exchange_beats
    } else {
        1
    };
    let card_history_window = lua_exchange_policy
        .as_ref()
        .map_or(MAXIMUM_ROLLING_SUGGESTED_LABELS, |policy| {
            policy.card_history_window
        });
    let (latest_blueprint, latest_room_state) = if !battle_launched && exchange_seed.is_some() {
        app.narrative()
            .atlas_snapshot()
            .and_then(|atlas| {
                atlas
                    .node(active_place_id)
                    .map(|node| (node.room_blueprint.clone(), node.room_state.clone()))
            })
            .unwrap_or((room_blueprint, room_state))
    } else {
        (room_blueprint, room_state)
    };
    let (beat1_delivered, continuation_seed, beat1_reply) = if !battle_launched
        && pre_unlock_beats > 0
        && let Some(seed) = exchange_seed
    {
        run_npc_exchange_loop(
            app,
            state,
            seed,
            NpcExchangeContext {
                seat_ids,
                party,
                actor_name,
                original_player_action: action_text,
                pass1_narration: &turn.narration,
                action_seat,
                active_seat_asks: &[],
                active_place_id,
                room_blueprint: latest_blueprint.as_ref(),
                room_state: latest_room_state.as_ref(),
                plate_slot,
                cancel_rx,
                max_beats: pre_unlock_beats,
                beat_offset: 0,
            },
        )
        .await
    } else {
        (0, None, None)
    };

    if *cancel_rx.borrow() {
        return;
    }

    if let Some((beat1_speaker, reply)) = beat1_reply {
        apply_pass2_grounded_asks(turn, &reply, party, action_seat, actor_name, &beat1_speaker);
        final_resolved_asks = resolve_seat_asks(seat_ids, party, turn, resolved_roll_summary);
        asking_cards = final_resolved_asks.fallback_cards();
    }

    let (mut ask_id, active_seat_asks) = post_seat_asks(app, seat_ids, final_resolved_asks);
    record_previous_suggested_cards(
        &state.adventure_title,
        active_place_id,
        &asking_cards,
        card_history_window,
    );
    save_loop_checkpoint(app, state, plate_slot, &asking_cards);

    let remaining_exchange_beats = effective_max_exchange_beats.saturating_sub(beat1_delivered);
    if !battle_launched
        && remaining_exchange_beats > 0
        && let Some(next_seed) = continuation_seed
    {
        let (more_beats, _, more_reply) = run_npc_exchange_loop(
            app,
            state,
            next_seed,
            NpcExchangeContext {
                seat_ids,
                party,
                actor_name,
                original_player_action: action_text,
                pass1_narration: &turn.narration,
                action_seat,
                active_seat_asks: &active_seat_asks,
                active_place_id,
                room_blueprint: latest_blueprint.as_ref(),
                room_state: latest_room_state.as_ref(),
                plate_slot,
                cancel_rx,
                max_beats: remaining_exchange_beats,
                beat_offset: beat1_delivered,
            },
        )
        .await;
        if more_beats > 0 {
            if let Some((latest_speaker, reply)) = more_reply
                && exchange_interruption_reason(app, seat_ids, &active_seat_asks, cancel_rx)
                    .is_none()
            {
                apply_pass2_grounded_asks(
                    turn,
                    &reply,
                    party,
                    action_seat,
                    actor_name,
                    &latest_speaker,
                );
                let refreshed_asks =
                    resolve_seat_asks(seat_ids, party, turn, resolved_roll_summary);
                asking_cards = refreshed_asks.fallback_cards();
                ask_id = post_seat_asks(app, seat_ids, refreshed_asks).0;
                record_previous_suggested_cards(
                    &state.adventure_title,
                    active_place_id,
                    &asking_cards,
                    card_history_window,
                );
            }
            save_loop_checkpoint(app, state, plate_slot, &asking_cards);
        }
    }

    if visual_strategy.is_composition() {
        let stage_location_id = if active_place_id.is_empty() {
            state.current_location.as_str()
        } else {
            active_place_id
        };
        let speaking_npc = effective_npc_speech
            .as_ref()
            .map(|npc| npc.speaker.as_str());
        let speech_beat = usize::try_from(state.turn_number).unwrap_or(0);
        sync_live_storybook_stage(
            app,
            stage_location_id,
            turn.camera_shot.key(),
            &state.scene_npcs,
            speaking_npc,
            speech_beat,
            Some(turn.music_mood),
        )
        .await;
    }

    let npc_gender = effective_npc_speech
        .as_ref()
        .map_or("none", |npc| npc.voice_gender.key());
    let any_npc_voiced = voice.npc_played || post_roll_npc_voiced;
    let timing_speaker = effective_npc_speech
        .as_ref()
        .map(|npc| npc.speaker.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            let trimmed = turn.speaker.trim();
            if trimmed.is_empty() {
                "Storyteller"
            } else {
                trimmed
            }
        });
    app.record_line(format!(
        "NARRATIVE turn_timing turn={} total_ms={} fast_path={fast_path} speaker={timing_speaker:?}",
        state.turn_number,
        turn_started.elapsed().as_millis(),
    ));
    app.record_line_and_echo(format!(
        "NARRATIVE turn_done turn={} location={:?} mood={} shot={} voiced={} npc_voiced={} \
         gender={npc_gender} npcs={} plate={} ask={ask_id}",
        state.turn_number,
        state.current_location,
        turn.music_mood.key(),
        turn.camera_shot.key(),
        voice.narration_played,
        any_npc_voiced,
        state.scene_npcs.len(),
        plate_rendered,
    ));
}
