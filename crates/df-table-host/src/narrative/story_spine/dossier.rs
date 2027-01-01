//! Living town dossier LLM generation (`generate_location_town_dossier`) merging sub-locations
//! and temporal cast schedules into the live [`super::StorySpineState`].

use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use df_ai::text::{TextPurpose, TextRequest};

use crate::state::AppState;
use crate::text::TextRuntime;

use super::badges::set_world_updating_badge;
use super::bootstrap::{
    BootstrapCastScheduleDraft, BootstrapLocationPlanDraft, sanitize_cast_schedule,
    sanitize_location_plans, storyteller_route,
};
use super::clock::WorldTimestamp;
use super::persistence::save_story_spine;
use super::schedule::{CastScheduleEntry, CastScheduleRole, MAXIMUM_CAST_SCHEDULE_ENTRIES};
use super::schemas::location_town_dossier_schema;
use super::{NEXT_SPINE_OPERATION, SPINE_SCOPE};

const TOWN_DOSSIER_OUTPUT_NAME: &str = "location_town_dossier";

static TOWN_DOSSIER_INSTRUCTION: LazyLock<String> = LazyLock::new(|| {
    concat!(
        "You are the DungeonFlux World & Town Simulation Director. ",
        "Given the current town/settlement, world atlas, campaign spine, and current world clock, ",
        "generate a rich, living town dossier for the Storyteller (DM-only): ",
        "1) Up to 8 connected key sub-locations in location_plans (with location_id, name, ",
        "a terse photorealistic architectural/material style_anchor describing real stone, timber, ",
        "metal, and practical light rather than painterly art terms, lighting_mode, ",
        "adjacent_locations, and 2-3 camera povs). ",
        "2) Up to 16 temporal NPC schedule entries in cast_schedule covering every notable NPC in ",
        "the town (including established NPCs plus grounded locals): actor_id, display_name, ",
        "location_id, preferred_pov, concrete from and until world timestamps (showing exactly ",
        "when they arrive and how long they stay — e.g. 60 to 240 minutes), activity (what they ",
        "are visibly doing right now at that location), departure_condition, next_location_id ",
        "(where they move when their window ends), role, and a concise visual_brief. ",
        "Give NPCs overlapping and staggered schedules so the town feels alive and player timing ",
        "naturally creates plot intersections, eavesdropping opportunities, and encounters. ",
        "Never contradict established NPCs or locations. Never use WotC Product Identity. ",
        "Return strictly valid JSON matching the schema."
    )
    .to_owned()
});

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TownDossierAnswer {
    #[serde(default)]
    location_plans: Vec<BootstrapLocationPlanDraft>,
    #[serde(default)]
    cast_schedule: Vec<BootstrapCastScheduleDraft>,
}

fn parse_town_dossier(value: &Value) -> Result<TownDossierAnswer, String> {
    serde_json::from_value::<TownDossierAnswer>(value.clone())
        .map_err(|error| format!("town dossier JSON parse failed: {error}"))
}

/// Generates (or refreshes) the living town dossier — sub-locations, NPC locations, activities,
/// and exact temporal dwell windows (`from`..`until` + `next_location_id`) — for `place_name`,
/// merges it into the live [`super::StorySpineState`], and persists `story-spine.json`.
pub(crate) async fn generate_location_town_dossier(
    app: &Arc<AppState>,
    place_id: &str,
    place_name: &str,
) -> Result<Value, String> {
    let text = app.text().ok_or_else(|| "text_unavailable".to_owned())?;
    let route = storyteller_route(&text).map_err(|_| "text_unavailable".to_owned())?;
    let spine_snapshot = app.narrative().spine_snapshot();
    let atlas_context = app
        .narrative()
        .atlas_snapshot()
        .map(|atlas| atlas.render_storyteller_context())
        .unwrap_or_default();
    let mut existing_npcs: Vec<Value> = spine_snapshot
        .characters
        .npcs
        .iter()
        .map(|npc| {
            json!({
                "slug": npc.slug,
                "name": npc.name,
                "role": npc.role,
                "last_seen_place": npc.last_seen_place_name,
                "attitude": npc.attitude_toward_party.key(),
                "key_fact": npc.key_fact,
            })
        })
        .collect();
    // Include currently staged on-stage NPCs (`sb_npc-*`) so the town dossier never contradicts
    // or duplicates the live cast already standing in `place_name` (R5 P1-3).
    let live_stage_npcs: Vec<(String, String)> = app
        .canvas()
        .elements()
        .filter(|el| el.id.as_str().starts_with("sb_npc-"))
        .map(|el| {
            let actor_id = el
                .id
                .as_str()
                .trim_start_matches("sb_npc-")
                .replace('-', "_");
            let display = el
                .fields
                .iter()
                .find(|(k, _)| k.as_str() == "name" || k.as_str() == "label")
                .and_then(|(_, v)| match v {
                    df_table::element::FieldValue::Text(t) if !t.trim().is_empty() => {
                        Some(t.trim().to_owned())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| actor_id.replace('_', " "));
            (actor_id, display)
        })
        .collect();
    for (actor_id, display) in &live_stage_npcs {
        if !existing_npcs.iter().any(|n| {
            n.get("name")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case(display))
        }) {
            existing_npcs.push(json!({
                "slug": actor_id,
                "name": display,
                "role": "present_on_stage",
                "last_seen_place": place_name,
                "attitude": "neutral",
                "key_fact": format!("Currently on stage at {place_name}; MUST be included as present_now."),
            }));
        }
    }
    let facts = json!({
        "target_place_id": place_id,
        "target_place_name": place_name,
        "world_time": spine_snapshot.world_clock.to_public_json(),
        "campaign_title": spine_snapshot.spine.campaign_title,
        "premise": spine_snapshot.spine.premise,
        "central_mystery": spine_snapshot.spine.central_mystery,
        "existing_npcs": existing_npcs,
        "world_atlas": atlas_context,
    });
    let ordinal = NEXT_SPINE_OPERATION.fetch_add(1, Ordering::Relaxed);
    let key = TextRuntime::key(SPINE_SCOPE, &format!("town_dossier:{ordinal}"))
        .ok_or_else(|| "invalid_key".to_owned())?;
    app.record_line_and_echo(format!(
        "NARRATIVE town_dossier_started place={place_id:?} name={place_name:?} model={}",
        route.profile().as_str()
    ));
    set_world_updating_badge(app, true, Some(place_name));
    let request = TextRequest {
        purpose: TextPurpose::Storyteller,
        profile: route.profile().clone(),
        instructions: TOWN_DOSSIER_INSTRUCTION.clone(),
        facts,
        output_name: TOWN_DOSSIER_OUTPUT_NAME.to_owned(),
        output_schema: location_town_dossier_schema(),
        deadline: Duration::from_secs(180),
        images: Vec::new(),
    };
    let ask_result = route.ask(&key, &request, parse_town_dossier).await;
    set_world_updating_badge(app, false, None);
    let answer = ask_result
        .map_err(|error| format!("town dossier ask failed: {error:?}"))?
        .value;
    let locations = sanitize_location_plans(answer.location_plans);
    let schedule = sanitize_cast_schedule(answer.cast_schedule);
    let merged = app.narrative().with_spine_mut(|current| {
        let _ = current.merge_town_dossier(locations, schedule);
        let now = current.world_clock.timestamp();
        let until_ts = WorldTimestamp {
            day: now.day,
            hour: (now.hour.saturating_add(3)).min(23),
            minute: now.minute,
        };
        for (actor_id, display_name) in &live_stage_npcs {
            let already_here = current.cast_schedule.iter().any(|entry| {
                (entry.actor_id.eq_ignore_ascii_case(actor_id)
                    || entry.display_name.eq_ignore_ascii_case(display_name))
                    && entry.is_active_at(now)
            });
            if !already_here && current.cast_schedule.len() < MAXIMUM_CAST_SCHEDULE_ENTRIES {
                current.cast_schedule.push(CastScheduleEntry {
                    actor_id: actor_id.clone(),
                    display_name: display_name.clone(),
                    location_id: place_id.to_owned(),
                    preferred_pov: None,
                    from: Some(now),
                    until: Some(until_ts),
                    activity: Some(format!("Present at {place_name}")),
                    departure_condition: None,
                    next_location_id: None,
                    role: CastScheduleRole::Neutral,
                    visual_brief: String::new(),
                });
            }
        }
        current.clone()
    });
    save_story_spine(app, &merged);
    app.record_line_and_echo(format!(
        "NARRATIVE town_dossier_ready place={place_id:?} locations={} schedule={}",
        merged.location_plans.len(),
        merged.cast_schedule.len()
    ));
    Ok(merged.build_town_roster_dm_only_json())
}
