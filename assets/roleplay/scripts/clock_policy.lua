-- Hot-reloadable world-clock dilation, lighting cues, weather plate cues, and NPC circadian
-- feeling policy for DungeonFlux roleplay scenes.
-- Pure Lua 5.4, sandbox-safe (no io/os/debug). Edits take effect live with zero Rust recompile.

local config = require("config")
local util = require("util")

local M = {}

local VALID_PERIODS = {
    dawn = true,
    morning = true,
    midday = true,
    afternoon = true,
    dusk = true,
    evening = true,
    night = true,
    midnight = true,
}

local PLATE_LIGHTING_CUES = {
    dawn = "early dawn pale blue-gold horizon light, long cool shadows, lingering dew",
    morning = "crisp morning sunlight at a low angle, cool clear air",
    midday = "bright high overhead daylight, short crisp shadows",
    afternoon = "warm slanted afternoon sunlight, rich amber highlights",
    dusk = "low golden-crimson twilight dusk, street lanterns just being lit",
    evening = "deep indigo evening twilight, warm oil-lantern and hearth glow dominating",
    night = "dark night sky outside, dim moonlight with localized warm torch and lantern pools",
    midnight = "pitch-dark midnight outside, stark shadow and flickering lantern light only",
}

local DEFAULT_CIRCADIAN_FEELINGS = {
    dawn = {
        energy = "waking",
        feeling = "groggy, quiet, shaking off sleep over early chores",
        storyteller_cue = "NPCs are just waking: voices are softer, movements unhurried, and some are still opening shutters or brewing tea.",
    },
    morning = {
        energy = "fresh",
        feeling = "alert, brisk, focused on morning trade and tasks",
        storyteller_cue = "NPCs are crisp, alert, and busy with morning deliveries, errands, and opening routines.",
    },
    midday = {
        energy = "peak",
        feeling = "active, bustling, direct in the midday rush",
        storyteller_cue = "NPCs are at peak energy, direct and lively amidst midday crowds.",
    },
    afternoon = {
        energy = "steady",
        feeling = "warm, settled into routine, starting to feel the long shift",
        storyteller_cue = "NPCs are steady and pragmatic, though the afternoon shift is starting to show in their shoulders.",
    },
    dusk = {
        energy = "weary",
        feeling = "fatigued and watchful as lanterns are lit",
        storyteller_cue = "NPCs are tired and watchful as shadows lengthen, ready to bolt doors or head for a warm hearth.",
    },
    evening = {
        energy = "winding_down",
        feeling = "tired, weary after a long day, eager to close up and rest",
        storyteller_cue = "NPCs are visibly tired in the evening: yawning, wiping down counters, packing stalls, and less patient with long detours.",
    },
    night = {
        energy = "exhausted_or_guarded",
        feeling = "drowsy, hushed, reluctant to be disturbed or tense in the dark",
        storyteller_cue = "NPCs still awake at night are either drowsy and curt at being woken, or tense and guarded in the lamplight.",
    },
}

local VIGILANT_ROLES = {
    antagonist = true,
    boss = true,
    guard = true,
    rival = true,
}

--- Derive canonical 8-band `DayPeriod` from an hour (`0..=23`, modulo 24).
function M.period_from_hour(hour)
    local h = util.to_non_negative_int(hour) % 24
    if h >= 5 and h <= 6 then
        return "dawn"
    elseif h >= 7 and h <= 11 then
        return "morning"
    elseif h >= 12 and h <= 13 then
        return "midday"
    elseif h >= 14 and h <= 16 then
        return "afternoon"
    elseif h >= 17 and h <= 19 then
        return "dusk"
    elseif h >= 20 and h <= 21 then
        return "evening"
    elseif h == 0 then
        return "midnight"
    else
        return "night"
    end
end

--- Compute role-adjusted time-of-day feeling summary (matching `WorldClock::npc_feeling_for_role`).
local function resolve_role_feeling(period, role)
    local normalized_role = util.lower_str(util.trim(role))
    local vigilant = VIGILANT_ROLES[normalized_role] == true

    if period == "dawn" then
        return "groggy, just starting the day"
    elseif period == "morning" then
        return "alert, brisk, focused on morning duties"
    elseif period == "midday" then
        return "energetic, busy in the midday pace"
    elseif period == "afternoon" then
        return "steady, slightly worn from the day's work"
    elseif period == "dusk" then
        return vigilant and "watchful, composed as dusk settles"
            or "tired, glancing toward home as lanterns come on"
    elseif period == "evening" then
        return vigilant and "composed and calculating while locals wind down"
            or "visibly tired after a long day, ready to close up and rest"
    else
        return vigilant and "alert, guarded, operating quietly in the dark"
            or "drowsy, hushed, irritable if kept awake"
    end
end

--- Evaluate world-clock dilation, lighting cues, weather plate cue, and NPC circadian feelings.
---
--- @param input table|nil `{ hour, minute, period, weather, role }`
--- @return table `{ game_minutes_per_real_minute, max_time_advance_min, period, plate_lighting_cue, weather_plate_cue, time_dilation_label, npc_energy, npc_baseline_feeling, npc_storyteller_cue, npc_role_feeling }`
function M.eval_world_clock_policy(input)
    input = util.as_table(input)

    local requested_period = util.lower_str(util.trim(input.period))
    local period = VALID_PERIODS[requested_period] and requested_period
        or M.period_from_hour(input.hour)

    local circadian_key = (period == "midnight") and "night" or period
    local configured_feelings = util.as_table(config.npc_time_of_day_feelings)
    local configured_entry = util.as_table(configured_feelings[circadian_key])
    local fallback_entry = DEFAULT_CIRCADIAN_FEELINGS[circadian_key] or DEFAULT_CIRCADIAN_FEELINGS.morning

    local weather_key = util.lower_str(util.trim(input.weather))
    local weather_preset = util.as_table(config.weather_presets)[weather_key]
    local weather_plate_cue = nil
    if type(weather_preset) == "table" and util.non_empty(weather_preset.plate_cue) then
        weather_plate_cue = weather_preset.plate_cue
    end

    local dilation_cfg = util.as_table(config.world_clock_dilation)
    local pace_mode = util.lower_str(util.trim(input.pace_mode))
    local rate = tonumber(config.world_clock_game_minutes_per_real_minute) or 6.0
    local dilation_label = util.non_empty_or(
        config.time_dilation_label,
        "1 in-game hour = 10 real-time minutes (6x realtime)"
    )
    if pace_mode == "heavy_interaction" then
        rate = tonumber(dilation_cfg.heavy_interaction_game_mins_per_real_min) or 2.0
        dilation_label = "1 in-game hour = 30 real-time minutes (heavy interaction)"
    elseif pace_mode == "high_pace" then
        rate = tonumber(dilation_cfg.high_pace_game_mins_per_real_min) or 4.0
        dilation_label = "1 in-game hour = 15 real-time minutes (high pace)"
    end

    return {
        game_minutes_per_real_minute = rate,
        max_time_advance_min = util.to_non_negative_int(config.max_time_advance_min or 480),
        period = period,
        plate_lighting_cue = PLATE_LIGHTING_CUES[period] or PLATE_LIGHTING_CUES.morning,
        weather_plate_cue = weather_plate_cue,
        time_dilation_label = dilation_label,
        npc_energy = util.non_empty_or(configured_entry.energy, fallback_entry.energy),
        npc_baseline_feeling = util.non_empty_or(configured_entry.feeling, fallback_entry.feeling),
        npc_storyteller_cue = util.non_empty_or(
            configured_entry.storyteller_cue,
            fallback_entry.storyteller_cue
        ),
        npc_role_feeling = resolve_role_feeling(period, input.role),
    }
end

return M
