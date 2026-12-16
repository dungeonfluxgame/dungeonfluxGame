//! Prefix-stable Pass-1 Director and audience-isolated Pass-2 NPC Context Pack builders,
//! mechanical roll-math sanitization, and zero-leak NPC fallback generation.

use serde_json::{Value, json};

use df_knowledge::memory::{
    Attitude, CanonicalFact, ContextPack, EmotionalState, EntityCard, EntityId, EntityKind,
    EntityStatus, InMemoryFactGraph, MemoryAudience, RetrievalQuery, normalize_entity_id,
    retrieve_context,
};
use df_narrative::engine::{NpcBeatIntent, build_safe_npc_fallback};

use super::state::{HeroSnapshot, NarrativeV2State};
use crate::narrative::SessionZeroConstraints;
use crate::narrative::story_spine::session_zero_json;
use crate::seat::talk::SavedLine;
use crate::world::atlas::{RoomBlueprint, RoomState};

/// Borrowed inputs for [`build_pass1_v2_facts`].
pub(crate) struct Pass1ContextInput<'a> {
    pub(crate) constraints: &'a SessionZeroConstraints,
    pub(crate) atlas_context: &'a str,
    pub(crate) current_room: Value,
    pub(crate) heroes: &'a [HeroSnapshot],
    pub(crate) present_entity_ids: &'a [EntityId],
    pub(crate) focus_entity_ids: &'a [EntityId],
    pub(crate) recent_rolls: &'a [String],
    pub(crate) transcript: &'a [SavedLine],
    pub(crate) actor_seat: u64,
    pub(crate) actor_name: &'a str,
    pub(crate) action_kind: &'a str,
    pub(crate) action_text: &'a str,
    pub(crate) action_target: Option<&'a str>,
    pub(crate) due_world_cues: &'a [String],
}

/// Assembles a high-speed, prefix-stable Pass-1 Director `facts` JSON object using
/// [`retrieve_context`] under [`MemoryAudience::Dm`].
///
/// Prefix stability: slow-changing `session_zero`, `world_charter_and_fronts`, and `world_history`
/// sit FIRST for high LLM prompt-cache hit rates, followed by active room/atlas state, real hero
/// sheets, tiered recalled facts & dossiers, and the working transcript tail.
#[must_use]
pub(crate) fn build_pass1_v2_facts(
    v2: &NarrativeV2State,
    input: &Pass1ContextInput<'_>,
) -> (Value, ContextPack) {
    let query = RetrievalQuery {
        audience: MemoryAudience::Dm,
        query_text: format!(
            "{} {} {}",
            input.action_text,
            input.action_target.unwrap_or(""),
            v2.runtime.charter.active_tension
        ),
        query_embedding: None,
        current_place_id: (!v2.runtime.current_place_id.trim().is_empty())
            .then(|| v2.runtime.current_place_id.clone()),
        present_entity_ids: input.present_entity_ids.to_vec(),
        focus_entity_ids: input.focus_entity_ids.to_vec(),
        current_turn: v2.runtime.current_turn,
        current_world_min: None,
    };
    let pack = retrieve_context(v2.memory.graph(), &query, &v2.config.memory);

    let tail_cap = v2.config.transcript_tail.saturating_mul(2).max(4);
    let tail_start = input.transcript.len().saturating_sub(tail_cap);
    let recent_transcript: Vec<Value> = input.transcript[tail_start..]
        .iter()
        .map(|line| {
            json!({
                "speaker": line.speaker.as_deref().unwrap_or("Storyteller"),
                "text": line.text,
            })
        })
        .collect();

    let party_json: Vec<Value> = input
        .heroes
        .iter()
        .map(|hero| {
            json!({
                "seat": hero.seat,
                "id": hero.id,
                "name": hero.name,
                "species": hero.species,
                "class": hero.class,
                "level": hero.level.max(1),
                "hp": hero.hp,
                "max_hp": hero.max_hp,
                "armor_class": hero.armor_class,
                "ability_modifiers": hero.ability_modifiers,
                "proficient_skills": hero.proficient_skills,
                "inventory": hero.inventory,
                "coins_gp": hero.coins_gp,
                "backstory": hero.backstory,
                "visual_condition": hero.visual_condition,
            })
        })
        .collect();

    let mut root = serde_json::Map::new();
    // Prefix-stable static/slow-changing blocks FIRST for prompt-cache hits.
    root.insert(
        "session_zero".to_owned(),
        session_zero_json(input.constraints),
    );
    root.insert(
        "world_charter_and_fronts".to_owned(),
        v2.runtime.render_director_brief(),
    );
    root.insert("world_history".to_owned(), json!(pack.history_callbacks));
    // Active place, room blueprint + discovered_features + room state.
    root.insert("atlas_context".to_owned(), json!(input.atlas_context));
    root.insert("current_room".to_owned(), input.current_room.clone());
    // Real party sheets (level, stats, skills, inventory, coins, conditions).
    root.insert("party".to_owned(), json!(party_json));
    // Tier 0/1/2 recalled canonical facts, entities, dossiers, and NPC beliefs.
    root.insert(
        "recalled_memory".to_owned(),
        json!({
            "pinned_facts": pack.pinned_facts.iter().map(compact_fact_json).collect::<Vec<_>>(),
            "room_facts": pack.room_facts.iter().map(compact_fact_json).collect::<Vec<_>>(),
            "recalled_facts": pack.recalled_facts.iter().map(|sf| compact_fact_json(&sf.fact)).collect::<Vec<_>>(),
            "present_entities": pack.present_entities.iter().map(compact_entity_json).collect::<Vec<_>>(),
            "related_entities": pack.related_entities.iter().map(compact_entity_json).collect::<Vec<_>>(),
            "entity_dossiers": pack.entity_dossiers,
            "npc_beliefs": pack.npc_beliefs,
            "room_beats": pack.room_beats,
        }),
    );
    if !input.due_world_cues.is_empty() {
        root.insert("due_world_cues".to_owned(), json!(input.due_world_cues));
    }
    root.insert("recent_rolls".to_owned(), json!(input.recent_rolls));
    root.insert("recent_transcript".to_owned(), json!(recent_transcript));
    root.insert(
        "incoming_action".to_owned(),
        json!({
            "seat": input.actor_seat,
            "actor_name": input.actor_name,
            "kind": input.action_kind,
            "text": input.action_text,
            "target": input.action_target,
        }),
    );

    (Value::Object(root), pack)
}

/// Borrowed inputs for [`build_pass2_v2_npc_facts`].
pub struct Pass2NpcContextInput<'a> {
    pub speaker_id_or_name: &'a str,
    pub place_id: &'a str,
    pub place_name: &'a str,
    pub pass1_narration: &'a str,
    pub beat_intent: Option<&'a NpcBeatIntent>,
    pub room_blueprint: Option<&'a RoomBlueprint>,
    pub room_state: Option<&'a RoomState>,
    pub current_action_actor: &'a str,
    pub current_action_kind: &'a str,
    pub current_action_text: &'a str,
    pub extra_legitimate_knowledge: &'a [String],
}

/// Assembles a strictly epistemically isolated Pass-2 NPC `facts` JSON object using
/// [`retrieve_context`] under [`MemoryAudience::Npc`].
///
/// Guarantees:
/// - NEVER includes `DmOnly` secrets, other heroes' private clues, or beats spoken before the NPC
///   arrived (`present_entity_ids` witness filter enforced before scoring).
/// - Includes ONLY this speaking NPC's own [`EntityCard`], `witnessed_facts`, `npc_beliefs`,
///   room-and-witness-filtered `room_beats`, permitted public `world_history`, and Pass 1's
///   sanitized `narration` (raw dice/DC/modifier math stripped!).
#[must_use]
pub fn build_pass2_v2_npc_facts(
    v2: &NarrativeV2State,
    input: &Pass2NpcContextInput<'_>,
) -> (Value, ContextPack) {
    let graph = v2.memory.graph();
    let canonical_speaker_id = graph
        .resolve_entity_id(input.speaker_id_or_name)
        .map(str::to_owned)
        .unwrap_or_else(|| input.speaker_id_or_name.trim().to_owned());

    let sanitized_narration = sanitize_narration_for_npc(input.pass1_narration);
    let sanitized_action = sanitize_narration_for_npc(input.current_action_text);

    let query = RetrievalQuery {
        audience: MemoryAudience::Npc(canonical_speaker_id.clone()),
        query_text: format!("{sanitized_action} {sanitized_narration}"),
        query_embedding: None,
        current_place_id: (!input.place_id.trim().is_empty()).then(|| input.place_id.to_owned()),
        present_entity_ids: vec![canonical_speaker_id.clone()],
        focus_entity_ids: vec![canonical_speaker_id.clone()],
        current_turn: v2.runtime.current_turn,
        current_world_min: None,
    };
    let pack = retrieve_context(graph, &query, &v2.config.memory);

    let speaker_card = graph.entity(&canonical_speaker_id).cloned();
    let speaker_json = match &speaker_card {
        Some(card) => json!({
            "id": card.id,
            "name": card.display_name,
            "role": card.summary,
            "look": card.look,
            "visual_condition": card.visual_condition,
            "voice": card.voice,
            "backstory": card.backstory,
            "backstory_profile": card.backstory_profile,
            "emotional_state": emotional_state_json(&card.emotional_state),
            "motivations": card.motivations,
            "flaws_or_sore_spots": card.flaws_or_sore_spots,
            "attitude": card.attitude.key(),
            "rapport": card.rapport,
        }),
        None => json!({
            "id": canonical_speaker_id,
            "name": input.speaker_id_or_name,
        }),
    };

    let acting_hero_json = graph
        .resolve_entity_id(input.current_action_actor)
        .and_then(|hero_id| graph.entity(hero_id))
        .filter(|card| card.kind == EntityKind::Hero)
        .map(|hero| {
            let hero_norm = normalize_entity_id(&hero.id);
            let feeling_toward_hero = speaker_card.as_ref().and_then(|speaker| {
                speaker
                    .emotional_state
                    .toward_heroes
                    .get(&hero_norm)
                    .or_else(|| {
                        speaker
                            .emotional_state
                            .toward_heroes
                            .get(&normalize_entity_id(&hero.display_name))
                    })
                    .cloned()
            });
            json!({
                "id": hero.id,
                "name": hero.display_name,
                "summary": hero.summary,
                "visual_condition": hero.visual_condition,
                "public_backstory": hero.backstory,
                "backstory_profile": hero.backstory_profile,
                "npc_feeling_toward_hero": feeling_toward_hero,
            })
        });

    let mut witnessed_facts: Vec<Value> = pack
        .pinned_facts
        .iter()
        .chain(pack.room_facts.iter())
        .chain(pack.recalled_facts.iter().map(|sf| &sf.fact))
        .map(compact_fact_json)
        .collect();
    for note in input.extra_legitimate_knowledge {
        let trimmed = note.trim();
        if !trimmed.is_empty() {
            witnessed_facts.push(json!({ "kind": "granted", "text": trimmed }));
        }
    }

    let npc_beliefs_json: Vec<Value> = pack
        .npc_beliefs
        .iter()
        .map(|belief| {
            json!({
                "claim": belief.claim,
                "confidence": belief.confidence.key(),
                "source": belief.source,
            })
        })
        .collect();

    let witnessed_beats_json: Vec<Value> = pack
        .room_beats
        .iter()
        .map(|beat| {
            json!({
                "turn": beat.turn,
                "speaker": beat.speaker_name,
                "text": sanitize_narration_for_npc(&beat.text),
            })
        })
        .collect();

    let history_json: Vec<Value> = pack
        .history_callbacks
        .iter()
        .map(|entry| {
            json!({
                "era": entry.era,
                "title": entry.title,
                "summary": entry.summary,
                "lingering_effects": entry.lingering_effects,
            })
        })
        .collect();

    let mut facts = json!({
        "npc": speaker_json,
        "world_time": {
            "day": v2.runtime.world_clock.day,
            "hour": v2.runtime.world_clock.hour,
            "minute": v2.runtime.world_clock.minute,
            "period": v2.runtime.world_clock.period().key(),
            "weather": v2.runtime.world_clock.weather,
        },
        "room": {
            "place_id": input.place_id,
            "place_name": input.place_name,
            "architecture": input.room_blueprint.map(|bp| bp.architecture.as_str()).unwrap_or(""),
            "discovered_features": input
                .room_blueprint
                .map(|bp| bp.discovered_features.as_slice())
                .unwrap_or(&[]),
            "state_changes": input
                .room_state
                .map(|rs| rs.state_changes.as_slice())
                .unwrap_or(&[]),
        },
        "witnessed_facts": witnessed_facts,
        "npc_beliefs": npc_beliefs_json,
        "witnessed_beats": witnessed_beats_json,
        "world_history": history_json,
        "pass1_narration": sanitized_narration,
        "beat_intent": input.beat_intent,
        "current_action": {
            "actor": input.current_action_actor,
            "kind": input.current_action_kind,
            "text": sanitized_action,
        },
    });
    if let Some(acting_hero) = acting_hero_json
        && let Some(obj) = facts.as_object_mut()
    {
        obj.insert("acting_hero".to_owned(), acting_hero);
    }
    if !pack.entity_dossiers.is_empty()
        && let Some(obj) = facts.as_object_mut()
    {
        obj.insert("dossiers".to_owned(), json!(pack.entity_dossiers));
    }

    (facts, pack)
}

/// Strips raw mechanical dice notation, DC/AC numbers, and roll-math parentheticals before
/// forwarding narration or post-roll summaries to an in-character Pass-2 NPC.
#[must_use]
pub fn sanitize_narration_for_npc(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut idx = 0_usize;

    while idx < chars.len() {
        // Strip parenthetical or bracketed mechanical roll tags, e.g. "(d20+4 = 18 vs DC 15)"
        // or "[Roll: Athletics 18 vs DC 15]".
        let closing = match chars[idx] {
            '(' => Some(')'),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(close_ch) = closing
            && let Some(rel_close) = chars[idx..].iter().position(|&c| c == close_ch)
        {
            let inner: String = chars[idx + 1..idx + rel_close].iter().collect();
            if looks_like_roll_math(&inner) {
                idx += rel_close + 1;
                continue;
            }
        }
        cleaned.push(chars[idx]);
        idx += 1;
    }

    // Token-level pass removing standalone `DC 15`, `AC 14`, `1d20+3`, `d20`, `+4`, `-2`.
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    let mut kept: Vec<&str> = Vec::with_capacity(tokens.len());
    let mut t_idx = 0_usize;
    while t_idx < tokens.len() {
        let tok = tokens[t_idx];
        let bare = tok.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | ':' | '!' | '?'));
        let lower = bare.to_ascii_lowercase();
        if (lower == "dc" || lower == "ac" || lower == "vs")
            && t_idx + 1 < tokens.len()
            && is_numeric_or_dc_token(tokens[t_idx + 1])
        {
            t_idx += 2;
            continue;
        }
        if is_dice_token(&lower) || is_signed_modifier_token(bare) {
            t_idx += 1;
            continue;
        }
        kept.push(tok);
        t_idx += 1;
    }

    kept.join(" ")
        .replace(" .", ".")
        .replace(" ,", ",")
        .trim()
        .to_owned()
}

fn looks_like_roll_math(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    lower.contains("dc ")
        || lower.contains("ac ")
        || lower.contains("d20")
        || lower.contains("d12")
        || lower.contains("d10")
        || lower.contains("d8")
        || lower.contains("d6")
        || lower.contains("d4")
        || lower.contains("roll")
        || lower.contains("modifier")
        || lower.contains("nat 20")
        || lower.contains("nat 1")
        || lower.split_whitespace().any(is_signed_modifier_token)
}

fn is_numeric_or_dc_token(tok: &str) -> bool {
    let bare = tok.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | ')'));
    if bare.is_empty() {
        return false;
    }
    let lower = bare.to_ascii_lowercase();
    bare.chars().all(|c| c.is_ascii_digit())
        || lower == "dc"
        || lower == "ac"
        || is_dice_token(&lower)
}

fn is_dice_token(lower: &str) -> bool {
    let Some((left, right)) = lower.split_once('d') else {
        return false;
    };
    if !left.is_empty() && !left.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let right_digits = right.split(['+', '-']).next().unwrap_or("");
    matches!(right_digits, "4" | "6" | "8" | "10" | "12" | "20" | "100")
}

fn is_signed_modifier_token(bare: &str) -> bool {
    let Some(rest) = bare.strip_prefix('+').or_else(|| bare.strip_prefix('-')) else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// Builds a guaranteed zero-leak fallback spoken line for an NPC when Pass 2 fails or times out.
#[must_use]
pub fn build_safe_fallback_for_npc(
    graph: &InMemoryFactGraph,
    speaker_name: &str,
    emotional_beat: &str,
) -> String {
    if let Some(card) = graph.entity(speaker_name) {
        return build_safe_npc_fallback(card, emotional_beat);
    }
    let fallback_card = EntityCard {
        id: normalize_entity_id(speaker_name),
        kind: EntityKind::Npc,
        display_name: speaker_name.trim().to_owned(),
        aliases: Vec::new(),
        status: EntityStatus::Alive,
        location_id: None,
        faction_id: None,
        summary: String::new(),
        look: None,
        visual_condition: None,
        voice: None,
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
    build_safe_npc_fallback(&fallback_card, emotional_beat)
}

fn compact_fact_json(fact: &CanonicalFact) -> Value {
    json!({
        "id": fact.id,
        "kind": fact.kind.key(),
        "subject_id": fact.subject_id,
        "place_id": fact.place_id,
        "salience": fact.salience,
        "turn": fact.created_turn,
        "text": fact.text,
    })
}

fn emotional_state_json(state: &EmotionalState) -> Value {
    json!({
        "primary_emotion": state.primary_emotion.key(),
        "intensity": state.intensity,
        "underlying_feeling": state.underlying_feeling,
        "triggered_by": state.triggered_by,
        "toward_heroes": state.toward_heroes,
    })
}

fn compact_entity_json(card: &EntityCard) -> Value {
    json!({
        "id": card.id,
        "kind": card.kind.key(),
        "name": card.display_name,
        "status": card.status.key(),
        "location_id": card.location_id,
        "faction_id": card.faction_id,
        "summary": card.summary,
        "look": card.look,
        "visual_condition": card.visual_condition,
        "attitude": card.attitude.key(),
        "rapport": card.rapport,
        "motivations": card.motivations,
        "flaws_or_sore_spots": card.flaws_or_sore_spots,
        "backstory_profile": card.backstory_profile,
        "emotional_state": emotional_state_json(&card.emotional_state),
    })
}
