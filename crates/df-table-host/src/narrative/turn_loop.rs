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
mod dispatch;
mod epistemic;
mod epistemic_turn;
mod facts;
mod fast_path;
mod inventory_spells;
mod lua_policy;
mod npc_exchange;
mod plates;
mod post_roll;
mod prompts;
mod recovery;
mod roll_flow;
mod scene_npcs;
mod schema;
mod speech_timing;
mod stage_sync;
mod turn_apply;
mod v2_bridge;
mod world_sync;

use super::MusicMood;
use super::scene_plate::{
    CameraShot, PlateSlot, ScenePlatePolicy, scene_visual_strategy_from_env,
    should_render_clock_plate_for_mode,
};
use crate::seat::adventure::AdventureMode;
use crate::seat::live_state::WitnessedBeat;
use crate::seat::talk::InboxEntry;
#[cfg(test)]
pub(super) use crate::speech::{VoiceAge, VoiceDelivery, VoiceGender};
use crate::state::AppState;
use df_playground::seat::wire::SayKind;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[cfg(test)]
pub(super) use self::asks::{asking_from_turn, post_seat_asks, resolve_seat_asks};
pub(super) use self::clues::sync_clue_board;
#[cfg(test)]
pub(super) use self::clues::{
    MAXIMUM_STORY_LEADS, apply_lead_update, clue_notes_from_leads, record_story_lead,
};
#[cfg(test)]
pub(super) use self::epistemic::{
    GmAdjudicationNeeded, NpcEpistemicContext, build_npc_epistemic_facts,
    build_npc_epistemic_facts_with_spine, build_post_roll_action_text,
    build_post_roll_action_text_with_breakthrough, npc_dialogue_schema, parse_npc_dialogue_reply,
    resolve_exchange_target, sanitize_post_roll_turn,
};
pub(super) use self::facts::{PartyHeroSnapshot, collect_party_snapshot};
#[cfg(test)]
pub(super) use self::facts::{TurnFactsContext, build_turn_facts, build_turn_facts_with_spine};
#[cfg(test)]
pub(super) use self::npc_exchange::MAXIMUM_NPC_EXCHANGE_BEATS;
pub(super) use self::plates::trigger_clock_plate_refresh;
#[cfg(test)]
pub(super) use self::prompts::{
    INSUFFICIENT_POOL_NOTICE, NPC_DIALOGUE_INSTRUCTION, STORYTELLER_TURN_INSTRUCTION,
};
#[cfg(test)]
pub(super) use self::scene_npcs::{
    apply_visual_condition_updates, enforce_arrival_staging, reconcile_npc_renames,
    resolve_thinking_region, should_defer_arrival_npc,
};
#[cfg(test)]
pub(super) use self::schema::{
    ArrivalMode, BattlePreset, BattleScene, LeadAction, LeadScope, NpcSpeech, SpeakerKind,
    StoryLeadUpdate, StorytellerTurn, TurnRollKind, TurnRollRequest, VisualConditionTarget,
    VisualConditionUpdate, parse_turn_response, storyteller_turn_schema,
};
pub(super) use self::schema::{DamageState, SceneNpc, StageLayer};
#[cfg(test)]
pub(super) use self::speech_timing::{
    MAXIMUM_SPEECH_QUEUE_WAIT_MS, MINIMUM_PLAYER_BUBBLE_DWELL_MS, POST_ROLL_SETTLE_DELAY,
    hero_presentation_and_pronouns, present_npc_speech, present_player_speech,
    voice_clip_duration_ms, voice_speaker_for, wait_for_active_tv_speech,
};
#[cfg(test)]
pub(super) use self::turn_apply::{TurnDelivery, apply_storyteller_turn};
#[cfg(test)]
pub(super) use self::v2_bridge::{
    TurnFailure, apply_spatial_update_resilient, ask_storyteller_turn,
    ask_storyteller_turn_with_guard, commit_v2_turn_effects,
};

use self::dispatch::handle_inbox_cast;
use self::facts::active_seat_ids;
use self::inventory_spells::ActiveTimedSpell;
use self::recovery::{handle_seat_left, run_guarded_player_turn};

/// Maximum recent transcript entries forwarded to the Storyteller on each turn.
const MAXIMUM_TRANSCRIPT_TURNS: usize = 16;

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
                let action = handle_inbox_cast(&app, &mut state, seat, note).await;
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
