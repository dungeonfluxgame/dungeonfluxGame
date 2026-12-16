//! Direct-dialogue Pass-2 fast path and speculative parallel Pass-1 / Pass-2 dispatch (`P0-A`,
//! `R5 P0-1`).

use crate::narrative::engine_v2::Pass2NpcContextInput;
use crate::narrative::scene_plate::CameraShot;
use crate::narrative::story_spine::{PacingDirective, StorySpineState, set_world_updating_badge};
use crate::narrative::storybook_stage::npc_actor_key;
use crate::state::AppState;
use crate::world::atlas::{RoomBlueprint, RoomState, SpatialUpdate};
use df_playground::seat::wire::SuggestedLine;
use serde_json::Value;
use std::sync::Arc;

use super::card_history::{attach_previous_suggested_labels, collect_prior_npc_knows};
use super::epistemic::{
    GmAdjudicationNeeded, NpcDialogueReply, NpcEpistemicContext, apply_pass2_grounded_asks,
    build_npc_epistemic_facts_with_spine, generate_npc_dialogue_bounded,
};
use super::facts::PartyHeroSnapshot;
use super::inventory_spells::attach_timed_spell_facts;
use super::schema::{ArrivalMode, NpcSpeech, SceneNpc, SpeakerKind, StorytellerTurn, TurnSceneNpc};
use super::v2_bridge::{TurnFailure, ask_storyteller_turn_with_guard, enrich_pass2_facts_from_v2};
use super::{DmLoopState, IncomingAction};

pub(super) struct Pass1DispatchContext<'a> {
    pub(super) state: &'a DmLoopState,
    pub(super) party: &'a [PartyHeroSnapshot],
    pub(super) seat_ids: &'a [u64],
    pub(super) action: &'a IncomingAction,
    pub(super) actor_name: &'a str,
    pub(super) is_admin_turn: bool,
    pub(super) directive: PacingDirective,
    pub(super) spine_snapshot: &'a StorySpineState,
    pub(super) current_place_id: &'a str,
    pub(super) active_room_blueprint: Option<&'a RoomBlueprint>,
    pub(super) active_room_state: Option<&'a RoomState>,
    pub(super) facts: Value,
}

pub(super) struct Pass1DispatchResult {
    pub(super) pass1_result: Result<StorytellerTurn, TurnFailure>,
    pub(super) speculative_npc_reply: Vec<(String, NpcDialogueReply)>,
    pub(super) fast_path: bool,
    pub(super) gm_escalation: GmAdjudicationNeeded,
}

pub(super) async fn dispatch_pass1_and_speculative_pass2(
    app: &Arc<AppState>,
    ctx: Pass1DispatchContext<'_>,
) -> Pass1DispatchResult {
    let Pass1DispatchContext {
        state,
        party,
        seat_ids,
        action,
        actor_name,
        is_admin_turn,
        directive,
        spine_snapshot,
        current_place_id,
        active_room_blueprint,
        active_room_state,
        mut facts,
    } = ctx;

    let allow_direct_fast_path = !is_admin_turn
        && !matches!(
            directive,
            PacingDirective::InjectWorldMove | PacingDirective::ResolveObstacleNow
        );
    let speculative_target_npc = if allow_direct_fast_path {
        action.target.as_deref().and_then(|target| {
            let trimmed = target.trim();
            state.scene_npcs.iter().find(|npc| {
                npc.name.eq_ignore_ascii_case(trimmed)
                    || npc_actor_key(&npc.name)
                        .trim_start_matches("npc-")
                        .replace('-', "_")
                        .eq_ignore_ascii_case(trimmed)
            })
        })
    } else {
        None
    };
    let speculative_pass2_facts = speculative_target_npc.map(|target_npc| {
        let prior_knows = collect_prior_npc_knows(app, &state.adventure_title, &target_npc.name);
        let synthetic_npc = NpcSpeech {
            speaker: target_npc.name.clone(),
            line: String::new(),
            spoken_performance: None,
            voice_gender: target_npc.voice_gender,
            voice_age: target_npc.voice_age,
            delivery: Default::default(),
            emotion_shift: None,
            npc_knows: prior_knows.clone(),
            addressed_npc: None,
            private_to_acting_hero: false,
        };
        let (mut npc_facts, _) = build_npc_epistemic_facts_with_spine(
            &NpcEpistemicContext {
                npc: &synthetic_npc,
                current_place_id,
                place_name: &state.current_location,
                room_blueprint: active_room_blueprint,
                room_state: active_room_state,
                scene_npcs: &state.scene_npcs,
                party,
                witnessed_beats: &state.witnessed_beats,
                current_action_actor: actor_name,
                current_action_kind: action.kind,
                current_action_text: &action.text,
                current_action_target: action.target.as_deref(),
            },
            Some(spine_snapshot),
        );
        attach_previous_suggested_labels(&mut npc_facts, &state.adventure_title, current_place_id);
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
                place_id: current_place_id,
                place_name: &state.current_location,
                pass1_narration: "",
                beat_intent: None,
                room_blueprint: active_room_blueprint,
                room_state: active_room_state,
                current_action_actor: actor_name,
                current_action_kind: action.kind,
                current_action_text: &action.text,
                extra_legitimate_knowledge: &synthetic_npc.npc_knows,
            },
        );
        (target_npc.name.clone(), npc_facts, prior_knows)
    });

    let (pass1_result, speculative_npc_reply, fast_path, gm_escalation) =
        match (speculative_target_npc, speculative_pass2_facts) {
            (Some(target_npc), Some((target_name, npc_facts, prior_knows))) => {
                // TRUE Direct-Dialogue Fast Path (P0-A): when the player explicitly speaks `To: <NPC>`
                // already in the room (non-admin), run Pass 2 alone (~7s) and synthesize a minimal
                // StorytellerTurn so the NPC answers immediately without a 20-33s Pass 1 wait!
                // If Pass 2 classifies `gm_adjudication_needed != None`, discard the fast reply and
                // escalate to Pass 1 (`ask_storyteller_turn_with_guard`) for authoritative DM rulings.
                let mut escalated_reason = GmAdjudicationNeeded::None;
                let fast_reply = match generate_npc_dialogue_bounded(app, npc_facts).await {
                    Some(reply) if reply.gm_adjudication_needed != GmAdjudicationNeeded::None => {
                        escalated_reason = reply.gm_adjudication_needed;
                        if let Some(incoming) = facts
                            .get_mut("incoming_action")
                            .and_then(Value::as_object_mut)
                        {
                            incoming
                                .insert("direct_dialogue_fast_path".to_owned(), Value::Bool(false));
                            incoming.insert(
                                "gm_adjudication_reason".to_owned(),
                                Value::String(escalated_reason.key().to_owned()),
                            );
                        }
                        app.record_line(format!(
                        "NARRATIVE direct_dialogue_fast_path_escalated reason={:?} speaker={:?}",
                        escalated_reason, target_name,
                    ));
                        None
                    }
                    other => other,
                };
                if let Some(reply) = fast_reply {
                    app.record_line(format!(
                        "NARRATIVE direct_dialogue_fast_path_hit speaker={:?} chars={}",
                        target_name,
                        reply.line.chars().count(),
                    ));
                    let npc_speech = NpcSpeech {
                        speaker: target_npc.name.clone(),
                        line: reply.line.clone(),
                        spoken_performance: reply.spoken_performance.clone(),
                        voice_gender: target_npc.voice_gender,
                        voice_age: target_npc.voice_age,
                        delivery: reply.delivery,
                        emotion_shift: reply.emotion_shift.clone(),
                        npc_knows: prior_knows,
                        addressed_npc: reply.addressed_npc.clone(),
                        private_to_acting_hero: reply.private_to_acting_hero,
                    };
                    let preserved_npcs: Vec<TurnSceneNpc> = state
                        .scene_npcs
                        .iter()
                        .map(|n| TurnSceneNpc {
                            name: n.name.clone(),
                            look: n.look.clone(),
                            voice_gender: n.voice_gender,
                            voice_age: n.voice_age,
                            stage_layer: n.stage_layer,
                            damage_state: n.damage_state,
                            replaces_name: None,
                            visual_condition: None,
                        })
                        .collect();
                    let mut fast_turn = StorytellerTurn {
                        narration: String::new(),
                        narration_delivery: None,
                        narration_performance: None,
                        speaker: target_npc.name.clone(),
                        speaker_kind: SpeakerKind::Npc,
                        npc_speech: Some(npc_speech),
                        npc_beat_intent: None,
                        scene_npcs: preserved_npcs,
                        visual_condition_updates: Vec::new(),
                        location: state.current_location.clone(),
                        prompt_for_party: format!(
                            "{} pauses, waiting for your response. What do you say or do?",
                            target_npc.name
                        ),
                        suggested_actions: vec![
                            SuggestedLine {
                                label: "Press for details".to_owned(),
                                line: "Tell me the rest — what are you still holding back?"
                                    .to_owned(),
                                thing: None,
                            },
                            SuggestedLine {
                                label: "Ease the tension".to_owned(),
                                line: "Take a breath. You can speak plainly with me.".to_owned(),
                                thing: None,
                            },
                            SuggestedLine {
                                label: "Look around".to_owned(),
                                line: "I glance around at the others nearby to see how they react."
                                    .to_owned(),
                                thing: None,
                            },
                        ],
                        seat_asks: Vec::new(),
                        story_lead_update: None,
                        lead_update: None,
                        time_advance_minutes: 1,
                        weather_update: None,
                        active_obstacle_key: None,
                        spine_delta: None,
                        fact_deltas: Vec::new(),
                        clock_deltas: Vec::new(),
                        music_mood: state.last_music_mood,
                        camera_shot: CameraShot::TwoShot,
                        render_scene_plate: false,
                        scene_visual_prompt: String::new(),
                        roll_request: None,
                        magic_action: None,
                        inventory_changes: Vec::new(),
                        combat_trigger: None,
                        spatial_update: SpatialUpdate::Stay,
                        discoveries: Vec::new(),
                        place_mutations: Vec::new(),
                        arrival_mode: ArrivalMode::None,
                        room_blueprint: None,
                        room_state_delta: None,
                    };
                    apply_pass2_grounded_asks(
                        &mut fast_turn,
                        &reply,
                        party,
                        action.seat,
                        actor_name,
                        &target_npc.name,
                    );
                    (
                        Ok(fast_turn),
                        vec![(target_name, reply)],
                        true,
                        GmAdjudicationNeeded::None,
                    )
                } else {
                    (
                        ask_storyteller_turn_with_guard(
                            app,
                            facts,
                            seat_ids,
                            Some(spine_snapshot),
                            state.turn_number,
                        )
                        .await,
                        Vec::new(),
                        false,
                        escalated_reason,
                    )
                }
            }
            _ => {
                // Show immediate Storyteller feedback while Pass 1 runs (P1-5).
                set_world_updating_badge(app, true, Some("Storyteller"));
                // When speaking ambiguously (`To: Everyone`) with present NPCs, speculatively run
                // Pass 2 for up to 2 distinct present NPCs in parallel with Pass 1 (R5 P0-1) so when
                // Pass 1 picks either of them, Pass 2 finishes with 0 ms extra wait!
                let build_candidate = |lead_npc: &SceneNpc| -> (String, Value) {
                    let prior_knows =
                        collect_prior_npc_knows(app, &state.adventure_title, &lead_npc.name);
                    let synthetic_npc = NpcSpeech {
                        speaker: lead_npc.name.clone(),
                        line: String::new(),
                        spoken_performance: None,
                        voice_gender: lead_npc.voice_gender,
                        voice_age: lead_npc.voice_age,
                        delivery: Default::default(),
                        emotion_shift: None,
                        npc_knows: prior_knows,
                        addressed_npc: None,
                        private_to_acting_hero: false,
                    };
                    let (mut npc_facts, _) = build_npc_epistemic_facts_with_spine(
                        &NpcEpistemicContext {
                            npc: &synthetic_npc,
                            current_place_id,
                            place_name: &state.current_location,
                            room_blueprint: active_room_blueprint,
                            room_state: active_room_state,
                            scene_npcs: &state.scene_npcs,
                            party,
                            witnessed_beats: &state.witnessed_beats,
                            current_action_actor: actor_name,
                            current_action_kind: action.kind,
                            current_action_text: &action.text,
                            current_action_target: None,
                        },
                        Some(spine_snapshot),
                    );
                    attach_previous_suggested_labels(
                        &mut npc_facts,
                        &state.adventure_title,
                        current_place_id,
                    );
                    attach_timed_spell_facts(
                        &mut npc_facts,
                        &state.active_timed_spells,
                        Some(spine_snapshot.world_clock.total_minutes()),
                    );
                    enrich_pass2_facts_from_v2(
                        app,
                        &mut npc_facts,
                        &Pass2NpcContextInput {
                            speaker_id_or_name: &lead_npc.name,
                            place_id: current_place_id,
                            place_name: &state.current_location,
                            pass1_narration: "",
                            beat_intent: None,
                            room_blueprint: active_room_blueprint,
                            room_state: active_room_state,
                            current_action_actor: actor_name,
                            current_action_kind: action.kind,
                            current_action_text: &action.text,
                            extra_legitimate_knowledge: &synthetic_npc.npc_knows,
                        },
                    );
                    (lead_npc.name.clone(), npc_facts)
                };
                let mut candidates: Vec<(String, Value)> = Vec::new();
                if !is_admin_turn
                    && action
                        .target
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                {
                    if let Some(last) = state.last_npc_speaker.as_deref()
                        && let Some(npc) = state
                            .scene_npcs
                            .iter()
                            .find(|n| n.name.eq_ignore_ascii_case(last))
                    {
                        candidates.push(build_candidate(npc));
                    }
                    for npc in &state.scene_npcs {
                        if candidates.len() >= 2 {
                            break;
                        }
                        if !candidates
                            .iter()
                            .any(|(name, _)| name.eq_ignore_ascii_case(&npc.name))
                        {
                            candidates.push(build_candidate(npc));
                        }
                    }
                }
                let res = match candidates.len() {
                    2 => {
                        let (name_b, facts_b) = candidates.pop().expect("len 2");
                        let (name_a, facts_a) = candidates.pop().expect("len 1");
                        let (p1, p2a, p2b) = tokio::join!(
                            ask_storyteller_turn_with_guard(
                                app,
                                facts,
                                seat_ids,
                                Some(spine_snapshot),
                                state.turn_number,
                            ),
                            generate_npc_dialogue_bounded(app, facts_a),
                            generate_npc_dialogue_bounded(app, facts_b),
                        );
                        let mut replies = Vec::new();
                        if let Some(reply) = p2a {
                            replies.push((name_a, reply));
                        }
                        if let Some(reply) = p2b {
                            replies.push((name_b, reply));
                        }
                        (p1, replies)
                    }
                    1 => {
                        let (name_a, facts_a) = candidates.pop().expect("len 1");
                        let (p1, p2a) = tokio::join!(
                            ask_storyteller_turn_with_guard(
                                app,
                                facts,
                                seat_ids,
                                Some(spine_snapshot),
                                state.turn_number,
                            ),
                            generate_npc_dialogue_bounded(app, facts_a),
                        );
                        let replies = p2a.map(|reply| vec![(name_a, reply)]).unwrap_or_default();
                        (p1, replies)
                    }
                    _ => (
                        ask_storyteller_turn_with_guard(
                            app,
                            facts,
                            seat_ids,
                            Some(spine_snapshot),
                            state.turn_number,
                        )
                        .await,
                        Vec::new(),
                    ),
                };
                set_world_updating_badge(app, false, None);
                (res.0, res.1, false, GmAdjudicationNeeded::None)
            }
        };

    Pass1DispatchResult {
        pass1_result,
        speculative_npc_reply,
        fast_path,
        gm_escalation,
    }
}
