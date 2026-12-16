-- Hot-reloadable turn-loop, exchange pacing, settle-delay, and roll-UX policy.
-- Pure Lua 5.4, sandbox-safe (no io/os/debug). Edits take effect live with zero Rust recompile.

local M = {}

local DEFAULT_CARD_HISTORY_WINDOW = 15
local DEFAULT_TURN_WATCHDOG_TIMEOUT_SECS = 120
local DEFAULT_ROLL_NEEDS_INTENT_TEMPLATE =
    "Say what you're trying to learn or do in Act first (or include what you're checking), and the Storyteller will call for the {check}."

local function is_danger_mood(mood)
    if type(mood) ~= "string" then
        return false
    end
    local lower = string.lower(mood)
    return lower == "danger" or lower == "combat_start"
end

--- Evaluate turn-loop, exchange-beat, narration-suppression, travel-speech, and roll-UX policies.
---
--- @param ctx table|nil `{ has_roll, music_mood, speech_playing, is_admin, is_escalated, has_world_move, has_fact_deltas, has_lead_update, has_room_changes, location_changed, is_composition, speaker_was_in_departure_scene, has_substantive_beat, card_history_window }`
--- @return table `{ max_exchange_beats, pre_unlock_exchange_beats, post_roll_settle_delay_ms, allow_suppress_dm_narration, preserve_travel_speech, card_history_window, turn_watchdog_timeout_secs, roll_needs_intent_template }`
function M.evaluate_turn_policy(ctx)
    ctx = type(ctx) == "table" and ctx or {}

    local has_roll = ctx.has_roll == true
    local speech_playing = ctx.speech_playing == true
    local in_danger = is_danger_mood(ctx.music_mood)

    local max_exchange_beats = (has_roll or in_danger) and 1 or 3
    local pre_unlock_exchange_beats = (not speech_playing) or (max_exchange_beats <= 2)
    local post_roll_settle_delay_ms = speech_playing and 4500 or 1200

    local allow_suppress_dm_narration = not (
        ctx.is_escalated == true
        or ctx.has_world_move == true
        or ctx.has_fact_deltas == true
        or ctx.has_lead_update == true
        or ctx.has_room_changes == true
        or ctx.is_admin == true
    )

    local preserve_travel_speech = (ctx.is_composition == true)
        or (ctx.speaker_was_in_departure_scene == true)
        or (ctx.has_substantive_beat == true)

    local card_history_window = DEFAULT_CARD_HISTORY_WINDOW
    if type(ctx.card_history_window) == "number" and ctx.card_history_window >= 1 then
        card_history_window = math.floor(ctx.card_history_window)
    end

    return {
        max_exchange_beats = max_exchange_beats,
        pre_unlock_exchange_beats = pre_unlock_exchange_beats,
        post_roll_settle_delay_ms = post_roll_settle_delay_ms,
        allow_suppress_dm_narration = allow_suppress_dm_narration,
        preserve_travel_speech = preserve_travel_speech,
        card_history_window = card_history_window,
        turn_watchdog_timeout_secs = DEFAULT_TURN_WATCHDOG_TIMEOUT_SECS,
        roll_needs_intent_template = DEFAULT_ROLL_NEEDS_INTENT_TEMPLATE,
    }
end

return M
