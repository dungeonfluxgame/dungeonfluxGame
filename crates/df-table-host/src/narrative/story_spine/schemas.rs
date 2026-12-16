//! Strict JSON Schemas for `StorytellerTurn::spine_delta`, `campaign_spine_bootstrap`,
//! and `location_town_dossier`.

use serde_json::{Value, json};

use df_narrative::StoryGenre;

use super::schedule::{CastScheduleRole, LocationLightingMode};
use super::types::{
    ActPhase, ActionOutcome, ActionTag, MilestoneStatus, NpcCanonStatus, NpcDisposition,
};

/// Strict OpenAI JSON Schema for `StorytellerTurn::spine_delta`.
#[must_use]
pub(crate) fn spine_delta_schema() -> Value {
    let phases: Vec<&str> = ActPhase::ALL.iter().map(|p| p.key()).collect();
    let milestone_statuses: Vec<&str> = MilestoneStatus::ALL.iter().map(|s| s.key()).collect();
    let npc_statuses: Vec<&str> = NpcCanonStatus::ALL.iter().map(|s| s.key()).collect();
    let dispositions: Vec<&str> = NpcDisposition::ALL.iter().map(|d| d.key()).collect();
    let outcomes: Vec<&str> = ActionOutcome::ALL.iter().map(|o| o.key()).collect();
    let tags: Vec<&str> = ActionTag::ALL.iter().map(|t| t.key()).collect();

    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "act_phase",
            "antagonist_clock_delta",
            "milestone_updates",
            "npc_updates",
            "hero_updates",
            "action_record",
            "world_move_injected"
        ],
        "properties": {
            "act_phase": {
                "anyOf": [
                    { "type": "null" },
                    { "type": "string", "enum": phases }
                ]
            },
            "antagonist_clock_delta": { "type": "integer", "enum": [-1, 0, 1] },
            "milestone_updates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "status"],
                    "properties": {
                        "id": { "type": "string" },
                        "status": { "type": "string", "enum": milestone_statuses }
                    }
                }
            },
            "npc_updates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "name",
                        "replaces_name",
                        "role",
                        "status",
                        "last_seen_place",
                        "attitude_toward_party",
                        "add_promise_or_debt",
                        "add_deed",
                        "key_fact",
                        "transition_reason"
                    ],
                    "properties": {
                        "name": { "type": "string" },
                        "replaces_name": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                        "role": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                        "status": { "type": "string", "enum": npc_statuses },
                        "last_seen_place": { "type": "string" },
                        "attitude_toward_party": { "type": "string", "enum": dispositions },
                        "add_promise_or_debt": {
                            "anyOf": [{ "type": "null" }, { "type": "string" }]
                        },
                        "add_deed": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                        "key_fact": { "type": "string" },
                        "transition_reason": {
                            "anyOf": [{ "type": "null" }, { "type": "string" }]
                        }
                    }
                }
            },
            "hero_updates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "seat",
                        "add_deed",
                        "add_promise_or_debt",
                        "add_reputation_tag"
                    ],
                    "properties": {
                        "seat": { "type": "integer" },
                        "add_deed": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                        "add_promise_or_debt": {
                            "anyOf": [{ "type": "null" }, { "type": "string" }]
                        },
                        "add_reputation_tag": {
                            "anyOf": [{ "type": "null" }, { "type": "string" }]
                        }
                    }
                }
            },
            "action_record": {
                "anyOf": [
                    { "type": "null" },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["actors", "summary", "outcome", "tags", "pinned"],
                        "properties": {
                            "actors": { "type": "array", "items": { "type": "string" } },
                            "summary": { "type": "string" },
                            "outcome": { "type": "string", "enum": outcomes },
                            "tags": {
                                "type": "array",
                                "items": { "type": "string", "enum": tags }
                            },
                            "pinned": { "type": "boolean" }
                        }
                    }
                ]
            },
            "world_move_injected": { "type": "boolean" }
        }
    })
}

/// Strict OpenAI JSON Schema for `campaign_spine_bootstrap`.
#[must_use]
pub(crate) fn campaign_spine_bootstrap_schema() -> Value {
    let genres: Vec<&str> = StoryGenre::ALL.iter().map(|g| g.key()).collect();
    let phases: Vec<&str> = ActPhase::ALL.iter().map(|p| p.key()).collect();
    let milestone_statuses: Vec<&str> = MilestoneStatus::ALL.iter().map(|s| s.key()).collect();
    let npc_statuses: Vec<&str> = NpcCanonStatus::ALL.iter().map(|s| s.key()).collect();
    let dispositions: Vec<&str> = NpcDisposition::ALL.iter().map(|d| d.key()).collect();
    let outcomes: Vec<&str> = ActionOutcome::ALL.iter().map(|o| o.key()).collect();
    let tags: Vec<&str> = ActionTag::ALL.iter().map(|t| t.key()).collect();
    let lighting_modes: Vec<&str> = LocationLightingMode::ALL.iter().map(|m| m.key()).collect();
    let cast_roles: Vec<&str> = CastScheduleRole::ALL.iter().map(|r| r.key()).collect();
    let optional_timestamp_schema = json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["day", "hour", "minute"],
                "properties": {
                    "day": { "type": "integer" },
                    "hour": { "type": "integer" },
                    "minute": { "type": "integer" }
                }
            }
        ]
    });

    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "campaign_title",
            "genre",
            "premise",
            "antagonist",
            "central_mystery",
            "stakes",
            "act_phase",
            "starting_clock",
            "milestones",
            "npc_canon",
            "initial_actions",
            "location_plans",
            "cast_schedule"
        ],
        "properties": {
            "campaign_title": { "type": "string" },
            "genre": { "type": "string", "enum": genres },
            "premise": { "type": "string" },
            "antagonist": {
                "type": "object",
                "additionalProperties": false,
                "required": ["name", "role_or_species", "goal", "method", "lair_location_hint"],
                "properties": {
                    "name": { "type": "string" },
                    "role_or_species": { "type": "string" },
                    "goal": { "type": "string" },
                    "method": { "type": "string" },
                    "lair_location_hint": { "type": "string" }
                }
            },
            "central_mystery": { "type": "string" },
            "stakes": { "type": "string" },
            "act_phase": { "type": "string", "enum": phases },
            "starting_clock": {
                "type": "object",
                "additionalProperties": false,
                "required": ["day", "hour", "minute", "weather"],
                "properties": {
                    "day": { "type": "integer" },
                    "hour": { "type": "integer" },
                    "minute": { "type": "integer" },
                    "weather": { "type": "string" }
                }
            },
            "milestones": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "id",
                        "title",
                        "situation",
                        "location_hint",
                        "lead_out",
                        "status"
                    ],
                    "properties": {
                        "id": { "type": "string" },
                        "title": { "type": "string" },
                        "situation": { "type": "string" },
                        "location_hint": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                        "lead_out": { "type": "string" },
                        "status": { "type": "string", "enum": milestone_statuses }
                    }
                }
            },
            "npc_canon": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "name",
                        "role",
                        "status",
                        "last_seen_place",
                        "attitude_toward_party",
                        "key_fact"
                    ],
                    "properties": {
                        "name": { "type": "string" },
                        "role": { "type": "string" },
                        "status": { "type": "string", "enum": npc_statuses },
                        "last_seen_place": { "type": "string" },
                        "attitude_toward_party": { "type": "string", "enum": dispositions },
                        "key_fact": { "type": "string" }
                    }
                }
            },
            "initial_actions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["place_name", "actors", "summary", "outcome", "tags", "pinned"],
                    "properties": {
                        "place_name": { "type": "string" },
                        "actors": { "type": "array", "items": { "type": "string" } },
                        "summary": { "type": "string" },
                        "outcome": { "type": "string", "enum": outcomes },
                        "tags": {
                            "type": "array",
                            "items": { "type": "string", "enum": tags }
                        },
                        "pinned": { "type": "boolean" }
                    }
                }
            },
            "location_plans": location_plans_schema(&lighting_modes),
            "cast_schedule": cast_schedule_schema(&cast_roles, optional_timestamp_schema)
        }
    })
}

/// Shared JSON Schema for `location_plans` arrays in bootstrap and town-dossier prompts.
fn location_plans_schema(lighting_modes: &[&str]) -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "location_id",
                "name",
                "style_anchor",
                "lighting_mode",
                "adjacent_locations",
                "povs"
            ],
            "properties": {
                "location_id": { "type": "string" },
                "name": { "type": "string" },
                "style_anchor": { "type": "string" },
                "lighting_mode": { "type": "string", "enum": lighting_modes },
                "adjacent_locations": { "type": "array", "items": { "type": "string" } },
                "povs": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["pov_id", "label", "camera_prompt", "framing_hint"],
                        "properties": {
                            "pov_id": { "type": "string" },
                            "label": { "type": "string" },
                            "camera_prompt": { "type": "string" },
                            "framing_hint": { "type": "string" }
                        }
                    }
                }
            }
        }
    })
}

/// Shared JSON Schema for `cast_schedule` arrays in bootstrap and town-dossier prompts.
fn cast_schedule_schema(cast_roles: &[&str], optional_timestamp_schema: Value) -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
                "actor_id",
                "display_name",
                "location_id",
                "preferred_pov",
                "from",
                "until",
                "activity",
                "departure_condition",
                "next_location_id",
                "role",
                "visual_brief"
            ],
            "properties": {
                "actor_id": { "type": "string" },
                "display_name": { "type": "string" },
                "location_id": { "type": "string" },
                "preferred_pov": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                "from": optional_timestamp_schema.clone(),
                "until": optional_timestamp_schema,
                "activity": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                "departure_condition": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                "next_location_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                "role": { "type": "string", "enum": cast_roles },
                "visual_brief": { "type": "string" }
            }
        }
    })
}

/// Strict JSON Schema for `location_town_dossier`.
pub(super) fn location_town_dossier_schema() -> Value {
    let lighting_modes = ["indoor_fixed", "outdoor_windowed"];
    let cast_roles = ["ally", "neutral", "rival", "boss", "antagonist"];
    let timestamp_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["day", "hour", "minute"],
        "properties": {
            "day": { "type": "integer", "minimum": 1 },
            "hour": { "type": "integer", "minimum": 0, "maximum": 23 },
            "minute": { "type": "integer", "minimum": 0, "maximum": 59 }
        }
    });
    let optional_timestamp_schema = json!({
        "anyOf": [{ "type": "null" }, timestamp_schema]
    });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["location_plans", "cast_schedule"],
        "properties": {
            "location_plans": location_plans_schema(&lighting_modes),
            "cast_schedule": cast_schedule_schema(&cast_roles, optional_timestamp_schema)
        }
    })
}
