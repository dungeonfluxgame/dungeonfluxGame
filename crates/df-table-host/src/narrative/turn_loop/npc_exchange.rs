//! Autonomous interruptible NPC-to-NPC voice exchange loop (`ALPHA-114`).

use crate::narrative::engine_v2::{
    Pass2NpcContextInput, WitnessedBeatInput, record_v2_witnessed_beat, resolve_npc_tts_expression,
};
use crate::narrative::scene_plate::PlateSlot;
use crate::speech::{VoiceDelivery, VoiceProfile};
use crate::state::AppState;
use crate::world::atlas::{RoomBlueprint, RoomState};
use df_providers::has_v3_audio_tags;
use df_scene_layout::CueKind;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

use super::DmLoopState;
use super::card_history::attach_previous_suggested_labels;
use super::clues::record_witnessed_beat;
use super::epistemic::{
    NpcDialogueReply, NpcEpistemicContext, build_npc_epistemic_facts_with_spine,
    generate_npc_dialogue_bounded, resolve_exchange_target,
};
use super::facts::PartyHeroSnapshot;
use super::inventory_spells::attach_timed_spell_facts;
use super::lua_policy::exchange_escalation_directive_with_lua_policy;
use super::schema::NpcSpeech;
use super::speech_timing::{
    MAXIMUM_NPC_SEQUENCING_DELAY, cue_change, cue_change_with_name, effective_speech_window,
    observer_safe_private_speech, present_npc_speech, set_active_tv_speech_until,
    voice_speaker_for,
};
use super::v2_bridge::{commit_npc_emotion_shift, enrich_pass2_facts_from_v2};

/// Default additional NPC-to-NPC exchange replies after the primary NPC speaks (`ALPHA-114`;
/// runtime cap is driven by `NarrativeEngineConfig::max_exchange_beats` up to
/// `df_narrative::engine::config::MAXIMUM_EXCHANGE_BEATS`).
#[cfg(test)]
pub(in crate::narrative) const MAXIMUM_NPC_EXCHANGE_BEATS: usize = 3;
/// Interruptible polling interval while pacing an NPC-to-NPC voice exchange (`ALPHA-114`).
const NPC_EXCHANGE_POLL_TICK: Duration = Duration::from_millis(250);

pub(super) struct NpcExchangeSeed {
    pub(super) npc: NpcSpeech,
    pub(super) clip_name: Option<String>,
    pub(super) clip_bytes: Option<u64>,
    pub(super) region_match: Option<(String, Vec<String>, String)>,
    pub(super) pending_narration_delay: Option<Duration>,
    pub(super) already_presented: bool,
}

pub(super) struct NpcExchangeContext<'a> {
    pub(super) seat_ids: &'a [u64],
    pub(super) party: &'a [PartyHeroSnapshot],
    pub(super) actor_name: &'a str,
    pub(super) action_seat: u64,
    pub(super) active_seat_asks: &'a [(u64, u64)],
    pub(super) active_place_id: &'a str,
    pub(super) room_blueprint: Option<&'a RoomBlueprint>,
    pub(super) room_state: Option<&'a RoomState>,
    pub(super) plate_slot: &'a Arc<PlateSlot>,
    pub(super) cancel_rx: &'a mut watch::Receiver<bool>,
    pub(super) max_beats: usize,
    pub(super) beat_offset: usize,
}

pub(super) fn exchange_interruption_reason(
    app: &AppState,
    seat_ids: &[u64],
    active_seat_asks: &[(u64, u64)],
    cancel_rx: &watch::Receiver<bool>,
) -> Option<&'static str> {
    if *cancel_rx.borrow() {
        return Some("cancelled");
    }
    if app.battle_session().status().active {
        return Some("battle_active");
    }
    let talk = app.seats().talk();
    if seat_ids.iter().any(|seat| talk.talk_waiting(*seat) > 0) {
        return Some("player_talk");
    }
    if !active_seat_asks.is_empty()
        && active_seat_asks
            .iter()
            .any(|(seat, ask_id)| talk.ask_of(*seat).map(|ask| ask.id) != Some(*ask_id))
    {
        return Some("player_answer");
    }
    None
}

async fn wait_for_exchange_turn(
    app: &AppState,
    seat_ids: &[u64],
    active_seat_asks: &[(u64, u64)],
    cancel_rx: &mut watch::Receiver<bool>,
    duration: Duration,
) -> Option<&'static str> {
    if let Some(reason) = exchange_interruption_reason(app, seat_ids, active_seat_asks, cancel_rx) {
        return Some(reason);
    }
    if duration.is_zero() {
        return None;
    }
    let deadline = tokio::time::Instant::now() + duration;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return exchange_interruption_reason(app, seat_ids, active_seat_asks, cancel_rx);
        }
        let step = deadline
            .saturating_duration_since(now)
            .min(NPC_EXCHANGE_POLL_TICK);
        tokio::select! {
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    return Some("cancelled");
                }
            }
            _ = tokio::time::sleep(step) => {}
        }
        if let Some(reason) =
            exchange_interruption_reason(app, seat_ids, active_seat_asks, cancel_rx)
        {
            return Some(reason);
        }
    }
}

/// Runs up to `MAXIMUM_NPC_EXCHANGE_BEATS` (3) direct NPC-to-NPC conversational replies with ZERO
/// Storyteller DM narration or DM TTS, polling for player interruption, battle start, or session
/// cancellation between clips and calls (`ALPHA-114`). Returns the number of additional NPC
/// exchange beats delivered.
pub(super) async fn run_npc_exchange_loop(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    seed: NpcExchangeSeed,
    context: NpcExchangeContext<'_>,
) -> (
    usize,
    Option<NpcExchangeSeed>,
    Option<(String, NpcDialogueReply)>,
) {
    let NpcExchangeContext {
        seat_ids,
        party,
        actor_name,
        action_seat,
        active_seat_asks,
        active_place_id,
        room_blueprint,
        room_state,
        plate_slot,
        cancel_rx,
        max_beats,
        beat_offset,
    } = context;

    // If the seed NPC was deferred behind DM narration, wait cleanly for narration to finish and
    // present the seed NPC first.
    if !seed.already_presented {
        let wait = seed.pending_narration_delay.unwrap_or(Duration::ZERO);
        if let Some(reason) =
            wait_for_exchange_turn(app, seat_ids, active_seat_asks, cancel_rx, wait).await
        {
            app.record_line_and_echo(format!(
                "NARRATIVE npc_exchange_interrupted beat=0 from={:?} reason={reason}",
                seed.npc.speaker
            ));
            return (0, None, None);
        }
        present_npc_speech(
            app,
            &seed.npc,
            seed.clip_name,
            seed.clip_bytes,
            seed.region_match,
        )
        .await;
        set_active_tv_speech_until(
            state,
            plate_slot,
            Some(tokio::time::Instant::now() + effective_speech_window(seed.clip_bytes)),
        );
    }

    let spine_snapshot = app.narrative().spine_snapshot();
    let configured_max_beats = usize::from(app.narrative().v2_config().max_exchange_beats).min(
        usize::from(df_narrative::engine::config::MAXIMUM_EXCHANGE_BEATS),
    );
    let mut beats_remaining = max_beats.min(configured_max_beats);
    let expressive_tts = app.narrative().v2_config().expressive_tts;
    let is_private_exchange = seed.npc.private_to_acting_hero;
    let mut delivered = 0_usize;
    let mut prev_speaker = seed.npc.speaker;
    let mut prev_line = seed.npc.line;
    let mut prev_clip_bytes = seed.clip_bytes;
    let mut next_addressed = seed.npc.addressed_npc;
    let mut last_spoken: Option<NpcSpeech> = None;
    let mut last_reply: Option<(String, NpcDialogueReply)> = None;

    while let Some(target_npc) = resolve_exchange_target(
        next_addressed.as_deref(),
        &prev_speaker,
        &state.scene_npcs,
        party,
        beats_remaining,
    )
    .cloned()
    {
        let beat_num = beat_offset + delivered + 1;
        if let Some(reason) =
            exchange_interruption_reason(app, seat_ids, active_seat_asks, cancel_rx)
        {
            app.record_line_and_echo(format!(
                "NARRATIVE npc_exchange_interrupted beat={beat_num} from={:?} to={:?} reason={reason}",
                prev_speaker,
                target_npc.name
            ));
            break;
        }

        // Overlap Beat N+1 generation + TTS with Beat N's audio playback (P1-3): record when
        // Beat N finishes and only await any remaining tail right before presenting Beat N+1.
        let wait_duration = prev_clip_bytes
            .map(AppState::estimated_audio_duration)
            .unwrap_or(Duration::ZERO)
            .min(MAXIMUM_NPC_SEQUENCING_DELAY);
        let beat_ready_at = tokio::time::Instant::now() + wait_duration;

        let target_region = plate_slot
            .find_speaker_region(&target_npc.name)
            .or_else(|| {
                crate::narrative::scene_plate::find_speaker_in_backdrop(app, &target_npc.name)
            });
        let thinking_label = target_region.as_ref().map(|(label, _, _)| label.clone());
        if let Some(label) = &thinking_label {
            let _ = crate::playground::apply_scene_change(
                app,
                cue_change_with_name(label, Some(&target_npc.name), CueKind::Thinking),
            )
            .await;
            app.record_line(format!("NARRATIVE npc_thinking region={label}"));
        }

        // Populate each responding NPC's real EntityCard, witnessed facts, and beliefs (never empty
        // `npc_knows = []`!).
        let npc_known_from_v2: Vec<String> = app.narrative().with_v2_ref(app, |v2| {
            let mut items = Vec::new();
            if let Some(card) = v2.graph().entity(&target_npc.name) {
                if !card.summary.trim().is_empty() {
                    items.push(format!("Role: {}", card.summary.trim()));
                }
                for m in card.motivations.iter().take(2) {
                    items.push(format!("Motivation: {m}"));
                }
            }
            for belief in v2.graph().beliefs_for(&target_npc.name).into_iter().take(4) {
                items.push(belief.claim.clone());
            }
            items
        });
        let draft_speech = NpcSpeech {
            speaker: target_npc.name.clone(),
            line: String::new(),
            voice_gender: target_npc.voice_gender,
            voice_age: target_npc.voice_age,
            delivery: VoiceDelivery::Neutral,
            spoken_performance: None,
            emotion_shift: None,
            npc_knows: npc_known_from_v2,
            addressed_npc: None,
            private_to_acting_hero: is_private_exchange,
        };
        let (mut npc_facts, _witnessed_count) = build_npc_epistemic_facts_with_spine(
            &NpcEpistemicContext {
                npc: &draft_speech,
                current_place_id: active_place_id,
                place_name: &state.current_location,
                room_blueprint,
                room_state,
                scene_npcs: &state.scene_npcs,
                party,
                witnessed_beats: &state.witnessed_beats,
                current_action_actor: &prev_speaker,
                current_action_kind: "npc_talk",
                current_action_text: &prev_line,
                current_action_target: Some(target_npc.name.as_str()),
            },
            Some(&spine_snapshot),
        );
        attach_previous_suggested_labels(&mut npc_facts, &state.adventure_title, active_place_id);
        let escalation_directive = exchange_escalation_directive_with_lua_policy(
            app.as_ref(),
            active_place_id,
            &state.current_location,
            state.last_music_mood,
            &target_npc.name,
        );
        if let Some(directive) = escalation_directive
            && let Some(obj) = npc_facts.as_object_mut()
        {
            obj.insert("exchange_escalation_directive".to_owned(), json!(directive));
        }
        attach_timed_spell_facts(
            &mut npc_facts,
            &state.active_timed_spells,
            Some(spine_snapshot.world_clock.total_minutes()),
        );
        enrich_pass2_facts_from_v2(
            app,
            &mut npc_facts,
            &Pass2NpcContextInput {
                speaker_id_or_name: &target_npc.name,
                place_id: active_place_id,
                place_name: &state.current_location,
                pass1_narration: "",
                beat_intent: None,
                room_blueprint,
                room_state,
                current_action_actor: &prev_speaker,
                current_action_kind: "npc_talk",
                current_action_text: &prev_line,
                extra_legitimate_knowledge: &draft_speech.npc_knows,
            },
        );
        // Race Beat N+1 generation against player interruption every 150ms (P1-1) so a player
        // speaking immediately cancels the in-flight exchange beat instead of stalling 7+ seconds!
        let gen_started = Instant::now();
        let reply = tokio::select! {
            res = generate_npc_dialogue_bounded(app, npc_facts) => res,
            reason = async {
                loop {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    if let Some(reason) = exchange_interruption_reason(app, seat_ids, active_seat_asks, cancel_rx) {
                        return reason;
                    }
                }
            } => {
                if let Some(label) = &thinking_label {
                    let _ = crate::playground::apply_scene_change(app, cue_change(label, CueKind::Quiet)).await;
                }
                app.record_line_and_echo(format!(
                    "NARRATIVE npc_exchange_interrupted beat={beat_num} from={:?} to={:?} reason={reason}",
                    prev_speaker,
                    target_npc.name
                ));
                break;
            }
        };
        let gen_ms = gen_started.elapsed().as_millis();

        if let Some(reason) =
            exchange_interruption_reason(app, seat_ids, active_seat_asks, cancel_rx)
        {
            if let Some(label) = &thinking_label {
                let _ =
                    crate::playground::apply_scene_change(app, cue_change(label, CueKind::Quiet))
                        .await;
            }
            app.record_line_and_echo(format!(
                "NARRATIVE npc_exchange_interrupted beat={beat_num} from={:?} to={:?} reason={reason}",
                prev_speaker,
                target_npc.name
            ));
            break;
        }

        let Some(reply) = reply else {
            if let Some(label) = &thinking_label {
                let _ =
                    crate::playground::apply_scene_change(app, cue_change(label, CueKind::Quiet))
                        .await;
            }
            break;
        };

        let exchange_turn_u32 = u32::try_from(state.turn_number).unwrap_or(u32::MAX);
        let reply_emotional_state = commit_npc_emotion_shift(
            app,
            &target_npc.name,
            actor_name,
            Some(action_seat),
            active_place_id,
            reply.emotion_shift.as_ref(),
            exchange_turn_u32,
        );
        let (clean_reply_line, tts_reply_line, reply_expression) = resolve_npc_tts_expression(
            &reply.line,
            reply.spoken_performance.as_deref(),
            reply.delivery,
            reply_emotional_state.as_ref(),
            expressive_tts,
        );

        let tts_started = Instant::now();
        let voiced = match app.speech_if_audible() {
            Some(speech) => {
                let mut profile = VoiceProfile::new(target_npc.voice_gender, target_npc.voice_age)
                    .with_delivery(reply_expression.delivery);
                if let Some(intensity) = reply_expression.intensity {
                    profile = profile.with_intensity(intensity);
                }
                let voice_key = voice_speaker_for(&state.npc_voice_aliases, &target_npc.name);
                speech.speak_as(voice_key, profile, &tts_reply_line).await
            }
            None => None,
        };
        let tts_ms = tts_started.elapsed().as_millis();
        let (clip_name, clip_bytes) = match &voiced {
            Some(crate::speech::Voiced::Played { clip, bytes, .. }) => {
                (Some(clip.clone()), Some(*bytes))
            }
            _ => (None, None),
        };

        if let Some(reason) =
            exchange_interruption_reason(app, seat_ids, active_seat_asks, cancel_rx)
        {
            if let Some(label) = &thinking_label {
                let _ =
                    crate::playground::apply_scene_change(app, cue_change(label, CueKind::Quiet))
                        .await;
            }
            app.record_line_and_echo(format!(
                "NARRATIVE npc_exchange_interrupted beat={beat_num} from={:?} to={:?} reason={reason}",
                prev_speaker,
                target_npc.name
            ));
            break;
        }

        let spoken = NpcSpeech {
            speaker: target_npc.name.clone(),
            line: clean_reply_line.clone(),
            voice_gender: target_npc.voice_gender,
            voice_age: target_npc.voice_age,
            delivery: reply_expression.delivery,
            spoken_performance: reply.spoken_performance.clone(),
            emotion_shift: reply.emotion_shift.clone(),
            npc_knows: Vec::new(),
            addressed_npc: reply.addressed_npc.clone(),
            private_to_acting_hero: is_private_exchange,
        };
        let tv_spoken = if is_private_exchange {
            observer_safe_private_speech(&spoken, actor_name)
        } else {
            spoken.clone()
        };
        let remaining_before_present =
            beat_ready_at.saturating_duration_since(tokio::time::Instant::now());
        if !remaining_before_present.is_zero()
            && let Some(reason) = wait_for_exchange_turn(
                app,
                seat_ids,
                active_seat_asks,
                cancel_rx,
                remaining_before_present,
            )
            .await
        {
            app.record_line_and_echo(format!(
                "NARRATIVE npc_exchange_interrupted beat={beat_num} from={:?} to={:?} reason={reason}",
                prev_speaker,
                target_npc.name
            ));
            break;
        }
        let fresh_region = plate_slot
            .find_speaker_region(&target_npc.name)
            .or_else(|| {
                crate::narrative::scene_plate::find_speaker_in_backdrop(app, &target_npc.name)
            });
        // Natural 300ms conversational breath between back-to-back NPC voices.
        tokio::time::sleep(Duration::from_millis(300)).await;
        app.record_line(format!(
            "NARRATIVE npc_exchange_timing beat={beat_num} gen_ms={gen_ms} tts_ms={tts_ms} breath_ms=300",
        ));
        present_npc_speech(app, &tv_spoken, clip_name, clip_bytes, fresh_region).await;
        set_active_tv_speech_until(
            state,
            plate_slot,
            Some(tokio::time::Instant::now() + effective_speech_window(clip_bytes)),
        );

        let exchange_present_npcs: Vec<String> = if is_private_exchange {
            vec![prev_speaker.clone(), target_npc.name.clone()]
        } else {
            state
                .scene_npcs
                .iter()
                .map(|npc| npc.name.clone())
                .collect()
        };
        {
            let mut talk = app.seats().talk();
            if is_private_exchange {
                talk.hear_private(action_seat, Some(&target_npc.name), &clean_reply_line);
            } else {
                talk.hear(Some(&target_npc.name), &clean_reply_line);
            }
        }
        record_witnessed_beat(
            &mut state.witnessed_beats,
            active_place_id,
            state.turn_number,
            Some(target_npc.name.clone()),
            &clean_reply_line,
            &exchange_present_npcs,
        );
        app.narrative().with_v2_mut(app, |v2| {
            let mut canonical_exchange_ids: Vec<String> = if is_private_exchange {
                vec![format!("hero:seat_{action_seat}")]
            } else {
                party
                    .iter()
                    .map(|h| format!("hero:seat_{}", h.seat))
                    .collect()
            };
            for npc_name in &exchange_present_npcs {
                let cid = crate::narrative::engine_v2::canonical_npc_id(v2.graph(), npc_name);
                if !cid.is_empty() && !canonical_exchange_ids.contains(&cid) {
                    canonical_exchange_ids.push(cid);
                }
            }
            let speaker_cid =
                crate::narrative::engine_v2::canonical_npc_id(v2.graph(), &target_npc.name);
            record_v2_witnessed_beat(
                v2,
                &WitnessedBeatInput {
                    place_id: active_place_id,
                    turn: u32::try_from(state.turn_number).unwrap_or(u32::MAX),
                    turn_seq: state.turn_number,
                    speaker_id: &speaker_cid,
                    speaker_name: &target_npc.name,
                    text: &clean_reply_line,
                    present_entity_ids: &canonical_exchange_ids,
                },
            );
        });
        state.last_npc_speaker = Some(target_npc.name.clone());

        delivered += 1;
        beats_remaining = beats_remaining.saturating_sub(1);
        let chars = clean_reply_line.chars().count();
        let perf_text = reply.spoken_performance.as_deref().unwrap_or("");
        let has_v3_tags = has_v3_audio_tags(perf_text);
        app.record_line_and_echo(format!(
            "NARRATIVE npc_exchange_beat beat={beat_num} from={:?} to={:?} delivery={} chars={chars} has_v3_tags={has_v3_tags}",
            prev_speaker,
            target_npc.name,
            reply_expression.delivery.as_str(),
        ));

        last_reply = Some((target_npc.name.clone(), reply.clone()));
        prev_speaker = target_npc.name;
        prev_line = clean_reply_line;
        prev_clip_bytes = clip_bytes;
        next_addressed = reply.addressed_npc;
        last_spoken = Some(spoken);
    }

    let continuation_seed = if next_addressed.is_some()
        && let Some(spoken) = last_spoken
    {
        Some(NpcExchangeSeed {
            npc: spoken,
            clip_name: None,
            clip_bytes: prev_clip_bytes,
            region_match: None,
            pending_narration_delay: None,
            already_presented: true,
        })
    } else {
        None
    };

    (delivered, continuation_seed, last_reply)
}
