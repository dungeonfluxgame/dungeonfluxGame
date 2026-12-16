//! Strict closed JSON schema builders for Storyteller turn structured outputs.

use crate::creation::narrative_magic_action_schema;
use crate::narrative::MusicMood;
use crate::narrative::scene_plate::CameraShot;
use crate::narrative::story_spine::spine_delta_schema;
use crate::speech::VoiceDelivery;
use df_knowledge::memory::{EmotionalTone, EntityStatus, FactKind};
use df_rules::roll::{Ability, Skill};
use serde_json::{Value, json};
use std::sync::LazyLock;

use super::spatial_schema::{
    place_discovery_schema, place_mutation_schema, room_blueprint_schema, room_state_delta_schema,
    spatial_update_schema,
};
use super::types::{BattlePreset, BattleScene, LeadAction, LeadScope};

static STORYTELLER_TURN_SCHEMA: LazyLock<Value> = LazyLock::new(build_storyteller_turn_schema);
static EMOTION_SHIFT_SCHEMA: LazyLock<Value> = LazyLock::new(build_emotion_shift_schema);
static SUGGESTED_ACTIONS_SCHEMA: LazyLock<Value> = LazyLock::new(build_suggested_actions_schema);

/// Strict closed JSON schema accepted by OpenAI Responses structured outputs (`strict: true`).
pub(in crate::narrative) fn storyteller_turn_schema() -> Value {
    STORYTELLER_TURN_SCHEMA.clone()
}

fn build_storyteller_turn_schema() -> Value {
    let moods: Vec<&str> = MusicMood::ALL.iter().map(|mood| mood.key()).collect();
    let deliveries: Vec<&str> = VoiceDelivery::ALL.iter().map(|d| d.as_str()).collect();
    let shots: Vec<&str> = CameraShot::ALL.iter().map(|shot| shot.key()).collect();
    let battle_presets: Vec<&str> = BattlePreset::ALL.iter().map(|p| p.key()).collect();
    let battle_scenes: Vec<&str> = BattleScene::ALL.iter().map(|s| s.key()).collect();
    let mut properties = serde_json::Map::new();
    properties.insert("narration".to_owned(), json!({ "type": "string" }));
    properties.insert(
        "narration_delivery".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string", "enum": deliveries }] }),
    );
    properties.insert(
        "narration_performance".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert("speaker".to_owned(), json!({ "type": "string" }));
    properties.insert(
        "speaker_kind".to_owned(),
        json!({ "type": "string", "enum": ["storyteller", "npc"] }),
    );
    properties.insert("npc_speech".to_owned(), npc_speech_schema());
    properties.insert("npc_beat_intent".to_owned(), npc_beat_intent_schema());
    properties.insert("scene_npcs".to_owned(), scene_npcs_schema());
    properties.insert(
        "visual_condition_updates".to_owned(),
        visual_condition_updates_schema(),
    );
    properties.insert("location".to_owned(), json!({ "type": "string" }));
    properties.insert("prompt_for_party".to_owned(), json!({ "type": "string" }));
    properties.insert("suggested_actions".to_owned(), suggested_actions_schema());
    properties.insert("seat_asks".to_owned(), seat_asks_schema());
    properties.insert(
        "story_lead_update".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert("lead_update".to_owned(), lead_update_schema());
    properties.insert(
        "time_advance_minutes".to_owned(),
        json!({ "type": "integer" }),
    );
    properties.insert(
        "weather_update".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert(
        "active_obstacle_key".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, { "type": "string" }] }),
    );
    properties.insert(
        "spine_delta".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, spine_delta_schema()] }),
    );
    properties.insert(
        "fact_deltas".to_owned(),
        json!({ "type": "array", "items": turn_fact_delta_schema() }),
    );
    properties.insert(
        "clock_deltas".to_owned(),
        json!({ "type": "array", "items": turn_clock_delta_schema() }),
    );
    properties.insert(
        "music_mood".to_owned(),
        json!({ "type": "string", "enum": moods }),
    );
    properties.insert(
        "camera_shot".to_owned(),
        json!({ "type": "string", "enum": shots }),
    );
    properties.insert(
        "render_scene_plate".to_owned(),
        json!({ "type": "boolean" }),
    );
    properties.insert(
        "scene_visual_prompt".to_owned(),
        json!({ "type": "string" }),
    );
    properties.insert("roll_request".to_owned(), roll_request_schema());
    properties.insert(
        "magic_action".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, narrative_magic_action_schema()] }),
    );
    properties.insert("inventory_changes".to_owned(), inventory_changes_schema());
    properties.insert(
        "combat_trigger".to_owned(),
        json!({
            "anyOf": [
                { "type": "null" },
                {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["preset", "scene", "title"],
                    "properties": {
                        "preset": { "type": "string", "enum": battle_presets },
                        "scene": { "type": "string", "enum": battle_scenes },
                        "title": { "type": "string" }
                    }
                }
            ]
        }),
    );
    properties.insert("spatial_update".to_owned(), spatial_update_schema());
    properties.insert(
        "discoveries".to_owned(),
        json!({ "type": "array", "items": place_discovery_schema() }),
    );
    properties.insert(
        "place_mutations".to_owned(),
        json!({ "type": "array", "items": place_mutation_schema() }),
    );
    properties.insert(
        "arrival_mode".to_owned(),
        json!({ "type": "string", "enum": ["none", "voluntary", "forced"] }),
    );
    properties.insert(
        "room_blueprint".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, room_blueprint_schema()] }),
    );
    properties.insert(
        "room_state_delta".to_owned(),
        json!({ "anyOf": [{ "type": "null" }, room_state_delta_schema()] }),
    );
    let required: Vec<Value> = properties
        .keys()
        .map(|key| Value::String(key.clone()))
        .collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": Value::Object(properties),
    })
}

fn inventory_changes_schema() -> Value {
    let item_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "qty"],
        "properties": {
            "name": { "type": "string", "minLength": 1 },
            "qty": { "type": "integer", "minimum": 1 }
        }
    });
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["hero_name", "coin_delta_cp", "add_items", "remove_items"],
            "properties": {
                "hero_name": { "type": "string", "minLength": 1 },
                "coin_delta_cp": { "type": "integer" },
                "add_items": { "type": "array", "items": item_schema },
                "remove_items": { "type": "array", "items": item_schema }
            }
        }
    })
}

fn npc_beat_intent_schema() -> Value {
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "speaker_id",
                    "addressee_id",
                    "communicative_goal",
                    "emotional_beat",
                    "granted_new_info"
                ],
                "properties": {
                    "speaker_id": { "type": "string" },
                    "addressee_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "communicative_goal": { "type": "string" },
                    "emotional_beat": { "type": "string" },
                    "granted_new_info": { "type": "array", "items": { "type": "string" } }
                }
            }
        ]
    })
}

fn turn_clock_delta_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["clock_id", "delta"],
        "properties": {
            "clock_id": { "type": "string" },
            "delta": { "type": "integer" }
        }
    })
}

fn turn_fact_delta_schema() -> Value {
    let kinds: Vec<&str> = FactKind::ALL.iter().map(|k| k.key()).collect();
    let statuses: Vec<&str> = EntityStatus::ALL.iter().map(|s| s.key()).collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "op",
            "kind",
            "text",
            "subject_id",
            "target_id",
            "status",
            "salience",
            "reason"
        ],
        "properties": {
            "op": {
                "type": "string",
                "enum": [
                    "assert_fact",
                    "resolve_fact",
                    "move_entity",
                    "set_entity_status",
                    "reveal_secret"
                ]
            },
            "kind": { "anyOf": [{ "type": "null" }, { "type": "string", "enum": kinds }] },
            "text": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "subject_id": { "type": "string" },
            "target_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "status": { "anyOf": [{ "type": "null" }, { "type": "string", "enum": statuses }] },
            "salience": { "anyOf": [{ "type": "null" }, { "type": "integer" }] },
            "reason": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
        }
    })
}

pub(in crate::narrative::turn_loop) fn emotion_shift_schema() -> Value {
    EMOTION_SHIFT_SCHEMA.clone()
}

fn build_emotion_shift_schema() -> Value {
    let tones: Vec<&str> = EmotionalTone::ALL.iter().map(|t| t.key()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "primary_emotion",
                    "intensity",
                    "underlying_feeling",
                    "triggered_by",
                    "rapport_delta",
                    "hero_feeling"
                ],
                "properties": {
                    "primary_emotion": { "type": "string", "enum": tones },
                    "intensity": { "type": "integer" },
                    "underlying_feeling": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "triggered_by": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "rapport_delta": { "type": "integer" },
                    "hero_feeling": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
                }
            }
        ]
    })
}

fn npc_speech_schema() -> Value {
    let genders = ["female", "male", "neutral"];
    let ages = ["child", "adult", "elder"];
    let deliveries: Vec<&str> = VoiceDelivery::ALL.iter().map(|d| d.as_str()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "speaker",
                    "line",
                    "voice_gender",
                    "voice_age",
                    "delivery",
                    "spoken_performance",
                    "emotion_shift",
                    "npc_knows",
                    "addressed_npc",
                    "private_to_acting_hero"
                ],
                "properties": {
                    "speaker": { "type": "string" },
                    "line": { "type": "string" },
                    "voice_gender": { "type": "string", "enum": genders },
                    "voice_age": { "type": "string", "enum": ages },
                    "delivery": { "type": "string", "enum": deliveries },
                    "spoken_performance": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "emotion_shift": emotion_shift_schema(),
                    "npc_knows": { "type": "array", "items": { "type": "string" } },
                    "addressed_npc": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "private_to_acting_hero": { "type": "boolean" }
                }
            }
        ]
    })
}

fn scene_npcs_schema() -> Value {
    let genders = ["female", "male", "neutral"];
    let ages = ["child", "adult", "elder"];
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "name",
                "look",
                "voice_gender",
                "voice_age",
                "stage_layer",
                "damage_state",
                "replaces_name",
                "visual_condition"
            ],
            "properties": {
                "name": { "type": "string" },
                "look": { "type": "string" },
                "voice_gender": { "type": "string", "enum": genders },
                "voice_age": { "type": "string", "enum": ages },
                "stage_layer": { "type": "string", "enum": ["foreground", "background"] },
                "damage_state": { "type": "string", "enum": ["none", "light", "heavy"] },
                "replaces_name": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                "visual_condition": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
            }
        }
    })
}

fn visual_condition_updates_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["target_type", "seat", "name", "condition"],
            "properties": {
                "target_type": { "type": "string", "enum": ["hero", "npc"] },
                "seat": { "anyOf": [{ "type": "null" }, { "type": "integer" }] },
                "name": { "type": "string" },
                "condition": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
            }
        }
    })
}

pub(in crate::narrative::turn_loop) fn suggested_actions_schema() -> Value {
    SUGGESTED_ACTIONS_SCHEMA.clone()
}

fn build_suggested_actions_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["label", "line"],
            "properties": {
                "label": { "type": "string" },
                "line": { "type": "string" }
            }
        }
    })
}

fn seat_asks_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["seat", "prompt", "suggested_actions"],
            "properties": {
                "seat": { "type": "integer" },
                "prompt": { "type": "string" },
                "suggested_actions": suggested_actions_schema()
            }
        }
    })
}

fn lead_update_schema() -> Value {
    let lead_scopes: Vec<&str> = LeadScope::ALL.iter().map(|s| s.key()).collect();
    let lead_actions: Vec<&str> = LeadAction::ALL.iter().map(|a| a.key()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["scope", "action", "lead_key", "title", "summary"],
                "properties": {
                    "scope": { "type": "string", "enum": lead_scopes },
                    "action": { "type": "string", "enum": lead_actions },
                    "lead_key": { "type": "string" },
                    "title": { "type": "string" },
                    "summary": { "type": "string" }
                }
            }
        ]
    })
}

fn roll_request_schema() -> Value {
    let abilities: Vec<&str> = Ability::ALL.iter().map(|ability| ability.key()).collect();
    let skills: Vec<&str> = Skill::ALL.iter().map(|skill| skill.key()).collect();
    json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "seat",
                    "kind",
                    "ability",
                    "skill",
                    "dc_or_ac",
                    "label",
                    "target_name",
                    "weapon_name",
                    "damage_dice"
                ],
                "properties": {
                    "seat": { "type": "integer" },
                    "kind": {
                        "type": "string",
                        "enum": [
                            "ability_check",
                            "skill_check",
                            "saving_throw",
                            "attack_roll"
                        ]
                    },
                    "ability": { "type": "string", "enum": abilities },
                    "skill": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": skills }
                        ]
                    },
                    "dc_or_ac": { "type": "integer" },
                    "label": { "type": "string" },
                    "target_name": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "weapon_name": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "damage_dice": {
                        "description": "For an Unarmed Strike set damage_dice to null or \"1d1\".",
                        "anyOf": [{ "type": "null" }, { "type": "string" }]
                    }
                }
            }
        ]
    })
}
