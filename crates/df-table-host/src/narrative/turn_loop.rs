//! Autonomous production Storyteller / DM turn loop (`ALPHA-020`, `ALPHA-036`, `ALPHA-037`,
//! `ALPHA-040`, `ALPHA-042`, `ALPHA-043`, `ALPHA-045`, `ALPHA-046`).
//!
//! Runs as a single bounded per-session Tokio task owned by [`super::NarrativeDirector`] (cancelled
//! and aborted automatically on drop or session restart). Continuously consumes player actions,
//! dialogue, and spell casts from `state.seats().next_line(...)`, invokes the configured
//! [`crate::text::TextRuntime`] against a strict closed JSON schema with SRD 5.2.1 rules,
//! mechanically resolves requested checks/attacks via `CheckRoutes` + `df-rules`, voices
//! 3rd-person Storyteller narration and distinct 1st-person NPC dialogue via `speech::Speech`,
//! attaches TV highlight callouts from SAM3 scans when an NPC speaks, emits typed musical impulses
//! to `app.tempo()`, triggers bounded continuity-aware scene plates with cooldown and cancellation,
//! and recovers fail-safely without wedging the table on empty-pool or provider errors.

mod asks;
mod card_history;
mod clues;
mod epistemic;
mod facts;
mod inventory_spells;
mod lua_policy;
mod npc_exchange;
mod plates;
mod post_roll;
mod prompts;
mod scene_npcs;
mod schema;
mod speech_timing;
mod v2_bridge;

use super::engine_v2::{
    Pass2NpcContextInput, WitnessedBeatInput, record_v2_witnessed_beat,
    resolve_narration_tts_expression, resolve_npc_tts_expression,
};
use super::scene_plate::{
    CameraShot, PlateSlot, ScenePlatePolicy, background_plate_cache_key, cached_plate_covers_npcs,
    is_beat_inset_shot, lighting_band_from_clock, restore_cached_plate,
    scene_visual_strategy_from_env, should_render_beat_inset, should_render_clock_plate_for_mode,
    should_render_composition_plate, should_render_turn_plate_for_slot,
};
use super::story_spine::{
    MAXIMUM_TIME_ADVANCE_MINUTES, NpcCanonStatus, PacingAdvance, PacingDirective,
    apply_spine_turn_updates, bootstrap_campaign_spine, save_story_spine,
};
use super::{MusicMood, NarrativeSignal, clean_phrase, emit_tempo_signal};
use crate::creation::{
    NarrativeMagicAction, execute_narrative_magic_action, resolve_phone_cast_healing,
};
use crate::persona::check::CheckRoutes;
use crate::seat::adventure::AdventureMode;
use crate::seat::live_state::{
    PersistedSceneNpc, WitnessedBeat, save_checkpoint, snapshot_from_state,
};
use crate::seat::talk::{Asking, InboxEntry};
use crate::speech::Speech;
pub(super) use crate::speech::{VoiceAge, VoiceGender, VoiceProfile};
#[cfg(test)]
pub(super) use crate::speech::VoiceDelivery;
use crate::state::AppState;
use crate::world::atlas::{OccupantDelta, PartyStaging, RoomState, RoomStateDelta, SpatialUpdate};
use df_playground::overlay::{Edit, Glyph, Progress, StoryMark};
use df_playground::scene::SceneChange;
use df_playground::seat::wire::{AskKind, SayKind, SuggestedLine};
use df_providers::{has_v3_audio_tags, strip_v3_audio_tags};
use df_rules::roll::Ability;
use df_scene_layout::CueKind;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[cfg(test)]
pub(super) use self::asks::asking_from_turn;
pub(super) use self::asks::{post_seat_asks, resolve_seat_asks};
#[cfg(test)]
pub(super) use self::clues::{MAXIMUM_STORY_LEADS, clue_notes_from_leads, record_story_lead};
pub(super) use self::clues::{apply_lead_update, sync_clue_board};
pub(super) use self::epistemic::{
    GmAdjudicationNeeded, NpcDialogueReply, NpcEpistemicContext, apply_pass2_grounded_asks,
    build_npc_epistemic_facts_with_spine, resolve_exchange_target,
};
#[cfg(test)]
pub(super) use self::epistemic::{
    build_npc_epistemic_facts, build_post_roll_action_text,
    build_post_roll_action_text_with_breakthrough, npc_dialogue_schema, parse_npc_dialogue_reply,
    sanitize_post_roll_turn,
};
#[cfg(test)]
pub(super) use self::facts::build_turn_facts;
pub(super) use self::facts::{
    PartyHeroSnapshot, TurnFactsContext, build_turn_facts_with_spine, collect_party_snapshot,
};
pub(super) use self::inventory_spells::{
    ActiveTimedSpell, attach_timed_spell_facts, expire_timed_spells_against_clock,
    record_active_timed_spell,
};
#[cfg(test)]
pub(super) use self::npc_exchange::MAXIMUM_NPC_EXCHANGE_BEATS;
pub(super) use self::plates::trigger_clock_plate_refresh;
pub(super) use self::prompts::{INSUFFICIENT_POOL_NOTICE, TRANSIENT_PAUSE_NOTICE};
#[cfg(test)]
pub(super) use self::prompts::{NPC_DIALOGUE_INSTRUCTION, STORYTELLER_TURN_INSTRUCTION};
pub(super) use self::scene_npcs::{
    apply_visual_condition_updates, enforce_arrival_staging, reconcile_npc_renames,
    resolve_thinking_region, should_defer_arrival_npc,
};
pub(super) use self::schema::{
    ArrivalMode, DamageState, NpcSpeech, SceneNpc, SpeakerKind, StageLayer, StorytellerTurn,
    TurnRollKind, TurnSceneNpc,
};
#[cfg(test)]
pub(super) use self::schema::{
    BattlePreset, BattleScene, LeadAction, LeadScope, StoryLeadUpdate, TurnRollRequest,
    VisualConditionTarget, VisualConditionUpdate, parse_turn_response, storyteller_turn_schema,
};
pub(super) use self::speech_timing::{
    MAXIMUM_SPEECH_QUEUE_WAIT_MS, effective_speech_window, observer_safe_private_speech,
    present_npc_speech, present_player_speech, speech_queue_remaining, voice_speaker_for,
    wait_for_active_tv_speech,
};
#[cfg(test)]
pub(super) use self::speech_timing::{
    MINIMUM_PLAYER_BUBBLE_DWELL_MS, POST_ROLL_SETTLE_DELAY, hero_presentation_and_pronouns,
    voice_clip_duration_ms,
};
pub(super) use self::v2_bridge::{
    TurnFailure, apply_spatial_update_resilient, ask_storyteller_turn_with_guard,
};
#[cfg(test)]
pub(super) use self::v2_bridge::{ask_storyteller_turn, commit_v2_turn_effects};

use self::card_history::{
    MAXIMUM_ROLLING_SUGGESTED_LABELS, attach_previous_suggested_labels, collect_prior_npc_knows,
    parse_admin_directive, record_granted_npc_knows, record_previous_suggested_cards,
};
use self::clues::record_witnessed_beat;
use self::epistemic::{
    apply_npc_dialogue_reply_fields, apply_pass2_fallback_to_turn, apply_pass2_reply_to_turn,
    attach_proposed_clue_from_pass1, finalize_npc_speech_line, generate_npc_dialogue_bounded,
};
use self::facts::active_seat_ids;
use self::inventory_spells::apply_narrative_inventory_changes;
use self::lua_policy::{
    eval_turn_policy, post_roll_settle_delay_with_lua_policy, turn_watchdog_timeout_with_lua_policy,
};
use self::npc_exchange::{
    NpcExchangeContext, NpcExchangeSeed, exchange_interruption_reason, run_npc_exchange_loop,
};
use self::plates::{
    BeatInsetContext, TurnPlateContext, trigger_beat_inset_render, trigger_turn_plate_render,
};
use self::post_roll::{PostRollContext, run_post_roll_resolution_beat};
use self::prompts::DEFAULT_SPEAKER;
use self::scene_npcs::{
    remove_scene_npc, resolved_npc_voice_age, sync_and_refresh_scene_npcs, upsert_scene_npc,
};
use self::schema::parse_damage_dice_expression;
use self::speech_timing::{
    MAXIMUM_NPC_SEQUENCING_DELAY, cue_change, cue_change_with_name, effective_player_bubble_dwell,
    set_active_tv_speech_until, wait_for_roll_settle,
};
use self::v2_bridge::{
    attach_v2_context_to_turn_facts, commit_npc_emotion_shift, commit_v2_turn_effects_inner,
    enrich_pass2_facts_from_v2,
};

/// Maximum recent transcript entries forwarded to the Storyteller on each turn.
const MAXIMUM_TRANSCRIPT_TURNS: usize = 16;
/// Maximum recent mechanical roll summaries kept in turn context so checks never loop.
const MAXIMUM_RECENT_ROLLS: usize = 8;

/// Poll interval passed to `SeatDesk::next_line` so active seats refresh dynamically.
const INBOX_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Backoff when no seats are currently seated at the table.
const EMPTY_TABLE_POLL_DELAY: Duration = Duration::from_millis(500);
/// Hard upper bound on a single player turn before the watchdog releases turn locks and resumes
/// the world clock so a stalled downstream call can never wedge the table (`T10`).
const TURN_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(180);

static NEXT_TURN_OPERATION: AtomicU64 = AtomicU64::new(1);

/// Owned lifecycle handle for one session's autonomous DM loop, latest scene-plate render, and
/// any sequenced NPC follow-up speech task. Dropping this handle cancels and aborts all tasks.
#[derive(Debug)]
pub(super) struct DmSessionHandle {
    cancel: watch::Sender<bool>,
    task: JoinHandle<()>,
    plate_slot: Arc<PlateSlot>,
    npc_followup: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl DmSessionHandle {
    /// Returns the shared plate-slot handle so opening and turn renders share cancellation state.
    pub(super) fn plate_slot(&self) -> Arc<PlateSlot> {
        Arc::clone(&self.plate_slot)
    }

    /// Stops the DM loop, any in-flight scene-plate / SAM3 tasks, and any NPC follow-up task.
    pub(super) fn stop(&self) {
        let _ = self.cancel.send(true);
        self.task.abort();
        self.plate_slot.stop();
        if let Some(handle) = self
            .npc_followup
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
    }
}

impl Drop for DmSessionHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Initial state handed to the autonomous Storyteller loop when a session opens or resumes play.
#[derive(Debug, Clone)]
pub(super) struct DmSessionSeed {
    pub(super) adventure_title: String,
    pub(super) adventure_mode: AdventureMode,
    pub(super) current_location: String,
    pub(super) total_scenes: u16,
    pub(super) scene_index: u16,
    pub(super) turn_number: u64,
    pub(super) turns_since_last_plate: u64,
    pub(super) recent_rolls: Vec<String>,
    pub(super) scene_npcs: Vec<SceneNpc>,
    pub(super) witnessed_beats: Vec<WitnessedBeat>,
    pub(super) story_leads: Vec<String>,
    pub(super) last_camera_shot: Option<CameraShot>,
    pub(super) hero_visual_conditions: BTreeMap<u64, String>,
    pub(super) npc_voice_aliases: BTreeMap<String, String>,
}

/// Spawns the bounded autonomous DM loop for `app` starting from `seed`.
pub(super) fn spawn_dm_loop(app: Arc<AppState>, seed: DmSessionSeed) -> DmSessionHandle {
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let plate_slot = PlateSlot::new();
    let npc_followup = Arc::new(Mutex::new(None));
    let loop_plate = Arc::clone(&plate_slot);
    let loop_followup = Arc::clone(&npc_followup);
    let task = tokio::spawn(run_dm_loop(app, seed, cancel_rx, loop_plate, loop_followup));
    DmSessionHandle {
        cancel: cancel_tx,
        task,
        plate_slot,
        npc_followup,
    }
}

pub(super) struct DmLoopState {
    pub(super) adventure_title: String,
    pub(super) adventure_mode: AdventureMode,
    pub(super) current_location: String,
    pub(super) total_scenes: u16,
    pub(super) scene_index: u16,
    pub(super) turn_number: u64,
    pub(super) turns_since_last_plate: u64,
    pub(super) recent_rolls: Vec<String>,
    pub(super) scene_npcs: Vec<SceneNpc>,
    pub(super) witnessed_beats: Vec<WitnessedBeat>,
    pub(super) story_leads: Vec<String>,
    pub(super) last_camera_shot: Option<CameraShot>,
    pub(super) last_music_mood: MusicMood,
    pub(super) last_npc_speaker: Option<String>,
    pub(super) last_activity_at: Instant,
    pub(super) last_clock_refresh_at: Option<Instant>,
    pub(super) active_tv_speech_until: Option<tokio::time::Instant>,
    pub(super) hero_visual_conditions: BTreeMap<u64, String>,
    pub(super) npc_visual_conditions: BTreeMap<String, String>,
    pub(super) npc_voice_aliases: BTreeMap<String, String>,
    pub(super) active_timed_spells: Vec<ActiveTimedSpell>,
}

pub(super) struct IncomingAction {
    pub(super) seat: u64,
    pub(super) kind: &'static str,
    pub(super) text: String,
    pub(super) target: Option<String>,
    pub(super) travel_place_id: Option<String>,
}

async fn run_dm_loop(
    app: Arc<AppState>,
    seed: DmSessionSeed,
    mut cancel_rx: watch::Receiver<bool>,
    plate_slot: Arc<PlateSlot>,
    npc_followup: Arc<Mutex<Option<JoinHandle<()>>>>,
) {
    let seeded_npc_conditions = app
        .narrative()
        .atlas_snapshot()
        .map(|atlas| atlas.npc_visual_conditions().clone())
        .unwrap_or_default();
    let mut state = DmLoopState {
        adventure_title: seed.adventure_title,
        adventure_mode: seed.adventure_mode,
        current_location: seed.current_location,
        total_scenes: seed.total_scenes.max(1),
        scene_index: seed.scene_index.max(1),
        turn_number: seed.turn_number,
        turns_since_last_plate: seed.turns_since_last_plate,
        recent_rolls: seed.recent_rolls,
        scene_npcs: seed.scene_npcs,
        witnessed_beats: seed.witnessed_beats,
        story_leads: seed.story_leads,
        last_camera_shot: seed.last_camera_shot,
        last_music_mood: MusicMood::Exploration,
        last_npc_speaker: None,
        last_activity_at: Instant::now(),
        last_clock_refresh_at: None,
        active_tv_speech_until: None,
        hero_visual_conditions: seed.hero_visual_conditions,
        npc_visual_conditions: seeded_npc_conditions,
        npc_voice_aliases: seed.npc_voice_aliases,
        active_timed_spells: Vec::new(),
    };
    app.record_line_and_echo(format!(
        "NARRATIVE dm_loop_started mode={} location={:?}",
        state.adventure_mode.key(),
        state.current_location
    ));

    loop {
        if *cancel_rx.borrow() {
            break;
        }
        let seat_ids = active_seat_ids(&app).await;
        if seat_ids.is_empty() {
            tokio::select! {
                _ = cancel_rx.changed() => break,
                _ = tokio::time::sleep(EMPTY_TABLE_POLL_DELAY) => continue,
            }
        }

        let next = tokio::select! {
            _ = cancel_rx.changed() => break,
            entry = app.seats().next_line(&seat_ids, INBOX_POLL_INTERVAL) => entry,
        };
        let Some((seat, entry)) = next else {
            let policy = ScenePlatePolicy::from_environment();
            let effective_elapsed = match (
                plate_slot.elapsed_since_last_plate(),
                state.last_clock_refresh_at,
            ) {
                (Some(plate_elapsed), Some(clock_at)) => {
                    Some(plate_elapsed.min(clock_at.elapsed()))
                }
                (Some(plate_elapsed), None) => Some(plate_elapsed),
                (None, _) => None,
            };
            if !scene_visual_strategy_from_env().is_composition()
                && should_render_clock_plate_for_mode(
                    app.narrative().visual_mode(),
                    policy,
                    effective_elapsed,
                    state.last_activity_at.elapsed(),
                    plate_slot.is_render_in_flight(),
                    !seat_ids.is_empty(),
                )
                && app.image_generator().generates()
            {
                trigger_clock_plate_refresh(&app, &mut state, &plate_slot).await;
            }
            continue;
        };
        if *cancel_rx.borrow() {
            break;
        }

        match entry {
            InboxEntry::Line(line) => {
                state.last_activity_at = Instant::now();
                let action = IncomingAction {
                    seat,
                    kind: match line.kind {
                        SayKind::Answer => "answer",
                        SayKind::Talk => "talk",
                    },
                    text: line.text,
                    target: line.to,
                    travel_place_id: line.travel_place_id,
                };
                run_guarded_player_turn(
                    &app,
                    &mut state,
                    action,
                    &seat_ids,
                    &plate_slot,
                    &npc_followup,
                    &mut cancel_rx,
                )
                .await;
            }
            InboxEntry::Cast { note, .. } => {
                state.last_activity_at = Instant::now();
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
                record_active_timed_spell(
                    &app,
                    &mut state,
                    seat,
                    &caster_name,
                    &note.spell,
                    cast_world_min,
                );
                if let Some(hero_id) = caster_hero
                    && let Some(outcome) = resolve_phone_cast_healing(
                        &app,
                        seat,
                        hero_id,
                        hero_id,
                        &note.spell,
                        note.level,
                    )
                    .await
                {
                    text.push(' ');
                    text.push_str(&outcome.summary);
                    record_recent_roll(&mut state.recent_rolls, outcome.summary.clone());
                    if outcome.applied {
                        app.seats().hear(None, &outcome.summary);
                    }
                }
                let action = IncomingAction {
                    seat,
                    kind: "cast",
                    text,
                    target: None,
                    travel_place_id: None,
                };
                run_guarded_player_turn(
                    &app,
                    &mut state,
                    action,
                    &seat_ids,
                    &plate_slot,
                    &npc_followup,
                    &mut cancel_rx,
                )
                .await;
            }
            InboxEntry::Left { .. } => {
                state.last_activity_at = Instant::now();
                handle_seat_left(&app, &state, seat).await;
            }
        }
    }

    app.record_line_and_echo("NARRATIVE dm_loop_stopped".to_owned());
}

/// Wraps [`process_player_turn`] in a hard watchdog timeout and post-turn lock guard so a stalled
/// provider/TTS call or unexpected early exit can NEVER leave a seat stuck resolving or freeze the
/// world clock (`T10`).
async fn run_guarded_player_turn(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    action: IncomingAction,
    seat_ids: &[u64],
    plate_slot: &Arc<PlateSlot>,
    npc_followup: &Arc<Mutex<Option<JoinHandle<()>>>>,
    cancel_rx: &mut watch::Receiver<bool>,
) {
    let seat = action.seat;
    let watchdog_timeout = turn_watchdog_timeout_with_lua_policy(app.as_ref());
    let timed = tokio::time::timeout(
        watchdog_timeout,
        process_player_turn(app, state, action, plate_slot, npc_followup, cancel_rx),
    )
    .await;
    if timed.is_err() {
        super::story_spine::set_world_updating_badge(app, false, None);
        crate::seat::routes::show_player_action_indicator(app, None).await;
        app.narrative().start_world_clock();
        app.narrative().ensure_world_clock_ticker(Arc::clone(app));
        app.record_line_and_echo(format!(
            "NARRATIVE turn_watchdog_timeout seat={seat} turn={} timeout_secs={}",
            state.turn_number,
            watchdog_timeout.as_secs()
        ));
        let fresh_seats = active_seat_ids(app).await;
        let target_seats = if fresh_seats.is_empty() {
            seat_ids
        } else {
            &fresh_seats
        };
        recover_from_turn_failure(
            app,
            state,
            seat,
            target_seats,
            TurnFailure::Service("turn_watchdog_timeout"),
        )
        .await;
        return;
    }
    if !*cancel_rx.borrow() && !app.battle_session().status().active {
        ensure_turn_lock_released(app, state, seat, seat_ids).await;
    }
}

/// Ensures that after a turn finishes (without an active battle or loop cancellation), no seat is
/// left stuck in `resolving_seat` with no open ask and the real-time world clock is running (`T10`).
async fn ensure_turn_lock_released(
    app: &Arc<AppState>,
    state: &DmLoopState,
    acting_seat: u64,
    fallback_seat_ids: &[u64],
) {
    let fresh_seats = active_seat_ids(app).await;
    let active_seats = if fresh_seats.is_empty() {
        fallback_seat_ids
    } else {
        &fresh_seats
    };
    if active_seats.is_empty() {
        return;
    }
    let stuck = {
        let talk = app.seats().talk();
        talk.is_resolving(acting_seat) || active_seats.iter().all(|id| talk.ask_of(*id).is_none())
    };
    if !stuck {
        return;
    }
    super::story_spine::set_world_updating_badge(app, false, None);
    crate::seat::routes::show_player_action_indicator(app, None).await;
    app.narrative().start_world_clock();
    app.narrative().ensure_world_clock_ticker(Arc::clone(app));
    let ask_id = app.seats().talk().ask(
        active_seats,
        Asking {
            kind: AskKind::Line,
            prompt: format!(
                "You are at {}. What would you like to do next?",
                state.current_location
            ),
            cards: vec![
                SuggestedLine {
                    label: "Press forward".to_owned(),
                    line: "I take stock of the situation and press forward.".to_owned(),
                    thing: None,
                },
                SuggestedLine {
                    label: "Look around".to_owned(),
                    line: "I scan the room and everyone in it for our next move.".to_owned(),
                    thing: None,
                },
            ],
            note: None,
        },
    );
    app.record_line_and_echo(format!(
        "NARRATIVE turn_lock_released_by_guard seat={acting_seat} turn={} ask={ask_id}",
        state.turn_number
    ));
}

async fn process_player_turn(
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
        super::story_spine::set_world_clock_badge(app, Some(&clock));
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

    let thinking_region = if is_admin_turn {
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
                    || super::storybook_stage::npc_actor_key(&npc.name)
                        .trim_start_matches("npc-")
                        .replace('-', "_")
                        .eq_ignore_ascii_case(target)
            })?;
            super::storybook_stage::storybook_element_id(&super::storybook_stage::npc_actor_key(
                &matched.name,
            ))
            .map(|id| id.as_str().to_owned())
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
                    || super::storybook_stage::npc_actor_key(&npc.name)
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
                current_place_id: &current_place_id,
                place_name: &state.current_location,
                room_blueprint: active_room_blueprint.as_ref(),
                room_state: active_room_state.as_ref(),
                scene_npcs: &state.scene_npcs,
                party: &party,
                witnessed_beats: &state.witnessed_beats,
                current_action_actor: actor_name,
                current_action_kind: action.kind,
                current_action_text: &action.text,
                current_action_target: action.target.as_deref(),
            },
            Some(&spine_snapshot),
        );
        attach_previous_suggested_labels(&mut npc_facts, &state.adventure_title, &current_place_id);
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
                place_id: &current_place_id,
                place_name: &state.current_location,
                pass1_narration: "",
                beat_intent: None,
                room_blueprint: active_room_blueprint.as_ref(),
                room_state: active_room_state.as_ref(),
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
                        &party,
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
                            &seat_ids,
                            Some(&spine_snapshot),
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
                super::story_spine::set_world_updating_badge(app, true, Some("Storyteller"));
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
                            current_place_id: &current_place_id,
                            place_name: &state.current_location,
                            room_blueprint: active_room_blueprint.as_ref(),
                            room_state: active_room_state.as_ref(),
                            scene_npcs: &state.scene_npcs,
                            party: &party,
                            witnessed_beats: &state.witnessed_beats,
                            current_action_actor: actor_name,
                            current_action_kind: action.kind,
                            current_action_text: &action.text,
                            current_action_target: None,
                        },
                        Some(&spine_snapshot),
                    );
                    attach_previous_suggested_labels(
                        &mut npc_facts,
                        &state.adventure_title,
                        &current_place_id,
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
                            place_id: &current_place_id,
                            place_name: &state.current_location,
                            pass1_narration: "",
                            beat_intent: None,
                            room_blueprint: active_room_blueprint.as_ref(),
                            room_state: active_room_state.as_ref(),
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
                                &seat_ids,
                                Some(&spine_snapshot),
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
                                &seat_ids,
                                Some(&spine_snapshot),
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
                            &seat_ids,
                            Some(&spine_snapshot),
                            state.turn_number,
                        )
                        .await,
                        Vec::new(),
                    ),
                };
                super::story_spine::set_world_updating_badge(app, false, None);
                (res.0, res.1, false, GmAdjudicationNeeded::None)
            }
        };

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
            if let Some(region_label) = &player_speaking_region {
                let _ = crate::playground::apply_scene_change(
                    app,
                    cue_change(region_label, CueKind::Quiet),
                )
                .await;
            }
            if let Some(region_label) = &thinking_region {
                let _ = crate::playground::apply_scene_change(
                    app,
                    cue_change(region_label, CueKind::Quiet),
                )
                .await;
            }
            if gm_escalation == GmAdjudicationNeeded::PhysicalAttackOrViolence {
                let fallback_target = action
                    .target
                    .as_deref()
                    .or_else(|| state.scene_npcs.first().map(|npc| npc.name.as_str()))
                    .map(str::to_owned);
                let title = format!("{actor_name} Strikes");
                if let Some((summary, outcome, _)) = resolve_battle_launch_fallback_roll(
                    app,
                    state,
                    action.seat,
                    &title,
                    fallback_target.as_deref(),
                )
                .await
                {
                    app.record_line_and_echo(format!(
                        "NARRATIVE violence_escalation_fallback_roll seat={} target={:?} outcome={outcome}",
                        action.seat, fallback_target
                    ));
                    super::story_spine::set_world_updating_badge(app, false, None);
                    crate::seat::routes::show_player_action_indicator(app, None).await;
                    app.narrative().start_world_clock();
                    app.narrative().ensure_world_clock_ticker(Arc::clone(app));
                    let _ = crate::playground::apply_scene_changes(
                        app,
                        vec![SceneChange::Narration {
                            text: Some(summary.clone()),
                            speaker: Edit::Set(DEFAULT_SPEAKER.to_owned()),
                            badge: Edit::Set(Glyph::Star),
                            continue_label: Edit::Keep,
                            voice: None,
                            placement: None,
                            progress: Edit::Keep,
                        }],
                    )
                    .await;
                    app.schedule_dm_narration_clear_with_bytes(
                        None,
                        None,
                        crate::persona::routes::rest_of_narration(&summary),
                    );
                    let scuffle_prompt = match outcome {
                        "critical_hit" => {
                            "A devastating blow lands in the heat of the scuffle — what do you do next?"
                        }
                        "hit" | "success" => {
                            "The blow lands in the heat of the scuffle — what do you do next?"
                        }
                        "miss" | "critical_miss" | "failure" => {
                            "Your swing misses in the heat of the scuffle — what do you do next?"
                        }
                        _ => "The scuffle erupts around you — what do you do next?",
                    };
                    {
                        let mut talk = app.seats().talk();
                        talk.hear(None, &summary);
                        let _ = talk.ask(
                            &seat_ids,
                            Asking {
                                kind: AskKind::Line,
                                prompt: scuffle_prompt.to_owned(),
                                cards: vec![
                                    SuggestedLine {
                                        label: "Press the attack".to_owned(),
                                        line: "I press forward and strike again before they recover.".to_owned(),
                                        thing: None,
                                    },
                                    SuggestedLine {
                                        label: "Grab and restrain".to_owned(),
                                        line: "I lunge in to grapple and pin them down.".to_owned(),
                                        thing: None,
                                    },
                                    SuggestedLine {
                                        label: "Step back, guard up".to_owned(),
                                        line: "I back off a step with my guard raised and watch the room.".to_owned(),
                                        thing: None,
                                    },
                                ],
                                note: None,
                            },
                        );
                    }
                    return;
                }
            }
            recover_from_turn_failure(app, state, action.seat, &seat_ids, failure).await;
        }
    }
}

pub(super) struct TurnDelivery<'a> {
    pub(super) seat_ids: &'a [u64],
    pub(super) party: &'a [PartyHeroSnapshot],
    pub(super) action_seat: u64,
    pub(super) actor_name: &'a str,
    pub(super) action_kind: &'a str,
    pub(super) action_text: &'a str,
    pub(super) action_target: Option<&'a str>,
    pub(super) thinking_region: Option<String>,
    pub(super) player_speaking_region: Option<String>,
    pub(super) plate_slot: &'a Arc<PlateSlot>,
    pub(super) npc_followup: &'a Arc<Mutex<Option<JoinHandle<()>>>>,
    pub(super) speculative_npc_reply: Vec<(String, NpcDialogueReply)>,
    pub(super) turn_started: Instant,
    pub(super) fast_path: bool,
    pub(super) gm_escalation: GmAdjudicationNeeded,
    pub(super) cancel_rx: &'a mut watch::Receiver<bool>,
}

fn record_recent_roll(recent_rolls: &mut Vec<String>, summary: String) {
    recent_rolls.push(summary);
    if recent_rolls.len() > MAXIMUM_RECENT_ROLLS {
        let excess = recent_rolls.len() - MAXIMUM_RECENT_ROLLS;
        recent_rolls.drain(..excess);
    }
}

fn save_loop_checkpoint(
    app: &AppState,
    state: &DmLoopState,
    plate_slot: &PlateSlot,
    asking_cards: &[SuggestedLine],
) {
    let mut checkpoint = snapshot_from_state(app, state.adventure_mode.key());
    checkpoint.adventure_title = state.adventure_title.clone();
    checkpoint.current_location = state.current_location.clone();
    checkpoint.turn_number = state.turn_number;
    checkpoint.turns_since_last_plate = state.turns_since_last_plate;
    if let Some(media) = plate_slot.active_media() {
        checkpoint.active_plate_media = Some(media);
    }
    checkpoint.active_cards = asking_cards.to_vec();
    checkpoint.scene_npcs = state
        .scene_npcs
        .iter()
        .map(|npc| PersistedSceneNpc {
            name: npc.name.clone(),
            look: npc.look.clone(),
            voice_gender: npc.voice_gender.key().to_owned(),
            voice_age: npc.voice_age.key().to_owned(),
            portrait_media: checkpoint
                .world_atlas
                .as_ref()
                .and_then(|atlas| atlas.npc_portrait(&npc.name))
                .map(str::to_owned),
        })
        .collect();
    checkpoint.recent_rolls = state.recent_rolls.clone();
    checkpoint.witnessed_beats = state.witnessed_beats.clone();
    checkpoint.story_leads = state.story_leads.clone();
    checkpoint.last_camera_shot = state.last_camera_shot.map(|shot| shot.key().to_owned());
    checkpoint.hero_visual_conditions = state.hero_visual_conditions.clone();
    checkpoint.npc_voice_aliases = state.npc_voice_aliases.clone();
    save_checkpoint(app, &checkpoint);
}

/// Authoritative tabletop SRD melee/unarmed attack fallback when the 3D `df-battle` server is
/// unreachable, ensuring declared physical violence ALWAYS produces a real mechanical outcome.
async fn resolve_battle_launch_fallback_roll(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    action_seat: u64,
    trigger_title: &str,
    target_name: Option<&str>,
) -> Option<(String, &'static str, bool)> {
    const TABLETOP_BRAWL_FALLBACK_AC: u8 = 10;
    let label = if trigger_title.trim().is_empty() {
        "Tabletop Melee Strike".to_owned()
    } else {
        format!("Tabletop Brawl — {}", trigger_title.trim())
    };
    // Pass `damage_dice: None` with `weapon_name: Some("Unarmed Strike")` so
    // `CheckRoutes::resolve_narrative_roll` derives damage from the acting hero's authoritative
    // sheet Unarmed Strike (`1 + str_mod`, minimum 1, matching `sheet::unarmed_strike`).
    match CheckRoutes::resolve_narrative_roll(
        app,
        action_seat,
        TurnRollKind::AttackRoll.key(),
        Ability::Strength,
        None,
        TABLETOP_BRAWL_FALLBACK_AC,
        &label,
        target_name,
        Some("Unarmed Strike"),
        None,
    )
    .await
    {
        Ok((view, damage_view, critical, summary)) => {
            let d20 = view
                .dice
                .iter()
                .find(|die| die.kept)
                .map_or(0, |die| die.face);
            let modifier: i32 = view.modifiers.iter().map(|entry| entry.value).sum();
            let dmg_total = damage_view.as_ref().map_or(0, |dmg| dmg.total);
            let outcome_key = view.outcome.map_or("rolled", |o| o.key());
            app.record_line_and_echo(format!(
                "NARRATIVE battle_fallback_roll_resolved seat={action_seat} kind=attack_roll \
                 d20={d20} mod={modifier} total={} target={TABLETOP_BRAWL_FALLBACK_AC} \
                 outcome={outcome_key} damage={dmg_total} crit={critical}",
                view.total,
            ));
            let decisive_breakthrough =
                d20 == 20 || view.total >= i32::from(TABLETOP_BRAWL_FALLBACK_AC).saturating_add(5);
            record_recent_roll(&mut state.recent_rolls, summary.clone());
            app.seats().talk().hear(None, &summary);
            Some((summary, outcome_key, decisive_breakthrough))
        }
        Err(error) => {
            app.record_line_and_echo(format!(
                "NARRATIVE battle_fallback_roll_failed seat={action_seat} error={}",
                error.key()
            ));
            None
        }
    }
}

pub(super) async fn apply_storyteller_turn(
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

    // Reconcile any placeholder NPC renames (`replaces_name` or inferred role/descriptor match)
    // across `WorldAtlas`, `PlateSlot` SAM3/portrait aliases, voice aliases, and `state.scene_npcs`
    // BEFORE applying room-state deltas so the renamed NPC never duplicates their placeholder entry
    // (`ALPHA-144`, `ALPHA-145`, `V-UI02`).
    let reconciled_renames = reconcile_npc_renames(app, state, plate_slot, &turn.scene_npcs);

    // Apply structured Living Atlas spatial updates, write-once room blueprint, and room state
    // deltas atomically (`ALPHA-062`, `ALPHA-063`, Living Atlas Phase 1B).
    let atlas_step = app.narrative().with_atlas_mut(|atlas| {
        let prior_place_id = atlas.party_location.clone();
        let (spatial_outcome, rejected_spatial) = apply_spatial_update_resilient(
            atlas,
            turn.spatial_update.clone(),
            &turn.discoveries,
            &turn.place_mutations,
        );
        let (location_changed, spatial_error) = match spatial_outcome {
            Ok(outcome) => (outcome.moved, None),
            Err(error) => (false, Some(error)),
        };

        let active_place_id = atlas.party_location.clone();
        let edge_travel_minutes = if location_changed {
            atlas
                .active_region()
                .and_then(|region| {
                    region
                        .edges
                        .iter()
                        .find(|edge| edge.connects(&prior_place_id, &active_place_id))
                        .map(|edge| {
                            u16::try_from(edge.travel_minutes)
                                .unwrap_or(MAXIMUM_TIME_ADVANCE_MINUTES)
                        })
                })
                .unwrap_or(0)
        } else {
            0
        };
        let place_name = atlas
            .node(&active_place_id)
            .map_or_else(|| clean_phrase(&turn.location), |node| node.name.clone());

        let entrance_hint = turn
            .room_blueprint
            .as_ref()
            .map(|bp| bp.entry_threshold.clone())
            .filter(|text| !text.trim().is_empty())
            .or_else(|| {
                atlas
                    .node(&active_place_id)
                    .and_then(|node| node.room_blueprint.as_ref())
                    .map(|bp| bp.entry_threshold.clone())
            })
            .unwrap_or_else(|| "the entrance".to_owned());

        let enforced_staging = enforce_arrival_staging(
            location_changed,
            turn.arrival_mode,
            turn.room_state_delta
                .as_ref()
                .and_then(|delta| delta.party_staging.clone()),
            &entrance_hint,
        );

        let mut blueprint_error = None;
        if atlas.needs_room_blueprint(&active_place_id)
            && let Some(blueprint) = turn.room_blueprint.clone()
        {
            let initial_state = RoomState {
                party_staging: enforced_staging.clone().unwrap_or_else(|| {
                    PartyStaging::Threshold {
                        entrance: blueprint.entry_threshold.clone(),
                    }
                }),
                occupants: Vec::new(),
                state_changes: Vec::new(),
            };
            if let Err(error) =
                atlas.install_room_blueprint(&active_place_id, blueprint, initial_state)
            {
                blueprint_error = Some(error);
            }
        }

        let mut delta_error = None;
        let has_delta = turn.room_state_delta.is_some()
            || enforced_staging.is_some()
            || (location_changed && !turn.scene_npcs.is_empty());
        if has_delta {
            let mut effective_delta = turn.room_state_delta.clone().unwrap_or_default();
            if let Some(staging) = enforced_staging.clone() {
                effective_delta.party_staging = Some(staging);
            }
            if effective_delta.occupant_updates.is_empty()
                && location_changed
                && !turn.scene_npcs.is_empty()
                && let Some(first_zone_id) = atlas
                    .node(&active_place_id)
                    .and_then(|node| node.room_blueprint.as_ref())
                    .and_then(|bp| bp.zones.first())
                    .map(|zone| zone.id.clone())
            {
                let existing_names: Vec<String> = atlas
                    .node(&active_place_id)
                    .and_then(|node| node.room_state.as_ref())
                    .map(|rs| rs.occupants.iter().map(|occ| occ.name.clone()).collect())
                    .unwrap_or_default();
                effective_delta.occupant_updates = turn
                    .scene_npcs
                    .iter()
                    .filter(|npc| {
                        !existing_names
                            .iter()
                            .any(|existing| existing.eq_ignore_ascii_case(&npc.name))
                    })
                    .map(|npc| OccupantDelta::Upsert {
                        name: npc.name.clone(),
                        look: npc.look.clone(),
                        voice_gender: Some(npc.voice_gender.key().to_owned()),
                        voice_age: Some(npc.voice_age.key().to_owned()),
                        zone_id: first_zone_id.clone(),
                        activity: "present in the room".to_owned(),
                    })
                    .collect();
            }
            if let Err(error) = atlas.apply_room_state_delta(&active_place_id, &effective_delta) {
                delta_error = Some(error);
                if let Some(staging) = enforced_staging {
                    let staging_only = RoomStateDelta {
                        party_staging: Some(staging),
                        ..RoomStateDelta::default()
                    };
                    let _ = atlas.apply_room_state_delta(&active_place_id, &staging_only);
                }
            }
        }

        let node = atlas.node(&active_place_id);
        let cached_plate = node.and_then(|n| n.cached_plate.clone());
        let room_blueprint = node.and_then(|n| n.room_blueprint.clone());
        let room_state = node.and_then(|n| n.room_state.clone());

        (
            location_changed,
            edge_travel_minutes,
            active_place_id,
            place_name,
            cached_plate,
            room_blueprint,
            room_state,
            spatial_error,
            rejected_spatial,
            blueprint_error,
            delta_error,
        )
    });

    let (
        location_changed,
        edge_travel_minutes,
        active_place_id,
        canonical_place_name,
        mut cached_plate,
        room_blueprint,
        room_state,
        spatial_error,
        rejected_spatial,
        blueprint_error,
        delta_error,
    ) = atlas_step;

    for item in &rejected_spatial {
        app.record_line(format!("NARRATIVE spatial_secondary_rejected item={item}"));
    }

    if let Some(error) = spatial_error {
        app.record_line_and_echo(format!(
            "NARRATIVE atlas_update_refused error={} detail={error}",
            error.key()
        ));
    }
    if let Some(error) = blueprint_error {
        app.record_line_and_echo(format!(
            "NARRATIVE room_blueprint_refused place_id={active_place_id} error={}",
            error.key()
        ));
    }
    if let Some(error) = delta_error {
        app.record_line_and_echo(format!(
            "NARRATIVE room_state_refused place_id={active_place_id} error={}",
            error.key()
        ));
    }

    state.last_music_mood = turn.music_mood;
    state.current_location = canonical_place_name;

    // Advance authoritative WorldClock, apply CampaignSpineDelta + Anti-Retcon Guard, advance
    // PacingGuard, and atomically persist `<players_dir>/story-spine.json` (`ALPHA-156`).
    let hero_names_by_seat: BTreeMap<u64, String> = party
        .iter()
        .map(|hero| (hero.seat, hero.name.clone()))
        .collect();
    let is_admin_override = parse_admin_directive(action_text).is_some();
    let admin_clock_target = if is_admin_override {
        action_text
            .split(|c: char| !c.is_ascii_digit() && c != ':')
            .find_map(|tok| {
                let (h, m) = tok.split_once(':')?;
                let hour = h.parse::<u8>().ok()?;
                let min = m.parse::<u8>().ok()?;
                (hour < 24 && min < 60).then_some((hour, min))
            })
    } else {
        None
    };
    let effective_minutes = turn
        .time_advance_minutes
        .max(edge_travel_minutes)
        .min(MAXIMUM_TIME_ADVANCE_MINUTES);
    let (
        period_changed,
        actual_delta_mins,
        updated_spine,
        spine_report,
        next_arc_rollover,
        admin_overdue_cues,
    ) = app.narrative().with_spine_mut(|spine| {
        let (period_changed, actual_delta) = if let Some((h, m)) = admin_clock_target {
            spine
                .world_clock
                .set_clock(h, m, turn.weather_update.as_deref())
        } else {
            let changed = spine
                .world_clock
                .advance(effective_minutes, turn.weather_update.as_deref());
            (changed, effective_minutes)
        };
        let overdue_cues = if admin_clock_target.is_some() {
            spine.reconcile_overdue_schedules(state.turn_number)
        } else {
            Vec::new()
        };
        let report = turn
            .spine_delta
            .as_ref()
            .map(|delta| {
                apply_spine_turn_updates(
                    spine,
                    delta,
                    state.turn_number,
                    &active_place_id,
                    &state.current_location,
                    &hero_names_by_seat,
                )
            })
            .unwrap_or_default();
        spine.pacing.advance(PacingAdvance {
            current_turn: state.turn_number,
            location_changed,
            milestone_advanced: report.milestones_changed > 0,
            world_move_injected: report.world_move_injected,
            obstacle_key: turn.active_obstacle_key.as_deref(),
            rolled_check: turn.roll_request.is_some(),
        });
        let rollover = (state.adventure_mode == AdventureMode::FreeRoam
            && spine.spine.ready_for_arc_rollover())
        .then(|| spine.archive_completed_arc(state.turn_number));
        (
            period_changed,
            actual_delta,
            spine.clone(),
            report,
            rollover,
            overdue_cues,
        )
    });
    if !admin_overdue_cues.is_empty() {
        app.record_line(format!(
            "NARRATIVE admin_clock_deadlines_reconciled count={}",
            admin_overdue_cues.len()
        ));
        app.narrative().push_due_world_cues(admin_overdue_cues);
    }
    if admin_clock_target.is_some() || actual_delta_mins > 0 || turn.weather_update.is_some() {
        super::story_spine::set_world_clock_badge(app, Some(&updated_spine.world_clock));
        app.record_line(format!(
            "NARRATIVE world_clock_advanced day={} time={} period={} delta_mins={} \
             period_changed={period_changed}",
            updated_spine.world_clock.day,
            updated_spine.world_clock.clock_display(),
            updated_spine.world_clock.period.key(),
            actual_delta_mins
        ));
    }
    expire_timed_spells_against_clock(app, state, updated_spine.world_clock.total_minutes());
    if turn.spine_delta.is_some() {
        app.record_line(format!(
            "NARRATIVE spine_delta_applied phase={} clock={} milestones={} npc_updates={} \
             hero_updates={} action_logged={} world_move={}",
            updated_spine.spine.act_phase.key(),
            updated_spine.spine.antagonist.clock_progress,
            spine_report.milestones_changed,
            spine_report.npc_updates_applied,
            spine_report.hero_updates_applied,
            spine_report.action_logged,
            spine_report.world_move_injected
        ));
        for transition in &spine_report.guarded_transitions {
            app.record_line(format!(
                "NARRATIVE canon_npc_transition name={:?} from={} to={} accepted={} reason={:?}",
                transition.name,
                transition.from.key(),
                transition.to.key(),
                transition.accepted,
                transition.reason.as_deref().unwrap_or("none")
            ));
        }
    }
    if period_changed && !active_place_id.is_empty() {
        let _ = app
            .narrative()
            .with_atlas_mut(|atlas| atlas.mark_plate_dirty(&active_place_id));
        if let Some(plate) = cached_plate.as_mut() {
            plate.dirty = true;
        }
    }
    save_story_spine(app, &updated_spine);
    if let Some(next_arc) = next_arc_rollover
        && app
            .text()
            .is_some_and(|text| !text.status().profile.starts_with("scripted"))
        && let Some(atlas_now) = app.narrative().atlas_snapshot()
    {
        let sequel_handoff = app.narrative().with_v2_mut(app, |v2| {
            let arc_title = updated_spine.spine.campaign_title.clone();
            let outcome = updated_spine.spine.central_mystery.clone();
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
        let rollover_clock = updated_spine.world_clock.clone();
        let handle = tokio::spawn(async move {
            match bootstrap_campaign_spine(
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
                Ok(next_spine) => {
                    let merged = rollover_app.narrative().with_spine_mut(|current| {
                        current.spine = next_spine.spine;
                        for npc in next_spine.characters.npcs {
                            if !current
                                .characters
                                .npcs
                                .iter()
                                .any(|existing| existing.matches_name(&npc.name))
                            {
                                current.characters.npcs.push(npc);
                            }
                        }
                        current.clone()
                    });
                    save_story_spine(&rollover_app, &merged);
                }
                Err(reason) => {
                    rollover_app
                        .record_line(format!("NARRATIVE spine_bootstrap_failed reason={reason}"));
                }
            }
            let _ = ready_tx.send(true);
        });
        app.narrative().track_spine_bootstrap(handle, ready_rx);
    }
    apply_visual_condition_updates(
        app,
        state,
        party,
        &turn.visual_condition_updates,
        &turn.scene_npcs,
    );

    // Sync currently present NPCs from canonical `room_state.occupants` plus any reported
    // `turn.scene_npcs` BEFORE backtrack cache evaluation so a cached plate missing a newly
    // present NPC is never blindly restored (`ALPHA-094`).
    let reported_scene_npcs: Vec<SceneNpc> = turn
        .scene_npcs
        .iter()
        .map(TurnSceneNpc::as_scene_npc)
        .collect();
    let authoritative_room_sync = room_state
        .as_ref()
        .is_some_and(|rs| !rs.occupants.is_empty());
    let mut synced_npcs: Vec<SceneNpc> = room_state
        .as_ref()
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
    for (old_name, _) in &reconciled_renames {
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
        && let Some(plate) = cached_plate.as_ref().filter(|plate| !plate.dirty)
    {
        if cached_plate_covers_npcs(app, &plate.media, &present_npc_names).await {
            restore_cached_plate(
                app,
                plate_slot,
                &active_place_id,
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
            && let Some(plate) = cached_plate.as_ref().filter(|plate| !plate.dirty)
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
    let room_plate_dirty = cached_plate.as_ref().is_some_and(|plate| plate.dirty);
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
    let visual_strategy = scene_visual_strategy_from_env();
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
            active_place_id.as_str()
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
        &active_place_id,
        location_changed,
        authoritative_room_sync,
        &synced_npcs,
        &removed_npc_names,
        effective_npc_speech.as_ref(),
    )
    .await;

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
                super::storybook_stage::storybook_element_id(
                    &super::storybook_stage::npc_actor_key(&npc.speaker),
                )
                .map(|id| id.as_str().to_owned())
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
            thinking_region = Some(label);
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
            apply_pass2_grounded_asks(
                &mut turn,
                &reply,
                party,
                action_seat,
                actor_name,
                &npc.speaker,
            );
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
                    current_place_id: &active_place_id,
                    place_name: &state.current_location,
                    room_blueprint: room_blueprint.as_ref(),
                    room_state: room_state.as_ref(),
                    scene_npcs: &state.scene_npcs,
                    party,
                    witnessed_beats: &state.witnessed_beats,
                    current_action_actor: actor_name,
                    current_action_kind: action_kind,
                    current_action_text: action_text,
                    current_action_target: action_target,
                },
                Some(&updated_spine),
            );
            attach_previous_suggested_labels(
                &mut npc_facts,
                &state.adventure_title,
                &active_place_id,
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
                    place_id: &active_place_id,
                    place_name: &state.current_location,
                    pass1_narration: &turn.narration,
                    beat_intent: turn.npc_beat_intent.as_ref(),
                    room_blueprint: room_blueprint.as_ref(),
                    room_state: room_state.as_ref(),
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
                    &mut turn,
                    npc,
                    reply,
                    party,
                    action_seat,
                    actor_name,
                    &active_place_id,
                    witnessed_count,
                );
            } else {
                // Fail-closed zero-leak fallback: NEVER speak Pass 1's omniscient draft line
                // and NEVER commit Pass 1's proposed clue as if the NPC disclosed it!
                apply_pass2_fallback_to_turn(
                    app,
                    &mut turn,
                    npc,
                    Some((&active_place_id, witnessed_count)),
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
            &active_place_id,
            npc.emotion_shift.as_ref(),
            turn_u32,
        )
    });

    if !is_admin_override {
        record_witnessed_beat(
            &mut state.witnessed_beats,
            &active_place_id,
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
            let cid = crate::narrative::engine_v2::canonical_npc_id(v2.graph(), npc_name);
            if !cid.is_empty() && !canonical_beat_ids.contains(&cid) {
                canonical_beat_ids.push(cid);
            }
        }
        if !is_admin_override {
            let actor_id = format!("hero:seat_{action_seat}");
            record_v2_witnessed_beat(
                v2,
                &WitnessedBeatInput {
                    place_id: &active_place_id,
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
                    place_id: &active_place_id,
                    turn: turn_u32,
                    turn_seq: state.turn_number,
                    speaker_id: "storyteller",
                    speaker_name: DEFAULT_SPEAKER,
                    text: &turn.narration,
                    present_entity_ids: &canonical_beat_ids,
                },
            );
        }
        if let Some(npc) = &effective_npc_speech {
            let speaker_cid =
                crate::narrative::engine_v2::canonical_npc_id(v2.graph(), &npc.speaker);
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
                    place_id: &active_place_id,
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
            &active_place_id,
            state.turn_number,
            None,
            &turn.narration,
            &beat_present_npcs,
        );
    }
    if let Some(npc) = &effective_npc_speech {
        let safe_private = npc
            .private_to_acting_hero
            .then(|| observer_safe_private_speech(npc, actor_name));
        let recorded_line = safe_private
            .as_ref()
            .map_or(npc.line.as_str(), |safe| safe.line.as_str());
        record_witnessed_beat(
            &mut state.witnessed_beats,
            &active_place_id,
            state.turn_number,
            Some(npc.speaker.clone()),
            recorded_line,
            &beat_present_npcs,
        );
    }

    let story_mode_completed = state.adventure_mode == AdventureMode::Story
        && (updated_spine.spine.act_phase == super::story_spine::ActPhase::Resolution
            || (!updated_spine.spine.milestones.is_empty()
                && updated_spine.spine.milestones.iter().all(|m| {
                    matches!(
                        m.status,
                        super::story_spine::MilestoneStatus::Completed
                            | super::story_spine::MilestoneStatus::Bypassed
                    )
                })));
    commit_v2_turn_effects_inner(
        app,
        state,
        &turn,
        party,
        &active_place_id,
        actual_delta_mins,
        effective_npc_speech.as_ref(),
        &beat_present_npcs,
        story_mode_completed,
        Some(&updated_spine.world_clock),
        Some(action_seat),
    );

    // 1. Mechanically resolve any requested SRD 5.2.1 check, saving throw, or attack roll
    //    (ALPHA-042, ALPHA-046).
    let mut resolved_roll = if let Some(roll) = &turn.roll_request {
        let is_unarmed = roll
            .weapon_name
            .as_deref()
            .is_some_and(|w| w.trim().eq_ignore_ascii_case("Unarmed Strike"));
        let damage_expr = roll.damage_dice.as_deref().and_then(|raw| {
            let trimmed = raw.trim();
            // For Unarmed Strike with flat "1" or "1d1", delegate to the hero's authoritative
            // sheet Unarmed Strike (`1 + str_mod`, minimum 1) in `resolve_narrative_roll`.
            if is_unarmed && (trimmed == "1" || trimmed.eq_ignore_ascii_case("1d1")) {
                return None;
            }
            let parsed = parse_damage_dice_expression(trimmed);
            if parsed.is_none() {
                app.record_line(format!(
                    "NARRATIVE invalid_damage_dice_cleared dice={trimmed:?}"
                ));
            }
            parsed
        });
        match CheckRoutes::resolve_narrative_roll(
            app,
            roll.seat,
            roll.kind.key(),
            roll.ability,
            roll.skill,
            roll.dc_or_ac,
            &roll.label,
            roll.target_name.as_deref(),
            roll.weapon_name.as_deref(),
            damage_expr,
        )
        .await
        {
            Ok((view, damage_view, critical, summary)) => {
                let d20 = view
                    .dice
                    .iter()
                    .find(|die| die.kept)
                    .map_or(0, |die| die.face);
                let modifier: i32 = view.modifiers.iter().map(|entry| entry.value).sum();
                let dmg_total = damage_view.as_ref().map_or(0, |dmg| dmg.total);
                let outcome_key = view.outcome.map_or("rolled", |o| o.key());
                app.record_line_and_echo(format!(
                    "NARRATIVE roll_resolved seat={} kind={} d20={d20} mod={modifier} total={} \
                     target={} outcome={outcome_key} damage={dmg_total} crit={critical}",
                    roll.seat,
                    roll.kind.key(),
                    view.total,
                    roll.dc_or_ac,
                ));
                let decisive_breakthrough =
                    d20 == 20 || view.total >= i32::from(roll.dc_or_ac).saturating_add(5);
                record_recent_roll(&mut state.recent_rolls, summary.clone());
                Some((summary, outcome_key, decisive_breakthrough))
            }
            Err(error) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE roll_failed seat={} kind={} error={}",
                    roll.seat,
                    roll.kind.key(),
                    error.key()
                ));
                None
            }
        }
    } else {
        None
    };
    let resolved_roll_summary = resolved_roll
        .as_ref()
        .map(|(summary, _, _)| summary.as_str());

    // 1b. Mechanically resolve any requested narrative spell, healing, damage, or rest action
    //     (`ALPHA-158`), updating live vitals/slots and recording the real outcome.
    let magic_applied_summary = if let Some(action) = &turn.magic_action {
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
                updated_spine.world_clock.total_minutes(),
            );
        }
        outcome.applied.then_some(outcome.summary)
    } else {
        None
    };

    // 1c. Synchronize any narrative coin spends/gains or physical item exchanges with each hero's
    //     authoritative `WorldBook` Bag (`V-STATE01`).
    apply_narrative_inventory_changes(app, party, &turn.inventory_changes).await;

    // 2. Voice Storyteller 3rd-person narration (when non-empty) and optional 1st-person NPC
    //    dialogue concurrently in distinct voices (`ALPHA-040`, `ALPHA-045`, `ALPHA-057`,
    //    `ALPHA-086`). When `narration` is empty for a direct NPC reply, skip DM TTS completely.
    let expressive_tts = app.narrative().v2_config().expressive_tts;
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
                match &effective_npc_speech {
                    Some(npc) if !npc.private_to_acting_hero => {
                        let age = resolved_npc_voice_age(npc, &state.scene_npcs);
                        let (_clean, tts_line, expression) = resolve_npc_tts_expression(
                            &npc.line,
                            npc.spoken_performance.as_deref(),
                            npc.delivery,
                            npc_emotional_state.as_ref(),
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
            return;
        }
    }

    let region_match = effective_npc_speech.as_ref().and_then(|npc| {
        plate_slot
            .find_speaker_region(&npc.speaker)
            .or_else(|| super::scene_plate::find_speaker_in_backdrop(app, &npc.speaker))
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
    if let Some(player_label) = &player_speaking_region {
        let same_speaker = region_match
            .as_ref()
            .is_some_and(|(label, _, _)| label == player_label);
        if !same_speaker {
            changes.push(cue_change(player_label, CueKind::Quiet));
        }
    }
    if let Some(thought_label) = &thinking_region {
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
        if let Some(npc) = &effective_npc_speech {
            if npc.private_to_acting_hero {
                talk.hear_private(action_seat, Some(npc.speaker.as_str()), &npc.line);
            } else {
                talk.hear(Some(npc.speaker.as_str()), &npc.line);
            }
        }
        if let Some(summary) = resolved_roll_summary {
            talk.hear(None, summary);
        }
        if let Some(summary) = magic_applied_summary.as_deref() {
            talk.hear(None, summary);
        }
    }

    // 4. Emit Tempo impulses for location change and musical mood (ALPHA-037).
    if location_changed {
        emit_tempo_signal(app, NarrativeSignal::SceneAdvance).await;
        let current_spine = app.narrative().spine_snapshot();
        if !current_spine.has_schedule_for_location(&active_place_id) {
            let dossier_app = Arc::clone(app);
            let dossier_place_id = active_place_id.clone();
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

    // 5. Autonomous Storyteller combat trigger (`ALPHA-090`): when the closed-schema turn asks
    //    for tactical combat and no battle is already active, launch the 3D battle engine and
    //    continue tabletop gracefully on error so the session never wedges.
    let mut battle_launched = app.battle_session().status().active;
    if let Some(trigger) = turn.combat_trigger.as_ref()
        && !battle_launched
    {
        let level = trigger.scene.level_id().to_owned();
        let preset = trigger.preset.key().to_owned();
        match crate::battle_session::launch_battle(
            app,
            crate::battle_session::LaunchBattleRequest {
                level: level.clone(),
                title: Some(trigger.title.clone()),
                encounter_id: Some(format!("narrative_turn_{}", state.turn_number)),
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
                if resolved_roll.is_none() {
                    let fallback_target = action_target
                        .or(primary_addressed_npc.as_deref())
                        .or_else(|| {
                            effective_npc_speech
                                .as_ref()
                                .map(|npc| npc.speaker.as_str())
                        })
                        .or_else(|| state.scene_npcs.first().map(|npc| npc.name.as_str()))
                        .map(str::to_owned);
                    resolved_roll = resolve_battle_launch_fallback_roll(
                        app,
                        state,
                        action_seat,
                        &trigger.title,
                        fallback_target.as_deref(),
                    )
                    .await;
                }
            }
        }
    }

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
                    active_place_id: &active_place_id,
                    turn: &turn,
                    location_changed,
                    cached_plate: cached_plate.as_ref(),
                    room_blueprint: room_blueprint.as_ref(),
                    room_state: room_state.as_ref(),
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
                    active_place_id: &active_place_id,
                    turn: &turn,
                    actor_seat: action_seat,
                    speaker_name: effective_npc_speech
                        .as_ref()
                        .map(|npc| npc.speaker.as_str()),
                    room_blueprint: room_blueprint.as_ref(),
                },
            )
            .await;
        }
    }

    let _ = apply_lead_update(
        app,
        state,
        &active_place_id,
        turn.lead_update.as_ref(),
        turn.story_lead_update.as_deref(),
    )
    .await;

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
        if narration_clip.is_some() && npc_clip.is_some() {
            let delay = AppState::estimated_audio_duration(narration_bytes.unwrap_or(0))
                .min(MAXIMUM_NPC_SEQUENCING_DELAY);
            if primary_has_exchange {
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
            primary_has_exchange.then_some(NpcExchangeSeed {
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

    // 8. Automatic post-roll consequence & direct NPC reaction beat (`ALPHA-115`): whenever a
    //    mechanical roll executed without launching combat, wait cleanly for the dice to settle
    //    and run ONE bounded resolution pass (with `roll_request` hard-cleared so rolls never
    //    recurse) before opening the next party Ask.
    let resolved_roll_summary = resolved_roll
        .as_ref()
        .map(|(summary, _, _)| summary.as_str());
    let mut final_resolved_asks = resolve_seat_asks(seat_ids, party, &turn, resolved_roll_summary);
    let mut exchange_seed = primary_exchange_seed;
    let mut post_roll_npc_voiced = false;
    if let Some((roll_summary, roll_outcome, decisive_breakthrough)) = &resolved_roll
        && !battle_launched
        && !*cancel_rx.borrow()
    {
        let speech_playing = app.speech_if_audible().is_some()
            && (matches!(narration_voiced, Some(crate::speech::Voiced::Played { .. }))
                || matches!(npc_voiced, Some(crate::speech::Voiced::Played { .. })));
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
                    active_place_id: &active_place_id,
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
                    .node(&active_place_id)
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
                action_seat,
                active_seat_asks: &[],
                active_place_id: &active_place_id,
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
        apply_pass2_grounded_asks(
            &mut turn,
            &reply,
            party,
            action_seat,
            actor_name,
            &beat1_speaker,
        );
        final_resolved_asks = resolve_seat_asks(seat_ids, party, &turn, resolved_roll_summary);
        asking_cards = final_resolved_asks.fallback_cards();
    }

    let (mut ask_id, active_seat_asks) = post_seat_asks(app, seat_ids, final_resolved_asks);
    record_previous_suggested_cards(
        &state.adventure_title,
        &active_place_id,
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
                action_seat,
                active_seat_asks: &active_seat_asks,
                active_place_id: &active_place_id,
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
                    &mut turn,
                    &reply,
                    party,
                    action_seat,
                    actor_name,
                    &latest_speaker,
                );
                let refreshed_asks =
                    resolve_seat_asks(seat_ids, party, &turn, resolved_roll_summary);
                asking_cards = refreshed_asks.fallback_cards();
                ask_id = post_seat_asks(app, seat_ids, refreshed_asks).0;
                record_previous_suggested_cards(
                    &state.adventure_title,
                    &active_place_id,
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
            active_place_id.as_str()
        };
        let speaking_npc = effective_npc_speech
            .as_ref()
            .map(|npc| npc.speaker.as_str());
        let speech_beat = usize::try_from(state.turn_number).unwrap_or(0);
        super::storybook_stage::sync_live_storybook_stage(
            app,
            stage_location_id,
            turn.camera_shot.key(),
            &state.scene_npcs,
            speaking_npc,
            speech_beat,
        )
        .await;
    }

    let npc_gender = effective_npc_speech
        .as_ref()
        .map_or("none", |npc| npc.voice_gender.key());
    let any_npc_voiced =
        matches!(npc_voiced, Some(crate::speech::Voiced::Played { .. })) || post_roll_npc_voiced;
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
        matches!(narration_voiced, Some(crate::speech::Voiced::Played { .. })),
        any_npc_voiced,
        state.scene_npcs.len(),
        plate_rendered,
    ));
}

async fn recover_from_turn_failure(
    app: &Arc<AppState>,
    state: &DmLoopState,
    seat: u64,
    seat_ids: &[u64],
    failure: TurnFailure,
) {
    let (reason, notice) = match failure {
        TurnFailure::InsufficientPool => ("insufficient_pool", INSUFFICIENT_POOL_NOTICE),
        TurnFailure::Service(key) => (key, TRANSIENT_PAUSE_NOTICE),
    };
    super::story_spine::set_world_updating_badge(app, false, None);
    crate::seat::routes::show_player_action_indicator(app, None).await;
    app.narrative().start_world_clock();
    app.narrative().ensure_world_clock_ticker(Arc::clone(app));
    let change = SceneChange::Narration {
        text: Some(notice.to_owned()),
        speaker: Edit::Set(DEFAULT_SPEAKER.to_owned()),
        badge: Edit::Set(Glyph::Star),
        continue_label: Edit::Keep,
        voice: None,
        placement: None,
        progress: Edit::Keep,
    };
    let _ = crate::playground::apply_scene_changes(app, vec![change]).await;
    app.schedule_dm_narration_clear_with_bytes(
        None,
        None,
        crate::persona::routes::rest_of_narration(notice),
    );
    let ask_id = {
        let mut talk = app.seats().talk();
        let ask_id = talk.ask(
            seat_ids,
            Asking {
                kind: AskKind::Line,
                prompt: format!(
                    "You are at {}. What would you like to do?",
                    state.current_location
                ),
                cards: vec![
                    SuggestedLine {
                        label: "Try again".to_owned(),
                        line: "I steady my breath and try my action again.".to_owned(),
                        thing: None,
                    },
                    SuggestedLine {
                        label: "Look around".to_owned(),
                        line: "I pause and survey the area around me.".to_owned(),
                        thing: None,
                    },
                ],
                note: Some(notice.to_owned()),
            },
        );
        talk.note(seat, notice);
        ask_id
    };
    app.record_line_and_echo(format!(
        "NARRATIVE turn_failed seat={seat} turn={} reason={reason} ask={ask_id}",
        state.turn_number
    ));
}

async fn handle_seat_left(app: &Arc<AppState>, state: &DmLoopState, seat: u64) {
    crate::seat::routes::show_player_action_indicator(app, None).await;
    let remaining = active_seat_ids(app).await;
    if !remaining.is_empty() {
        let mut talk = app.seats().talk();
        let any_open = remaining.iter().any(|id| talk.ask_of(*id).is_some());
        if !any_open {
            talk.ask(
                &remaining,
                Asking {
                    kind: AskKind::Line,
                    prompt: format!(
                        "You remain at {}. What do you do next?",
                        state.current_location
                    ),
                    cards: vec![SuggestedLine {
                        label: "Carry on".to_owned(),
                        line: "We regroup and continue forward.".to_owned(),
                        thing: None,
                    }],
                    note: None,
                },
            );
        }
    }
    app.record_line_and_echo(format!(
        "NARRATIVE seat_left seat={seat} remaining={}",
        remaining.len()
    ));
}
