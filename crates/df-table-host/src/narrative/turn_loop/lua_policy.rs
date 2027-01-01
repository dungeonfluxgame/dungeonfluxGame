//! Hot-reloadable Lua policy invocation helpers (`prompt_policy.lua`, `turn_policy.lua`,
//! `journal_policy.lua`) with fail-safe Rust defaults.

use crate::narrative::MusicMood;
use crate::state::AppState;
use serde_json::Value;
use std::time::Duration;

use super::TURN_WATCHDOG_TIMEOUT;
use super::prompts::{NPC_DIALOGUE_INSTRUCTION, STORYTELLER_TURN_INSTRUCTION};
use super::speech_timing::effective_post_roll_settle_delay;

fn append_lua_addendum(base: &str, addendum: &str) -> String {
    let extra = addendum.trim();
    if extra.is_empty() {
        base.to_owned()
    } else {
        format!("{base}\n\n{extra}")
    }
}

fn prompt_policy_input_from_facts(
    facts: &Value,
    active_place_id: &str,
) -> df_roleplay_script::PromptPolicyInput {
    let location_id = facts
        .get("current_place")
        .and_then(|place| place.get("place_id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            facts
                .get("current_room")
                .and_then(|room| room.get("place_id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
        .or_else(|| {
            facts
                .get("active_place_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
        .or_else(|| {
            facts
                .get("place_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
        .unwrap_or(active_place_id)
        .to_owned();
    let location_name = facts
        .get("current_place")
        .and_then(|place| place.get("place_name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            facts
                .get("adventure")
                .and_then(|adv| adv.get("location"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
        })
        .or_else(|| {
            facts
                .get("room")
                .and_then(|room| room.get("place_name"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
        })
        .or_else(|| {
            facts
                .get("current_room")
                .and_then(|room| room.get("place_name"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
        })
        .or_else(|| facts.get("current_location").and_then(Value::as_str))
        .or_else(|| facts.get("location").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    let lighting_band = facts
        .get("world_time")
        .and_then(|clock| clock.get("period"))
        .and_then(Value::as_str)
        .or_else(|| {
            facts
                .get("world_clock")
                .and_then(|clock| clock.get("period"))
                .and_then(Value::as_str)
        })
        .or_else(|| facts.get("lighting_band").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    let weather = facts
        .get("world_time")
        .and_then(|clock| clock.get("weather"))
        .and_then(Value::as_str)
        .or_else(|| {
            facts
                .get("world_clock")
                .and_then(|clock| clock.get("weather"))
                .and_then(Value::as_str)
        })
        .or_else(|| facts.get("weather").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    let is_indoor = facts
        .get("is_indoor")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_admin = facts
        .get("incoming_action")
        .and_then(|action| action.get("is_admin_override"))
        .and_then(Value::as_bool)
        .or_else(|| facts.get("is_admin_override").and_then(Value::as_bool))
        .or_else(|| {
            facts
                .get("incoming_action")
                .and_then(|action| action.get("kind"))
                .and_then(Value::as_str)
                .map(|kind| kind.eq_ignore_ascii_case("admin"))
        })
        .or_else(|| {
            facts
                .get("current_action")
                .and_then(|action| action.get("is_admin_override"))
                .and_then(Value::as_bool)
        })
        .or_else(|| {
            facts
                .get("current_action")
                .and_then(|action| action.get("kind"))
                .and_then(Value::as_str)
                .map(|kind| kind.eq_ignore_ascii_case("admin"))
        })
        .unwrap_or(false);
    let music_mood = facts
        .get("music_mood")
        .and_then(Value::as_str)
        .or_else(|| facts.get("last_music_mood").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    let active_speaker = facts
        .get("npc_speaker")
        .and_then(Value::as_str)
        .or_else(|| {
            facts
                .get("npc")
                .and_then(|npc| npc.get("name"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned);
    let departed_npcs = facts
        .get("departed_npcs")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let is_continuing_beat = facts
        .get("adventure")
        .and_then(|adv| adv.get("turn_number"))
        .and_then(Value::as_u64)
        .or_else(|| facts.get("turn_number").and_then(Value::as_u64))
        .is_some_and(|turn| turn > 1);
    let is_storyteller_clarification = facts
        .get("incoming_action")
        .and_then(|action| action.get("is_storyteller_clarification"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    df_roleplay_script::PromptPolicyInput {
        location_id,
        location_name,
        lighting_band,
        weather,
        is_indoor,
        is_admin,
        music_mood,
        active_speaker,
        departed_npcs,
        is_continuing_beat,
        is_storyteller_clarification,
    }
}

/// Evaluates `director.decide_dialogue_routing` via Lua (with a minimal Rust fallback when Lua is
/// inactive) to determine whether a player message is a direct Storyteller clarification /
/// world-knowledge question (`BL-27`).
pub(super) fn decide_dialogue_routing_for_turn(
    app: &AppState,
    is_admin_override: bool,
    action_kind: &str,
    action_text: &str,
    target_npc: Option<&str>,
    target_is_present: bool,
    present_npc_count: usize,
    pacing_directive: &str,
) -> df_roleplay_script::DialogueRoutingDecision {
    let input = df_roleplay_script::DialogueRoutingInput {
        is_admin_override,
        action_kind: action_kind.to_owned(),
        target_npc: target_npc.map(str::to_owned),
        target_is_present,
        present_npc_count,
        pacing_directive: pacing_directive.to_owned(),
        action_text: action_text.to_owned(),
    };
    if let Some(decision) = app
        .narrative()
        .lua_runtime()
        .decide_dialogue_routing(&input)
    {
        return decision;
    }
    let lower = action_text.trim().to_ascii_lowercase();
    let is_clarification = !is_admin_override
        && (lower.starts_with("/dm ")
            || lower.starts_with("/ooc ")
            || lower.starts_with("dm:")
            || lower.starts_with("storyteller:")
            || lower.starts_with("storyteller,")
            || lower.starts_with("what is a ")
            || lower.starts_with("what is an ")
            || lower.starts_with("what's a ")
            || lower.starts_with("what's an ")
            || lower.starts_with("what is happening")
            || lower.starts_with("what's happening")
            || lower.starts_with("explain "));
    if is_clarification {
        return df_roleplay_script::DialogueRoutingDecision {
            mode: "storyteller_clarification".to_owned(),
            use_direct_fast_path: false,
            is_ambiguous_group: false,
            suppress_dm_narration: false,
            clock_advance_minutes: 0,
            max_speculative_npcs: 0,
            max_exchange_beats: 0,
            is_storyteller_clarification: true,
        };
    }
    df_roleplay_script::DialogueRoutingDecision::default()
}
/// Evaluates `prompt_policy.lua` against `facts` and returns the Storyteller system instructions
/// with any non-empty Lua addendum appended.
pub(super) fn storyteller_instructions_with_lua_policy(
    app: &AppState,
    facts: &Value,
    active_place_id: &str,
) -> String {
    let input = prompt_policy_input_from_facts(facts, active_place_id);
    app.narrative()
        .lua_runtime()
        .eval_prompt_policy(Some(app), &input)
        .map_or_else(
            || STORYTELLER_TURN_INSTRUCTION.clone(),
            |policy| {
                append_lua_addendum(&STORYTELLER_TURN_INSTRUCTION, &policy.storyteller_addendum)
            },
        )
}

/// Evaluates `prompt_policy.lua` against Pass-2 NPC `facts` and returns the NPC dialogue system
/// instructions with any non-empty Lua addendum appended.
pub(super) fn npc_dialogue_instructions_with_lua_policy(app: &AppState, facts: &Value) -> String {
    let input = prompt_policy_input_from_facts(facts, "");
    app.narrative()
        .lua_runtime()
        .eval_prompt_policy(Some(app), &input)
        .map_or_else(
            || NPC_DIALOGUE_INSTRUCTION.clone(),
            |policy| append_lua_addendum(&NPC_DIALOGUE_INSTRUCTION, &policy.npc_dialogue_addendum),
        )
}

/// Evaluates `prompt_policy.lua` for an NPC-to-NPC exchange escalation directive, falling back to
/// the danger/combat default when active danger is present.
pub(super) fn exchange_escalation_directive_with_lua_policy(
    app: &AppState,
    active_place_id: &str,
    location_name: &str,
    music_mood: MusicMood,
    speaker: &str,
) -> Option<String> {
    app.narrative()
        .lua_runtime()
        .eval_prompt_policy(
            Some(app),
            &df_roleplay_script::PromptPolicyInput {
                location_id: active_place_id.to_owned(),
                location_name: location_name.to_owned(),
                music_mood: music_mood.key().to_owned(),
                active_speaker: Some(speaker.to_owned()),
                ..df_roleplay_script::PromptPolicyInput::default()
            },
        )
        .map(|policy| policy.exchange_escalation_directive.trim().to_owned())
        .filter(|directive| !directive.is_empty())
        .or_else(|| {
            matches!(music_mood, MusicMood::Danger | MusicMood::CombatStart).then(|| {
                "ACTIVE DANGER/ASSAULT: escalate real tabletop stakes right now (grab an improvised defensive object, shout for the town watch, bar the door, shelter behind cover, or retreat to safety) — NEVER loop on minor dropped props or repeat calm small talk."
                    .to_owned()
            })
        })
}

/// Evaluates `turn_policy.lua` for the given input.
pub(super) fn eval_turn_policy(
    app: &AppState,
    input: &df_roleplay_script::TurnPolicyInput,
) -> Option<df_roleplay_script::TurnPolicyOutput> {
    app.narrative()
        .lua_runtime()
        .eval_turn_policy(Some(app), input)
}

/// Evaluates `turn_policy.lua` for the per-turn watchdog timeout, falling back to
/// [`TURN_WATCHDOG_TIMEOUT`].
pub(super) fn turn_watchdog_timeout_with_lua_policy(app: &AppState) -> Duration {
    eval_turn_policy(app, &df_roleplay_script::TurnPolicyInput::default())
        .map(|policy| policy.turn_watchdog_timeout_secs)
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs)
        .unwrap_or(TURN_WATCHDOG_TIMEOUT)
}

/// Evaluates `turn_policy.lua` for the post-roll dice-settle delay, falling back to
/// [`effective_post_roll_settle_delay`].
pub(super) fn post_roll_settle_delay_with_lua_policy(
    app: &AppState,
    music_mood: MusicMood,
    speech_playing: bool,
) -> Duration {
    eval_turn_policy(
        app,
        &df_roleplay_script::TurnPolicyInput {
            has_roll: true,
            music_mood: music_mood.key().to_owned(),
            speech_playing,
            ..df_roleplay_script::TurnPolicyInput::default()
        },
    )
    .map_or_else(
        || effective_post_roll_settle_delay(speech_playing),
        |policy| Duration::from_millis(policy.post_roll_settle_delay_ms),
    )
}

/// Evaluates `journal_policy.lua` with fail-safe defaults.
pub(super) fn eval_journal_policy(app: &AppState) -> df_roleplay_script::JournalPolicyOutput {
    app.narrative()
        .lua_runtime()
        .eval_journal_policy(Some(app))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::prompt_policy_input_from_facts;
    use serde_json::json;

    #[test]
    fn prompt_policy_input_reads_nested_pass1_facts() {
        let facts = json!({
            "world_time": {
                "period": "dusk",
                "weather": "cold drizzle"
            },
            "current_place": {
                "place_id": "tavern_hearth",
                "place_name": "The Lantern Hearth"
            },
            "adventure": {
                "location": "Fallback Name",
                "turn_number": 4
            },
            "incoming_action": {
                "kind": "talk",
                "is_admin_override": true
            }
        });
        let input = prompt_policy_input_from_facts(&facts, "fallback_id");
        assert_eq!(input.location_id, "tavern_hearth");
        assert_eq!(input.location_name, "The Lantern Hearth");
        assert_eq!(input.lighting_band, "dusk");
        assert_eq!(input.weather, "cold drizzle");
        assert!(input.is_admin);
        assert!(input.is_continuing_beat);
    }

    #[test]
    fn prompt_policy_input_reads_nested_pass2_facts() {
        let facts = json!({
            "npc": { "name": "Bram" },
            "room": { "place_name": "Cellar Vault" },
            "world_time": {
                "period": "midnight",
                "weather": "clear"
            },
            "current_action": {
                "kind": "admin"
            }
        });
        let input = prompt_policy_input_from_facts(&facts, "cellar_vault");
        assert_eq!(input.location_id, "cellar_vault");
        assert_eq!(input.location_name, "Cellar Vault");
        assert_eq!(input.lighting_band, "midnight");
        assert_eq!(input.weather, "clear");
        assert_eq!(input.active_speaker.as_deref(), Some("Bram"));
        assert!(input.is_admin);
        assert!(!input.is_continuing_beat);
    }

    #[test]
    fn prompt_policy_input_preserves_flat_key_fallbacks() {
        let facts = json!({
            "active_place_id": "market_square",
            "current_location": "Market Square",
            "world_clock": {
                "period": "morning",
                "weather": "foggy"
            },
            "is_admin_override": true,
            "turn_number": 2
        });
        let input = prompt_policy_input_from_facts(&facts, "");
        assert_eq!(input.location_id, "market_square");
        assert_eq!(input.location_name, "Market Square");
        assert_eq!(input.lighting_band, "morning");
        assert_eq!(input.weather, "foggy");
        assert!(input.is_admin);
        assert!(input.is_continuing_beat);
    }
}
