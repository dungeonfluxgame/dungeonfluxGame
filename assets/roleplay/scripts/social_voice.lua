-- Hot-reloadable social disposition, portrait expression mapping, expressive TTS voice delivery,
-- and rapport clamping policy for DungeonFlux roleplay scenes.
-- Pure Lua 5.4, sandbox-safe (no io/os/debug). Edits take effect live with zero Rust recompile.

local config = require("config")
local util = require("util")

local M = {}

local VALID_DELIVERIES = {
    neutral = true,
    whisper = true,
    hushed = true,
    urgent = true,
    frightened = true,
    angry = true,
    shouting = true,
    warm = true,
    sarcastic = true,
    solemn = true,
    amused = true,
    weary = true,
}

local EMOTION_TO_EXPRESSION_KEY = {
    calm = "trust",
    warm = "affection",
    amused = "amusement",
    hopeful = "joy",
    guarded = "fear",
    anxious = "fear",
    frightened = "fear",
    weary = "sadness",
    grieving = "sadness",
    remorseful = "sadness",
    bitter = "irritation",
    angry = "irritation",
    furious = "irritation",
    awestruck = "surprise",
    conflicted = "embarrassment",
    defiant = "pride",
}

local EMOTION_TO_DEFAULT_DELIVERY = {
    calm = "neutral",
    warm = "warm",
    hopeful = "warm",
    amused = "amused",
    guarded = "hushed",
    awestruck = "hushed",
    conflicted = "hushed",
    weary = "weary",
    anxious = "urgent",
    frightened = "frightened",
    grieving = "solemn",
    remorseful = "solemn",
    bitter = "sarcastic",
    angry = "angry",
    defiant = "angry",
    furious = "shouting",
}

local function resolve_disposition(attitude, rapport, friendly_threshold)
    local key = util.lower_str(util.trim(attitude))
    if key == "friendly" then
        return (rapport >= friendly_threshold) and "allied" or "friendly"
    elseif key == "warm" then
        return "friendly"
    elseif key == "guarded" then
        return "wary"
    elseif key == "hostile" then
        return "hostile"
    end
    return "neutral"
end

local function resolve_narration_delivery_and_intensity(music_mood, expressive_tts)
    if not expressive_tts then
        return "neutral", nil
    end
    local mood = util.lower_str(util.trim(music_mood))
    if mood == "exploration" or mood == "mystery" then
        return "hushed", nil
    elseif mood == "tension" then
        return "urgent", 60
    elseif mood == "danger" or mood == "combat_start" then
        return "urgent", 70
    else
        -- calm, victory, or unspecified default
        return "warm", nil
    end
end

--- Evaluate NPC social disposition, portrait expression key, expressive TTS delivery/intensity,
--- Storyteller narration delivery/intensity, and clamped rapport delta.
---
--- @param input table|nil `{ attitude, rapport, primary_emotion, intensity, requested_delivery, music_mood, expressive_tts, raw_rapport_delta }`
--- @return table `{ disposition, expression_key, effective_delivery, intensity, narration_delivery, narration_intensity, clamped_rapport_delta, high_drama_intensity_floor }`
function M.eval_social_voice_policy(input)
    input = util.as_table(input)
    local cfg = util.as_table(config.social_voice)

    local high_drama_floor = util.clamp(
        util.to_non_negative_int(cfg.high_drama_intensity_floor or 65),
        0,
        100
    )
    local friendly_threshold = util.to_int(cfg.friendly_rapport_threshold or 45)
    local min_delta = util.to_int(cfg.min_rapport_delta or -100)
    local max_delta = util.to_int(cfg.max_rapport_delta or 100)

    local rapport = util.to_int(input.rapport)
    local disposition = resolve_disposition(input.attitude, rapport, friendly_threshold)

    local emotion = util.lower_str(util.trim(input.primary_emotion))
    local expression_key = EMOTION_TO_EXPRESSION_KEY[emotion] or "trust"

    local expressive_tts = input.expressive_tts == true
    local requested = util.lower_str(util.trim(input.requested_delivery))
    local base_intensity = util.clamp(util.to_non_negative_int(input.intensity), 0, 100)

    local effective_delivery = "neutral"
    local resolved_intensity = nil
    if expressive_tts then
        if VALID_DELIVERIES[requested] and requested ~= "neutral" then
            effective_delivery = requested
        elseif emotion ~= "" and emotion ~= "calm" then
            effective_delivery = EMOTION_TO_DEFAULT_DELIVERY[emotion] or "neutral"
        end

        if effective_delivery ~= "neutral" then
            resolved_intensity = math.max(base_intensity, high_drama_floor)
        elseif base_intensity > 0 then
            resolved_intensity = base_intensity
        end
    end

    local narration_delivery, narration_intensity =
        resolve_narration_delivery_and_intensity(input.music_mood, expressive_tts)

    local clamped_rapport_delta = util.clamp(util.to_int(input.raw_rapport_delta), min_delta, max_delta)

    return {
        disposition = disposition,
        expression_key = expression_key,
        effective_delivery = effective_delivery,
        intensity = resolved_intensity,
        narration_delivery = narration_delivery,
        narration_intensity = narration_intensity,
        clamped_rapport_delta = clamped_rapport_delta,
        high_drama_intensity_floor = high_drama_floor,
    }
end

return M
