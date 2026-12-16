-- Cast schedule and spatial prewarm evaluator for DungeonFlux roleplay scenes.
-- Resolves active/departed cast at the current location, 1-hop prewarm locations/actors,
-- and 2-hop upcoming boss/antagonist alerts. Pure Lua 5.4, sandbox-safe.

local config = require("config")

local M = {}

--- Append `value` to `list` only if non-empty and not already recorded in `seen`.
local function push_unique(list, seen, value)
    if type(value) ~= "string" or value == "" then
        return
    end
    if not seen[value] then
        seen[value] = true
        list[#list + 1] = value
    end
end

--- Build a map of `location_id -> adjacent_locations[]` from `locations`.
local function build_adjacency(locations)
    local adjacency = {}
    if type(locations) ~= "table" then
        return adjacency
    end
    for i = 1, #locations do
        local loc = locations[i]
        if type(loc) == "table" and type(loc.location_id) == "string" and loc.location_id ~= "" then
            local neighbors = {}
            if type(loc.adjacent_locations) == "table" then
                for j = 1, #loc.adjacent_locations do
                    local adj = loc.adjacent_locations[j]
                    if type(adj) == "string" and adj ~= "" then
                        neighbors[#neighbors + 1] = adj
                    end
                end
            end
            adjacency[loc.location_id] = neighbors
        end
    end
    return adjacency
end

--- Collect all location IDs reachable within `max_hops` from `start_id` in BFS order.
local function collect_within_hops(start_id, adjacency, max_hops)
    local ordered = {}
    local seen = {}
    if type(start_id) ~= "string" or start_id == "" then
        return ordered, seen
    end

    push_unique(ordered, seen, start_id)
    local queue = { { id = start_id, depth = 0 } }
    local head = 1

    while head <= #queue do
        local current = queue[head]
        head = head + 1

        if current.depth < max_hops then
            local neighbors = adjacency[current.id]
            if neighbors then
                for i = 1, #neighbors do
                    local next_id = neighbors[i]
                    if not seen[next_id] then
                        push_unique(ordered, seen, next_id)
                        queue[#queue + 1] = { id = next_id, depth = current.depth + 1 }
                    end
                end
            end
        end
    end

    return ordered, seen
end

--- Return true when `member` is scheduled to be present at `minute`.
local function is_active_at(member, minute)
    local from_min = member.from_minute
    local until_min = member.until_minute
    local after_start = (from_min == nil) or (minute >= from_min)
    local before_end = (until_min == nil) or (minute < until_min)
    return after_start and before_end
end

--- Return true when `member` is active now or becomes active within `[now, now + lookahead]`.
local function is_active_within_lookahead(member, now_minute, lookahead_minutes)
    local from_min = member.from_minute
    local until_min = member.until_minute
    local starts_before_horizon = (from_min == nil) or (from_min <= (now_minute + lookahead_minutes))
    local not_yet_departed = (until_min == nil) or (now_minute < until_min)
    return starts_before_horizon and not_yet_departed
end

--- Return true when `role` is configured as a boss/antagonist role.
local function is_boss_role(role)
    if type(role) ~= "string" then
        return false
    end
    return config.boss_roles[role] == true
end

--- Evaluate cast presence, departures, prewarm targets, and upcoming bosses.
---
--- @param input table `{ current_location_id, now_minute, locations = {...}, cast = {...} }`
--- @return table `{ active_actors, departed_actors, prewarm_locations, prewarm_actors, upcoming_bosses }`
function M.evaluate_cast_schedule(input)
    input = input or {}

    local current_loc = type(input.current_location_id) == "string" and input.current_location_id or ""
    local now_minute = math.floor(tonumber(input.now_minute) or 0)
    local cast = type(input.cast) == "table" and input.cast or {}
    local adjacency = build_adjacency(input.locations)

    local prewarm_hops = config.prewarm_location_hops or 1
    local boss_hops = config.boss_warning_hops or 2
    local lookahead = config.prewarm_lookahead_minutes or 120

    local prewarm_locations, prewarm_loc_set = collect_within_hops(current_loc, adjacency, prewarm_hops)
    local _, boss_loc_set = collect_within_hops(current_loc, adjacency, boss_hops)

    local active_actors = {}
    local active_seen = {}

    local departed_actors = {}
    local departed_seen = {}

    local prewarm_actors = {}
    local prewarm_actor_seen = {}

    local upcoming_bosses = {}
    local boss_seen = {}

    for i = 1, #cast do
        local member = cast[i]
        if type(member) == "table" and type(member.actor_key) == "string" and member.actor_key ~= "" then
            local loc_id = member.location_id
            local actor_key = member.actor_key

            if loc_id == current_loc then
                if is_active_at(member, now_minute) then
                    push_unique(active_actors, active_seen, actor_key)
                end
                if member.until_minute ~= nil and now_minute >= member.until_minute then
                    push_unique(departed_actors, departed_seen, actor_key)
                end
            end

            if prewarm_loc_set[loc_id] and is_active_within_lookahead(member, now_minute, lookahead) then
                push_unique(prewarm_actors, prewarm_actor_seen, actor_key)
            end

            if boss_loc_set[loc_id] and is_boss_role(member.role) then
                push_unique(upcoming_bosses, boss_seen, actor_key)
            end
        end
    end

    return {
        active_actors = active_actors,
        departed_actors = departed_actors,
        prewarm_locations = prewarm_locations,
        prewarm_actors = prewarm_actors,
        upcoming_bosses = upcoming_bosses,
    }
end

--- Expose boss/antagonist role predicate for event handlers in `director.lua`.
function M.is_boss_role(role)
    return is_boss_role(role)
end

--- Convert an array of actor keys into a fast `{ [actor_key] = true }` lookup set.
function M.to_actor_set(actor_keys)
    local set = {}
    if type(actor_keys) ~= "table" then
        return set
    end
    for i = 1, #actor_keys do
        local key = actor_keys[i]
        if type(key) == "string" and key ~= "" then
            set[key] = true
        end
    end
    return set
end

--- Return true if any NPC in `active_set` has a configured boss/antagonist role.
function M.has_active_boss(npcs, active_set)
    if type(npcs) ~= "table" then
        return false
    end
    for i = 1, #npcs do
        local npc = npcs[i]
        if type(npc) == "table" and type(npc.actor_key) == "string" then
            if (active_set == nil or active_set[npc.actor_key] == true) and is_boss_role(npc.role) then
                return true
            end
        end
    end
    return false
end

--- Compare `before_active` and `after_active` actor-key lists to find arrivals and departures.
function M.diff_active_cast(before_active, after_active)
    local before_set = M.to_actor_set(before_active)
    local after_set = M.to_actor_set(after_active)
    local arrived = {}
    local departed = {}

    if type(after_active) == "table" then
        for i = 1, #after_active do
            local key = after_active[i]
            if type(key) == "string" and key ~= "" and not before_set[key] then
                arrived[#arrived + 1] = key
            end
        end
    end

    if type(before_active) == "table" then
        for i = 1, #before_active do
            local key = before_active[i]
            if type(key) == "string" and key ~= "" and not after_set[key] then
                departed[#departed + 1] = key
            end
        end
    end

    return arrived, departed
end

return M
