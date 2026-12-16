//! Canonical entity-id resolution, NPC/hero entity synchronization, fact deduplication and
//! commit, and witness-scoped spoken beat recording.

use std::collections::{BTreeMap, BTreeSet};

use df_knowledge::memory::{
    Attitude, EmotionalState, EntityCard, EntityId, EntityKind, EntityStatus, FactDelta, FactId,
    FactKind, FactVisibility, InMemoryFactGraph, JsonStoryMemoryStore, NewFact, StoryMemoryStore,
    VoiceProfile as MemoryVoiceProfile, WitnessedBeat, normalize_entity_id,
};

use super::atlas_sync::append_room_feature_or_hook;
use super::state::{NarrativeV2Error, NarrativeV2State, next_v2_operation};
use crate::narrative::story_spine::trimmed_non_empty;
use crate::world::atlas::WorldAtlas;

fn strip_entity_prefix(raw: &str) -> (&str, &str) {
    let trimmed = raw.trim();
    for prefix in ["npc:", "hero:", "place:", "item:", "faction:"] {
        if let Some(rest) = trimmed
            .get(..prefix.len())
            .filter(|head| head.eq_ignore_ascii_case(prefix))
            .map(|_| &trimmed[prefix.len()..])
        {
            return (prefix, rest);
        }
    }
    ("", trimmed)
}

fn snake_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch == '\'' || ch == '\u{2019}' {
            continue;
        }
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    out.trim_matches('_').to_owned()
}

fn canonicalize_snake_id(raw: &str) -> String {
    let (prefix, body) = strip_entity_prefix(raw);
    let slug = snake_slug(body);
    if slug.is_empty() {
        String::new()
    } else if prefix.is_empty() {
        slug
    } else {
        format!("{prefix}{slug}")
    }
}

pub(super) fn resolve_harvester_subject_id(
    raw: &str,
    present_entity_ids: &[EntityId],
    place_id: &str,
) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return place_id.trim().to_owned();
    }
    let (_, raw_body) = strip_entity_prefix(trimmed);
    let target_slug = snake_slug(raw_body);
    if !target_slug.is_empty() {
        for present in present_entity_ids {
            if present.eq_ignore_ascii_case(trimmed) {
                return present.clone();
            }
            let (_, present_body) = strip_entity_prefix(present);
            if snake_slug(present_body) == target_slug {
                return present.clone();
            }
        }
    }
    let canonical = canonicalize_snake_id(trimmed);
    if canonical.is_empty() {
        place_id.trim().to_owned()
    } else {
        canonical
    }
}

fn resolve_existing_entity_id(graph: &InMemoryFactGraph, raw: &str) -> Option<EntityId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(exact) = graph.resolve_entity_id(trimmed) {
        return Some(exact.to_owned());
    }
    let full_canon = canonicalize_snake_id(trimmed);
    if !full_canon.is_empty()
        && let Some(exact) = graph.resolve_entity_id(&full_canon)
    {
        return Some(exact.to_owned());
    }
    let (_, raw_body) = strip_entity_prefix(trimmed);
    let target_slug = snake_slug(raw_body);
    if target_slug.is_empty() {
        return None;
    }
    if let Some(exact) = graph.resolve_entity_id(&target_slug) {
        return Some(exact.to_owned());
    }
    for card in graph.entities() {
        let (_, card_body) = strip_entity_prefix(&card.id);
        if snake_slug(card_body) == target_slug
            || snake_slug(&card.display_name) == target_slug
            || card
                .aliases
                .iter()
                .any(|alias| snake_slug(alias) == target_slug)
        {
            return Some(card.id.clone());
        }
    }
    None
}

fn resolve_canonical_subject_id(
    graph: &InMemoryFactGraph,
    raw: &str,
    fallback_place_id: Option<&str>,
) -> String {
    if let Some(found) = resolve_existing_entity_id(graph, raw) {
        return found;
    }
    let canonical = canonicalize_snake_id(raw);
    if !canonical.is_empty() {
        return canonical;
    }
    if let Some(place_id) = fallback_place_id
        && !place_id.trim().is_empty()
    {
        if let Some(found) = resolve_existing_entity_id(graph, place_id) {
            return found;
        }
        let place_canon = canonicalize_snake_id(place_id);
        if !place_canon.is_empty() {
            return place_canon;
        }
    }
    raw.trim().to_owned()
}

fn normalize_fact_text_for_dedup(text: &str) -> String {
    let mut words = Vec::new();
    for raw_word in text.split_whitespace() {
        let cleaned: String = raw_word
            .chars()
            .filter(|ch| ch.is_alphanumeric() || *ch == '\'' || *ch == '-')
            .flat_map(char::to_lowercase)
            .collect();
        if !cleaned.is_empty() {
            words.push(cleaned);
        }
    }
    words.join(" ")
}

fn is_near_duplicate_fact(existing_norm: &str, candidate_norm: &str) -> bool {
    if existing_norm == candidate_norm {
        return true;
    }
    let shorter_len = existing_norm.len().min(candidate_norm.len());
    if shorter_len >= 20
        && (existing_norm.contains(candidate_norm) || candidate_norm.contains(existing_norm))
    {
        return true;
    }
    let a: BTreeSet<&str> = existing_norm.split_whitespace().collect();
    let b: BTreeSet<&str> = candidate_norm.split_whitespace().collect();
    if a.len() >= 4 && b.len() >= 4 {
        let intersection = a.intersection(&b).count();
        let union = a.union(&b).count();
        if union > 0 && intersection * 5 >= union * 4 {
            return true;
        }
    }
    false
}

/// Resolves an NPC display name or alias to its canonical `npc:<slug>` [`EntityId`], preserving
/// any already-prefixed `npc:` or `hero:` identifier.
#[must_use]
pub fn canonical_npc_id(graph: &InMemoryFactGraph, name: &str) -> EntityId {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(existing) = resolve_existing_entity_id(graph, trimmed) {
        return existing;
    }
    if trimmed.starts_with("npc:") || trimmed.starts_with("hero:") {
        return trimmed.to_owned();
    }
    let slug = snake_slug(trimmed);
    if slug.is_empty() {
        trimmed.to_owned()
    } else {
        format!("npc:{slug}")
    }
}

/// Ensures a dynamically introduced NPC has a canonical [`EntityCard`] in `memory` and updates
/// its `location_id` / `summary` when already present. Preserves established live `location_id`
/// during late bootstrap merges. Returns the canonical [`EntityId`], or `None` when `name` is blank.
pub fn ensure_npc_entity(
    memory: &mut JsonStoryMemoryStore,
    name: &str,
    role: &str,
    location_id: Option<&str>,
) -> Option<EntityId> {
    ensure_npc_entity_inner(memory, name, role, None, location_id, None, None, false)
}

/// Authoritative live scene-sync upsert for a visible or speaking NPC: always keeps
/// `location_id` current with the active scene and fills empty `look` and `voice` fields.
pub fn ensure_npc_entity_from_scene(
    memory: &mut JsonStoryMemoryStore,
    name: &str,
    look: &str,
    location_id: Option<&str>,
    voice_gender: Option<&str>,
    voice_age: Option<&str>,
) -> Option<EntityId> {
    let look_opt = (!look.trim().is_empty()).then_some(look);
    ensure_npc_entity_inner(
        memory,
        name,
        look,
        look_opt,
        location_id,
        voice_gender,
        voice_age,
        true,
    )
}

fn voice_profile_from_hints(gender: Option<&str>, age: Option<&str>) -> MemoryVoiceProfile {
    MemoryVoiceProfile {
        rhythm: String::new(),
        diction: String::new(),
        verbal_tics: Vec::new(),
        voice_pack: None,
        voice_gender: gender.map(str::to_owned),
        voice_age: age.map(str::to_owned),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "shared canonical NPC merge helper for both bootstrap and authoritative scene sync"
)]
fn merge_existing_npc_card(
    mut updated: EntityCard,
    trimmed_name: &str,
    role_trimmed: &str,
    look_trimmed: Option<&str>,
    location: Option<String>,
    gender_trimmed: Option<&str>,
    age_trimmed: Option<&str>,
    authoritative_location: bool,
) -> Option<EntityCard> {
    let established = updated.created_turn > 0
        || updated.updated_turn > 0
        || updated.emotional_state.last_shift_turn > 0;
    let mut changed = false;
    if let Some(loc) = location {
        let should_set_location = if authoritative_location || !established {
            updated.location_id.as_deref() != Some(loc.as_str())
        } else {
            updated
                .location_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
        };
        if should_set_location {
            updated.location_id = Some(loc);
            changed = true;
        }
    }
    if updated.summary.trim().is_empty() && !role_trimmed.is_empty() {
        updated.summary = role_trimmed.to_owned();
        changed = true;
    }
    if updated
        .look
        .as_deref()
        .is_none_or(|text| text.trim().is_empty())
        && let Some(scene_look) = look_trimmed
    {
        updated.look = Some(scene_look.to_owned());
        changed = true;
    }
    if gender_trimmed.is_some() || age_trimmed.is_some() {
        match &mut updated.voice {
            Some(voice) => {
                if voice
                    .voice_gender
                    .as_deref()
                    .is_none_or(|g| g.trim().is_empty())
                    && let Some(g) = gender_trimmed
                {
                    voice.voice_gender = Some(g.to_owned());
                    changed = true;
                }
                if voice
                    .voice_age
                    .as_deref()
                    .is_none_or(|a| a.trim().is_empty())
                    && let Some(a) = age_trimmed
                {
                    voice.voice_age = Some(a.to_owned());
                    changed = true;
                }
            }
            None => {
                updated.voice = Some(voice_profile_from_hints(gender_trimmed, age_trimmed));
                changed = true;
            }
        }
    }
    if !updated.display_name.eq_ignore_ascii_case(trimmed_name)
        && !updated
            .aliases
            .iter()
            .any(|alias| alias.eq_ignore_ascii_case(trimmed_name))
    {
        updated.aliases.push(trimmed_name.to_owned());
        changed = true;
    }
    changed.then_some(updated)
}

#[allow(
    clippy::too_many_arguments,
    reason = "shared canonical NPC upsert for both bootstrap and authoritative scene sync"
)]
fn ensure_npc_entity_inner(
    memory: &mut JsonStoryMemoryStore,
    name: &str,
    role: &str,
    look: Option<&str>,
    location_id: Option<&str>,
    voice_gender: Option<&str>,
    voice_age: Option<&str>,
    authoritative_location: bool,
) -> Option<EntityId> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return None;
    }
    let location = trimmed_non_empty(location_id).map(str::to_owned);
    let role_trimmed = role.trim();
    let look_trimmed = trimmed_non_empty(look);
    let gender_trimmed = trimmed_non_empty(voice_gender);
    let age_trimmed = trimmed_non_empty(voice_age);

    if let Some(existing_id) = resolve_existing_entity_id(memory.graph(), trimmed_name) {
        if let Some(existing) = memory.graph().entity(&existing_id).cloned()
            && let Some(updated) = merge_existing_npc_card(
                existing,
                trimmed_name,
                role_trimmed,
                look_trimmed,
                location,
                gender_trimmed,
                age_trimmed,
                authoritative_location,
            )
        {
            let _ = memory.apply_delta(FactDelta::UpsertEntity(updated));
        }
        return Some(existing_id);
    }

    let slug = snake_slug(trimmed_name);
    if slug.is_empty() {
        return None;
    }
    let id = format!("npc:{slug}");
    let voice = (gender_trimmed.is_some() || age_trimmed.is_some())
        .then(|| voice_profile_from_hints(gender_trimmed, age_trimmed));
    let card = EntityCard {
        id: id.clone(),
        kind: EntityKind::Npc,
        display_name: trimmed_name.to_owned(),
        aliases: vec![slug],
        status: EntityStatus::Alive,
        location_id: location,
        faction_id: None,
        summary: role_trimmed.to_owned(),
        look: look_trimmed.map(str::to_owned),
        visual_condition: None,
        voice,
        motivations: Vec::new(),
        flaws_or_sore_spots: Vec::new(),
        backstory: None,
        backstory_profile: None,
        emotional_state: EmotionalState::default(),
        attitude: Attitude::Neutral,
        rapport: 0,
        created_turn: 0,
        updated_turn: 0,
    };
    let _ = memory.apply_delta(FactDelta::UpsertEntity(card));
    Some(id)
}

/// Moves every [`EntityKind::Hero`] entity in `memory` to `location_id` on location transitions.
/// Returns the number of hero entities updated.
pub fn sync_hero_entities_location(
    memory: &mut JsonStoryMemoryStore,
    location_id: &str,
    turn: u32,
) -> usize {
    let trimmed_loc = location_id.trim();
    if trimmed_loc.is_empty() {
        return 0;
    }
    let deltas: Vec<FactDelta> = memory
        .graph()
        .entities()
        .filter(|card| {
            card.kind == EntityKind::Hero && card.location_id.as_deref() != Some(trimmed_loc)
        })
        .map(|card| FactDelta::MoveEntity {
            entity_id: card.id.clone(),
            place_id: trimmed_loc.to_owned(),
            turn,
        })
        .collect();
    let count = deltas.len();
    if !deltas.is_empty() {
        let _ = memory.apply_deltas(deltas);
    }
    count
}

/// Commits harvested facts into `v2.memory` (canonicalizing `subject_id` against known entities,
/// deduplicating near-identical facts across `FactKind` per subject and place, and preserving
/// immutable source-turn timestamps) and appends accepted non-duplicate [`FactKind::RoomFeature`]
/// entries to [`WorldAtlas::append_room_feature`].
pub fn commit_harvested_facts(
    v2: &mut NarrativeV2State,
    atlas: Option<&mut WorldAtlas>,
    mut facts: Vec<NewFact>,
) -> Result<Vec<FactId>, NarrativeV2Error> {
    if facts.is_empty() {
        return Ok(Vec::new());
    }
    let mut existing_by_subject: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut existing_by_place: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for existing in v2.memory.graph().facts() {
        if existing.valid_until_world_min.is_some() {
            continue;
        }
        let canonical_subject = resolve_canonical_subject_id(
            v2.memory.graph(),
            &existing.subject_id,
            existing.place_id.as_deref(),
        );
        let norm_text = normalize_fact_text_for_dedup(&existing.text);
        if !norm_text.is_empty() {
            existing_by_subject
                .entry(canonical_subject)
                .or_default()
                .push(norm_text.clone());
            if let Some(place_id) = trimmed_non_empty(existing.place_id.as_deref()) {
                existing_by_place
                    .entry(normalize_entity_id(place_id))
                    .or_default()
                    .push(norm_text);
            }
        }
    }

    // Process non-RoomFeature facts (such as transient Events) before RoomFeature facts so that
    // if a batch emits the same occurrence as both Event and RoomFeature, the Event wins.
    facts.sort_by_key(|fact| fact.kind == FactKind::RoomFeature);

    let mut room_features: Vec<(String, String)> = Vec::new();
    let mut deltas = Vec::with_capacity(facts.len());
    for mut fact in facts {
        let trimmed_text = fact.text.trim();
        if trimmed_text.is_empty() {
            continue;
        }
        fact.text = trimmed_text.to_owned();
        fact.subject_id = resolve_canonical_subject_id(
            v2.memory.graph(),
            &fact.subject_id,
            fact.place_id.as_deref(),
        );

        let norm_text = normalize_fact_text_for_dedup(&fact.text);
        if norm_text.is_empty() {
            continue;
        }
        let subject_bucket = existing_by_subject
            .entry(fact.subject_id.clone())
            .or_default();
        if subject_bucket
            .iter()
            .any(|seen| is_near_duplicate_fact(seen, &norm_text))
        {
            continue;
        }
        let canonical_place = trimmed_non_empty(fact.place_id.as_deref()).map(normalize_entity_id);
        if matches!(fact.kind, FactKind::RoomFeature | FactKind::Event)
            && let Some(place_key) = canonical_place.as_deref()
            && existing_by_place.get(place_key).is_some_and(|seen_list| {
                seen_list
                    .iter()
                    .any(|seen| is_near_duplicate_fact(seen, &norm_text))
            })
        {
            continue;
        }
        subject_bucket.push(norm_text.clone());
        if let Some(place_key) = canonical_place {
            existing_by_place
                .entry(place_key)
                .or_default()
                .push(norm_text);
        }

        if fact.kind == FactKind::RoomFeature
            && let Some(place_id) = fact.place_id.as_deref()
            && !place_id.trim().is_empty()
        {
            room_features.push((place_id.to_owned(), fact.text.clone()));
        }
        deltas.push(FactDelta::AssertFact(fact));
    }
    if deltas.is_empty() {
        return Ok(Vec::new());
    }
    let committed = v2.memory.apply_deltas(deltas)?;
    if let Some(atlas_ref) = atlas {
        for (place_id, feature) in room_features {
            append_room_feature_or_hook(atlas_ref, &place_id, feature);
        }
    }
    Ok(committed)
}

/// Borrowed inputs for [`record_v2_witnessed_beat`].
pub struct WitnessedBeatInput<'a> {
    pub place_id: &'a str,
    pub turn: u32,
    pub turn_seq: u64,
    pub speaker_id: &'a str,
    pub speaker_name: &'a str,
    pub text: &'a str,
    pub present_entity_ids: &'a [EntityId],
}

/// Records one witness-scoped spoken beat into [`NarrativeV2State`].
pub fn record_v2_witnessed_beat(v2: &mut NarrativeV2State, input: &WitnessedBeatInput<'_>) {
    let trimmed_text = input.text.trim();
    let trimmed_place = input.place_id.trim();
    if trimmed_text.is_empty() || trimmed_place.is_empty() {
        return;
    }
    let ordinal = next_v2_operation();
    let beat = WitnessedBeat {
        id: format!("beat:{}:{ordinal}", input.turn),
        place_id: trimmed_place.to_owned(),
        turn: input.turn,
        source_turn_seq: input.turn_seq,
        speaker_id: input.speaker_id.to_owned(),
        speaker_name: input.speaker_name.to_owned(),
        text: trimmed_text.to_owned(),
        present_entity_ids: input.present_entity_ids.to_vec(),
        visibility: FactVisibility::WitnessedOnly,
    };
    let _ = v2.memory.apply_delta(FactDelta::RecordBeat(beat));
}
