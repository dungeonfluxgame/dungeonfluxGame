//! `WorldAtlas` synchronization: forged-world atlas construction, NPC schedule roster moves,
//! room feature/hook updates, and tactical battle aftermath writeback.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use df_knowledge::memory::{
    EntityCard, EntityId, EntityKind, EntityStatus, FactDelta, FactId, FactKind, FactVisibility,
    InMemoryFactGraph, NewFact, normalize_entity_id,
};
use df_narrative::engine::NpcScheduleMove;

use super::forge::ForgedWorldOutput;
use super::state::{NarrativeV2Error, NarrativeV2State};
use crate::narrative::sanitize_atlas_id;
use crate::narrative::story_spine::{non_empty_or, trimmed_non_empty};
use crate::world::atlas::{
    AtlasNpc, DiscoveryState, EdgeKind, EdgeState, RoomStateDelta, SeedLink, SeedPlace, WorldAtlas,
};

/// Generates a deduplicated `WorldAtlas` place id from `raw_id`, appending `_{index + 1}` on collision.
pub(super) fn dedup_atlas_id(
    raw_id: &str,
    index: usize,
    fallback_prefix: &str,
    used: &[String],
) -> String {
    let fallback_id = format!("{fallback_prefix}_{}", index + 1);
    let base_id = sanitize_atlas_id(raw_id, &fallback_id);
    if used.contains(&base_id) {
        format!("{}_{}", &base_id[..base_id.len().min(54)], index + 1)
    } else {
        base_id
    }
}

/// Appends a discovered `feature` to `place_id`'s room blueprint, falling back to a case-insensitive
/// deduplicated `open_hooks` entry when the room has no blueprint yet.
pub(super) fn append_room_feature_or_hook(atlas: &mut WorldAtlas, place_id: &str, feature: String) {
    if !atlas.append_room_feature(place_id, feature.clone())
        && let Some(region) = atlas.active_region_mut()
        && let Some(node) = region.nodes.get_mut(place_id)
        && !node
            .open_hooks
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&feature))
    {
        node.open_hooks.push(feature);
    }
}

/// Appends an [`AtlasNpc`] built from `card` into `npcs` if no matching name is already present.
fn insert_atlas_npc_if_absent(npcs: &mut Vec<AtlasNpc>, card: &EntityCard) {
    if npcs
        .iter()
        .any(|existing| existing.name.eq_ignore_ascii_case(&card.display_name))
    {
        return;
    }
    npcs.push(AtlasNpc {
        name: card.display_name.clone(),
        look: card.look.clone().unwrap_or_default(),
        voice_gender: card.voice.as_ref().and_then(|v| v.voice_gender.clone()),
        voice_age: card.voice.as_ref().and_then(|v| v.voice_age.clone()),
        portrait_media: None,
        visual_condition: card.visual_condition.clone(),
    });
}

/// Builds a rich [`WorldAtlas`] directly from a validated [`ForgedWorldOutput`], preserving
/// `RegionAtlas.look`, varied `PlaceKind`/`PlaceScale`, real `travel_minutes`, place hooks, and
/// placing each NPC in their true `location_id`.
#[must_use]
pub fn build_atlas_from_forged_world(forged: &ForgedWorldOutput) -> WorldAtlas {
    if forged.places.is_empty() {
        return WorldAtlas::seed_free_roam();
    }

    let region_title = non_empty_or(&forged.blueprint.charter.region_name, "Forged Frontier");
    let region_id = sanitize_atlas_id(
        if forged.region_id.trim().is_empty() {
            &region_title
        } else {
            &forged.region_id
        },
        "forged_region",
    );

    let mut id_map: BTreeMap<String, String> = BTreeMap::new();
    let mut normalized_ids: Vec<String> = Vec::with_capacity(forged.places.len());
    for (idx, place) in forged.places.iter().enumerate() {
        let canonical = dedup_atlas_id(&place.id, idx, "place", &normalized_ids);
        id_map.insert(normalize_entity_id(&place.id), canonical.clone());
        normalized_ids.push(canonical);
    }

    let resolve_place =
        |raw: &str| -> Option<String> { id_map.get(&normalize_entity_id(raw)).cloned() };

    let mut seed_places = Vec::with_capacity(forged.places.len());
    for (idx, place) in forged.places.iter().enumerate() {
        let pid = normalized_ids[idx].clone();
        let mut links = Vec::new();
        for exit in &place.exits {
            if let Some(target_id) = resolve_place(&exit.to)
                && target_id != pid
            {
                let (state, lock_reason) = match trimmed_non_empty(exit.lock_reason.as_deref()) {
                    Some(reason) => (EdgeState::Locked, Some(reason.to_owned())),
                    None => (EdgeState::Open, None),
                };
                links.push(SeedLink {
                    to: target_id,
                    label: non_empty_or(&exit.label, "Path onward"),
                    kind: exit.kind,
                    compass: exit.compass,
                    bidirectional: exit.bidirectional,
                    state,
                    lock_reason,
                    travel_minutes: exit.travel_minutes.max(1),
                });
            }
        }
        if links.is_empty() && idx + 1 < normalized_ids.len() {
            links.push(SeedLink {
                to: normalized_ids[idx + 1].clone(),
                label: format!("Route to {}", forged.places[idx + 1].name),
                kind: EdgeKind::Road,
                compass: None,
                bidirectional: true,
                state: EdgeState::Open,
                lock_reason: None,
                travel_minutes: 15,
            });
        }
        seed_places.push(SeedPlace {
            id: pid,
            name: non_empty_or(&place.name, &format!("Site {}", idx + 1)),
            kind: place.kind,
            scale: place.scale,
            summary: place.summary.trim().to_owned(),
            parent_id: None,
            visibility: Some(if idx == 0 {
                DiscoveryState::Visited
            } else {
                DiscoveryState::Seen
            }),
            links,
            battle_level: place.battle_level.clone(),
        });
    }

    let starting_id =
        resolve_place(&forged.opening_place_id).unwrap_or_else(|| normalized_ids[0].clone());
    let starting_name = seed_places
        .iter()
        .find(|p| p.id == starting_id)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| region_title.clone());

    let mut atlas = WorldAtlas::seed_from_named_places(
        region_id,
        region_title,
        starting_id,
        starting_name,
        &seed_places,
    )
    .unwrap_or_else(|_| WorldAtlas::seed_free_roam());

    if let Some(region) = atlas.active_region_mut() {
        let look = if !forged.region_look.trim().is_empty() {
            forged.region_look.trim().to_owned()
        } else {
            forged.blueprint.charter.unmistakable_wonder.clone()
        };
        region.look = look;

        for (idx, place) in forged.places.iter().enumerate() {
            let pid = &normalized_ids[idx];
            if let Some(node) = region.nodes.get_mut(pid) {
                node.open_hooks = place
                    .hooks
                    .iter()
                    .map(|h| h.trim().to_owned())
                    .filter(|h| !h.is_empty())
                    .collect();
            }
        }

        for card in &forged.blueprint.cast {
            if card.kind != EntityKind::Npc {
                continue;
            }
            let target_pid = card
                .location_id
                .as_deref()
                .and_then(&resolve_place)
                .unwrap_or_else(|| normalized_ids[0].clone());
            if let Some(node) = region.nodes.get_mut(&target_pid) {
                insert_atlas_npc_if_absent(&mut node.npcs, card);
            }
        }
    }

    atlas
}

/// Synchronizes off-screen NPC schedule moves from
/// [`df_narrative::engine::StoryRuntimeState::tick_world_time`] into [`WorldAtlas`] node occupant
/// rosters.
pub fn sync_schedule_moves_to_atlas(
    atlas: &mut WorldAtlas,
    graph: &InMemoryFactGraph,
    moves: &[NpcScheduleMove],
) {
    let Some(region) = atlas.active_region_mut() else {
        return;
    };
    for mv in moves {
        let Some(card) = graph.entity(&mv.npc_id) else {
            continue;
        };
        if let Some(from_id) = &mv.from_place_id
            && let Some(from_node) = region.nodes.get_mut(from_id)
        {
            from_node
                .npcs
                .retain(|npc| !npc.name.eq_ignore_ascii_case(&card.display_name));
        }
        if let Some(to_node) = region.nodes.get_mut(&mv.to_place_id) {
            insert_atlas_npc_if_absent(&mut to_node.npcs, card);
        }
    }
}

/// One NPC combat outcome written back after tactical battle completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleNpcFate {
    pub entity_id: EntityId,
    pub status: EntityStatus,
    pub reason: String,
}

/// One hero wound/condition written back after tactical battle completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleHeroWound {
    pub seat: u64,
    pub hero_id: Option<EntityId>,
    pub hero_name: String,
    pub condition: Option<String>,
    pub hp_summary: Option<String>,
}

/// Structured tactical combat aftermath payload written back into Narrative Engine v2.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BattleAftermathInput {
    pub encounter_id: String,
    pub place_id: String,
    pub outcome_summary: String,
    pub victory: bool,
    pub npc_fates: Vec<BattleNpcFate>,
    pub hero_wounds: Vec<BattleHeroWound>,
    pub room_state_changes: Vec<String>,
    pub loot_gained: Vec<String>,
    pub turn: u32,
    pub turn_seq: u64,
}

/// Commits tactical battle aftermath (combat ruling, NPC fates, hero wounds, room damage, and
/// loot) directly into [`NarrativeV2State`] and [`WorldAtlas`].
pub fn apply_battle_aftermath(
    v2: &mut NarrativeV2State,
    atlas: &mut WorldAtlas,
    aftermath: &BattleAftermathInput,
) -> Result<Vec<FactId>, NarrativeV2Error> {
    let place_id = if aftermath.place_id.trim().is_empty() {
        atlas.party_location.clone()
    } else {
        aftermath.place_id.trim().to_owned()
    };
    let world_min = v2.runtime.world_clock.total_minutes();
    let encounter_id = non_empty_or(&aftermath.encounter_id, "battle_encounter");

    let created_ids = v2.with_graph_and_runtime_mut(|runtime, graph| {
        let mut ids = Vec::new();
        runtime.mark_encounter_resolved(
            &encounter_id,
            &aftermath.outcome_summary,
            graph,
            aftermath.turn_seq,
        );

        let ruling_text = format!(
            "Battle '{}' ({}): {}",
            encounter_id,
            if aftermath.victory {
                "victory"
            } else {
                "retreat/defeat"
            },
            non_empty_or(&aftermath.outcome_summary, "Combat concluded.")
        );
        if let Ok(fid) = graph.assert_fact(NewFact {
            id: None,
            kind: FactKind::Ruling,
            text: ruling_text,
            subject_id: encounter_id.clone(),
            related_ids: aftermath
                .npc_fates
                .iter()
                .map(|fate| fate.entity_id.clone())
                .collect(),
            place_id: (!place_id.is_empty()).then(|| place_id.clone()),
            witness_ids: Vec::new(),
            visibility: FactVisibility::Public,
            salience: 5,
            valid_from_world_min: world_min,
            created_turn: aftermath.turn,
            source_turn_seq: aftermath.turn_seq,
            reveal_conditions: None,
            embedding: None,
        }) {
            ids.push(fid);
        }

        for fate in &aftermath.npc_fates {
            if let Ok(Some(fid)) = graph.apply_delta(FactDelta::SetEntityStatus {
                entity_id: fate.entity_id.clone(),
                status: fate.status,
                reason: fate.reason.clone(),
                turn: aftermath.turn,
                world_min,
            }) {
                ids.push(fid);
            }
        }

        for wound in &aftermath.hero_wounds {
            let hero_key = wound
                .hero_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(wound.hero_name.as_str());
            if let Some(mut card) = graph.entity(hero_key).cloned() {
                card.visual_condition = wound.condition.clone();
                card.updated_turn = aftermath.turn;
                graph.upsert_entity(card);
            }
            if let Some(cond) = trimmed_non_empty(wound.condition.as_deref()) {
                let hp_note = trimmed_non_empty(wound.hp_summary.as_deref())
                    .map(|s| format!(" ({s})"))
                    .unwrap_or_default();
                if let Ok(fid) = graph.assert_fact(NewFact {
                    id: None,
                    kind: FactKind::Condition,
                    text: format!(
                        "{} emerged from battle {}{}.",
                        wound.hero_name, cond, hp_note
                    ),
                    subject_id: hero_key.to_owned(),
                    related_ids: vec![encounter_id.clone()],
                    place_id: (!place_id.is_empty()).then(|| place_id.clone()),
                    witness_ids: Vec::new(),
                    visibility: FactVisibility::Party,
                    salience: 4,
                    valid_from_world_min: world_min,
                    created_turn: aftermath.turn,
                    source_turn_seq: aftermath.turn_seq,
                    reveal_conditions: None,
                    embedding: None,
                }) {
                    ids.push(fid);
                }
            }
        }

        for change in &aftermath.room_state_changes {
            let trimmed = change.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(fid) = graph.assert_fact(NewFact {
                id: None,
                kind: FactKind::RoomFeature,
                text: trimmed.to_owned(),
                subject_id: place_id.clone(),
                related_ids: vec![encounter_id.clone()],
                place_id: (!place_id.is_empty()).then(|| place_id.clone()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 4,
                valid_from_world_min: world_min,
                created_turn: aftermath.turn,
                source_turn_seq: aftermath.turn_seq,
                reveal_conditions: None,
                embedding: None,
            }) {
                ids.push(fid);
            }
        }

        for loot in &aftermath.loot_gained {
            let trimmed = loot.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(fid) = graph.assert_fact(NewFact {
                id: None,
                kind: FactKind::Event,
                text: format!("Party claimed battle loot: {trimmed}"),
                subject_id: encounter_id.clone(),
                related_ids: Vec::new(),
                place_id: (!place_id.is_empty()).then(|| place_id.clone()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Party,
                salience: 4,
                valid_from_world_min: world_min,
                created_turn: aftermath.turn,
                source_turn_seq: aftermath.turn_seq,
                reveal_conditions: None,
                embedding: None,
            }) {
                ids.push(fid);
            }
        }

        ids
    })?;

    if !place_id.is_empty() {
        let atlas_place_id = atlas
            .active_region()
            .and_then(|region| {
                if region.nodes.contains_key(&place_id) {
                    Some(place_id.clone())
                } else {
                    let sanitized = sanitize_atlas_id(&place_id, &atlas.party_location);
                    region.nodes.contains_key(&sanitized).then_some(sanitized)
                }
            })
            .unwrap_or_else(|| place_id.clone());
        for change in &aftermath.room_state_changes {
            let trimmed = change.trim();
            if !trimmed.is_empty() {
                append_room_feature_or_hook(atlas, &atlas_place_id, trimmed.to_owned());
            }
        }
        if !aftermath.room_state_changes.is_empty() {
            let _ = atlas.apply_room_state_delta(
                &atlas_place_id,
                &RoomStateDelta {
                    state_changes_added: aftermath.room_state_changes.clone(),
                    plate_dirty: true,
                    ..RoomStateDelta::default()
                },
            );
            let _ = atlas.mark_plate_dirty(&atlas_place_id);
        }
    }

    Ok(created_ids)
}
