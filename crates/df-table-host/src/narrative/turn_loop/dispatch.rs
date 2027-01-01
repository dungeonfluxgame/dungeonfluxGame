//! Incoming player turn preamble, spell-cast normalization, pre-call TV presentation, and
//! dispatch to fast-path / Pass 1 / turn application / recovery.

use crate::creation::resolve_phone_cast_healing;
use crate::narrative::scene_plate::PlateSlot;
use crate::narrative::story_spine::{PacingDirective, set_world_clock_badge};
use crate::narrative::storybook_stage::{npc_actor_key, storybook_element_id};
use crate::seat::talk::CastNote;
use crate::state::AppState;
use df_scene_layout::CueKind;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::card_history::parse_admin_directive;
use super::facts::{TurnFactsContext, build_turn_facts_with_spine, collect_party_snapshot};
use super::fast_path::{
    Pass1DispatchContext, Pass1DispatchResult, dispatch_pass1_and_speculative_pass2,
};
use super::inventory_spells::{expire_timed_spells_against_clock, record_active_timed_spell};
use super::recovery::{DispatchFailureContext, handle_turn_dispatch_failure};
use super::roll_flow::record_recent_roll;
use super::scene_npcs::resolve_thinking_region;
use super::speech_timing::{
    cue_change_with_name, effective_player_bubble_dwell, present_player_speech,
    set_active_tv_speech_until,
};
use super::turn_apply::{TurnDelivery, apply_storyteller_turn};
use super::v2_bridge::attach_v2_context_to_turn_facts;
use super::{DmLoopState, IncomingAction};

pub(super) async fn handle_inbox_cast(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    seat: u64,
    note: CastNote,
) -> IncomingAction {
    let mut text = format!(
        "Casts {} (level {}{}): {}",
        note.name,
        note.level,
        if note.ritual { ", ritual" } else { "" },
        note.summary
    );
    let (caster_hero, caster_name) = match app.seats().open().await {
        Ok(mut open) => {
            let books = open.books();
            let record = books.records().iter().find(|record| record.seat == seat);
            let hero_id = record.and_then(|r| r.hero);
            let name = hero_id
                .and_then(|id| books.hero(id))
                .map(|h| h.name.clone())
                .or_else(|| record.map(|r| r.name.clone()))
                .unwrap_or_else(|| format!("Seat {seat}"));
            (hero_id, name)
        }
        Err(_) => (None, format!("Seat {seat}")),
    };
    let cast_world_min = app.narrative().spine_snapshot().world_clock.total_minutes();
    record_active_timed_spell(app, state, seat, &caster_name, &note.spell, cast_world_min);
    if let Some(hero_id) = caster_hero
        && let Some(outcome) =
            resolve_phone_cast_healing(app, seat, hero_id, hero_id, &note.spell, note.level).await
    {
        text.push(' ');
        text.push_str(&outcome.summary);
        record_recent_roll(&mut state.recent_rolls, outcome.summary.clone());
        if outcome.applied {
            app.seats().hear(None, &outcome.summary);
        }
    }
    IncomingAction {
        seat,
        kind: "cast",
        text,
        target: None,
        travel_place_id: None,
    }
}

pub(super) async fn process_player_turn(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    action: IncomingAction,
    plate_slot: &Arc<PlateSlot>,
    npc_followup: &Arc<Mutex<Option<JoinHandle<()>>>>,
    cancel_rx: &mut watch::Receiver<bool>,
) {
    let turn_started = Instant::now();
    state.turn_number = state.turn_number.saturating_add(1);
    let is_admin_turn = parse_admin_directive(&action.text).is_some();
    let party = collect_party_snapshot(app).await;
    let seat_ids: Vec<u64> = if party.is_empty() {
        vec![action.seat]
    } else {
        party.iter().map(|hero| hero.seat).collect()
    };
    let actor = party.iter().find(|hero| hero.seat == action.seat);
    let actor_name = actor
        .map(|hero| hero.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or("Adventurer");

    // Record the player's action in the shared Story transcript before asking the Storyteller,
    // excluding administrative `/admin` directives so they never leak into shared speech or NPC memory.
    if !is_admin_turn {
        app.seats().hear(Some(actor_name), &action.text);
    }
    let spine_wait_started = Instant::now();
    app.narrative().wait_for_initial_spine().await;
    let spine_wait_ms = spine_wait_started.elapsed().as_millis();
    let total_handoff_ms = turn_started.elapsed().as_millis();
    app.record_line(format!(
        "NARRATIVE turn_handoff turn={} spine_wait_ms={spine_wait_ms} total_handoff_ms={total_handoff_ms} is_admin={is_admin_turn}",
        state.turn_number,
    ));
    let (realtime_mins, _realtime_period_changed) = app.narrative().tick_world_clock_realtime();
    if realtime_mins > 0 {
        let clock = app.narrative().spine_snapshot().world_clock;
        set_world_clock_badge(app, Some(&clock));
    }
    let pre_turn_world_min = app.narrative().spine_snapshot().world_clock.total_minutes();
    expire_timed_spells_against_clock(app, state, pre_turn_world_min);
    if is_admin_turn {
        app.record_line(format!(
            "NARRATIVE admin_override seat={} directive={:?}",
            action.seat,
            action.text.trim(),
        ));
    }
    let spine_snapshot = app.narrative().spine_snapshot();
    let directive = spine_snapshot.pacing.directive(state.turn_number);
    if directive != PacingDirective::Normal || spine_snapshot.pacing.active_obstacle_key.is_some() {
        app.record_line(format!(
            "NARRATIVE pacing_directive turn={} directive={} room_turns={} obstacle={} checks={}",
            state.turn_number,
            directive.key(),
            spine_snapshot.pacing.turns_in_current_place,
            spine_snapshot
                .pacing
                .active_obstacle_key
                .as_deref()
                .unwrap_or("none"),
            spine_snapshot.pacing.checks_on_current_obstacle,
        ));
    }
    let transcript = app.seats().talk().snapshot_heard();
    let constraints = app.narrative().constraints();
    let (current_place_id, atlas_context, current_room, active_room_blueprint, active_room_state) =
        match app.narrative().atlas_snapshot() {
            Some(atlas) => {
                let node = atlas.node(&atlas.party_location);
                (
                    atlas.party_location.clone(),
                    atlas.render_storyteller_context(),
                    atlas.render_room_context_json(),
                    node.and_then(|n| n.room_blueprint.clone()),
                    node.and_then(|n| n.room_state.clone()),
                )
            }
            None => (String::new(), String::new(), Value::Null, None, None),
        };
    let mut facts = build_turn_facts_with_spine(
        state,
        TurnFactsContext {
            constraints: &constraints,
            party: &party,
            transcript: &transcript,
            action: &action,
            actor_name,
            atlas_context: &atlas_context,
            current_room,
        },
        Some(&spine_snapshot),
        &current_place_id,
    );
    attach_v2_context_to_turn_facts(
        app,
        &mut facts,
        state,
        &party,
        &current_place_id,
        &action.text,
        action.target.as_deref(),
    );

    let target_present = action.target.as_deref().is_some_and(|target| {
        let trimmed = target.trim();
        !trimmed.is_empty()
            && state.scene_npcs.iter().any(|npc| {
                npc.name.eq_ignore_ascii_case(trimmed)
                    || npc_actor_key(&npc.name)
                        .trim_start_matches("npc-")
                        .replace('-', "_")
                        .eq_ignore_ascii_case(trimmed)
            })
    });
    let dialogue_routing = super::lua_policy::decide_dialogue_routing_for_turn(
        app.as_ref(),
        is_admin_turn,
        action.kind,
        &action.text,
        action.target.as_deref(),
        target_present,
        state.scene_npcs.len(),
        directive.key(),
    );
    let is_clarification_turn = dialogue_routing.is_storyteller_clarification;
    if is_clarification_turn {
        if let Some(incoming) = facts
            .get_mut("incoming_action")
            .and_then(Value::as_object_mut)
        {
            incoming.insert("target".to_owned(), Value::Null);
            incoming.insert("direct_dialogue_fast_path".to_owned(), Value::Bool(false));
            incoming.insert("ambiguous_group_address".to_owned(), Value::Bool(false));
            incoming.insert("is_storyteller_clarification".to_owned(), Value::Bool(true));
        }
        app.record_line(format!(
            "NARRATIVE storyteller_clarification_routed seat={} chars={}",
            action.seat,
            action.text.chars().count(),
        ));
    }

    let thinking_region = if is_admin_turn || is_clarification_turn {
        None
    } else {
        resolve_thinking_region(
            plate_slot,
            action.target.as_deref(),
            state.last_npc_speaker.as_deref(),
            &state.current_location,
        )
        .or_else(|| {
            let target = action.target.as_deref()?.trim();
            if target.is_empty() {
                return None;
            }
            let matched = state.scene_npcs.iter().find(|npc| {
                npc.name.eq_ignore_ascii_case(target)
                    || npc_actor_key(&npc.name)
                        .trim_start_matches("npc-")
                        .replace('-', "_")
                        .eq_ignore_ascii_case(target)
            })?;
            storybook_element_id(&npc_actor_key(&matched.name)).map(|id| id.as_str().to_owned())
        })
    };
    // Never caption raw `/admin ...` directives as the hero speaking aloud (P1-4), and never
    // block the model call behind a 13s old speech window (P0-1) — start the LLM immediately!
    let player_speaking_region = if is_admin_turn {
        None
    } else {
        let region = present_player_speech(
            app,
            plate_slot,
            action.seat,
            actor_name,
            &action.text,
            thinking_region.as_deref(),
        )
        .await;
        let dwell_until = tokio::time::Instant::now() + effective_player_bubble_dwell();
        // Never shrink an actively playing Storyteller/NPC TTS clip window — only extend it
        // so incoming TTS queues cleanly behind the current clip instead of cutting it off.
        let preserved_until = state
            .active_tv_speech_until
            .map_or(dwell_until, |prev| prev.max(dwell_until));
        set_active_tv_speech_until(state, plate_slot, Some(preserved_until));
        region
    };
    if let Some(region_label) = &thinking_region
        && player_speaking_region.as_deref() != Some(region_label.as_str())
    {
        app.speaker_rest().cancel();
        let _ = crate::playground::apply_scene_change(
            app,
            cue_change_with_name(region_label, action.target.as_deref(), CueKind::Thinking),
        )
        .await;
        app.record_line(format!("NARRATIVE npc_thinking region={region_label}"));
    }

    let Pass1DispatchResult {
        pass1_result,
        speculative_npc_reply,
        fast_path,
        gm_escalation,
    } = dispatch_pass1_and_speculative_pass2(
        app,
        Pass1DispatchContext {
            state,
            party: &party,
            seat_ids: &seat_ids,
            action: &action,
            actor_name,
            is_admin_turn,
            directive,
            spine_snapshot: &spine_snapshot,
            current_place_id: &current_place_id,
            active_room_blueprint: active_room_blueprint.as_ref(),
            active_room_state: active_room_state.as_ref(),
            facts,
        },
    )
    .await;

    match pass1_result {
        Ok(turn) => {
            let delivery = TurnDelivery {
                seat_ids: &seat_ids,
                party: &party,
                action_seat: action.seat,
                actor_name,
                action_kind: action.kind,
                action_text: &action.text,
                action_target: action.target.as_deref(),
                thinking_region,
                player_speaking_region,
                plate_slot,
                npc_followup,
                speculative_npc_reply,
                turn_started,
                fast_path,
                gm_escalation,
                cancel_rx,
            };
            apply_storyteller_turn(app, state, turn, delivery).await;
        }
        Err(failure) => {
            handle_turn_dispatch_failure(
                app,
                state,
                DispatchFailureContext {
                    action: &action,
                    actor_name,
                    seat_ids: &seat_ids,
                    player_speaking_region: player_speaking_region.as_deref(),
                    thinking_region: thinking_region.as_deref(),
                    gm_escalation,
                },
                failure,
            )
            .await;
        }
    }
}
