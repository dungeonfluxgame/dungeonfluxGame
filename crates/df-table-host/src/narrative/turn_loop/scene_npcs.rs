//! Room NPC roster reconciliation, arrival staging, visual conditions, atlas sync, and
//! damaged-pose/portrait refreshes.

use crate::narrative::scene_plate::{PlateSlot, spawn_missing_npc_portraits};
use crate::speech::{Speech, VoiceAge, VoiceGender};
use crate::state::AppState;
use crate::world::atlas::{
    MAXIMUM_TRACKED_NPC_CONDITIONS, OccupantDelta, PartyStaging, RoomStateDelta,
};
use std::sync::Arc;

use super::DmLoopState;
use super::facts::PartyHeroSnapshot;
use super::schema::{
    ArrivalMode, DamageState, NpcSpeech, SceneNpc, StageLayer, TurnSceneNpc, VisualConditionTarget,
    VisualConditionUpdate,
};
use super::speech_timing::{
    MAXIMUM_TRACKED_HERO_CONDITIONS, register_npc_voice_alias, truncate_condition,
};

/// Maximum visible NPCs retained in room state for SAM3 identification (`ALPHA-057`).
const MAXIMUM_SCENE_NPCS: usize = 12;

/// Resolves an anchored SAM3 region label that should display `CueKind::Thinking` while the
/// Storyteller generates the turn's reply (`ALPHA-057`, `ALPHA-083`). Only returns a pre-turn
/// thinking target when the player explicitly targeted that character (`action_target`); never
/// speculatively pops a thinking bubble over `last_npc_speaker` during unrelated turns.
pub(in crate::narrative) fn resolve_thinking_region(
    plate_slot: &PlateSlot,
    action_target: Option<&str>,
    _last_npc_speaker: Option<&str>,
    _current_location: &str,
) -> Option<String> {
    if let Some(target) = action_target.map(str::trim).filter(|text| !text.is_empty())
        && let Some((label, _, _)) = plate_slot.find_speaker_region(target)
    {
        return Some(label);
    }
    None
}

/// Deterministically enforces the World Authority vs. Player Agency staging contract
/// (`ALPHA-062`, zero keyword matching):
/// - `ArrivalMode::Forced` preserves [`PartyStaging::ForcedEvent`] verbatim (so ambushes,
///   interceptions, and abductions/teleports stay 100% under Storyteller world authority).
/// - Moving into a place without `ArrivalMode::Forced` clamps staging to
///   [`PartyStaging::Threshold`] so heroes spawn at the opening rather than auto-seated.
/// - Staying in-room with `ArrivalMode::None` / `Voluntary` preserves the requested staging.
pub(in crate::narrative) fn enforce_arrival_staging(
    moved: bool,
    arrival_mode: ArrivalMode,
    requested: Option<PartyStaging>,
    entrance: &str,
) -> Option<PartyStaging> {
    let default_entrance = {
        let trimmed = entrance.trim();
        if trimmed.is_empty() {
            "the entrance".to_owned()
        } else {
            trimmed.to_owned()
        }
    };
    match arrival_mode {
        ArrivalMode::Forced => match requested {
            Some(staging @ PartyStaging::ForcedEvent { .. }) => Some(staging),
            _ => Some(PartyStaging::ForcedEvent {
                description: format!("Caught in a sudden involuntary event at {default_entrance}"),
            }),
        },
        ArrivalMode::Voluntary | ArrivalMode::None => {
            if moved {
                match requested {
                    Some(PartyStaging::Threshold { entrance: req }) if !req.trim().is_empty() => {
                        Some(PartyStaging::Threshold {
                            entrance: req.trim().to_owned(),
                        })
                    }
                    _ => Some(PartyStaging::Threshold {
                        entrance: default_entrance,
                    }),
                }
            } else {
                requested
            }
        }
    }
}

/// Returns `true` when an unrequested NPC speech arrived on a voluntary location transition whose
/// new room plate is about to render and whose speaker is not anchored on the current plate yet
/// (`ALPHA-055`, `ALPHA-062`). Always returns `false` when `arrival_mode == ArrivalMode::Forced`
/// so ambushes, door interceptions, and sudden twists speak immediately.
pub(in crate::narrative) fn should_defer_arrival_npc(
    location_changed: bool,
    arrival_mode: ArrivalMode,
    plate_will_render: bool,
    action_target: Option<&str>,
    npc_speech: Option<&NpcSpeech>,
    plate_slot: &PlateSlot,
) -> bool {
    if arrival_mode == ArrivalMode::Forced {
        return false;
    }
    if !location_changed || !plate_will_render {
        return false;
    }
    if action_target.is_some_and(|target| !target.trim().is_empty()) {
        return false;
    }
    let Some(npc) = npc_speech else {
        return false;
    };
    plate_slot.find_speaker_region(&npc.speaker).is_none()
}

fn significant_descriptor_tokens(text: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "the", "and", "for", "with", "from", "that", "this", "into", "onto", "over", "under",
        "beneath", "near", "beside", "behind", "inside", "outside", "wearing", "dressed",
    ];
    text.split(|ch: char| !ch.is_ascii_alphanumeric())
        .map(|part| part.to_ascii_lowercase())
        .filter(|tok| tok.len() >= 3 && !STOPWORDS.contains(&tok.as_str()))
        .collect()
}

/// Infers when a newly named NPC (e.g., `"Ned"` with look `"stocky young kitchen porter..."`)
/// is renaming an existing role/descriptor placeholder (`"Kitchen Porter"`, `"Woman in Russet
/// Apron"`) in the current scene even if the model omitted `replaces_name` (`V-UI02`).
fn infer_placeholder_rename_target(
    existing_npcs: &[SceneNpc],
    incoming: &TurnSceneNpc,
) -> Option<String> {
    let incoming_name = incoming.name.trim();
    if incoming_name.is_empty() {
        return None;
    }
    let incoming_slug = Speech::npc_voice_slug(incoming_name);
    if existing_npcs.iter().any(|existing| {
        existing.name.eq_ignore_ascii_case(incoming_name)
            || incoming_slug.as_deref().is_some_and(|slug| {
                Speech::npc_voice_slug(&existing.name)
                    .as_deref()
                    .is_some_and(|existing_slug| existing_slug.eq_ignore_ascii_case(slug))
            })
    }) {
        return None;
    }
    let incoming_look_tokens = significant_descriptor_tokens(&incoming.look);
    if incoming_look_tokens.is_empty() {
        return None;
    }
    let incoming_name_tokens = significant_descriptor_tokens(incoming_name);
    let mut matched: Option<&SceneNpc> = None;
    for existing in existing_npcs {
        let gender_ok = existing.voice_gender == incoming.voice_gender
            || existing.voice_gender == VoiceGender::Neutral
            || incoming.voice_gender == VoiceGender::Neutral;
        if !gender_ok || existing.voice_age != incoming.voice_age {
            continue;
        }
        let existing_name_tokens = significant_descriptor_tokens(&existing.name);
        if existing_name_tokens.is_empty() {
            continue;
        }
        let all_placeholder_tokens_in_look = existing_name_tokens
            .iter()
            .all(|tok| incoming_look_tokens.iter().any(|lt| lt == tok));
        if !all_placeholder_tokens_in_look {
            continue;
        }
        let existing_look_tokens = significant_descriptor_tokens(&existing.look);
        let reverse_match = !incoming_name_tokens.is_empty()
            && incoming_name_tokens
                .iter()
                .all(|tok| existing_look_tokens.iter().any(|lt| lt == tok));
        if reverse_match {
            continue;
        }
        if matched.is_some() {
            return None;
        }
        matched = Some(existing);
    }
    matched.map(|npc| npc.name.clone())
}

/// Reconciles placeholder NPC renames (`replaces_name` or inferred role/descriptor match) across
/// `state.scene_npcs`, `state.npc_voice_aliases`, `state.npc_visual_conditions`,
/// `state.last_npc_speaker`, `WorldAtlas`, and `plate_slot` SAM3/portrait aliases (`ALPHA-144`,
/// `ALPHA-145`, `V-UI02`). Returns `(old_name, new_name)` pairs that were reconciled.
pub(in crate::narrative) fn reconcile_npc_renames(
    app: &AppState,
    state: &mut DmLoopState,
    plate_slot: &PlateSlot,
    reported: &[TurnSceneNpc],
) -> Vec<(String, String)> {
    let mut reconciled = Vec::new();
    for incoming in reported {
        let new_name = incoming.name.trim();
        if new_name.is_empty() {
            continue;
        }
        let explicit_old = incoming
            .replaces_name
            .as_deref()
            .map(str::trim)
            .filter(|old| !old.is_empty())
            .map(str::to_owned);
        let Some(old_name) =
            explicit_old.or_else(|| infer_placeholder_rename_target(&state.scene_npcs, incoming))
        else {
            continue;
        };
        if old_name.eq_ignore_ascii_case(new_name) {
            continue;
        }
        let old_slug = Speech::npc_voice_slug(&old_name);
        let new_slug = Speech::npc_voice_slug(new_name);
        let look_override = (!incoming.look.is_empty()).then_some(incoming.look.as_str());

        let _ = app
            .narrative()
            .with_atlas_mut(|atlas| atlas.rename_npc(&old_name, new_name, look_override));
        plate_slot.register_speaker_alias(&old_name, new_name);
        plate_slot.migrate_npc_portrait_claim(&old_name, new_name);
        register_npc_voice_alias(&mut state.npc_voice_aliases, &old_name, new_name);

        if let (Some(old_s), Some(new_s)) = (old_slug.as_deref(), new_slug.as_deref())
            && old_s != new_s
            && let Some(cond) = state.npc_visual_conditions.remove(old_s)
        {
            state
                .npc_visual_conditions
                .entry(new_s.to_owned())
                .or_insert(cond);
        }

        if state.last_npc_speaker.as_deref().is_some_and(|last| {
            last.eq_ignore_ascii_case(&old_name)
                || old_slug.as_deref().is_some_and(|slug| {
                    Speech::npc_voice_slug(last)
                        .as_deref()
                        .is_some_and(|last_slug| last_slug.eq_ignore_ascii_case(slug))
                })
        }) {
            state.last_npc_speaker = Some(new_name.to_owned());
        }

        remove_scene_npc(&mut state.scene_npcs, &old_name);
        upsert_scene_npc(&mut state.scene_npcs, &incoming.as_scene_npc());

        app.record_line_and_echo(format!(
            "NARRATIVE npc_renamed from={old_name:?} to={new_name:?}"
        ));
        reconciled.push((old_name, new_name.to_owned()));
    }
    reconciled
}

/// Applies closed-schema persistent physical wear/condition updates for heroes and NPCs
/// (`ALPHA-141`). Setting `condition: None` clears the tracked wear when they wash or change.
pub(in crate::narrative) fn apply_visual_condition_updates(
    app: &AppState,
    state: &mut DmLoopState,
    party: &[PartyHeroSnapshot],
    updates: &[VisualConditionUpdate],
    reported_npcs: &[TurnSceneNpc],
) {
    for npc in reported_npcs {
        if let Some(cond) = npc
            .visual_condition
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            set_npc_condition_in_state_and_atlas(app, state, &npc.name, Some(cond));
        }
    }
    for update in updates {
        let condition = update
            .condition
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        match update.target_type {
            VisualConditionTarget::Hero => {
                let seat = update
                    .seat
                    .filter(|s| party.iter().any(|hero| hero.seat == *s))
                    .or_else(|| {
                        let target = update.name.trim();
                        (!target.is_empty()).then(|| {
                            party
                                .iter()
                                .find(|hero| hero.name.eq_ignore_ascii_case(target))
                                .map(|hero| hero.seat)
                        })?
                    });
                let Some(seat_id) = seat else {
                    continue;
                };
                match condition {
                    Some(text) => {
                        state
                            .hero_visual_conditions
                            .insert(seat_id, truncate_condition(text));
                        while state.hero_visual_conditions.len() > MAXIMUM_TRACKED_HERO_CONDITIONS {
                            let Some(evict) = state
                                .hero_visual_conditions
                                .keys()
                                .find(|key| **key != seat_id)
                                .copied()
                            else {
                                break;
                            };
                            state.hero_visual_conditions.remove(&evict);
                        }
                    }
                    None => {
                        state.hero_visual_conditions.remove(&seat_id);
                    }
                }
            }
            VisualConditionTarget::Npc => {
                if !update.name.trim().is_empty() {
                    set_npc_condition_in_state_and_atlas(app, state, &update.name, condition);
                }
            }
        }
    }
}

fn set_npc_condition_in_state_and_atlas(
    app: &AppState,
    state: &mut DmLoopState,
    npc_name: &str,
    condition: Option<&str>,
) {
    let Some(slug) = Speech::npc_voice_slug(npc_name) else {
        return;
    };
    let clean = condition.map(str::trim).filter(|text| !text.is_empty());
    match clean {
        Some(text) => {
            let truncated = truncate_condition(text);
            state
                .npc_visual_conditions
                .insert(slug.clone(), truncated.clone());
            while state.npc_visual_conditions.len() > MAXIMUM_TRACKED_NPC_CONDITIONS {
                let Some(evict) = state
                    .npc_visual_conditions
                    .keys()
                    .find(|key| key.as_str() != slug.as_str())
                    .cloned()
                else {
                    break;
                };
                state.npc_visual_conditions.remove(&evict);
            }
            let _ = app
                .narrative()
                .with_atlas_mut(|atlas| atlas.set_npc_visual_condition(npc_name, Some(&truncated)));
        }
        None => {
            state.npc_visual_conditions.remove(&slug);
            let _ = app
                .narrative()
                .with_atlas_mut(|atlas| atlas.set_npc_visual_condition(npc_name, None));
        }
    }
}

pub(super) fn remove_scene_npc(scene_npcs: &mut Vec<SceneNpc>, name: &str) {
    let target = name.trim();
    if target.is_empty() {
        return;
    }
    let target_slug = Speech::npc_voice_slug(target);
    scene_npcs.retain(|existing| {
        !existing.name.eq_ignore_ascii_case(target)
            && !target_slug.as_deref().is_some_and(|slug| {
                Speech::npc_voice_slug(&existing.name)
                    .as_deref()
                    .is_some_and(|existing_slug| existing_slug.eq_ignore_ascii_case(slug))
            })
    });
}

/// Updates `state.scene_npcs` and `state.last_npc_speaker` from the Storyteller's turn report.
/// Clears prior-room NPCs when `location_changed` is true, replaces with canonical room occupants
/// when `authoritative_room_sync` is true (preventing stale placeholder duplicates; `ALPHA-144`),
/// and otherwise prunes `removed_names` and merges by normalized id/name.
fn update_scene_npcs(
    state: &mut DmLoopState,
    location_changed: bool,
    authoritative_room_sync: bool,
    reported: &[SceneNpc],
    removed_names: &[&str],
    spoken: Option<&NpcSpeech>,
) {
    // V88: Capture any prior metadata (`look`, `voice_age`, `damage_state`) for an NPC who spoke
    // during a travel turn (e.g., walking alongside the party) before `location_changed` resets
    // `state.scene_npcs`, so upserting them back into the arrival scene preserves their portrait
    // and voice profile.
    let prior_spoken = spoken
        .and_then(|npc| {
            let spoken_slug = Speech::npc_voice_slug(&npc.speaker);
            state.scene_npcs.iter().find(|existing| {
                existing.name.eq_ignore_ascii_case(&npc.speaker)
                    || spoken_slug.as_deref().is_some_and(|slug| {
                        Speech::npc_voice_slug(&existing.name)
                            .as_deref()
                            .is_some_and(|existing_slug| existing_slug.eq_ignore_ascii_case(slug))
                    })
            })
        })
        .cloned();

    if location_changed || authoritative_room_sync {
        state.scene_npcs = reported.iter().take(MAXIMUM_SCENE_NPCS).cloned().collect();
        for removed in removed_names {
            remove_scene_npc(&mut state.scene_npcs, removed);
        }
        if location_changed {
            state.last_npc_speaker = None;
        }
    } else {
        for removed in removed_names {
            remove_scene_npc(&mut state.scene_npcs, removed);
        }
        for npc in reported {
            upsert_scene_npc(&mut state.scene_npcs, npc);
        }
    }
    if let Some(npc) = spoken {
        let spoken_is_removed = removed_names.iter().any(|removed| {
            let target = removed.trim();
            if target.is_empty() {
                return false;
            }
            let target_slug = Speech::npc_voice_slug(target);
            npc.speaker.eq_ignore_ascii_case(target)
                || target_slug.as_deref().is_some_and(|slug| {
                    Speech::npc_voice_slug(&npc.speaker)
                        .as_deref()
                        .is_some_and(|speaker_slug| speaker_slug.eq_ignore_ascii_case(slug))
                })
        });
        if !spoken_is_removed {
            state.last_npc_speaker = Some(npc.speaker.clone());
            let spoken_entry = if let Some(prior) = prior_spoken {
                SceneNpc {
                    name: npc.speaker.clone(),
                    look: prior.look,
                    voice_gender: npc.voice_gender,
                    voice_age: if npc.voice_age != VoiceAge::Adult {
                        npc.voice_age
                    } else {
                        prior.voice_age
                    },
                    stage_layer: StageLayer::Foreground,
                    damage_state: prior.damage_state,
                }
            } else {
                SceneNpc {
                    name: npc.speaker.clone(),
                    look: String::new(),
                    voice_gender: npc.voice_gender,
                    voice_age: npc.voice_age,
                    stage_layer: StageLayer::Foreground,
                    damage_state: DamageState::None,
                }
            };
            upsert_scene_npc(&mut state.scene_npcs, &spoken_entry);
        }
    }
}

/// Synchronizes `state.scene_npcs` additions and `removed_names` departures back into the Living
/// Atlas `room_state.occupants` and `v2.memory` on the same turn so Talk's `To:` recipient list
/// (`live_scene_people`) never omits a newly building NPC (`V72`) or retains a departed NPC
/// (`V-ART03`).
fn sync_scene_npcs_to_atlas(
    app: &Arc<AppState>,
    active_place_id: &str,
    scene_npcs: &[SceneNpc],
    removed_names: &[&str],
) {
    let place_id = active_place_id.trim();
    if place_id.is_empty() {
        return;
    }
    let _ = app.narrative().with_atlas_mut(|atlas| {
        let Some(node) = atlas.node(place_id) else {
            return;
        };
        let default_zone_id = node
            .room_blueprint
            .as_ref()
            .and_then(|bp| bp.zones.first())
            .map(|zone| zone.id.clone())
            .unwrap_or_else(|| "main".to_owned());
        let existing_occupants: Vec<String> = node
            .room_state
            .as_ref()
            .map(|rs| rs.occupants.iter().map(|occ| occ.name.clone()).collect())
            .unwrap_or_default();

        let mut occupant_updates: Vec<OccupantDelta> = Vec::new();
        for removed in removed_names {
            let trimmed = removed.trim();
            if trimmed.is_empty() {
                continue;
            }
            let removed_slug = Speech::npc_voice_slug(trimmed);
            for occ_name in &existing_occupants {
                let matches = occ_name.eq_ignore_ascii_case(trimmed)
                    || removed_slug.as_deref().is_some_and(|slug| {
                        Speech::npc_voice_slug(occ_name)
                            .as_deref()
                            .is_some_and(|occ_slug| occ_slug.eq_ignore_ascii_case(slug))
                    });
                if matches {
                    occupant_updates.push(OccupantDelta::Remove {
                        name: occ_name.clone(),
                    });
                }
            }
        }
        for npc in scene_npcs {
            let npc_name = npc.name.trim();
            if npc_name.is_empty() {
                continue;
            }
            let npc_slug = Speech::npc_voice_slug(npc_name);
            let already_present = existing_occupants.iter().any(|occ_name| {
                occ_name.eq_ignore_ascii_case(npc_name)
                    || npc_slug.as_deref().is_some_and(|slug| {
                        Speech::npc_voice_slug(occ_name)
                            .as_deref()
                            .is_some_and(|occ_slug| occ_slug.eq_ignore_ascii_case(slug))
                    })
            });
            if !already_present {
                occupant_updates.push(OccupantDelta::Upsert {
                    name: npc_name.to_owned(),
                    look: npc.look.clone(),
                    voice_gender: Some(npc.voice_gender.key().to_owned()),
                    voice_age: Some(npc.voice_age.key().to_owned()),
                    zone_id: default_zone_id.clone(),
                    activity: String::new(),
                });
            }
        }
        if !occupant_updates.is_empty() {
            let _ = atlas.apply_room_state_delta(
                place_id,
                &RoomStateDelta {
                    occupant_updates,
                    ..RoomStateDelta::default()
                },
            );
        }
    });
    if !scene_npcs.is_empty() {
        app.narrative().with_v2_mut(app, |v2| {
            for npc in scene_npcs {
                let _ = crate::narrative::engine_v2::ensure_npc_entity_from_scene(
                    &mut v2.memory,
                    &npc.name,
                    &npc.look,
                    Some(place_id),
                    Some(npc.voice_gender.key()),
                    Some(npc.voice_age.key()),
                );
            }
        });
    }
}

pub(super) fn upsert_scene_npc(scene_npcs: &mut Vec<SceneNpc>, incoming: &SceneNpc) {
    let incoming_slug = Speech::npc_voice_slug(&incoming.name);
    if let Some(existing) = scene_npcs.iter_mut().find(|existing| {
        existing.name.eq_ignore_ascii_case(&incoming.name)
            || incoming_slug.as_deref().is_some_and(|slug| {
                Speech::npc_voice_slug(&existing.name)
                    .as_deref()
                    .is_some_and(|existing_slug| existing_slug.eq_ignore_ascii_case(slug))
            })
    }) {
        if !incoming.look.is_empty() {
            existing.look = incoming.look.clone();
            existing.stage_layer = incoming.stage_layer;
            existing.damage_state = incoming.damage_state;
        } else if incoming.damage_state != DamageState::None {
            existing.damage_state = incoming.damage_state;
        }
        existing.voice_gender = incoming.voice_gender;
        if incoming.voice_age != VoiceAge::Adult || !incoming.look.is_empty() {
            existing.voice_age = incoming.voice_age;
        }
        return;
    }
    if scene_npcs.len() < MAXIMUM_SCENE_NPCS {
        scene_npcs.push(incoming.clone());
    }
}

async fn trigger_damaged_npc_poses(app: &Arc<AppState>, scene_npcs: &[SceneNpc]) {
    for npc in scene_npcs {
        if npc.damage_state != DamageState::None {
            let actor_key = crate::narrative::storybook_stage::npc_actor_key(&npc.name);
            let _ = crate::creation::expressions::ensure_actor_damage_pose(
                app,
                actor_key,
                npc.name.clone(),
                npc.look.clone(),
                npc.damage_state.as_str(),
            )
            .await;
        }
    }
}

pub(super) fn resolved_npc_voice_age(npc: &NpcSpeech, scene_npcs: &[SceneNpc]) -> VoiceAge {
    if npc.voice_age != VoiceAge::Adult {
        return npc.voice_age;
    }
    let slug = Speech::npc_voice_slug(&npc.speaker);
    scene_npcs
        .iter()
        .find(|entry| {
            entry.name.eq_ignore_ascii_case(&npc.speaker)
                || slug.as_deref().is_some_and(|target| {
                    Speech::npc_voice_slug(&entry.name)
                        .as_deref()
                        .is_some_and(|entry_slug| entry_slug.eq_ignore_ascii_case(target))
                })
        })
        .map_or(npc.voice_age, |entry| entry.voice_age)
}
/// Canonical Pass-1 / post-roll NPC roster sync: updates `state.scene_npcs`, syncs occupants to
/// the spatial atlas, triggers damaged NPC poses, and kicks off missing portrait generation.
#[allow(
    clippy::too_many_arguments,
    reason = "shared NPC roster synchronization boundary for Pass-1 and post-roll turns"
)]
pub(super) async fn sync_and_refresh_scene_npcs(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    plate_slot: &Arc<PlateSlot>,
    place_id: &str,
    location_changed: bool,
    authoritative_room_sync: bool,
    incoming_npcs: &[SceneNpc],
    removed_names: &[&str],
    speaking_npc: Option<&NpcSpeech>,
) {
    update_scene_npcs(
        state,
        location_changed,
        authoritative_room_sync,
        incoming_npcs,
        removed_names,
        speaking_npc,
    );
    sync_scene_npcs_to_atlas(app, place_id, &state.scene_npcs, removed_names);
    trigger_damaged_npc_poses(app, &state.scene_npcs).await;
    let _ = spawn_missing_npc_portraits(Arc::clone(app), Arc::clone(plate_slot), &state.scene_npcs);
}
