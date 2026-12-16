//! Pure `df-world` and `df-experience` evaluation, turn advancement, and prompt cue projection.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use df_experience::cooldown::{RefusalMemory, RefusalScope};
use df_experience::pacing::{
    self, NoInterventionReason, PacingLimits, PacingOutcome, PacingPolicy, PacingPreferences,
    PacingRequest, PacingSuggestion,
};
use df_experience::spotlight::{
    self, SpotlightCandidate, SpotlightLimits, SpotlightParticipant, SpotlightReason,
    SpotlightRequest,
};
use df_experience::window::{
    AcceptedActivity, ActivityWindow as ExperienceActivityWindow, ActivityWindowLimits,
};
use df_model::checkpoint::{AudienceScope, CharacterHook, PresenceKind, RecordId};
use df_types::MemberId;
use df_world::{
    AdmittedEnvironmentalChange, AdmittedScheduleDestination, DueSelectionLimits,
    DueSelectionRequest, EnvironmentalDeltaLimits, ScheduleAdvancementLimits, select_due_events,
    stage_environmental_delta, stage_schedule_advancement,
};

use super::checkpoint::{
    PreparedCheckpoint, build_checkpoint, member_id, operation_id, record_id, seat_prefs,
};
use super::types::{
    DUE_SELECTION_DEADLINE_SECS, DueWorldEventCue, EnvironmentalChangeCue, MAX_OUTPUT_BYTES,
    MAX_WORLD_RECORDS, NpcMovementCue, PACING_LOWER_AFTER_FATIGUE, PACING_LOWER_INTENSITY_AT,
    PACING_REST_AFTER_SECS, PacingCue, SPOTLIGHT_DECLINE_COOLDOWN_SECS, SPOTLIGHT_HORIZON_SECS,
    SPOTLIGHT_TTL_SECS, SpotlightCue, WorldExperienceCue, WorldExperienceError,
};
use crate::persona::story::Story;
use crate::state::AppState;

static WORLD_EXPERIENCE_TICKS_ENABLED: AtomicBool = AtomicBool::new(true);
static SPOTLIGHT_FAIRNESS_ENABLED: AtomicBool = AtomicBool::new(true);
static MACRO_PACING_ENABLED: AtomicBool = AtomicBool::new(true);

/// Updates the live runtime flag for `narration.world_experience_ticks`.
pub(crate) fn set_world_experience_ticks_enabled(enabled: bool) {
    WORLD_EXPERIENCE_TICKS_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Updates the live runtime flag for `world_experience.spotlight_fairness`.
pub(crate) fn set_spotlight_fairness_enabled(enabled: bool) {
    SPOTLIGHT_FAIRNESS_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Updates the live runtime flag for `world_experience.macro_pacing`.
pub(crate) fn set_macro_pacing_enabled(enabled: bool) {
    MACRO_PACING_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Live toggle flags controlling world-experience tick advancement, spotlight fairness, and macro
/// story pacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorldExperienceToggles {
    pub(crate) ticks: bool,
    pub(crate) spotlight_fairness: bool,
    pub(crate) macro_pacing: bool,
}

impl WorldExperienceToggles {
    /// Reads the process-wide synced runtime flags (used by callers without an [`AppState`]).
    #[must_use]
    pub(crate) fn live_runtime() -> Self {
        Self {
            ticks: WORLD_EXPERIENCE_TICKS_ENABLED.load(Ordering::Relaxed),
            spotlight_fairness: SPOTLIGHT_FAIRNESS_ENABLED.load(Ordering::Relaxed),
            macro_pacing: MACRO_PACING_ENABLED.load(Ordering::Relaxed),
        }
    }

    /// Reads live toggle values directly from `state.toggles()`.
    #[must_use]
    pub(crate) fn from_state(state: &AppState) -> Self {
        Self {
            ticks: state
                .toggles()
                .is_enabled("narration.world_experience_ticks", true),
            spotlight_fairness: state
                .toggles()
                .is_enabled("world_experience.spotlight_fairness", true),
            macro_pacing: state
                .toggles()
                .is_enabled("world_experience.macro_pacing", true),
        }
    }
}

/// Evaluates `df-world` (due events, NPC schedule advancement, environmental deltas) and
/// `df-experience` (activity window, refusal cooldown, voluntary spotlight, macro pacing)
/// against `story` at `story.world_experience.logical_ticks + advance_ticks` without mutating
/// `story`.
pub fn evaluate_world_experience(
    story: &Story,
    advance_ticks: u64,
) -> Result<WorldExperienceCue, WorldExperienceError> {
    evaluate_world_experience_with_toggles(
        story,
        advance_ticks,
        WorldExperienceToggles::live_runtime(),
    )
}

/// Evaluates `df-world` and `df-experience` against `story` honoring explicit runtime `toggles`.
pub(crate) fn evaluate_world_experience_with_toggles(
    story: &Story,
    advance_ticks: u64,
    toggles: WorldExperienceToggles,
) -> Result<WorldExperienceCue, WorldExperienceError> {
    let wx = &story.world_experience;
    let PreparedCheckpoint {
        checkpoint,
        pins,
        basis,
        current_time,
        target_time,
        target_tick,
        session,
        run,
        revision,
        policy_ref,
        pacing_policy_ref,
        spotlight_policy_ref,
        hook_def,
        seed_fact_id,
        seats,
        primary_seat,
        place_id_to_name,
        npc_id_to_name,
        event_id_to_story,
        schedule_dest_storage,
        env_delta_storage,
    } = build_checkpoint(story, advance_ticks)?;

    // --- df-world: 1) select_due_events ---
    let due_limits = DueSelectionLimits {
        queue_events: MAX_WORLD_RECORDS,
        selected_events: MAX_WORLD_RECORDS,
        output_bytes: MAX_OUTPUT_BYTES,
    };
    let due_selection = select_due_events(
        &checkpoint,
        &pins,
        DueSelectionRequest {
            expected_basis: basis,
            target_time,
            paused: false,
            deadline_remaining: Duration::from_secs(DUE_SELECTION_DEADLINE_SECS),
            policy: &policy_ref,
        },
        due_limits,
    )
    .map_err(WorldExperienceError::DueSelection)?;

    let due_events: Vec<DueWorldEventCue> = due_selection
        .events
        .iter()
        .filter_map(|scheduled| {
            let story_event = event_id_to_story.get(&scheduled.id)?;
            Some(DueWorldEventCue {
                id: story_event.id.clone(),
                label: story_event.label.clone(),
                due_tick: scheduled.due.ticks,
            })
        })
        .collect();
    let remaining_due_events = due_selection.remaining_due();

    // --- df-world: 2) stage_schedule_advancement ---
    let admitted_destinations: Vec<AdmittedScheduleDestination<'_>> = schedule_dest_storage
        .iter()
        .map(
            |(ev_id, def, ent, expected_loc, dest)| AdmittedScheduleDestination {
                event: *ev_id,
                definition: def,
                entity: *ent,
                expected_location: *expected_loc,
                destination: *dest,
            },
        )
        .collect();
    let advancement = stage_schedule_advancement(
        &checkpoint,
        &pins,
        Some(DueSelectionRequest {
            expected_basis: basis,
            target_time,
            paused: false,
            deadline_remaining: Duration::from_secs(DUE_SELECTION_DEADLINE_SECS),
            policy: &policy_ref,
        }),
        &admitted_destinations,
        ScheduleAdvancementLimits {
            selection: due_limits,
            entities: MAX_WORLD_RECORDS,
            destinations: MAX_WORLD_RECORDS,
            movements: MAX_WORLD_RECORDS,
            output_bytes: MAX_OUTPUT_BYTES,
        },
    )
    .map_err(WorldExperienceError::ScheduleAdvancement)?;

    let npc_movements: Vec<NpcMovementCue> = advancement
        .movements
        .iter()
        .filter_map(|mv| {
            let event_id = event_id_to_story.get(&mv.event)?.id.clone();
            let npc_id = npc_id_to_name.get(&mv.entity)?.clone();
            let from_place = mv
                .before
                .and_then(|loc| place_id_to_name.get(&loc).cloned());
            let to_place = place_id_to_name.get(&mv.after)?.clone();
            Some(NpcMovementCue {
                event_id,
                npc_id,
                from_place,
                to_place,
            })
        })
        .collect();

    // --- df-world: 3) stage_environmental_delta ---
    let admitted_env: Vec<AdmittedEnvironmentalChange<'_>> = env_delta_storage
        .iter()
        .map(
            |(expected, replacement, geometry, _, _, _)| AdmittedEnvironmentalChange {
                expected,
                replacement,
                geometry,
            },
        )
        .collect();
    let env_delta = stage_environmental_delta(
        &checkpoint,
        &pins,
        basis,
        Some(&admitted_env),
        EnvironmentalDeltaLimits {
            input_records: MAX_WORLD_RECORDS,
            changes: MAX_WORLD_RECORDS,
            output_bytes: MAX_OUTPUT_BYTES,
        },
    )
    .map_err(WorldExperienceError::EnvironmentalDelta)?;

    let environmental_changes: Vec<EnvironmentalChangeCue> = env_delta
        .replacements
        .iter()
        .filter_map(|replacement| {
            env_delta_storage
                .iter()
                .find(|(_, cand, _, _, _, _)| cand.location == replacement.location)
                .map(
                    |(_, _, _, place, previous_condition, condition)| EnvironmentalChangeCue {
                        place: place.clone(),
                        previous_condition: previous_condition.clone(),
                        condition: condition.clone(),
                    },
                )
        })
        .collect();

    // --- df-experience: 4) window + cooldown + spotlight ---
    let spotlight_cue = if toggles.spotlight_fairness {
        let now_duration = Duration::from_secs(target_tick);
        let mut activity_window = ExperienceActivityWindow::<MemberId, u64>::new(
            session,
            run,
            ActivityWindowLimits {
                max_events: MAX_WORLD_RECORDS,
                horizon: Duration::from_secs(SPOTLIGHT_HORIZON_SECS),
            },
        )
        .map_err(WorldExperienceError::ActivityWindow)?;

        let mut ordered_activity = wx.seat_activity.clone();
        ordered_activity.sort_by_key(|record| (record.tick, record.event_seq));
        let cutoff = now_duration.checked_sub(Duration::from_secs(SPOTLIGHT_HORIZON_SECS));
        for record in &ordered_activity {
            let at = Duration::from_secs(record.tick);
            if at > now_duration || cutoff.is_some_and(|cut| at <= cut) {
                continue;
            }
            let op = operation_id(
                "seat-turn",
                &format!("{}:{}", record.seat_id, record.event_seq),
            );
            activity_window
                .observe(
                    AcceptedActivity {
                        session,
                        run,
                        operation: op,
                        revision,
                        participant: member_id(&record.seat_id),
                        event: record.event_seq,
                        at,
                    },
                    revision,
                    at,
                )
                .map_err(WorldExperienceError::ActivityWindow)?;
        }
        activity_window
            .advance(now_duration)
            .map_err(WorldExperienceError::ActivityWindow)?;

        let refusal_scope = RefusalScope { session, run };
        let mut refusal_memory = RefusalMemory::<MemberId, RecordId>::new(
            refusal_scope,
            MAX_WORLD_RECORDS,
            Duration::from_secs(SPOTLIGHT_DECLINE_COOLDOWN_SECS),
        )
        .map_err(WorldExperienceError::RefusalMemory)?;

        let mut ordered_declines = wx.seat_declines.clone();
        ordered_declines.sort_by_key(|record| (record.declined_at_tick, record.opportunity_seq));
        for decline in &ordered_declines {
            let at = Duration::from_secs(decline.declined_at_tick);
            if at > now_duration {
                continue;
            }
            let opp_id = record_id(
                "spotlight-decline",
                &format!("{}:{}", decline.seat_id, decline.opportunity_seq),
            );
            refusal_memory
                .record_decline(refusal_scope, member_id(&decline.seat_id), opp_id, at)
                .map_err(WorldExperienceError::RefusalMemory)?;
        }

        let mut member_to_seat: BTreeMap<MemberId, String> = BTreeMap::new();
        let mut participants: Vec<SpotlightParticipant> = Vec::with_capacity(seats.len());
        let mut hooks: Vec<(String, RecordId, CharacterHook)> = Vec::with_capacity(seats.len());
        for seat in &seats {
            let m_id = member_id(seat);
            member_to_seat.insert(m_id, seat.clone());
            let prefs = seat_prefs(wx, seat);
            participants.push(SpotlightParticipant {
                member: m_id,
                opted_in: prefs.opted_in,
                consent_generation: prefs.consent_generation.max(1),
                presence: if prefs.away {
                    PresenceKind::VoluntaryAfk
                } else {
                    PresenceKind::Connected
                },
            });
            let opp_id = record_id("spotlight-opp", seat);
            let hook = CharacterHook {
                id: record_id("spotlight-hook", seat),
                member: m_id,
                definition: hook_def.clone(),
                source_facts: vec![seed_fact_id],
                consent_generation: prefs.consent_generation.max(1),
                audience: AudienceScope::Shared,
            };
            hooks.push((seat.clone(), opp_id, hook));
        }

        let candidates: Vec<SpotlightCandidate<'_>> = hooks
            .iter()
            .map(|(_, opp_id, hook)| SpotlightCandidate {
                id: *opp_id,
                hook,
                basis,
                policy: &spotlight_policy_ref,
                expires: now_duration + Duration::from_secs(SPOTLIGHT_TTL_SECS),
                relevant: true,
            })
            .collect();

        let spotlight_outcome = spotlight::recommend(SpotlightRequest {
            basis,
            now: now_duration,
            policy: &spotlight_policy_ref,
            participants: &participants,
            candidates: &candidates,
            activity: &activity_window,
            refusals: &refusal_memory,
            limits: SpotlightLimits {
                max_participants: 64,
                max_candidates: 64,
                max_recommendations: 1,
            },
        })
        .map_err(WorldExperienceError::Spotlight)?;

        let (recommended_seat, accepted_activity) = match spotlight_outcome.recommendations.first()
        {
            Some(rec) => (
                member_to_seat.get(&rec.member).cloned(),
                Some(rec.accepted_activity),
            ),
            None => (None, None),
        };
        let cooling_down: Vec<String> = spotlight_outcome
            .decisions
            .iter()
            .filter(|decision| decision.reason == SpotlightReason::CoolingDown)
            .filter_map(|decision| {
                hooks
                    .iter()
                    .find(|(_, opp_id, _)| *opp_id == decision.opportunity)
                    .map(|(seat, _, _)| seat.clone())
            })
            .collect();
        SpotlightCue {
            recommended_seat,
            accepted_activity,
            cooling_down,
        }
    } else {
        SpotlightCue {
            recommended_seat: None,
            accepted_activity: None,
            cooling_down: Vec::new(),
        }
    };

    // --- df-experience: 5) pacing::recommend ---
    let primary_prefs = seat_prefs(wx, &primary_seat);
    let pacing_cue = if toggles.macro_pacing {
        let pacing_policy = PacingPolicy {
            definition: pacing_policy_ref.clone(),
            rest_after: Duration::from_secs(PACING_REST_AFTER_SECS),
            lower_intensity_at: PACING_LOWER_INTENSITY_AT,
            lower_after_fatigue: PACING_LOWER_AFTER_FATIGUE,
        };
        let pacing_outcome = pacing::recommend(
            Some(&checkpoint),
            &pins,
            PacingRequest {
                expected_basis: basis,
                member: member_id(&primary_seat),
                expected_policy: &pacing_policy_ref,
                observed_logical_time: current_time,
                observed_presentation_ticks: wx.presentation_ticks,
                paused: false,
            },
            Some(&pacing_policy),
            Some(PacingPreferences {
                basis,
                member: member_id(&primary_seat),
                allow_suggestions: primary_prefs.allow_pacing,
                reduced_motion: primary_prefs.reduced_motion,
                quiet: primary_prefs.quiet,
            }),
            PacingLimits {
                maximum_checkpoint_bytes: MAX_OUTPUT_BYTES,
                maximum_activity_windows: 64,
                maximum_observed_facts: 64,
                maximum_fatigue_entries: 64,
            },
        )
        .map_err(WorldExperienceError::Pacing)?;

        match pacing_outcome {
            PacingOutcome::Recommendation(rec) => PacingCue {
                suggestion: match rec.suggestion {
                    PacingSuggestion::Continue => "continue".to_owned(),
                    PacingSuggestion::LowerIntensity => "lower_intensity".to_owned(),
                    PacingSuggestion::Rest => "rest".to_owned(),
                },
                quiet: rec.quiet,
                reduced_motion: rec.reduced_motion,
            },
            PacingOutcome::NoIntervention { reason, .. } => PacingCue {
                suggestion: match reason {
                    NoInterventionReason::Declined => "declined".to_owned(),
                    NoInterventionReason::NoActivity => "no_activity".to_owned(),
                    NoInterventionReason::Paused => "paused".to_owned(),
                    NoInterventionReason::Replay => "replay".to_owned(),
                },
                quiet: primary_prefs.quiet,
                reduced_motion: primary_prefs.reduced_motion,
            },
        }
    } else {
        PacingCue {
            suggestion: "disabled".to_owned(),
            quiet: primary_prefs.quiet,
            reduced_motion: primary_prefs.reduced_motion,
        }
    };

    Ok(WorldExperienceCue {
        logical_tick: target_tick,
        due_events,
        remaining_due_events,
        npc_movements,
        environmental_changes,
        pacing: pacing_cue,
        spotlight: spotlight_cue,
    })
}

/// Evaluates and commits one story-turn advance onto `story.world_experience`, applying all
/// staged due events, NPC schedule movements, and environmental deltas.
#[cfg(test)]
pub fn advance_world_experience(
    story: &mut Story,
    advance_ticks: u64,
) -> Result<WorldExperienceCue, WorldExperienceError> {
    advance_world_experience_with_toggles(
        story,
        advance_ticks,
        WorldExperienceToggles::live_runtime(),
    )
}

/// Evaluates and commits one story-turn advance honoring explicit runtime `toggles`.
/// When `toggles.ticks` is `false`, leaves `story.world_experience` untouched and returns a
/// zero-advance snapshot cue.
pub(crate) fn advance_world_experience_with_toggles(
    story: &mut Story,
    advance_ticks: u64,
    toggles: WorldExperienceToggles,
) -> Result<WorldExperienceCue, WorldExperienceError> {
    if !toggles.ticks {
        let cue = evaluate_world_experience_with_toggles(story, 0, toggles)?;
        df_observe::record_audit_line(
            "WORLD_EXPERIENCE",
            format!(
                "WORLD_EXPERIENCE tick_skipped reason=toggle_disabled tick={}",
                cue.logical_tick
            ),
        );
        return Ok(cue);
    }
    let cue = evaluate_world_experience_with_toggles(story, advance_ticks, toggles)?;
    let wx = &mut story.world_experience;
    wx.logical_ticks = cue.logical_tick;
    wx.revision_sequence = wx.revision_sequence.saturating_add(1).max(1);
    wx.presentation_ticks = wx.presentation_ticks.saturating_add(1);
    if advance_ticks > 0 {
        wx.fatigue_beats = wx.fatigue_beats.saturating_add(1);
    }
    for fired in &cue.due_events {
        if let Some(event) = wx.world_events.iter_mut().find(|ev| ev.id == fired.id) {
            event.fired = true;
        }
    }
    for movement in &cue.npc_movements {
        wx.npc_locations
            .insert(movement.npc_id.clone(), movement.to_place.clone());
    }
    for change in &cue.environmental_changes {
        wx.environments
            .insert(change.place.clone(), change.condition.clone());
        for delta in wx.pending_env_deltas.iter_mut() {
            if delta.place == change.place
                && delta.condition == change.condition
                && delta.due_tick <= cue.logical_tick
            {
                delta.applied = true;
            }
        }
    }
    df_observe::record_audit_line(
        "WORLD_EXPERIENCE",
        format!(
            "WORLD_EXPERIENCE tick_advanced tick={} advance_ticks={} due_events={} \
             npc_movements={} env_changes={} pacing={}",
            cue.logical_tick,
            advance_ticks,
            cue.due_events.len(),
            cue.npc_movements.len(),
            cue.environmental_changes.len(),
            cue.pacing.suggestion,
        ),
    );
    Ok(cue)
}

/// Evaluates the current `story` state without mutating it and returns the prompt-ready JSON cue
/// for Jev's story context.
pub(crate) fn prompt_cue_json(story: &Story) -> Value {
    match evaluate_world_experience(story, 0) {
        Ok(cue) => cue.to_prompt_json(),
        Err(_) => Value::Null,
    }
}

/// Evaluates the current `story` state honoring live `state.toggles()` and returns the
/// prompt-ready JSON cue for Jev's story context.
pub(crate) fn prompt_cue_json_for_state(state: &AppState, story: &Story) -> Value {
    let toggles = WorldExperienceToggles::from_state(state);
    match evaluate_world_experience_with_toggles(story, 0, toggles) {
        Ok(cue) => cue.to_prompt_json(),
        Err(_) => Value::Null,
    }
}
