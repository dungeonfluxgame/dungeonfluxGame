//! Living Atlas spatial/room-state updates, authoritative WorldClock advancement, CampaignSpine
//! updates, and Free Roam arc rollover (`ALPHA-062`, `ALPHA-063`, `ALPHA-156`).

use crate::narrative::clean_phrase;
use crate::narrative::story_spine::{
    MAXIMUM_TIME_ADVANCE_MINUTES, PacingAdvance, StorySpineState, apply_spine_turn_updates,
    bootstrap_campaign_spine, save_story_spine, set_world_clock_badge,
};
use crate::seat::adventure::AdventureMode;
use crate::state::AppState;
use crate::world::atlas::{
    CachedPlate, OccupantDelta, PartyStaging, RoomBlueprint, RoomState, RoomStateDelta,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio::sync::watch;

use super::DmLoopState;
use super::card_history::parse_admin_directive;
use super::facts::PartyHeroSnapshot;
use super::inventory_spells::expire_timed_spells_against_clock;
use super::scene_npcs::enforce_arrival_staging;
use super::schema::StorytellerTurn;
use super::v2_bridge::apply_spatial_update_resilient;

pub(super) struct AtlasTurnStep {
    pub(super) location_changed: bool,
    pub(super) edge_travel_minutes: u16,
    pub(super) active_place_id: String,
    pub(super) canonical_place_name: String,
    pub(super) cached_plate: Option<CachedPlate>,
    pub(super) room_blueprint: Option<RoomBlueprint>,
    pub(super) room_state: Option<RoomState>,
}

pub(super) struct SpineUpdateContext<'a> {
    pub(super) party: &'a [PartyHeroSnapshot],
    pub(super) action_text: &'a str,
    pub(super) active_place_id: &'a str,
    pub(super) location_changed: bool,
    pub(super) edge_travel_minutes: u16,
    pub(super) is_clarification: bool,
    pub(super) cached_plate: &'a mut Option<CachedPlate>,
}

pub(super) struct SpineTurnStep {
    pub(super) is_admin_override: bool,
    pub(super) period_changed: bool,
    pub(super) actual_delta_mins: u16,
    pub(super) updated_spine: StorySpineState,
}

/// Applies structured Living Atlas spatial updates, write-once room blueprint, and room state
/// deltas atomically (`ALPHA-062`, `ALPHA-063`, Living Atlas Phase 1B).
pub(super) fn apply_atlas_and_room_updates(
    app: &AppState,
    turn: &StorytellerTurn,
) -> AtlasTurnStep {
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
        cached_plate,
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

    AtlasTurnStep {
        location_changed,
        edge_travel_minutes,
        active_place_id,
        canonical_place_name,
        cached_plate,
        room_blueprint,
        room_state,
    }
}

/// Advances authoritative `WorldClock`, applies `CampaignSpineDelta` + Anti-Retcon Guard, advances
/// `PacingGuard`, atomically persists `<players_dir>/story-spine.json` (`ALPHA-156`), and spawns
/// Free Roam arc rollover bootstrap when an arc completes.
pub(super) fn apply_spine_and_clock_updates(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    turn: &StorytellerTurn,
    ctx: SpineUpdateContext<'_>,
) -> SpineTurnStep {
    let SpineUpdateContext {
        party,
        action_text,
        active_place_id,
        location_changed,
        edge_travel_minutes,
        is_clarification,
        cached_plate,
    } = ctx;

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
    let effective_minutes = if is_clarification {
        0
    } else {
        turn.time_advance_minutes
            .max(edge_travel_minutes)
            .min(MAXIMUM_TIME_ADVANCE_MINUTES)
    };
    let (
        period_changed,
        actual_delta_mins,
        updated_spine,
        spine_report,
        next_arc_rollover,
        admin_overdue_cues,
    ) = app.narrative().with_spine_mut(|spine| {
        let (period_changed, actual_delta) = if is_clarification {
            (false, 0)
        } else if let Some((h, m)) = admin_clock_target {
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
        let report = if is_clarification {
            Default::default()
        } else {
            turn.spine_delta
                .as_ref()
                .map(|delta| {
                    apply_spine_turn_updates(
                        spine,
                        delta,
                        state.turn_number,
                        active_place_id,
                        &state.current_location,
                        &hero_names_by_seat,
                    )
                })
                .unwrap_or_default()
        };
        if !is_clarification {
            spine.pacing.advance(PacingAdvance {
                current_turn: state.turn_number,
                location_changed,
                milestone_advanced: report.milestones_changed > 0,
                world_move_injected: report.world_move_injected,
                obstacle_key: turn.active_obstacle_key.as_deref(),
                rolled_check: turn.roll_request.is_some(),
            });
        }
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
        set_world_clock_badge(app, Some(&updated_spine.world_clock));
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
            .with_atlas_mut(|atlas| atlas.mark_plate_dirty(active_place_id));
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

    SpineTurnStep {
        is_admin_override,
        period_changed,
        actual_delta_mins,
        updated_spine,
    }
}
