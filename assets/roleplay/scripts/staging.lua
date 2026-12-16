-- Storybook stage composition for DungeonFlux roleplay scenes.
-- Computes deterministic figure placement, facing, scale, layering, and mood/talking frames
-- from live-editable tunables in `config.lua`. Pure Lua 5.4, sandbox-safe.

local config = require("config")

local M = {}

--- Build a lookup set from an array of ready emotion keys.
local function build_ready_set(ready_emotions)
    local set = {}
    if type(ready_emotions) ~= "table" then
        return set
    end
    for i = 1, #ready_emotions do
        local key = ready_emotions[i]
        if type(key) == "string" and key ~= "" then
            set[key] = true
        end
    end
    return set
end

--- Compute a non-negative integer speech beat for frame indexing.
local function normalize_beat(speech_beat)
    local n = tonumber(speech_beat)
    if n == nil or n < 0 then
        return 0
    end
    return math.floor(n)
end

--- Distribute `count` actors evenly inside `[min_x, max_x]`.
--- A single actor on a side anchors at the midpoint of that side's band.
function M.compute_slot_x(slot_index, count, min_x, max_x)
    if count <= 1 then
        return (min_x + max_x) * 0.5
    end
    local t = (slot_index - 1) / (count - 1)
    return min_x + (max_x - min_x) * t
end

--- Resolve `{ use_talking, mood_key, frame_index }` for one actor.
function M.resolve_mood(actor)
    local speaking = actor.speaking == true
    local has_talking = actor.has_talking_frames == true
    local beat = normalize_beat(actor.speech_beat)

    if speaking and has_talking then
        local count = config.talking_frame_count or 3
        return true, "talking", beat % count
    end

    local idle_count = config.idle_frame_count or 3
    local frame_index = beat % idle_count
    local ready = build_ready_set(actor.ready_emotions)
    local dominant = actor.dominant_emotion

    if type(dominant) == "string" and dominant ~= "" and ready[dominant] then
        return false, dominant, frame_index
    end

    local fallback = nil
    if type(dominant) == "string" and dominant ~= "" then
        fallback = config.emotion_fallbacks[dominant]
    end
    local mood_key = fallback or config.default_emotion or "joy"
    return false, mood_key, frame_index
end

--- Compose the storybook stage figure list for the current scene.
---
--- @param input table `{ location_id, pov_id, actors = { ... } }`
--- @return table `{ location_id, pov_id, figures = { ... } }`
function M.compose_storybook_stage(input)
    input = input or {}
    local actors = type(input.actors) == "table" and input.actors or {}
    local total = #actors

    local location_id = type(input.location_id) == "string" and input.location_id or ""
    local pov_id = (type(input.pov_id) == "string" and input.pov_id ~= "")
        and input.pov_id
        or config.default_pov

    if total == 0 then
        return {
            location_id = location_id,
            pov_id = pov_id,
            figures = {},
        }
    end

    -- Count heroes and NPCs so each side can be evenly spaced within its band.
    local hero_count = 0
    local npc_count = 0
    for i = 1, total do
        if actors[i].is_party_hero == true then
            hero_count = hero_count + 1
        else
            npc_count = npc_count + 1
        end
    end

    local hero_slot = 0
    local npc_slot = 0
    local figures = {}

    for idx = 1, total do
        local actor = actors[idx]
        local is_hero = actor.is_party_hero == true
        local speaking = actor.speaking == true
        local use_talking, mood_key, frame_index = M.resolve_mood(actor)

        local x_percent
        local facing
        if total == 1 then
            x_percent = config.single_actor_x
            facing = "right"
        elseif is_hero then
            hero_slot = hero_slot + 1
            x_percent = M.compute_slot_x(hero_slot, hero_count, config.hero_x_min, config.hero_x_max)
            facing = "right"
        else
            npc_slot = npc_slot + 1
            x_percent = M.compute_slot_x(npc_slot, npc_count, config.npc_x_min, config.npc_x_max)
            facing = "left"
        end

        local scale = speaking and config.speaker_scale or config.listener_scale
        local z_index = speaking and (config.speaker_z_base + idx) or (config.listener_z_base + idx)

        figures[idx] = {
            actor_key = type(actor.actor_key) == "string" and actor.actor_key or "",
            display_name = type(actor.display_name) == "string" and actor.display_name or "",
            mood_key = mood_key,
            use_talking = use_talking,
            frame_index = frame_index,
            speaking = speaking,
            facing = facing,
            x_percent = x_percent,
            y_percent = config.stage_y_percent,
            scale = scale,
            z_index = z_index,
        }
    end

    return {
        location_id = location_id,
        pov_id = pov_id,
        figures = figures,
    }
end

--- Assemble the ordered visible cast (`party` + active `npcs`) for stage composition.
---
--- When `active_speaker` is a non-empty string, marks only that actor as `speaking = true`
--- and optionally updates their `speech_beat` for talking-frame cycling.
---
--- @param party table|nil List of party actor views from `rp.party()`.
--- @param npcs table|nil List of NPC actor views from `rp.npcs()`.
--- @param active_set table|nil Lookup set `{ [actor_key] = true }` of active NPCs here.
--- @param active_speaker string|nil Optional actor_key currently speaking.
--- @param speech_beat number|nil Optional speech beat override for the active speaker.
--- @return table actors Ordered list of actor inputs for `compose_storybook_stage`.
--- @return table actor_by_key Map of `actor_key -> actor` for pose/fallback lookup.
function M.build_visible_cast(party, npcs, active_set, active_speaker, speech_beat)
    local actors = {}
    local actor_by_key = {}
    local has_speaker_override = type(active_speaker) == "string" and active_speaker ~= ""
    local beat_override = speech_beat ~= nil and normalize_beat(speech_beat) or nil

    local function push_actor(src, force_hero)
        if type(src) ~= "table" or type(src.actor_key) ~= "string" or src.actor_key == "" then
            return
        end
        if actor_by_key[src.actor_key] ~= nil then
            return
        end

        local speaking = src.speaking == true
        local beat = normalize_beat(src.speech_beat)
        if has_speaker_override then
            speaking = (src.actor_key == active_speaker)
            if speaking and beat_override ~= nil then
                beat = beat_override
            end
        end

        local entry = {
            actor_key = src.actor_key,
            display_name = type(src.display_name) == "string" and src.display_name or src.actor_key,
            dominant_emotion = type(src.dominant_emotion) == "string" and src.dominant_emotion or "",
            speaking = speaking,
            speech_beat = beat,
            is_party_hero = force_hero or (src.is_party_hero == true),
            ready_emotions = src.ready_emotions,
            has_talking_frames = src.has_talking_frames == true,
            fallback_picture = src.fallback_picture,
            role = src.role,
        }
        actors[#actors + 1] = entry
        actor_by_key[entry.actor_key] = entry
    end

    if type(party) == "table" then
        for i = 1, #party do
            push_actor(party[i], true)
        end
    end

    if type(npcs) == "table" then
        for i = 1, #npcs do
            local npc = npcs[i]
            if type(npc) == "table" and type(npc.actor_key) == "string" then
                if active_set == nil or active_set[npc.actor_key] == true then
                    push_actor(npc, false)
                end
            end
        end
    end

    return actors, actor_by_key
end

return M
