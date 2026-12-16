-- Roleplay pacing and tempo guardrails for DungeonFlux.
-- Keeps scenes moving by capping obstacle loops, triggering world moves on room stalls,
-- clamping time advances, and settling stale emotions. Pure Lua 5.4, sandbox-safe.

local config = require("config")

local M = {}

local function to_non_negative_int(value)
    local n = tonumber(value)
    if n == nil or n < 0 then
        return 0
    end
    return math.floor(n)
end

--- Evaluate pacing triggers and clamps for the current roleplay turn.
---
--- @param input table `{ turns_in_room, obstacle_checks, obstacle_turns, turns_since_world_move, requested_time_advance_min, turns_since_emotion_shift }`
--- @return table `{ force_obstacle_resolution, inject_world_move, clamped_time_advance_min, settle_emotions }`
function M.evaluate_pacing(input)
    input = input or {}

    local turns_in_room = to_non_negative_int(input.turns_in_room)
    local obstacle_checks = to_non_negative_int(input.obstacle_checks)
    local obstacle_turns = to_non_negative_int(input.obstacle_turns)
    local turns_since_world_move = to_non_negative_int(input.turns_since_world_move)
    local requested_time = to_non_negative_int(input.requested_time_advance_min)
    local turns_since_emotion_shift = to_non_negative_int(input.turns_since_emotion_shift)

    local force_obstacle_resolution = (obstacle_checks >= config.obstacle_max_checks)
        or (obstacle_turns >= config.obstacle_max_turns)

    local inject_world_move = (turns_in_room >= config.room_stall_turns)
        and (turns_since_world_move >= config.world_move_cooldown_turns)

    local max_advance = to_non_negative_int(config.max_time_advance_min)
    local clamped_time_advance_min = requested_time
    if clamped_time_advance_min > max_advance then
        clamped_time_advance_min = max_advance
    end

    local settle_emotions = turns_since_emotion_shift >= config.emotion_decay_turns

    return {
        force_obstacle_resolution = force_obstacle_resolution,
        inject_world_move = inject_world_move,
        clamped_time_advance_min = clamped_time_advance_min,
        settle_emotions = settle_emotions,
    }
end

--- Select active calm NPCs whose emotion should gently settle toward `config.settle_target_emotion`.
---
--- @param npcs table|nil List of NPC actor views from `rp.npcs()`.
--- @param active_set table|nil Lookup set `{ [actor_key] = true }` of active NPCs in the scene.
--- @return table List of `{ actor_key, emotion, reason }` payloads for `rp.cmd.set_emotion`.
function M.select_emotions_to_settle(npcs, active_set)
    local updates = {}
    if type(npcs) ~= "table" then
        return updates
    end

    local target = config.settle_target_emotion or "trust"
    local skip = config.settle_skip_emotions or {}

    for i = 1, #npcs do
        local npc = npcs[i]
        if type(npc) == "table" and type(npc.actor_key) == "string" and npc.actor_key ~= "" then
            if active_set == nil or active_set[npc.actor_key] == true then
                local current = type(npc.dominant_emotion) == "string" and npc.dominant_emotion or ""
                if current ~= "" and current ~= target and skip[current] ~= true then
                    updates[#updates + 1] = {
                        actor_key = npc.actor_key,
                        emotion = target,
                        reason = "pacing_emotion_decay",
                    }
                end
            end
        end
    end

    return updates
end

return M
