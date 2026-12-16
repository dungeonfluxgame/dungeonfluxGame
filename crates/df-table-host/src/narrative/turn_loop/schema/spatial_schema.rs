//! Closed JSON schema definitions for spatial atlas updates, discoveries, and room blueprints.

use crate::world::atlas::{CompassDir, EdgeKind, PlaceKind, PlaceScale, ScreenPosition};
use serde_json::{Value, json};

pub(super) fn spatial_update_schema() -> Value {
    let place_kinds: Vec<&str> = PlaceKind::ALL.iter().map(|kind| kind.key()).collect();
    let place_scales: Vec<&str> = PlaceScale::ALL.iter().map(|scale| scale.key()).collect();
    let edge_kinds: Vec<&str> = EdgeKind::ALL.iter().map(|kind| kind.key()).collect();
    let compass_dirs: Vec<&str> = CompassDir::ALL.iter().map(|dir| dir.key()).collect();
    json!({
        "anyOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["stay"] }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action", "place_id", "edge_id"],
                "properties": {
                    "action": { "type": "string", "enum": ["move_to_known"] },
                    "place_id": { "type": "string" },
                    "edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "action",
                    "id",
                    "name",
                    "kind",
                    "scale",
                    "parent_id",
                    "edge_label",
                    "edge_kind",
                    "compass",
                    "summary"
                ],
                "properties": {
                    "action": { "type": "string", "enum": ["discover_and_move"] },
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": place_kinds },
                    "scale": { "type": "string", "enum": place_scales },
                    "parent_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "edge_label": { "type": "string" },
                    "edge_kind": { "type": "string", "enum": edge_kinds },
                    "compass": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": compass_dirs }
                        ]
                    },
                    "summary": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action", "target_place_id", "edge_id", "reason"],
                "properties": {
                    "action": { "type": "string", "enum": ["travel_blocked"] },
                    "target_place_id": { "type": "string" },
                    "edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
                    "reason": { "type": "string" }
                }
            }
        ]
    })
}

pub(super) fn place_discovery_schema() -> Value {
    let place_kinds: Vec<&str> = PlaceKind::ALL.iter().map(|kind| kind.key()).collect();
    let place_scales: Vec<&str> = PlaceScale::ALL.iter().map(|scale| scale.key()).collect();
    let edge_kinds: Vec<&str> = EdgeKind::ALL.iter().map(|kind| kind.key()).collect();
    let compass_dirs: Vec<&str> = CompassDir::ALL.iter().map(|dir| dir.key()).collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "id",
            "name",
            "kind",
            "scale",
            "parent_id",
            "from_place_id",
            "edge_label",
            "edge_kind",
            "compass",
            "visibility",
            "rumor_note"
        ],
        "properties": {
            "id": { "type": "string" },
            "name": { "type": "string" },
            "kind": { "type": "string", "enum": place_kinds },
            "scale": { "type": "string", "enum": place_scales },
            "parent_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "from_place_id": { "type": "string" },
            "edge_label": { "type": "string" },
            "edge_kind": { "type": "string", "enum": edge_kinds },
            "compass": {
                "anyOf": [
                    { "type": "null" },
                    { "type": "string", "enum": compass_dirs }
                ]
            },
            "visibility": { "type": "string", "enum": ["rumored", "seen"] },
            "rumor_note": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
        }
    })
}

pub(super) fn place_mutation_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "place_id",
            "mark_cleared",
            "plate_dirty",
            "add_hook",
            "remove_hook",
            "unlock_edge_id",
            "lock_edge_id",
            "lock_reason"
        ],
        "properties": {
            "place_id": { "type": "string" },
            "mark_cleared": { "type": "boolean" },
            "plate_dirty": { "type": "boolean" },
            "add_hook": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "remove_hook": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "unlock_edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "lock_edge_id": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
            "lock_reason": { "anyOf": [{ "type": "null" }, { "type": "string" }] }
        }
    })
}

pub(super) fn room_blueprint_schema() -> Value {
    let positions: Vec<&str> = ScreenPosition::ALL.iter().map(|pos| pos.key()).collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "architecture",
            "lighting",
            "palette",
            "entry_threshold",
            "zones"
        ],
        "properties": {
            "architecture": { "type": "string" },
            "lighting": { "type": "string" },
            "palette": { "type": "string" },
            "entry_threshold": { "type": "string" },
            "zones": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "name", "screen_position", "description"],
                    "properties": {
                        "id": { "type": "string" },
                        "name": { "type": "string" },
                        "screen_position": { "type": "string", "enum": positions },
                        "description": { "type": "string" }
                    }
                }
            }
        }
    })
}

pub(super) fn room_state_delta_schema() -> Value {
    let genders = ["female", "male", "neutral"];
    let ages = ["child", "adult", "elder"];
    let party_staging = json!({
        "anyOf": [
            { "type": "null" },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "entrance"],
                "properties": {
                    "kind": { "type": "string", "enum": ["threshold"] },
                    "entrance": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "zone_id", "posture"],
                "properties": {
                    "kind": { "type": "string", "enum": ["in_zone"] },
                    "zone_id": { "type": "string" },
                    "posture": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "description"],
                "properties": {
                    "kind": { "type": "string", "enum": ["forced_event"] },
                    "description": { "type": "string" }
                }
            }
        ]
    });
    let occupant_delta = json!({
        "anyOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "action",
                    "name",
                    "look",
                    "voice_gender",
                    "voice_age",
                    "zone_id",
                    "activity"
                ],
                "properties": {
                    "action": { "type": "string", "enum": ["upsert"] },
                    "name": { "type": "string" },
                    "look": { "type": "string" },
                    "voice_gender": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": genders }
                        ]
                    },
                    "voice_age": {
                        "anyOf": [
                            { "type": "null" },
                            { "type": "string", "enum": ages }
                        ]
                    },
                    "zone_id": { "type": "string" },
                    "activity": { "type": "string" }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["action", "name"],
                "properties": {
                    "action": { "type": "string", "enum": ["remove"] },
                    "name": { "type": "string" }
                }
            }
        ]
    });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "party_staging",
            "occupant_updates",
            "state_changes_added",
            "plate_dirty"
        ],
        "properties": {
            "party_staging": party_staging,
            "occupant_updates": {
                "type": "array",
                "items": occupant_delta
            },
            "state_changes_added": {
                "type": "array",
                "items": { "type": "string" }
            },
            "plate_dirty": { "type": "boolean" }
        }
    })
}
