//! Watchdog guard, fail-safe turn recovery, violence escalation fallback, seat-left cleanup, and
//! live session checkpoint persistence (`T10`, `ALPHA-040`).

use crate::narrative::scene_plate::PlateSlot;
use crate::narrative::story_spine::set_world_updating_badge;
use crate::seat::live_state::{PersistedSceneNpc, save_checkpoint, snapshot_from_state};
use crate::seat::talk::Asking;
use crate::state::AppState;
use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::SceneChange;
use df_playground::seat::wire::{AskKind, SuggestedLine};
use df_scene_layout::CueKind;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::dispatch::process_player_turn;
use super::epistemic::GmAdjudicationNeeded;
use super::facts::active_seat_ids;
use super::lua_policy::turn_watchdog_timeout_with_lua_policy;
use super::prompts::{DEFAULT_SPEAKER, INSUFFICIENT_POOL_NOTICE, TRANSIENT_PAUSE_NOTICE};
use super::roll_flow::resolve_battle_launch_fallback_roll;
use super::speech_timing::cue_change;
use super::v2_bridge::TurnFailure;
use super::{DmLoopState, IncomingAction};

pub(super) struct DispatchFailureContext<'a> {
    pub(super) action: &'a IncomingAction,
    pub(super) actor_name: &'a str,
    pub(super) seat_ids: &'a [u64],
    pub(super) player_speaking_region: Option<&'a str>,
    pub(super) thinking_region: Option<&'a str>,
    pub(super) gm_escalation: GmAdjudicationNeeded,
}

/// Wraps [`process_player_turn`] in a hard watchdog timeout and post-turn lock guard so a stalled
/// provider/TTS call or unexpected early exit can NEVER leave a seat stuck resolving or freeze the
/// world clock (`T10`).
pub(super) async fn run_guarded_player_turn(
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
        set_world_updating_badge(app, false, None);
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
    set_world_updating_badge(app, false, None);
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
                    label: "Force the moment".to_owned(),
                    line: format!(
                        "I seize the initiative in {} and push straight into the thick of it.",
                        state.current_location
                    ),
                    thing: None,
                },
                SuggestedLine {
                    label: "Switch your angle".to_owned(),
                    line: format!(
                        "I shift position in {} to test a different exit, witness, or hidden detail.",
                        state.current_location
                    ),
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

pub(super) fn save_loop_checkpoint(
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

pub(super) async fn handle_turn_dispatch_failure(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    ctx: DispatchFailureContext<'_>,
    failure: TurnFailure,
) {
    if let Some(region_label) = ctx.player_speaking_region {
        let _ =
            crate::playground::apply_scene_change(app, cue_change(region_label, CueKind::Quiet))
                .await;
    }
    if let Some(region_label) = ctx.thinking_region {
        let _ =
            crate::playground::apply_scene_change(app, cue_change(region_label, CueKind::Quiet))
                .await;
    }
    if ctx.gm_escalation == GmAdjudicationNeeded::PhysicalAttackOrViolence {
        let fallback_target = ctx
            .action
            .target
            .as_deref()
            .or_else(|| state.scene_npcs.first().map(|npc| npc.name.as_str()))
            .map(str::to_owned);
        let title = format!("{} Strikes", ctx.actor_name);
        if let Some((summary, outcome, _)) = resolve_battle_launch_fallback_roll(
            app,
            state,
            ctx.action.seat,
            &title,
            fallback_target.as_deref(),
        )
        .await
        {
            app.record_line_and_echo(format!(
                "NARRATIVE violence_escalation_fallback_roll seat={} target={:?} outcome={outcome}",
                ctx.action.seat, fallback_target
            ));
            set_world_updating_badge(app, false, None);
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
                    ctx.seat_ids,
                    Asking {
                        kind: AskKind::Line,
                        prompt: scuffle_prompt.to_owned(),
                        cards: vec![
                            SuggestedLine {
                                label: "Press the attack".to_owned(),
                                line: "I press forward and strike again before they recover."
                                    .to_owned(),
                                thing: None,
                            },
                            SuggestedLine {
                                label: "Grab and restrain".to_owned(),
                                line: "I lunge in to grapple and pin them down.".to_owned(),
                                thing: None,
                            },
                            SuggestedLine {
                                label: "Step back, guard up".to_owned(),
                                line: "I back off a step with my guard raised and watch the room."
                                    .to_owned(),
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
    recover_from_turn_failure(app, state, ctx.action.seat, ctx.seat_ids, failure).await;
}

pub(super) async fn recover_from_turn_failure(
    app: &Arc<AppState>,
    state: &DmLoopState,
    seat: u64,
    seat_ids: &[u64],
    failure: TurnFailure,
) {
    let (reason, notice) = match failure {
        TurnFailure::InsufficientPool => {
            crate::narrative::story_spine::set_pool_empty_badge(app, true);
            ("insufficient_pool", INSUFFICIENT_POOL_NOTICE)
        }
        TurnFailure::Service(key) => (key, TRANSIENT_PAUSE_NOTICE),
    };
    set_world_updating_badge(app, false, None);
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
                        label: "Retry your move".to_owned(),
                        line: "I steady my breath and commit to my move again.".to_owned(),
                        thing: None,
                    },
                    SuggestedLine {
                        label: "Try a bold angle".to_owned(),
                        line: format!(
                            "I pivot sharply and test a bolder approach in {}.",
                            state.current_location
                        ),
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

pub(super) async fn handle_seat_left(app: &Arc<AppState>, state: &DmLoopState, seat: u64) {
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
                        label: "Push the scene".to_owned(),
                        line: format!(
                            "We tighten up and drive the action forward in {}.",
                            state.current_location
                        ),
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
