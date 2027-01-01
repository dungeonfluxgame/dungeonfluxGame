-- Storybook stage composition for DungeonFlux roleplay scenes.
-- Computes deterministic figure placement, facing, scale, layering, and mood/talking frames
-- from live-editable tunables in `config.lua`. Pure Lua 5.4, sandbox-safe.

local config = require("config")
local util = require("util")

local M = {}

--- Whether floating name tags render on TV stage figures (driven by `config.show_stage_nameplates`,
--- default `false` so cutout figures stand cleanly without nameplates under/behind boots).
function M.show_stage_nameplates()
    return config.show_stage_nameplates == true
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

--- Pick a calm, scene-appropriate idle pose from `ready` (preferring calm Tier-2 sets when ready,
--- and falling back cleanly to Tier-1 `"joy"` frame 0 rather than returning an unready `"trust"`
--- key that leaves the sprite blank while Tier 2 is still generating, `BL-29`/`BL-39`).
local function pick_calm_idle(ready, _frame_index)
    for _, calm_key in ipairs({ "trust", "pride", "amusement" }) do
        if ready[calm_key] then
            return calm_key, 0
        end
    end
    if ready["joy"] then
        return "joy", 0
    end
    if ready["surprise"] then
        return "surprise", 0
    end
    return "trust", 0
end

--- Strong expressive emotions that should show their expressive pose even while speaking rather
--- than being flattened into generic `"talking"` (`BL-29`/`BL-39`).
local EXPRESSIVE_SPEAKING_MOODS = {
    irritation = true,
    anger = true,
    fear = true,
    sadness = true,
    surprise = true,
    amusement = true,
    disgust = true,
    embarrassment = true,
    affection = true,
    pride = true,
    jealousy = true,
    anticipation = true,
}

--- Normalize a character's relative height scale percentage (`50..=120`, default `100`).
local function normalize_scale_pct(raw)
    local n = tonumber(raw)
    if n == nil or n <= 0 then
        return 100
    end
    return math.floor(util.clamp(n, 50, 120) + 0.5)
end

--- Whether the current scene/POV is framing central focal scenery (so characters step to the
--- outer edges facing inward instead of obscuring the center of the backdrop).
local function is_focal_scenery_context(pov_id, fg_npc_count, hero_count)
    local lower_pov = util.lower_str(pov_id)
    if lower_pov == "focal" or lower_pov == "inspect" or lower_pov == "detail" or lower_pov == "board" then
        return true
    end
    -- Party-only exploration/investigation scenes (no foreground NPC to converse with) always
    -- frame the central scenery from the outer edges rather than crowding the center.
    if hero_count > 0 and fg_npc_count == 0 then
        return true
    end
    return false
end

--- Resolve `{ use_talking, mood_key, frame_index }` for one actor.
function M.resolve_mood(actor)
    local speaking = actor.speaking == true
    local has_talking = actor.has_talking_frames == true
    local beat = util.to_non_negative_int(actor.speech_beat)
    local idle_count = config.idle_frame_count or 3
    local frame_index = beat % idle_count
    local ready = util.string_set(actor.ready_emotions)

    -- Damage pose priority: damaged actors ALWAYS show their injury pose when ready,
    -- and while the injury strip is still generating they fall back to tense/hurt emotions
    -- (irritation/fear/sadness) — NEVER a happy/smiling pose.
    local damage_state = type(actor.damage_state) == "string" and actor.damage_state or "none"
    if damage_state == "heavy" then
        if ready["damage_heavy"] then
            return false, "damage_heavy", frame_index
        end
        for _, hurt_key in ipairs({ "fear", "irritation", "anger", "sadness", "anticipation" }) do
            if ready[hurt_key] then
                return false, hurt_key, frame_index
            end
        end
    elseif damage_state == "light" then
        if ready["damage_light"] then
            return false, "damage_light", frame_index
        end
        for _, hurt_key in ipairs({ "irritation", "anger", "fear", "anticipation", "sadness" }) do
            if ready[hurt_key] then
                return false, hurt_key, frame_index
            end
        end
    end

    local dominant = util.lower_str(actor.dominant_emotion)

    if speaking then
        if EXPRESSIVE_SPEAKING_MOODS[dominant] then
            if ready[dominant] then
                return false, dominant, frame_index
            end
            local speaking_fallback = (config.emotion_fallbacks or {})[dominant]
            if speaking_fallback and speaking_fallback ~= "joy" and ready[speaking_fallback] then
                return false, speaking_fallback, frame_index
            end
        end
        if has_talking then
            local count = config.talking_frame_count or 3
            return true, "talking", beat % count
        end
    end

    -- Non-speaking actors settle back to a calm idle pose rather than staying frozen in a
    -- celebratory wave (`"joy"` frames 1/2) or stale neutral/trust fallback.
    local is_calm_or_empty = (dominant == "" or dominant == "trust" or dominant == "neutral" or dominant == "anticipation")
    if not speaking and (is_calm_or_empty or dominant == "joy") then
        if not actor.is_party_hero then
            local period = actor.time_of_day_period
            local tod = type(period) == "string" and (config.npc_time_of_day_feelings or {})[period] or nil
            if tod and tod.preferred_npc_mood and tod.preferred_npc_mood ~= "joy" and ready[tod.preferred_npc_mood] then
                return false, tod.preferred_npc_mood, 0
            end
        end
        local calm_key, calm_frame = pick_calm_idle(ready, frame_index)
        if ready[calm_key] then
            return false, calm_key, calm_frame
        end
        -- If only `"joy"` exists on disk while calm/Tier-2 sets are still generating, clamp to
        -- frame 0 (relaxed smile, hands at sides) — never celebratory waving frames 1 or 2.
        if dominant == "joy" and ready["joy"] then
            return false, "joy", 0
        end
        return false, calm_key, calm_frame
    end

    if dominant ~= "" and ready[dominant] then
        -- Even when explicitly joyful while speaking without talking frames, avoid stuck wave frames.
        if dominant == "joy" and not speaking then
            return false, "joy", 0
        end
        return false, dominant, frame_index
    end

    -- Never fall back to "joy" (grinning/waving!) on discovery, investigation, neutral, or
    -- unready sets: pick the closest non-celebratory ready emotion.
    local fallback = nil
    if dominant ~= "" then
        local configured = (config.emotion_fallbacks or {})[dominant]
        if configured ~= nil and configured ~= "joy" then
            fallback = configured
        end
    end
    if fallback and ready[fallback] then
        return false, fallback, frame_index
    end
    local calm_key, calm_frame = pick_calm_idle(ready, frame_index)
    if ready[calm_key] then
        return false, calm_key, calm_frame
    end
    return false, fallback or "trust", 0
end

--- Compose the storybook stage figure list for the current scene.
---
--- @param input table `{ location_id, pov_id, actors = { ... } }`
--- @return table `{ location_id, pov_id, figures = { ... } }`
function M.compose_storybook_stage(input)
    input = input or {}
    local actors = util.as_table(input.actors)
    local total = #actors

    local location_id = type(input.location_id) == "string" and input.location_id or ""
    local pov_id = util.non_empty_or(input.pov_id, config.default_pov)

    if total == 0 then
        return {
            location_id = location_id,
            pov_id = pov_id,
            figures = {},
        }
    end

    -- Count heroes and NPCs, detect active speaking NPC, and resolve effective depth layers
    -- (`V-ART04`): in large NPC crowds (`>= 4` NPCs), cap foreground NPCs at 3 (always promoting
    -- any speaking NPC to foreground) and stagger excess crowd NPCs into `"background"` across
    -- the full available stage width instead of stacking shoulder-to-shoulder on one edge.
    local hero_count = 0
    local npc_count = 0
    local speaking_npc_idx = nil
    for i = 1, total do
        if actors[i].is_party_hero == true then
            hero_count = hero_count + 1
        else
            npc_count = npc_count + 1
            if actors[i].speaking == true and speaking_npc_idx == nil then
                speaking_npc_idx = i
            end
        end
    end

    local crowd_mode = npc_count >= 4
    local crowd_max_fg_npcs = 3
    local effective_layers = {}
    local assigned_fg_npcs = speaking_npc_idx ~= nil and 1 or 0
    local fg_npc_count = 0
    local bg_npc_count = 0

    for i = 1, total do
        local actor = actors[i]
        local is_hero = actor.is_party_hero == true
        local speaking = actor.speaking == true
        local layer
        if is_hero or speaking then
            layer = "foreground"
        elseif actor.layer == "background" then
            layer = "background"
        elseif crowd_mode then
            if assigned_fg_npcs < crowd_max_fg_npcs then
                assigned_fg_npcs = assigned_fg_npcs + 1
                layer = "foreground"
            else
                layer = "background"
            end
        else
            layer = "foreground"
        end
        effective_layers[i] = layer
        if not is_hero then
            if layer == "background" then
                bg_npc_count = bg_npc_count + 1
            else
                fg_npc_count = fg_npc_count + 1
            end
        end
    end

    local fg_other_npc_count = fg_npc_count - (speaking_npc_idx ~= nil and 1 or 0)
    local focal_scenery = is_focal_scenery_context(pov_id, fg_npc_count, hero_count)
    local left_hero_count = math.ceil(hero_count / 2)
    local right_hero_count = math.floor(hero_count / 2)

    local hero_slot = 0
    local left_hero_slot = 0
    local right_hero_slot = 0
    local fg_npc_slot = 0
    local fg_other_npc_slot = 0
    local bg_npc_slot = 0
    local figures = {}

    for idx = 1, total do
        local actor = actors[idx]
        local is_hero = actor.is_party_hero == true
        local layer = effective_layers[idx]
        local speaking = actor.speaking == true
        local use_talking, mood_key, frame_index = M.resolve_mood(actor)
        local scale_pct = normalize_scale_pct(actor.scale_pct)

        local x_percent
        local facing
        if focal_scenery and is_hero and fg_npc_count == 0 then
            -- Frame central focal scenery (e.g. charter board, altar, doorway) along the outer
            -- left (`16%`) and outer right (`84%`) edges facing inward toward the focal prop.
            hero_slot = hero_slot + 1
            if hero_slot % 2 == 1 then
                left_hero_slot = left_hero_slot + 1
                x_percent = left_hero_count <= 1
                    and 16.0
                    or M.compute_slot_x(left_hero_slot, left_hero_count, 13.0, 24.0)
                facing = "right"
            else
                right_hero_slot = right_hero_slot + 1
                x_percent = right_hero_count <= 1
                    and 84.0
                    or M.compute_slot_x(right_hero_slot, right_hero_count, 76.0, 87.0)
                facing = "left"
            end
        elseif total == 1 then
            x_percent = is_hero and 16.0 or config.single_actor_x
            facing = "right"
        elseif is_hero then
            hero_slot = hero_slot + 1
            if crowd_mode then
                x_percent = hero_count == 1
                    and 16.0
                    or M.compute_slot_x(hero_slot, hero_count, 14.0, 28.0)
            else
                local min_x = focal_scenery and 12.0 or (hero_count >= 3 and 11.0 or math.min(config.hero_x_min or 18.0, 16.0))
                local max_x = focal_scenery and 28.0 or (hero_count >= 3 and math.max(config.hero_x_max or 42.0, 45.0) or math.max(config.hero_x_max or 42.0, 36.0))
                x_percent = hero_count == 1
                    and (focal_scenery and 16.0 or 20.0)
                    or M.compute_slot_x(hero_slot, hero_count, min_x, max_x)
            end
            facing = "right"
        elseif layer == "background" then
            bg_npc_slot = bg_npc_slot + 1
            local bg_min
            local bg_max
            if crowd_mode or bg_npc_count >= 2 then
                bg_min = hero_count > 0 and 36.0 or 18.0
                bg_max = 84.0
            else
                bg_min = config.bg_npc_x_min or 42.0
                bg_max = config.bg_npc_x_max or 50.0
            end
            x_percent = M.compute_slot_x(bg_npc_slot, bg_npc_count, bg_min, bg_max)
            facing = "left"
        elseif crowd_mode and speaking_npc_idx ~= nil then
            if speaking then
                x_percent = hero_count > 0 and 54.0 or 50.0
            else
                fg_other_npc_slot = fg_other_npc_slot + 1
                x_percent = fg_other_npc_count <= 1
                    and 80.0
                    or M.compute_slot_x(fg_other_npc_slot, fg_other_npc_count, 74.0, 88.0)
            end
            facing = "left"
        elseif crowd_mode then
            fg_npc_slot = fg_npc_slot + 1
            local fg_min = hero_count > 0 and 46.0 or 18.0
            x_percent = M.compute_slot_x(fg_npc_slot, fg_npc_count, fg_min, 88.0)
            facing = "left"
        else
            fg_npc_slot = fg_npc_slot + 1
            local min_x = focal_scenery and 74.0 or (config.npc_x_min or 58.0)
            local max_x = focal_scenery and 86.0 or math.max(config.npc_x_max or 82.0, 84.0)
            x_percent = fg_npc_count == 1
                and (focal_scenery and 84.0 or 80.0)
                or M.compute_slot_x(fg_npc_slot, fg_npc_count, min_x, max_x)
            facing = "left"
        end

        -- Subtle dynamic step inward for the active foreground speaker so staging feels alive
        -- (skipped in crowd mode where the active speaker already holds a dedicated spotlight).
        if speaking and layer == "foreground" and total > 1 and not crowd_mode then
            if facing == "right" then
                x_percent = math.min(x_percent + 2.5, 44.0)
            else
                x_percent = math.max(x_percent - 2.5, 56.0)
            end
        end

        local scale
        local z_index
        local y_percent
        if layer == "background" then
            scale = (config.background_scale or 0.64) * (scale_pct / 100.0)
            z_index = 1
            y_percent = config.background_y_percent or 66.0
        else
            -- Apply species/height scale_pct while keeping ALL foreground characters anchored to
            -- a shared ground line with safe bottom margin (`<= 80%`) so nameplates sit cleanly
            -- below character boots without clipping at the viewport edge (`V-ART01`).
            local base_scale = speaking and config.speaker_scale or config.listener_scale
            scale = base_scale * (scale_pct / 100.0)
            z_index = speaking and (config.speaker_z_base + idx) or (config.listener_z_base + idx)
            local raw_y = tonumber(config.stage_y_percent) or 80.0
            y_percent = math.min(raw_y, 80.0)
        end

        figures[idx] = {
            actor_key = type(actor.actor_key) == "string" and actor.actor_key or "",
            display_name = type(actor.display_name) == "string" and actor.display_name or "",
            mood_key = mood_key,
            use_talking = use_talking,
            frame_index = frame_index,
            speaking = speaking,
            facing = facing,
            x_percent = x_percent,
            y_percent = y_percent,
            scale = scale,
            scale_pct = scale_pct,
            z_index = z_index,
            layer = layer,
            player_label = (M.show_stage_nameplates() and type(actor.player_label) == "string")
                and actor.player_label
                or nil,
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
    local has_speaker_override = util.non_empty(active_speaker)
    local beat_override = speech_beat ~= nil and util.to_non_negative_int(speech_beat) or nil

    local function push_actor(src, force_hero)
        if type(src) ~= "table" or not util.non_empty(src.actor_key) then
            return
        end
        if actor_by_key[src.actor_key] ~= nil then
            return
        end

        local speaking = src.speaking == true
        local beat = util.to_non_negative_int(src.speech_beat)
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
            layer = (src.layer == "background" and not force_hero) and "background" or "foreground",
            damage_state = type(src.damage_state) == "string" and src.damage_state or "none",
            scale_pct = normalize_scale_pct(src.scale_pct),
            player_label = (M.show_stage_nameplates() and type(src.player_label) == "string")
                and src.player_label
                or nil,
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
