//! Confirmed-NPC Layer B epistemic Pass-2 dialogue resolution, Layer A + Narrative Engine v2
//! witness-scoped beat recording, emotion shift commit, and v2 turn effect commit (`ALPHA-069`,
//! `ALPHA-083`).

use crate::narrative::engine_v2::{
    Pass2NpcContextInput, WitnessedBeatInput, canonical_npc_id, record_v2_witnessed_beat,
};
use crate::narrative::scene_plate::PlateSlot;
use crate::narrative::story_spine::{ActPhase, MilestoneStatus, StorySpineState};
use crate::narrative::storybook_stage::{npc_actor_key, storybook_element_id};
use crate::seat::adventure::AdventureMode;
use crate::state::AppState;
use crate::world::atlas::{RoomBlueprint, RoomState};
use df_knowledge::memory::EmotionalState;
use df_scene_layout::CueKind;
use std::sync::Arc;

use super::DmLoopState;
use super::card_history::attach_previous_suggested_labels;
use super::clues::record_witnessed_beat;
use super::epistemic::{
    NpcDialogueReply, NpcEpistemicContext, apply_npc_dialogue_reply_fields,
    apply_pass2_fallback_to_turn, apply_pass2_grounded_asks, apply_pass2_reply_to_turn,
    attach_proposed_clue_from_pass1, build_npc_epistemic_facts_with_spine,
    finalize_npc_speech_line, generate_npc_dialogue_bounded,
};
use super::facts::PartyHeroSnapshot;
use super::inventory_spells::attach_timed_spell_facts;
use super::prompts::DEFAULT_SPEAKER;
use super::schema::{NpcSpeech, StorytellerTurn};
use super::speech_timing::{cue_change, cue_change_with_name, observer_safe_private_speech};
use super::v2_bridge::{
    commit_npc_emotion_shift, commit_v2_turn_effects_inner, enrich_pass2_facts_from_v2,
};

pub(super) struct EpistemicTurnContext<'a> {
    pub(super) party: &'a [PartyHeroSnapshot],
    pub(super) action_seat: u64,
    pub(super) actor_name: &'a str,
    pub(super) action_kind: &'a str,
    pub(super) action_text: &'a str,
    pub(super) action_target: Option<&'a str>,
    pub(super) active_place_id: &'a str,
    pub(super) room_blueprint: Option<&'a RoomBlueprint>,
    pub(super) room_state: Option<&'a RoomState>,
    pub(super) updated_spine: &'a StorySpineState,
    pub(super) actual_delta_mins: u16,
    pub(super) is_admin_override: bool,
    pub(super) has_narration: bool,
    pub(super) plate_slot: &'a Arc<PlateSlot>,
    pub(super) speculative_npc_reply: Vec<(String, NpcDialogueReply)>,
}

pub(super) struct EpistemicTurnOutcome {
    pub(super) primary_addressed_npc: Option<String>,
    pub(super) npc_emotional_state: Option<EmotionalState>,
}

pub(super) async fn resolve_confirmed_npc_pass2_and_beats(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    turn: &mut StorytellerTurn,
    effective_npc_speech: &mut Option<NpcSpeech>,
    thinking_region: &mut Option<String>,
    ctx: EpistemicTurnContext<'_>,
) -> EpistemicTurnOutcome {
    let EpistemicTurnContext {
        party,
        action_seat,
        actor_name,
        action_kind,
        action_text,
        action_target,
        active_place_id,
        room_blueprint,
        room_state,
        updated_spine,
        actual_delta_mins,
        is_admin_override,
        has_narration,
        plate_slot,
        speculative_npc_reply,
    } = ctx;

    // When a mechanical roll is pending on this turn, suppress pre-roll Pass-2 NPC speech and carry
    // the directly addressed NPC into `run_post_roll_resolution_beat` so the NPC voices ONCE after
    // the roll, already knowing the mechanical outcome!
    let primary_addressed_npc: Option<String> = if turn.roll_request.is_some() {
        effective_npc_speech.take().map(|npc| {
            app.record_line(format!(
                "NARRATIVE pre_roll_npc_deferred speaker={:?} roll={:?}",
                npc.speaker,
                turn.roll_request
                    .as_ref()
                    .map(|roll| roll.label.as_str())
                    .unwrap_or(""),
            ));
            npc.speaker
        })
    } else {
        None
    };

    // Layer B epistemic NPC isolation (`ALPHA-069`, `ALPHA-083`): now that the Storyteller has
    // confirmed which NPC (if any) is replying, show `CueKind::Thinking` ONLY on that confirmed
    // anchored NPC while their bounded dialogue + TTS synthesize.
    if let Some(npc) = effective_npc_speech.as_ref() {
        let resolved_label = plate_slot
            .find_speaker_region(&npc.speaker)
            .map(|(label, _, _)| label)
            .or_else(|| {
                storybook_element_id(&npc_actor_key(&npc.speaker)).map(|id| id.as_str().to_owned())
            });
        if let Some(label) = resolved_label
            && thinking_region.as_deref() != Some(label.as_str())
        {
            app.speaker_rest().cancel();
            if let Some(prev) = thinking_region.take() {
                let _ =
                    crate::playground::apply_scene_change(app, cue_change(&prev, CueKind::Quiet))
                        .await;
            }
            let _ = crate::playground::apply_scene_change(
                app,
                cue_change_with_name(&label, Some(&npc.speaker), CueKind::Thinking),
            )
            .await;
            app.record_line(format!("NARRATIVE npc_thinking region={label}"));
            *thinking_region = Some(label);
        }
    }
    if let Some(npc) = effective_npc_speech.as_mut()
        && app.text().is_some()
    {
        // Only reuse a speculative Pass-2 reply when Pass 1 stayed completely silent AND emitted
        // no world-state mutations (no narration, no fact deltas, no injected world move, no lead
        // update, no roll request, and no combat trigger). Otherwise run Pass 2 grounded in
        // `pass1_narration` so DM and NPC dialogue are 100% congruent!
        let allow_speculative = turn.narration.trim().is_empty()
            && turn.fact_deltas.is_empty()
            && !turn
                .spine_delta
                .as_ref()
                .is_some_and(|delta| delta.world_move_injected)
            && turn.lead_update.is_none()
            && turn.story_lead_update.is_none()
            && turn.roll_request.is_none()
            && turn.combat_trigger.is_none();
        let matched_idx = if allow_speculative {
            speculative_npc_reply
                .iter()
                .position(|(name, _)| name.eq_ignore_ascii_case(&npc.speaker))
        } else {
            if !speculative_npc_reply.is_empty() {
                app.record_line(format!(
                    "NARRATIVE speculative_discarded reason=pass1_state_or_narration speaker={:?}",
                    npc.speaker
                ));
            }
            None
        };
        if let Some(idx) = matched_idx {
            let mut speculative_npc_reply = speculative_npc_reply;
            let (_, reply) = speculative_npc_reply.swap_remove(idx);
            apply_pass2_grounded_asks(turn, &reply, party, action_seat, actor_name, &npc.speaker);
            let metrics = apply_npc_dialogue_reply_fields(npc, reply);
            app.record_line_and_echo(format!(
                "NARRATIVE npc_epistemic_reply_speculative_hit speaker={:?} place_id={active_place_id} \
                 delivery={} chars={} has_v3_tags={} perf_chars={}",
                npc.speaker,
                npc.delivery.as_str(),
                metrics.chars,
                metrics.has_v3_tags,
                metrics.perf_chars,
            ));
        } else {
            if !speculative_npc_reply.is_empty() {
                let guessed: Vec<&str> = speculative_npc_reply
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .collect();
                app.record_line(format!(
                    "NARRATIVE speculative_miss guessed={guessed:?} chosen={:?}",
                    npc.speaker
                ));
            }
            let (mut npc_facts, witnessed_count) = build_npc_epistemic_facts_with_spine(
                &NpcEpistemicContext {
                    npc,
                    current_place_id: active_place_id,
                    place_name: &state.current_location,
                    room_blueprint,
                    room_state,
                    scene_npcs: &state.scene_npcs,
                    party,
                    witnessed_beats: &state.witnessed_beats,
                    current_action_actor: actor_name,
                    current_action_kind: action_kind,
                    current_action_text: action_text,
                    current_action_target: action_target,
                },
                Some(updated_spine),
            );
            attach_previous_suggested_labels(
                &mut npc_facts,
                &state.adventure_title,
                active_place_id,
            );
            attach_timed_spell_facts(
                &mut npc_facts,
                &state.active_timed_spells,
                Some(updated_spine.world_clock.total_minutes()),
            );
            enrich_pass2_facts_from_v2(
                app,
                &mut npc_facts,
                &Pass2NpcContextInput {
                    speaker_id_or_name: &npc.speaker,
                    place_id: active_place_id,
                    place_name: &state.current_location,
                    pass1_narration: &turn.narration,
                    beat_intent: turn.npc_beat_intent.as_ref(),
                    room_blueprint,
                    room_state,
                    current_action_actor: actor_name,
                    current_action_kind: action_kind,
                    current_action_text: action_text,
                    extra_legitimate_knowledge: &npc.npc_knows,
                },
            );
            attach_proposed_clue_from_pass1(
                &mut npc_facts,
                turn.lead_update.as_ref(),
                turn.story_lead_update.as_deref(),
            );
            if let Some(reply) = generate_npc_dialogue_bounded(app, npc_facts).await {
                apply_pass2_reply_to_turn(
                    app,
                    turn,
                    npc,
                    reply,
                    party,
                    action_seat,
                    actor_name,
                    active_place_id,
                    witnessed_count,
                );
            } else {
                // Fail-closed zero-leak fallback: NEVER speak Pass 1's omniscient draft line
                // and NEVER commit Pass 1's proposed clue as if the NPC disclosed it!
                apply_pass2_fallback_to_turn(
                    app,
                    turn,
                    npc,
                    Some((active_place_id, witnessed_count)),
                );
            }
        }
    }
    if let Some(npc) = effective_npc_speech.as_mut() {
        finalize_npc_speech_line(app, npc, turn.npc_beat_intent.as_ref());
    }

    // Layer A per-location witnessed beat log (`ALPHA-069`) + Narrative Engine v2 witness-scoped
    // beats (per-place indexed in `story-memory.json`, zero late-arrival leaks!).
    let beat_present_npcs: Vec<String> = state
        .scene_npcs
        .iter()
        .map(|npc| npc.name.clone())
        .collect();
    let turn_u32 = u32::try_from(state.turn_number).unwrap_or(u32::MAX);

    let npc_emotional_state = effective_npc_speech.as_ref().and_then(|npc| {
        commit_npc_emotion_shift(
            app,
            &npc.speaker,
            actor_name,
            Some(action_seat),
            active_place_id,
            npc.emotion_shift.as_ref(),
            turn_u32,
        )
    });

    if !is_admin_override {
        record_witnessed_beat(
            &mut state.witnessed_beats,
            active_place_id,
            state.turn_number,
            Some(actor_name.to_owned()),
            action_text,
            &beat_present_npcs,
        );
    }
    app.narrative().with_v2_mut(app, |v2| {
        let mut canonical_beat_ids: Vec<String> = party
            .iter()
            .map(|h| format!("hero:seat_{}", h.seat))
            .collect();
        for npc_name in &beat_present_npcs {
            let cid = canonical_npc_id(v2.graph(), npc_name);
            if !cid.is_empty() && !canonical_beat_ids.contains(&cid) {
                canonical_beat_ids.push(cid);
            }
        }
        if !is_admin_override {
            let actor_id = format!("hero:seat_{action_seat}");
            record_v2_witnessed_beat(
                v2,
                &WitnessedBeatInput {
                    place_id: active_place_id,
                    turn: turn_u32,
                    turn_seq: state.turn_number,
                    speaker_id: &actor_id,
                    speaker_name: actor_name,
                    text: action_text,
                    present_entity_ids: &canonical_beat_ids,
                },
            );
        }
        if has_narration {
            record_v2_witnessed_beat(
                v2,
                &WitnessedBeatInput {
                    place_id: active_place_id,
                    turn: turn_u32,
                    turn_seq: state.turn_number,
                    speaker_id: "storyteller",
                    speaker_name: DEFAULT_SPEAKER,
                    text: &turn.narration,
                    present_entity_ids: &canonical_beat_ids,
                },
            );
        }
        if let Some(npc) = effective_npc_speech.as_ref() {
            let speaker_cid = canonical_npc_id(v2.graph(), &npc.speaker);
            let private_present;
            let (beat_text, beat_witnesses): (&str, &[String]) = if npc.private_to_acting_hero {
                private_present = vec![format!("hero:seat_{action_seat}"), speaker_cid.clone()];
                (&npc.line, &private_present)
            } else {
                (&npc.line, &canonical_beat_ids)
            };
            record_v2_witnessed_beat(
                v2,
                &WitnessedBeatInput {
                    place_id: active_place_id,
                    turn: turn_u32,
                    turn_seq: state.turn_number,
                    speaker_id: &speaker_cid,
                    speaker_name: &npc.speaker,
                    text: beat_text,
                    present_entity_ids: beat_witnesses,
                },
            );
        }
    });
    if has_narration {
        record_witnessed_beat(
            &mut state.witnessed_beats,
            active_place_id,
            state.turn_number,
            None,
            &turn.narration,
            &beat_present_npcs,
        );
    }
    if let Some(npc) = effective_npc_speech.as_ref() {
        let safe_private = npc
            .private_to_acting_hero
            .then(|| observer_safe_private_speech(npc, actor_name));
        let recorded_line = safe_private
            .as_ref()
            .map_or(npc.line.as_str(), |safe| safe.line.as_str());
        record_witnessed_beat(
            &mut state.witnessed_beats,
            active_place_id,
            state.turn_number,
            Some(npc.speaker.clone()),
            recorded_line,
            &beat_present_npcs,
        );
    }

    let story_mode_completed = state.adventure_mode == AdventureMode::Story
        && (updated_spine.spine.act_phase == ActPhase::Resolution
            || (!updated_spine.spine.milestones.is_empty()
                && updated_spine.spine.milestones.iter().all(|m| {
                    matches!(
                        m.status,
                        MilestoneStatus::Completed | MilestoneStatus::Bypassed
                    )
                })));
    commit_v2_turn_effects_inner(
        app,
        state,
        turn,
        party,
        active_place_id,
        actual_delta_mins,
        effective_npc_speech.as_ref(),
        &beat_present_npcs,
        story_mode_completed,
        Some(&updated_spine.world_clock),
        Some(action_seat),
    );

    EpistemicTurnOutcome {
        primary_addressed_npc,
        npc_emotional_state,
    }
}
