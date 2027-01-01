//! Narrative Engine v2 bridge: Pass-1 Storyteller LLM calls with CanonGate & pacing guards,
//! spatial update resilience, Pass-2 v2 context enrichment, and atomic v2 turn-effect commits.

use crate::narrative::MusicMood;
use crate::narrative::engine_v2::{
    HarvestTurnInput, HeroSnapshot, NarrativeV2State, Pass1ContextInput, Pass2NpcContextInput,
    SemanticVerdict, build_pass1_v2_facts, build_pass2_v2_npc_facts, spawn_canon_harvester,
    sync_schedule_moves_to_atlas, verify_turn_semantics_with_route,
};
use crate::narrative::story_spine::{
    PacingDirective, StorySpineState, save_story_spine, storyteller_route,
    storyteller_route_with_override, truncate_chars,
};
use crate::seat::adventure::AdventureMode;
use crate::speech::Speech;
use crate::state::AppState;
use crate::text::{ServiceReason, TEXT_DEADLINE, TextAskError, TextRuntime};
use crate::world::atlas::{OccupantDelta, PlaceDiscovery, PlaceMutation, SpatialUpdate};
use df_ai::text::{TextPurpose, TextRequest};
use df_knowledge::memory::{EmotionalState, FactDelta, FactKind, FactVisibility, StoryMemoryStore};
use df_narrative::engine::{CanonGate, DirectorProposal, GateViolationKind, NpcBeatIntent};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::facts::PartyHeroSnapshot;
use super::lua_policy::storyteller_instructions_with_lua_policy;
use super::prompts::{TURN_OUTPUT_NAME, TURN_SCOPE};
use super::schema::{
    NpcEmotionShiftDraft, NpcSpeech, StorytellerTurn, TurnParseError, parse_turn_response,
    storyteller_turn_schema,
};
use super::{DmLoopState, NEXT_TURN_OPERATION};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::narrative) enum TurnFailure {
    InsufficientPool,
    Service(&'static str),
}

#[cfg(test)]
pub(in crate::narrative) async fn ask_storyteller_turn(
    app: &AppState,
    facts: Value,
    seat_ids: &[u64],
) -> Result<StorytellerTurn, TurnFailure> {
    ask_storyteller_turn_with_guard(app, facts, seat_ids, None, 0).await
}

/// Enriches Pass-1 Storyteller `facts` with Narrative Engine v2 context (WorldCharter, Factions,
/// Fronts, Clocks, WorldHistory, Tier 0/1/2 recalled facts & dossiers, and fired off-screen world
/// cues) in prefix-stable order.
pub(super) fn attach_v2_context_to_turn_facts(
    app: &AppState,
    facts: &mut Value,
    state: &DmLoopState,
    party: &[PartyHeroSnapshot],
    current_place_id: &str,
    action_text: &str,
    action_target: Option<&str>,
) {
    let due_world_cues = app.narrative().take_due_world_cues();
    let Some(obj) = facts.as_object_mut() else {
        return;
    };
    let present_entity_ids: Vec<String> = party
        .iter()
        .map(|h| format!("hero:seat_{}", h.seat))
        .chain(state.scene_npcs.iter().map(|n| n.name.clone()))
        .collect();
    let focus_entity_ids: Vec<String> = action_target.into_iter().map(str::to_owned).collect();
    let heroes: Vec<HeroSnapshot> = party
        .iter()
        .map(|h| HeroSnapshot {
            seat: h.seat,
            id: format!("hero:seat_{}", h.seat),
            name: h.name.clone(),
            species: h.species.clone(),
            class: h.class.clone(),
            level: h.level,
            hp: h.hp,
            max_hp: h.max_hp,
            armor_class: h.armor_class,
            ability_modifiers: h.ability_modifiers.clone(),
            proficient_skills: h.proficient_skills.clone(),
            inventory: h.inventory.clone(),
            coins_gp: h.coins_gp,
            backstory: h.backstory.clone(),
            visual_condition: state.hero_visual_conditions.get(&h.seat).cloned(),
        })
        .collect();
    let constraints = app.narrative().constraints();
    let atlas_context = obj
        .get("atlas_context")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let current_room = obj
        .get("current_room")
        .cloned()
        .unwrap_or_else(|| json!({ "place_id": current_place_id }));

    app.narrative().with_v2_ref(app, |v2| {
        let has_v2_world = !v2.runtime.charter.region_name.trim().is_empty()
            || !v2.runtime.factions.is_empty()
            || !v2.runtime.fronts.is_empty()
            || !v2.runtime.clocks.is_empty()
            || v2.graph().facts().next().is_some();
        if !has_v2_world && due_world_cues.is_empty() {
            return;
        }
        let (v2_facts, pack) = build_pass1_v2_facts(
            v2,
            &Pass1ContextInput {
                constraints: &constraints,
                atlas_context: &atlas_context,
                current_room,
                heroes: &heroes,
                present_entity_ids: &present_entity_ids,
                focus_entity_ids: &focus_entity_ids,
                recent_rolls: &state.recent_rolls,
                transcript: &[],
                actor_seat: 0,
                actor_name: "",
                action_kind: "turn",
                action_text,
                action_target,
                due_world_cues: &due_world_cues,
            },
        );
        if let Some(v2_obj) = v2_facts.as_object() {
            if let Some(brief) = v2_obj.get("world_charter_and_fronts") {
                obj.insert("world_charter_and_fronts".to_owned(), brief.clone());
            }
            if !pack.history_callbacks.is_empty()
                && let Some(history) = v2_obj.get("world_history")
            {
                obj.insert("world_history".to_owned(), history.clone());
            }
            if (!pack.pinned_facts.is_empty()
                || !pack.room_facts.is_empty()
                || !pack.recalled_facts.is_empty()
                || !pack.entity_dossiers.is_empty())
                && let Some(recalled) = v2_obj.get("recalled_memory")
            {
                obj.insert("recalled_memory".to_owned(), recalled.clone());
            }
            if let Some(cues) = v2_obj.get("due_world_cues") {
                obj.insert("due_world_cues".to_owned(), cues.clone());
            }
        }
        if v2.runtime.epilogue_ready && !v2.runtime.closing_questions.is_empty() {
            obj.insert(
                "epilogue_directive".to_owned(),
                json!({
                    "ready": true,
                    "closing_questions": v2.runtime.closing_questions,
                }),
            );
        }
    });
}

/// Builds a [`DirectorProposal`] from a parsed [`StorytellerTurn`] for deterministic
/// [`CanonGate::validate`] checking on EVERY attempt (including retries).
fn build_director_proposal_from_parts(
    turn: &StorytellerTurn,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    runtime: &df_narrative::engine::StoryRuntimeState,
    turn_number: u64,
    active_place_id: &str,
) -> DirectorProposal {
    let mut scene_npc_ids: Vec<String> =
        turn.scene_npcs.iter().map(|npc| npc.name.clone()).collect();
    if let Some(speech) = &turn.npc_speech
        && !scene_npc_ids
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&speech.speaker))
    {
        scene_npc_ids.push(speech.speaker.clone());
    }
    let occupant_npc_ids: Vec<String> = turn
        .room_state_delta
        .as_ref()
        .map(|delta| {
            delta
                .occupant_updates
                .iter()
                .filter_map(|update| match update {
                    OccupantDelta::Upsert { name, .. } => Some(name.clone()),
                    OccupantDelta::Remove { .. } => None,
                })
                .collect()
        })
        .unwrap_or_default();

    let npc_beat_intent = turn.npc_beat_intent.clone().or_else(|| {
        turn.npc_speech.as_ref().map(|speech| NpcBeatIntent {
            speaker_id: speech.speaker.clone(),
            addressee_id: speech.addressed_npc.clone(),
            communicative_goal: "respond in character".to_owned(),
            emotional_beat: speech.delivery.as_str().to_owned(),
            granted_new_info: speech.npc_knows.clone(),
        })
    });

    let target_place_id = match &turn.spatial_update {
        SpatialUpdate::MoveToKnown { place_id, .. } => Some(place_id.clone()),
        _ => None,
    };
    let allowed_exit_ids: Vec<String> = atlas
        .and_then(|a| {
            let region = a.active_region()?;
            let mut exits: Vec<String> = region
                .edges
                .iter()
                .filter(|edge| edge.state == crate::world::atlas::EdgeState::Open)
                .filter_map(|edge| edge.target_from(&a.party_location).map(str::to_owned))
                .collect();
            // Also allow destinations whose edges are being unlocked in this same turn.
            for mutation in &turn.place_mutations {
                if let Some(edge_id) = &mutation.unlock_edge_id
                    && let Some(edge) = region.edges.iter().find(|e| e.id == *edge_id)
                    && let Some(dest) = edge.target_from(&a.party_location)
                {
                    exits.push(dest.to_owned());
                }
            }
            Some(exits)
        })
        .unwrap_or_default();

    let turn_u32 = u32::try_from(turn_number).unwrap_or(u32::MAX);
    let world_min = runtime.world_clock.total_minutes();
    let fact_deltas: Vec<FactDelta> = turn
        .fact_deltas
        .iter()
        .cloned()
        .filter_map(|draft| {
            draft.into_fact_delta(
                turn_u32,
                turn_number,
                world_min,
                active_place_id,
                &scene_npc_ids,
            )
        })
        .collect();
    let clock_deltas: Vec<(String, i8)> = turn
        .clock_deltas
        .iter()
        .map(|cd| (cd.clock_id.clone(), cd.delta))
        .collect();
    let mut transition_reasons: Vec<(String, String)> = Vec::new();
    if let Some(spine_delta) = &turn.spine_delta {
        for upd in &spine_delta.npc_updates {
            if let Some(reason) = upd
                .transition_reason
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
            {
                transition_reasons.push((upd.name.clone(), reason.to_owned()));
            }
        }
    }
    for delta in &turn.fact_deltas {
        if let Some(reason) = delta
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
        {
            transition_reasons.push((delta.subject_id.clone(), reason.to_owned()));
        }
    }

    // Allow empty narration on direct-NPC conversation turns without tripping EmptyNarration.
    let effective_narration = if turn.narration.trim().is_empty() && turn.npc_speech.is_some() {
        turn.npc_speech
            .as_ref()
            .map(|s| s.line.clone())
            .unwrap_or_default()
    } else {
        turn.narration.clone()
    };

    DirectorProposal {
        narration: effective_narration,
        scene_npc_ids,
        occupant_npc_ids,
        npc_beat_intent,
        target_place_id,
        allowed_exit_ids,
        fact_deltas,
        clock_deltas,
        transition_reasons,
        failed_roll_occurred: false,
        claimed_mechanical_outcomes: Vec::new(),
        resolved_mechanical_outcomes: Vec::new(),
    }
}

fn build_director_proposal_for_turn(
    turn: &StorytellerTurn,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    v2: &NarrativeV2State,
    turn_number: u64,
    active_place_id: &str,
) -> DirectorProposal {
    build_director_proposal_from_parts(turn, atlas, &v2.runtime, turn_number, active_place_id)
}

/// Executes a Storyteller turn call through [`storyteller_route`] (`DF_TEXT_STORYTELLER_MODEL` ->
/// fallback to `DF_TEXT_PERSONA_MODEL`/default), enforcing fail-closed [`CanonGate::validate`],
/// `PacingGuard` obstacle cap (`ObstacleStallCapExceeded`), dead-NPC anti-retcon checks (across
/// `scene_npcs`, `npc_speech.speaker`, and `room_state_delta.occupant_updates`), and targeted fast
/// semantic verification on **EVERY attempt** (never disabled on retries).
pub(in crate::narrative) async fn ask_storyteller_turn_with_guard(
    app: &AppState,
    mut facts: Value,
    seat_ids: &[u64],
    spine: Option<&StorySpineState>,
    turn_number: u64,
) -> Result<StorytellerTurn, TurnFailure> {
    let Some(text) = app.text() else {
        return Err(TurnFailure::Service("no_text_runtime"));
    };
    let route = storyteller_route(&text).map_err(|_| TurnFailure::Service("invalid_model"))?;
    let resolve_obstacle_now = spine.and_then(|s| {
        (s.pacing.directive(turn_number) == PacingDirective::ResolveObstacleNow)
            .then(|| s.pacing.active_obstacle_key.clone())
            .flatten()
    });
    let obstacle_checks = spine.map_or(0, |s| s.pacing.checks_on_current_obstacle);
    let atlas_snapshot = app.narrative().atlas_snapshot();
    let active_place_id = atlas_snapshot
        .as_ref()
        .map(|atlas| atlas.party_location.clone())
        .unwrap_or_default();
    let v2_config = app.narrative().v2_config();
    let storyteller_instructions =
        storyteller_instructions_with_lua_policy(app, &facts, &active_place_id);

    for attempt in 1..=2_u8 {
        let ordinal = NEXT_TURN_OPERATION.fetch_add(1, Ordering::Relaxed);
        let Some(key) = TextRuntime::key(TURN_SCOPE, &format!("turn:{ordinal}")) else {
            return Err(TurnFailure::Service("invalid_key"));
        };
        let request = TextRequest {
            purpose: TextPurpose::Storyteller,
            profile: route.profile().clone(),
            instructions: storyteller_instructions.clone(),
            facts: facts.clone(),
            output_name: TURN_OUTPUT_NAME.to_owned(),
            output_schema: storyteller_turn_schema(),
            deadline: TEXT_DEADLINE,
            images: Vec::new(),
        };
        let seats = seat_ids.to_vec();
        // Fail-closed: enforce obstacle_guard, spine_guard, and CanonGate on EVERY attempt!
        let obstacle_guard = resolve_obstacle_now.clone();
        let spine_guard = spine.cloned();
        let gate_atlas = atlas_snapshot.clone();
        let gate_place_id = active_place_id.clone();
        let (gate_graph, gate_runtime) = app
            .narrative()
            .with_v2_ref(app, |v2| (v2.graph().clone(), v2.runtime.clone()));

        match route
            .ask(&key, &request, move |candidate| {
                let parsed = parse_turn_response(candidate, &seats)?;
                if let Some(active_obstacle) = obstacle_guard.as_deref()
                    && parsed.roll_request.is_some()
                    && parsed.active_obstacle_key.as_deref() == Some(active_obstacle)
                {
                    return Err(TurnParseError::ObstacleStallCapExceeded {
                        obstacle: active_obstacle.to_owned(),
                    });
                }
                if let Some(spine_state) = spine_guard.as_ref() {
                    let mut live_names: Vec<String> = parsed
                        .scene_npcs
                        .iter()
                        .map(|npc| npc.name.clone())
                        .collect();
                    if let Some(speech) = &parsed.npc_speech {
                        live_names.push(speech.speaker.clone());
                    }
                    if let Some(delta) = &parsed.room_state_delta {
                        for upd in &delta.occupant_updates {
                            if let OccupantDelta::Upsert { name, .. } = upd {
                                live_names.push(name.clone());
                            }
                        }
                    }
                    if let Some(dead_npc) = spine_state
                        .detect_dead_npc_contradiction(&live_names, parsed.spine_delta.as_ref())
                    {
                        return Err(TurnParseError::CanonContradiction {
                            speaker: dead_npc.to_owned(),
                        });
                    }
                }
                if gate_graph.entities().next().is_some() || !gate_runtime.clocks.is_empty() {
                    let proposal = build_director_proposal_from_parts(
                        &parsed,
                        gate_atlas.as_ref(),
                        &gate_runtime,
                        turn_number,
                        &gate_place_id,
                    );
                    let verdict = CanonGate::validate(&gate_graph, &gate_runtime, &proposal);
                    if !verdict.passed
                        && let Some(first) = verdict.violations.first()
                    {
                        return Err(TurnParseError::CanonGateViolation {
                            kind: first.kind,
                            detail: first.detail.clone(),
                        });
                    }
                }
                Ok(parsed)
            })
            .await
        {
            Ok(asked) => {
                let candidate = asked.value;
                let hidden_secrets_for_verify: Option<Vec<String>> = if v2_config.verifier_enabled
                    && !text.status().profile.starts_with("scripted")
                {
                    app.narrative().with_v2_ref(app, |v2| {
                        let proposal = build_director_proposal_for_turn(
                            &candidate,
                            atlas_snapshot.as_ref(),
                            v2,
                            turn_number,
                            &active_place_id,
                        );
                        let verdict = CanonGate::validate(v2.graph(), &v2.runtime, &proposal);
                        verdict.needs_semantic_verifier.then(|| {
                            v2.graph()
                                .facts()
                                .filter(|fact| {
                                    fact.is_active()
                                        && (fact.kind == FactKind::Secret
                                            || matches!(fact.visibility, FactVisibility::DmOnly))
                                })
                                .take(12)
                                .map(|fact| fact.text.clone())
                                .collect()
                        })
                    })
                } else {
                    None
                };
                if let Some(hidden_secrets) = hidden_secrets_for_verify
                    && let Ok(verifier_route) =
                        storyteller_route_with_override(&text, v2_config.verifier_model.as_deref())
                {
                    let semantic = match verify_turn_semantics_with_route(
                        &verifier_route,
                        &candidate.narration,
                        candidate.npc_speech.as_ref().map(|s| s.line.as_str()),
                        &hidden_secrets,
                        &[],
                        false,
                    )
                    .await
                    {
                        Ok(verdict) => verdict,
                        Err(_) => SemanticVerdict::pass(),
                    };
                    if !semantic.passed {
                        app.record_line_and_echo(format!(
                            "NARRATIVE semantic_verifier_rejected attempt={attempt} spoiler={} \
                             authority={} reason={:?}",
                            semantic.spoiler_leak, semantic.authority_violation, semantic.reason
                        ));
                        if attempt == 1 {
                            if let Some(obj) = facts.as_object_mut() {
                                obj.insert(
                                    "previous_validation_error".to_owned(),
                                    Value::String(format!(
                                        "semantic verifier rejected turn: {}",
                                        semantic.reason
                                    )),
                                );
                            }
                            continue;
                        }
                        return Err(TurnFailure::Service("semantic_verifier_rejected"));
                    }
                }
                return Ok(candidate);
            }
            Err(TextAskError::Service {
                reason: Some(ServiceReason::InsufficientPool),
                ..
            }) => return Err(TurnFailure::InsufficientPool),
            Err(
                error @ (TextAskError::AnswerRefused(_)
                | TextAskError::ReplayRefused(_)
                | TextAskError::Service {
                    reason: Some(ServiceReason::Invalid),
                    ..
                }),
            ) => {
                let (cause, detail) = error.service_cause();
                let reason = detail.unwrap_or_else(|| cause.key().to_owned());
                let refused_error = match &error {
                    TextAskError::AnswerRefused(err) | TextAskError::ReplayRefused(err) => {
                        Some(err)
                    }
                    TextAskError::Service { .. } => None,
                };
                match refused_error {
                    Some(TurnParseError::ObstacleStallCapExceeded { obstacle }) => {
                        app.record_line_and_echo(format!(
                            "NARRATIVE pacing_obstacle_cap_hit obstacle={obstacle} \
                             checks={obstacle_checks} attempt={attempt}"
                        ));
                    }
                    Some(TurnParseError::CanonContradiction { .. }) => {
                        app.record_line_and_echo(format!(
                            "NARRATIVE canon_contradiction_detected detail={reason:?} \
                             kind={}",
                            GateViolationKind::DeadNpcResurrection.key()
                        ));
                    }
                    Some(TurnParseError::CanonGateViolation { kind, .. }) => {
                        app.record_line_and_echo(format!(
                            "NARRATIVE canon_contradiction_detected detail={reason:?} \
                             kind={}",
                            kind.key()
                        ));
                    }
                    _ => {}
                }
                app.record_line_and_echo(format!(
                    "NARRATIVE turn_answer_rejected reason={reason} attempt={attempt}"
                ));
                if attempt == 1 {
                    if let Some(obj) = facts.as_object_mut() {
                        obj.insert(
                            "previous_validation_error".to_owned(),
                            Value::String(reason),
                        );
                    }
                    continue;
                }
                return Err(TurnFailure::Service(cause.key()));
            }
            Err(error) => {
                let (cause, _detail) = error.service_cause();
                return Err(TurnFailure::Service(cause.key()));
            }
        }
    }
    Err(TurnFailure::Service("answer_refused"))
}

/// Applies a spatial update plus discoveries and place mutations resiliently: if the batch fails
/// because one secondary discovery or mutation is invalid, applies the primary transition first
/// and then validates/applies every valid discovery and mutation individually while returning the
/// rejected item errors for logging (never silently discarding valid items).
pub(in crate::narrative) fn apply_spatial_update_resilient(
    atlas: &mut crate::world::atlas::WorldAtlas,
    update: SpatialUpdate,
    discoveries: &[PlaceDiscovery],
    mutations: &[PlaceMutation],
) -> (
    Result<crate::world::atlas::SpatialApplyOutcome, crate::world::atlas::AtlasError>,
    Vec<String>,
) {
    let mut rejected = Vec::new();
    match atlas.apply_spatial_update(update.clone(), discoveries, mutations) {
        Ok(outcome) => (Ok(outcome), rejected),
        Err(batch_err) if !discoveries.is_empty() || !mutations.is_empty() => {
            let mut applied_unlock_indices = Vec::new();
            for (idx, mutation) in mutations.iter().enumerate() {
                if mutation.unlock_edge_id.is_some()
                    && atlas
                        .apply_spatial_update(
                            SpatialUpdate::Stay,
                            &[],
                            std::slice::from_ref(mutation),
                        )
                        .is_ok()
                {
                    applied_unlock_indices.push(idx);
                }
            }
            let primary = atlas.apply_spatial_update(update, &[], &[]);
            let Ok(mut outcome) = primary else {
                return (Err(batch_err), rejected);
            };
            for discovery in discoveries {
                match atlas.apply_spatial_update(
                    SpatialUpdate::Stay,
                    std::slice::from_ref(discovery),
                    &[],
                ) {
                    Ok(sub) => outcome.discovered_ids.extend(sub.discovered_ids),
                    Err(err) => rejected.push(format!("discovery:{}:{}", discovery.id, err.key())),
                }
            }
            for (idx, mutation) in mutations.iter().enumerate() {
                if applied_unlock_indices.contains(&idx) {
                    continue;
                }
                if let Err(err) = atlas.apply_spatial_update(
                    SpatialUpdate::Stay,
                    &[],
                    std::slice::from_ref(mutation),
                ) {
                    rejected.push(format!("mutation:{}:{}", mutation.place_id, err.key()));
                }
            }
            (Ok(outcome), rejected)
        }
        Err(err) => (Err(err), rejected),
    }
}

/// Enriches Pass-2 epistemic NPC `facts` with Narrative Engine v2's canonical `EntityCard`,
/// audience-filtered `witnessed_facts`, `npc_beliefs`, `world_history`, witness-scoped
/// `room_beats`, `beat_intent`, and Pass-1's sanitized narration (raw dice/DC stripped).
pub(super) fn enrich_pass2_facts_from_v2(
    app: &AppState,
    npc_facts: &mut Value,
    input: &Pass2NpcContextInput<'_>,
) {
    let Some(obj) = npc_facts.as_object_mut() else {
        return;
    };
    let (v2_facts, _pack) = app
        .narrative()
        .with_v2_ref(app, |v2| build_pass2_v2_npc_facts(v2, input));
    let Some(v2_obj) = v2_facts.as_object() else {
        return;
    };
    if let Some(npc_card) = v2_obj.get("npc") {
        obj.insert("npc_card".to_owned(), npc_card.clone());
    }
    if let Some(wf) = v2_obj.get("witnessed_facts") {
        obj.insert("witnessed_facts".to_owned(), wf.clone());
    }
    if let Some(beliefs) = v2_obj.get("npc_beliefs") {
        obj.insert("npc_beliefs".to_owned(), beliefs.clone());
    }
    if let Some(hist) = v2_obj.get("world_history") {
        obj.insert("world_history".to_owned(), hist.clone());
    }
    if let Some(narration) = v2_obj.get("pass1_narration") {
        obj.insert("pass1_narration".to_owned(), narration.clone());
    }
    if let Some(intent) = v2_obj.get("beat_intent")
        && !intent.is_null()
    {
        obj.insert("beat_intent".to_owned(), intent.clone());
    }
    if let Some(acting_hero) = v2_obj.get("acting_hero") {
        obj.insert("acting_hero".to_owned(), acting_hero.clone());
    }
    if let Some(dossiers) = v2_obj.get("dossiers") {
        obj.insert("dossiers".to_owned(), dossiers.clone());
    }
}

/// Infers a fallback [`NpcEmotionShiftDraft`] from an NPC's voice `delivery`, `spoken_performance`
/// stage direction, or active tense/dangerous `music_mood` whenever the model omits an explicit
/// `emotion_shift` block (`BL-39`). Ensures stressed, urgent, or angry NPCs never remain stuck in
/// a relaxed `Calm` sprite pose.
pub(super) fn infer_npc_emotion_shift_from_delivery(
    delivery: df_providers::VoiceDelivery,
    spoken_performance: Option<&str>,
    music_mood: Option<MusicMood>,
) -> Option<NpcEmotionShiftDraft> {
    let perf = spoken_performance.unwrap_or("").to_ascii_lowercase();
    let (primary, intensity) = if perf.contains("panic")
        || perf.contains("frantic")
        || perf.contains("terror")
        || perf.contains("fright")
    {
        ("frightened", 80)
    } else if perf.contains("stress")
        || perf.contains("anxious")
        || perf.contains("nervous")
        || perf.contains("trembl")
        || perf.contains("breathless")
        || perf.contains("tense")
        || perf.contains("strain")
        || perf.contains("worried")
        || perf.contains("rattled")
        || perf.contains("desperat")
        || perf.contains("urgent")
    {
        ("anxious", 74)
    } else if perf.contains("furious")
        || perf.contains("snarl")
        || perf.contains("snap")
        || perf.contains("angry")
        || perf.contains("heated")
        || perf.contains("sharp")
        || perf.contains("bark")
    {
        ("angry", 74)
    } else if perf.contains("griev")
        || perf.contains("sorrow")
        || perf.contains("weary")
        || perf.contains("exhaust")
        || perf.contains("somber")
        || perf.contains("heavy")
    {
        ("weary", 64)
    } else if perf.contains("gasp")
        || perf.contains("shock")
        || perf.contains("startl")
        || perf.contains("awestruck")
    {
        ("awestruck", 70)
    } else if perf.contains("defiant") || perf.contains("fierce") || perf.contains("proud") {
        ("defiant", 68)
    } else if perf.contains("amus") || perf.contains("chuckl") || perf.contains("smirk") {
        ("amused", 58)
    } else if perf.contains("warm") || perf.contains("gentl") || perf.contains("reliev") {
        ("warm", 58)
    } else {
        match delivery {
            df_providers::VoiceDelivery::Frightened => ("frightened", 78),
            df_providers::VoiceDelivery::Urgent => ("anxious", 75),
            df_providers::VoiceDelivery::Whisper | df_providers::VoiceDelivery::Hushed => {
                ("guarded", 65)
            }
            df_providers::VoiceDelivery::Angry | df_providers::VoiceDelivery::Shouting => {
                ("angry", 78)
            }
            df_providers::VoiceDelivery::Weary | df_providers::VoiceDelivery::Solemn => {
                ("weary", 65)
            }
            df_providers::VoiceDelivery::Amused | df_providers::VoiceDelivery::Sarcastic => {
                ("amused", 60)
            }
            df_providers::VoiceDelivery::Warm => ("warm", 60),
            df_providers::VoiceDelivery::Neutral => match music_mood {
                Some(MusicMood::Danger | MusicMood::CombatStart) => ("frightened", 70),
                Some(MusicMood::Tension) => ("anxious", 64),
                _ => return None,
            },
        }
    };
    Some(NpcEmotionShiftDraft {
        primary_emotion: primary.to_owned(),
        intensity,
        underlying_feeling: None,
        triggered_by: Some("live_scene_delivery".to_owned()),
        rapport_delta: 0,
        hero_feeling: None,
    })
}

/// Persists an NPC's emitted [`NpcEmotionShiftDraft`] via `FactDelta::UpdateEntityEmotion` into
/// `v2.memory` and returns the NPC's updated live [`EmotionalState`] when present in the graph.
pub(super) fn commit_npc_emotion_shift(
    app: &AppState,
    speaker_name: &str,
    actor_name: &str,
    action_seat: Option<u64>,
    active_place_id: &str,
    shift: Option<&NpcEmotionShiftDraft>,
    turn_u32: u32,
) -> Option<EmotionalState> {
    if let Some(draft) = shift {
        let mut emotion_err: Option<String> = None;
        let mut save_err: Option<String> = None;
        let (updated, synced_attitude, entity_summary) = app.narrative().with_v2_mut(app, |v2| {
            let location_id = (!active_place_id.trim().is_empty())
                .then(|| active_place_id.trim().to_owned())
                .or_else(|| {
                    (!v2.runtime.current_place_id.trim().is_empty())
                        .then(|| v2.runtime.current_place_id.clone())
                });
            let Some(entity_id) = crate::narrative::engine_v2::ensure_npc_entity_from_scene(
                &mut v2.memory,
                speaker_name,
                "",
                location_id.as_deref(),
                None,
                None,
            ) else {
                return (None, None, None);
            };
            let target_hero_id = v2
                .graph()
                .resolve_entity_id(actor_name)
                .filter(|id| id.starts_with("hero:"))
                .map(str::to_owned)
                .or_else(|| action_seat.map(|seat| format!("hero:seat_{seat}")));
            if let Some(delta) = draft.to_fact_delta(entity_id.clone(), target_hero_id, turn_u32) {
                if let Err(err) = v2.memory.apply_delta(delta) {
                    emotion_err = Some(err.to_string());
                }
                if let Err(err) = v2.save_all() {
                    save_err = Some(err.to_string());
                }
            }
            let card = v2.graph().entity(&entity_id);
            (
                card.map(|c| c.emotional_state.clone()),
                card.map(|c| {
                    crate::narrative::story_spine::NpcDisposition::from_v2_attitude(
                        c.attitude, c.rapport,
                    )
                }),
                card.map(|c| c.summary.clone()),
            )
        });
        if let Some(disposition) = synced_attitude {
            let trimmed_place_id = active_place_id.trim();
            let resolved_place_name = (!trimmed_place_id.is_empty())
                .then(|| {
                    app.narrative()
                        .atlas_snapshot()
                        .and_then(|atlas| atlas.node(trimmed_place_id).map(|n| n.name.clone()))
                })
                .flatten();
            let updated_spine = app.narrative().with_spine_mut(|spine| {
                let ts = spine.world_clock.timestamp();
                let turn_u64 = u64::from(turn_u32);
                let mut matched = false;
                for entry in &mut spine.characters.npcs {
                    if entry.matches_name(speaker_name) {
                        entry.attitude_toward_party = disposition;
                        entry.last_updated_turn = entry.last_updated_turn.max(turn_u64);
                        if !trimmed_place_id.is_empty() {
                            entry.last_seen_place_id = trimmed_place_id.to_owned();
                        }
                        if let Some(place_name) = resolved_place_name.as_deref()
                            && !place_name.trim().is_empty()
                        {
                            entry.last_seen_place_name = place_name.to_owned();
                        }
                        entry.last_seen_time = ts;
                        matched = true;
                    }
                }
                if !matched && let Some(slug) = Speech::npc_voice_slug(speaker_name) {
                    let role = entity_summary
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| truncate_chars(s, 64))
                        .unwrap_or_default();
                    spine
                        .characters
                        .npcs
                        .push(crate::narrative::story_spine::NpcCanonEntry {
                            slug,
                            name: speaker_name.trim().to_owned(),
                            aliases: Vec::new(),
                            role,
                            status: crate::narrative::story_spine::NpcCanonStatus::Alive,
                            last_seen_place_id: trimmed_place_id.to_owned(),
                            last_seen_place_name: resolved_place_name.unwrap_or_default(),
                            last_seen_time: ts,
                            attitude_toward_party: disposition,
                            promises_or_debts: Vec::new(),
                            notable_deeds: Vec::new(),
                            key_fact: String::new(),
                            last_updated_turn: turn_u64,
                        });
                }
                spine.clone()
            });
            save_story_spine(app, &updated_spine);
        }
        if let Some(err) = emotion_err {
            app.record_line(format!(
                "NARRATIVE npc_emotion_shift_apply_failed speaker={speaker_name:?} error={err:?}"
            ));
        }
        if let Some(err) = save_err {
            app.record_line(format!(
                "NARRATIVE npc_emotion_shift_save_failed speaker={speaker_name:?} error={err:?}"
            ));
        }
        updated
    } else {
        app.narrative().with_v2_ref(app, |v2| {
            v2.graph()
                .resolve_entity_id(speaker_name)
                .and_then(|id| v2.graph().entity(id))
                .or_else(|| v2.graph().entity(speaker_name))
                .map(|card| card.emotional_state.clone())
        })
    }
}

/// Commits Narrative Engine v2 turn effects (fact deltas, clock deltas, living `df-world` clock
/// tick + off-screen NPC schedule sync + Grim Portents, Story Mode epilogue detection, and async
/// Canon Harvester) for BOTH normal turns and post-roll resolution beats.
#[cfg(test)]
#[allow(
    clippy::too_many_arguments,
    reason = "shared commit boundary across normal and post-roll turns"
)]
pub(in crate::narrative) fn commit_v2_turn_effects(
    app: &Arc<AppState>,
    state: &DmLoopState,
    turn: &StorytellerTurn,
    party: &[PartyHeroSnapshot],
    active_place_id: &str,
    effective_minutes: u16,
    spoken_npc: Option<&NpcSpeech>,
    present_npc_names: &[String],
    story_mode_completed: bool,
) {
    commit_v2_turn_effects_inner(
        app,
        state,
        turn,
        party,
        active_place_id,
        effective_minutes,
        spoken_npc,
        present_npc_names,
        story_mode_completed,
        None,
        party.first().map(|hero| hero.seat),
    );
}

#[allow(
    clippy::too_many_arguments,
    reason = "shared commit boundary with optional exact committed spine clock"
)]
pub(super) fn commit_v2_turn_effects_inner(
    app: &Arc<AppState>,
    state: &DmLoopState,
    turn: &StorytellerTurn,
    party: &[PartyHeroSnapshot],
    active_place_id: &str,
    effective_minutes: u16,
    spoken_npc: Option<&NpcSpeech>,
    present_npc_names: &[String],
    story_mode_completed: bool,
    exact_clock: Option<&crate::narrative::story_spine::WorldClock>,
    acting_seat: Option<u64>,
) {
    let turn_u32 = u32::try_from(state.turn_number).unwrap_or(u32::MAX);
    let turn_seq = state.turn_number;
    let is_private_turn = spoken_npc.is_some_and(|npc| npc.private_to_acting_hero);
    let hero_entity_ids: Vec<String> = party
        .iter()
        .map(|h| format!("hero:seat_{}", h.seat))
        .collect();

    let mut room_features_to_append: Vec<String> = Vec::new();
    let mut already_logged: Vec<String> = Vec::new();
    for delta in &turn.fact_deltas {
        if let Some(text) = delta
            .text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            already_logged.push(text.to_owned());
            if !is_private_turn && delta.kind == Some(FactKind::RoomFeature) {
                room_features_to_append.push(text.to_owned());
            }
        }
    }

    let active_place_opt = (!active_place_id.trim().is_empty()).then_some(active_place_id);
    let (moved_npcs, graph_snapshot, due_cues, world_min, fact_witness_ids) =
        app.narrative().with_v2_mut(app, |v2| {
            let cfg = v2.config.clone();

            // P0-4 / P1-1: upsert EVERY visible scene NPC into `v2.memory` with canonical
            // `npc:<slug>` IDs, authoritative live `location_id`, `look`, and `voice`, and keep
            // hero entities' `location_id` synced with the active place.
            for scene_npc in &state.scene_npcs {
                let _ = crate::narrative::engine_v2::ensure_npc_entity_from_scene(
                    &mut v2.memory,
                    &scene_npc.name,
                    &scene_npc.look,
                    active_place_opt,
                    Some(scene_npc.voice_gender.key()),
                    Some(scene_npc.voice_age.key()),
                );
            }
            if let Some(place_id) = active_place_opt {
                let _ = crate::narrative::engine_v2::sync_hero_entities_location(
                    &mut v2.memory,
                    place_id,
                    turn_u32,
                );
            }
            let speaker_canonical_id = spoken_npc.and_then(|npc| {
                crate::narrative::engine_v2::ensure_npc_entity_from_scene(
                    &mut v2.memory,
                    &npc.speaker,
                    "",
                    active_place_opt,
                    Some(npc.voice_gender.key()),
                    Some(npc.voice_age.key()),
                )
            });
            let mut canonical_present_ids = hero_entity_ids.clone();
            for npc_name in present_npc_names {
                let canonical = crate::narrative::engine_v2::canonical_npc_id(v2.graph(), npc_name);
                if !canonical.is_empty() && !canonical_present_ids.contains(&canonical) {
                    canonical_present_ids.push(canonical);
                }
            }

            let tick_result = v2.with_graph_and_runtime_mut(|runtime, graph| {
                let mut location_changed = false;
                if !active_place_id.trim().is_empty() {
                    if runtime.current_place_id != active_place_id {
                        runtime.current_place_id = active_place_id.to_owned();
                        runtime.turns_in_place = 0;
                        location_changed = true;
                    } else {
                        runtime.turns_in_place = runtime.turns_in_place.saturating_add(1);
                    }
                }
                runtime.current_turn = turn_u32;

                let mut cues = Vec::new();
                let mut clock_progressed = false;
                for clock_delta in &turn.clock_deltas {
                    if clock_delta.delta != 0 {
                        clock_progressed = true;
                    }
                    if let Some(filled) = runtime.apply_clock_delta(
                        &clock_delta.clock_id,
                        clock_delta.delta,
                        graph,
                        turn_seq,
                    ) {
                        cues.push(format!(
                            "Clock '{}' filled ({}/{}): {}",
                            filled.name,
                            filled.segments,
                            filled.segments,
                            filled.on_fill_consequence
                        ));
                    }
                }

                if location_changed || clock_progressed || turn.combat_trigger.is_some() {
                    runtime.turns_since_progress = 0;
                } else {
                    runtime.turns_since_progress = runtime.turns_since_progress.saturating_add(1);
                }

                let mut moved = Vec::new();
                let stalled_world_move =
                    runtime.turns_since_progress >= u32::from(cfg.stall_turns_world_move);
                let exact_target_min = exact_clock.map(|clock| {
                    u64::from(clock.day.saturating_sub(1))
                        .saturating_mul(24 * 60)
                        .saturating_add(u64::from(clock.hour % 24) * 60)
                        .saturating_add(u64::from(clock.minute % 60))
                });
                let current_v2_min = runtime.world_clock.total_minutes();
                let clock_jumped = exact_target_min.is_some_and(|target| target != current_v2_min);
                if effective_minutes > 0
                    || clock_jumped
                    || turn.weather_update.is_some()
                    || stalled_world_move
                {
                    let tick_minutes = match exact_target_min {
                        Some(target) if target > current_v2_min => {
                            u32::try_from(target - current_v2_min).unwrap_or(u32::MAX)
                        }
                        _ => u32::from(effective_minutes),
                    };
                    let weather_for_tick = turn.weather_update.clone().or_else(|| {
                        exact_clock
                            .map(|c| c.weather.trim())
                            .filter(|w| !w.is_empty())
                            .map(str::to_owned)
                    });
                    let outcome = runtime.tick_world_time(
                        tick_minutes,
                        weather_for_tick,
                        graph,
                        &cfg,
                        turn_seq,
                    );
                    moved = outcome.moved_npcs;
                    cues.extend(outcome.due_prompt_cues);
                } else {
                    let _ =
                        graph.settle_npc_emotions(runtime.current_turn, cfg.emotion_decay_turns);
                }

                // Pin v2 world_clock to the exact committed absolute timestamp so `/admin` jumps
                // (including exact hour:minute overrides) never drift from StorySpine.
                if let Some(spine_clock) = exact_clock {
                    runtime.world_clock.day = spine_clock.day.max(1);
                    runtime.world_clock.hour = spine_clock.hour % 24;
                    runtime.world_clock.minute = spine_clock.minute % 60;
                    let trimmed_weather = spine_clock.weather.trim();
                    if !trimmed_weather.is_empty() {
                        runtime.world_clock.weather = trimmed_weather.to_owned();
                    }
                }

                if story_mode_completed
                    && state.adventure_mode == AdventureMode::Story
                    && !runtime.epilogue_ready
                {
                    runtime.epilogue_ready = true;
                    if !runtime.closing_questions.is_empty() {
                        cues.push(format!(
                            "Story Mode Epilogue ready — resolve these closing questions: {}",
                            runtime.closing_questions.join(" | ")
                        ));
                    }
                }

                let graph_snap = (!moved.is_empty()).then(|| graph.clone());
                (moved, graph_snap, cues, runtime.world_clock.total_minutes())
            });

            let (moved, graph_snap, cues, synced_world_min) = match tick_result {
                Ok(tuple) => tuple,
                Err(_) => (
                    Vec::new(),
                    None,
                    Vec::new(),
                    v2.runtime.world_clock.total_minutes(),
                ),
            };

            // P0-5: when an NPC speaks privately (`private_to_acting_hero == true`), restrict BOTH
            // structured fact_deltas and harvested fact visibility to ONLY the acting hero and the
            // speaking NPC's canonical entity ID.
            let fact_witness_ids = if is_private_turn {
                let mut isolated = Vec::with_capacity(2);
                if let Some(seat) = acting_seat.or_else(|| party.first().map(|h| h.seat)) {
                    isolated.push(format!("hero:seat_{seat}"));
                }
                if let Some(speaker_id) = speaker_canonical_id {
                    isolated.push(speaker_id);
                } else if let Some(npc) = spoken_npc {
                    isolated.push(crate::narrative::engine_v2::canonical_npc_id(
                        v2.graph(),
                        &npc.speaker,
                    ));
                }
                isolated
            } else {
                canonical_present_ids
            };

            // Stamp structured fact_deltas with the exact synchronized post-tick `synced_world_min`
            // so structured facts and Canon Harvester facts share the exact same world timestamp.
            let deltas: Vec<FactDelta> = turn
                .fact_deltas
                .iter()
                .cloned()
                .filter_map(|draft| {
                    draft.into_fact_delta(
                        turn_u32,
                        turn_seq,
                        synced_world_min,
                        active_place_id,
                        &fact_witness_ids,
                    )
                })
                .collect();
            if !deltas.is_empty() {
                let _ = v2.memory.apply_deltas(deltas);
            }

            (moved, graph_snap, cues, synced_world_min, fact_witness_ids)
        });

    if !moved_npcs.is_empty() || (!is_private_turn && !room_features_to_append.is_empty()) {
        app.narrative().with_atlas_mut(|atlas| {
            if !moved_npcs.is_empty()
                && let Some(graph_snapshot) = graph_snapshot.as_ref()
            {
                sync_schedule_moves_to_atlas(atlas, graph_snapshot, &moved_npcs);
            }
            if !is_private_turn && !active_place_id.is_empty() {
                for feat in room_features_to_append {
                    atlas.append_room_feature(active_place_id, feat);
                }
            }
        });
    }
    if !due_cues.is_empty() {
        app.narrative().push_due_world_cues(due_cues);
    }

    if let Some(handle) = spawn_canon_harvester(
        Arc::clone(app),
        HarvestTurnInput {
            turn: turn_u32,
            turn_seq,
            world_min,
            place_id: active_place_id.to_owned(),
            present_entity_ids: fact_witness_ids,
            narration: turn.narration.clone(),
            npc_speaker: spoken_npc.map(|s| s.speaker.clone()),
            npc_line: spoken_npc.map(|s| s.line.clone()),
            already_logged_facts: already_logged,
            is_private: is_private_turn,
        },
    ) {
        app.narrative().track_harvester(handle);
    }
}
