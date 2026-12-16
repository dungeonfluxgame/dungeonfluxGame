//! Strict closed JSON Schema for the Grounded-Wonder Dynamic World Forge output.

use std::sync::LazyLock;

use serde_json::{Value, json};

use df_knowledge::memory::{Attitude, EmotionalTone, EntityKind, EntityStatus};
use df_narrative::StoryGenre;
use df_narrative::engine::{ClockKind, DayPeriod as V2DayPeriod, FactionRelationKind};

use crate::world::atlas::{CompassDir, EdgeKind, PlaceKind, PlaceScale};

fn nullable_string() -> Value {
    json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] })
}

fn string_array() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

static FORGED_WORLD_OUTPUT_SCHEMA: LazyLock<Value> =
    LazyLock::new(build_forged_world_output_schema);

pub(super) fn forged_world_output_schema() -> Value {
    FORGED_WORLD_OUTPUT_SCHEMA.clone()
}

fn build_forged_world_output_schema() -> Value {
    let genres: Vec<&str> = StoryGenre::ALL.iter().map(|g| g.key()).collect();
    let relations: Vec<&str> = FactionRelationKind::ALL.iter().map(|r| r.key()).collect();
    let clock_kinds: Vec<&str> = ClockKind::ALL.iter().map(|c| c.key()).collect();
    let entity_kinds: Vec<&str> = EntityKind::ALL.iter().map(|k| k.key()).collect();
    let statuses: Vec<&str> = EntityStatus::ALL.iter().map(|s| s.key()).collect();
    let attitudes: Vec<&str> = Attitude::ALL.iter().map(|a| a.key()).collect();
    let emotional_tones: Vec<&str> = EmotionalTone::ALL.iter().map(|t| t.key()).collect();
    let periods: Vec<&str> = V2DayPeriod::ALL.iter().map(|p| p.key()).collect();
    let place_kinds: Vec<&str> = PlaceKind::ALL.iter().map(|p| p.key()).collect();
    let place_scales: Vec<&str> = PlaceScale::ALL.iter().map(|s| s.key()).collect();
    let edge_kinds: Vec<&str> = EdgeKind::ALL.iter().map(|e| e.key()).collect();
    let compasses: Vec<&str> = CompassDir::ALL.iter().map(|c| c.key()).collect();

    let exit_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["to", "label", "kind", "compass", "travel_minutes", "bidirectional", "lock_reason"],
        "properties": {
            "to": { "type": "string" },
            "label": { "type": "string" },
            "kind": { "type": "string", "enum": edge_kinds },
            "compass": { "anyOf": [{ "type": "null" }, { "type": "string", "enum": compasses }] },
            "travel_minutes": { "type": "integer" },
            "bidirectional": { "type": "boolean" },
            "lock_reason": nullable_string()
        }
    });

    let places_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "name", "kind", "scale", "summary", "hooks", "battle_level", "exits"],
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "kind": { "type": "string", "enum": place_kinds },
                "scale": { "type": "string", "enum": place_scales },
                "summary": { "type": "string" },
                "hooks": string_array(),
                "battle_level": nullable_string(),
                "exits": { "type": "array", "items": exit_schema }
            }
        }
    });

    let history_item_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "id", "era", "title", "summary", "years_ago",
            "affected_place_ids", "affected_faction_ids",
            "lingering_effects", "hooks_into_present", "salience"
        ],
        "properties": {
            "id": { "type": "string" },
            "era": { "type": "string" },
            "title": { "type": "string" },
            "summary": { "type": "string" },
            "years_ago": { "anyOf": [{ "type": "null" }, { "type": "integer" }] },
            "affected_place_ids": string_array(),
            "affected_faction_ids": string_array(),
            "lingering_effects": string_array(),
            "hooks_into_present": string_array(),
            "salience": { "type": "integer" }
        }
    });

    let charter_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "region_name",
            "genre",
            "tone",
            "unmistakable_wonder",
            "mundane_consequences",
            "active_tension",
            "cultural_norms",
            "world_rules",
            "history",
            "starting_weather",
            "starting_hour",
            "starting_minute"
        ],
        "properties": {
            "region_name": { "type": "string" },
            "genre": { "type": "string", "enum": genres },
            "tone": { "type": "string" },
            "unmistakable_wonder": { "type": "string" },
            "mundane_consequences": string_array(),
            "active_tension": { "type": "string" },
            "cultural_norms": string_array(),
            "world_rules": string_array(),
            "history": { "type": "array", "items": history_item_schema },
            "starting_weather": { "type": "string" },
            "starting_hour": { "type": "integer" },
            "starting_minute": { "type": "integer" }
        }
    });

    let faction_relation_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["target_faction_id", "kind", "note"],
        "properties": {
            "target_faction_id": { "type": "string" },
            "kind": { "type": "string", "enum": relations },
            "note": { "type": "string" }
        }
    });

    let factions_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "id", "name", "desire", "method", "leverage", "aesthetic_tell",
                "voice_pack", "home_place_id", "influence", "relations"
            ],
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "desire": { "type": "string" },
                "method": { "type": "string" },
                "leverage": { "type": "string" },
                "aesthetic_tell": { "type": "string" },
                "voice_pack": nullable_string(),
                "home_place_id": nullable_string(),
                "influence": { "type": "integer" },
                "relations": { "type": "array", "items": faction_relation_schema }
            }
        }
    });

    let portent_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["stage", "sign", "place_id", "fired"],
        "properties": {
            "stage": { "type": "integer" },
            "sign": { "type": "string" },
            "place_id": nullable_string(),
            "fired": { "type": "boolean" }
        }
    });

    let fronts_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "name", "faction_id", "urgency", "portents", "impending_doom", "active"],
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "faction_id": { "type": "string" },
                "urgency": { "type": "integer" },
                "portents": { "type": "array", "items": portent_schema },
                "impending_doom": { "type": "string" },
                "active": { "type": "boolean" }
            }
        }
    });

    let clocks_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "id", "name", "kind", "segments", "filled",
                "on_fill_consequence", "place_id", "linked_front_id", "completed"
            ],
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "kind": { "type": "string", "enum": clock_kinds },
                "segments": { "type": "integer", "enum": [4, 6, 8] },
                "filled": { "type": "integer" },
                "on_fill_consequence": { "type": "string" },
                "place_id": nullable_string(),
                "linked_front_id": nullable_string(),
                "completed": { "type": "boolean" }
            }
        }
    });

    let backstory_profile_schema = json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "formative_wound_or_loss",
                    "core_drive_or_pride",
                    "emotional_triggers",
                    "coping_style",
                    "speech_cadence",
                    "baseline_mood"
                ],
                "properties": {
                    "formative_wound_or_loss": { "type": "string" },
                    "core_drive_or_pride": { "type": "string" },
                    "emotional_triggers": string_array(),
                    "coping_style": { "type": "string" },
                    "speech_cadence": { "type": "string" },
                    "baseline_mood": { "type": "string", "enum": emotional_tones }
                }
            }
        ]
    });

    let cast_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "id", "kind", "display_name", "status", "location_id", "faction_id",
                "summary", "look", "motivations", "flaws_or_sore_spots", "backstory",
                "backstory_profile", "attitude"
            ],
            "properties": {
                "id": { "type": "string" },
                "kind": { "type": "string", "enum": entity_kinds },
                "display_name": { "type": "string" },
                "status": { "type": "string", "enum": statuses },
                "location_id": nullable_string(),
                "faction_id": nullable_string(),
                "summary": { "type": "string" },
                "look": nullable_string(),
                "motivations": string_array(),
                "flaws_or_sore_spots": string_array(),
                "backstory": nullable_string(),
                "backstory_profile": backstory_profile_schema,
                "attitude": { "type": "string", "enum": attitudes }
            }
        }
    });

    let secrets_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "subject_id", "text", "known_by", "reveal_conditions", "place_id", "salience"],
            "properties": {
                "id": { "type": "string" },
                "subject_id": { "type": "string" },
                "text": { "type": "string" },
                "known_by": string_array(),
                "reveal_conditions": { "type": "string" },
                "place_id": nullable_string(),
                "salience": { "type": "integer" }
            }
        }
    });

    let bonds_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["from", "to", "kind", "history", "public"],
            "properties": {
                "from": { "type": "string" },
                "to": { "type": "string" },
                "kind": { "type": "string" },
                "history": { "type": "string" },
                "public": { "type": "boolean" }
            }
        }
    });

    let schedules_schema = json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["npc_id", "period", "place_id", "activity"],
            "properties": {
                "npc_id": { "type": "string" },
                "period": { "type": "string", "enum": periods },
                "place_id": { "type": "string" },
                "activity": { "type": "string" }
            }
        }
    });

    let blueprint_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "charter",
            "factions",
            "fronts",
            "clocks",
            "cast",
            "secrets",
            "bonds",
            "schedules",
            "closing_questions",
            "place_ids"
        ],
        "properties": {
            "charter": charter_schema,
            "factions": factions_schema,
            "fronts": fronts_schema,
            "clocks": clocks_schema,
            "cast": cast_schema,
            "secrets": secrets_schema,
            "bonds": bonds_schema,
            "schedules": schedules_schema,
            "closing_questions": string_array(),
            "place_ids": string_array()
        }
    });

    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "region_id",
            "region_look",
            "opening_place_id",
            "opening_narration",
            "places",
            "blueprint"
        ],
        "properties": {
            "region_id": { "type": "string" },
            "region_look": { "type": "string" },
            "opening_place_id": { "type": "string" },
            "opening_narration": { "type": "string" },
            "places": places_schema,
            "blueprint": blueprint_schema
        }
    })
}
