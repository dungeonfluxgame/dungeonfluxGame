-- Hot-reloadable 3D tactical battle view policy and Lua orchestration API.
-- Controls default saved-replay loading, arena aliases, scene transition style/timing,
-- Studio framing, and ergonomic `spawn` / `transition` / `configure` / `close` helpers
-- backed by typed `rp.cmd.*` host commands.

local config = require("config")
local util = require("util")

local M = {}

--- Default 3D battle scene configuration (hot-reloadable with zero Rust recompile).
--- Loads the latest Hollywood R41 Slufter Meadow warband replay by default in clean cinema
--- presentation (`dev_tools = false`, preserving all `body:not(.dev-panels)` TV HUD rules; press
--- `D` or pass `dev_tools = true` via Lua/HTTP/MCP whenever raw dev panels are desired) and
--- resumes live so seated phone controllers immediately claim and command heroes.
M.defaults = {
    level = "74a03f36",
    title = "Slufter Warband Battle",
    replay_id = "74a03f36-1797360705498-8",
    preset = "warband",
    actor_id = "hero_fighter",
    encounter_id = "playground_slufter_warband",
    fixture = "battle_scene.json",
    tabletop_fixture = "painters_day.json",
    dev_tools = false,
    paused = false,
    transition_style = "fade",
    transition_ms = 600,
    aspect_16_9 = true,
    resolution = "1080p",
}

--- Friendly arena aliases -> CounterSplat level id, default title, and default saved replay id.
M.arenas = {
    slufter = {
        level = "74a03f36",
        title = "Slufter Warband Battle",
        replay_id = "74a03f36-1797360705498-8",
        preset = "warband",
    },
    church = {
        level = "34eb266d",
        title = "Church Battle",
        replay_id = "34eb266d-1797311560805-47",
        preset = "bandit_captain",
    },
    barn = {
        level = "58d333ae",
        title = "Barn Ambush",
        replay_id = "latest",
        preset = "goblin_ambush",
    },
    ghost_town = {
        level = "fb3b5ed5",
        title = "Ghost Town Skirmish",
        replay_id = "latest",
        preset = "bandit_captain",
    },
}

local function normalize_transition_style(raw)
    local lower = util.lower_str(raw)
    if lower == "cut" or lower == "fade" or lower == "wipe" then
        return lower
    end
    return M.defaults.transition_style
end

local function normalize_resolution(raw)
    local lower = util.lower_str(raw)
    if lower == "720p" or lower == "720" then
        return "720p"
    end
    if lower == "1080p" or lower == "1080" then
        return "1080p"
    end
    return M.defaults.resolution
end

--- Resolve a complete, validated 3D battle view specification from optional caller overrides.
---
--- @param input table|nil `{ arena, level, title, replay_id, preset, actor_id, encounter_id, fixture, dev_tools, paused, seek_step, resume_live, round_cap, transition_style, transition_ms, aspect_16_9, resolution }`
--- @return table
function M.resolve(input)
    input = util.as_table(input)
    local routing = util.as_table(config.encounter_routing)
    local scene_levels = util.as_table(routing.scene_levels)

    local arena_key = util.lower_str(input.arena or input.scene_key or "")
    local arena = M.arenas[arena_key]

    local raw_level = util.trim(input.level or "")
    local level
    if raw_level ~= "" then
        local mapped = M.arenas[util.lower_str(raw_level)]
        if mapped ~= nil then
            arena = arena or mapped
            level = mapped.level
        else
            local route_mapped = scene_levels[util.lower_str(raw_level)]
            level = util.non_empty_or(route_mapped, raw_level)
        end
    elseif arena ~= nil then
        level = arena.level
    else
        level = M.defaults.level
    end

    local default_title = (arena and arena.title) or M.defaults.title
    local default_preset = (arena and arena.preset) or M.defaults.preset
    local default_replay = (arena and arena.replay_id) or M.defaults.replay_id

    local replay_id
    if input.replay_id == false or input.replay_id == "" or input.live_only == true then
        replay_id = nil
    elseif util.non_empty(input.replay_id) then
        replay_id = util.trim(input.replay_id)
    elseif level == M.defaults.level then
        replay_id = default_replay
    elseif arena ~= nil and util.non_empty(arena.replay_id) then
        replay_id = arena.replay_id
    else
        replay_id = nil
    end

    local dev_tools = M.defaults.dev_tools
    if type(input.dev_tools) == "boolean" then
        dev_tools = input.dev_tools
    end

    local paused = nil
    if type(input.paused) == "boolean" then
        paused = input.paused
    end

    local aspect_16_9 = nil
    if type(input.aspect_16_9) == "boolean" then
        aspect_16_9 = input.aspect_16_9
    end

    local resolution = nil
    if util.non_empty(input.resolution) then
        resolution = normalize_resolution(input.resolution)
    end

    local transition_ms = util.to_non_negative_int(
        input.transition_ms ~= nil and input.transition_ms or M.defaults.transition_ms
    )
    if transition_ms > 10000 then
        transition_ms = 10000
    end

    local seek_step = nil
    if type(input.seek_step) == "number" and input.seek_step >= 0 then
        seek_step = math.floor(input.seek_step)
    end

    local round_cap = nil
    if type(input.round_cap) == "number" and input.round_cap >= 1 then
        round_cap = math.floor(input.round_cap)
    end

    local review_only = input.review_only == true
    local resume_live = input.resume_live == true
    if input.resume_live == nil and not review_only and paused ~= true then
        resume_live = true
    end

    return {
        level = level,
        title = util.non_empty_or(input.title, default_title),
        replay_id = replay_id,
        preset = util.non_empty_or(input.preset, default_preset),
        actor_id = util.non_empty_or(input.actor_id, M.defaults.actor_id),
        encounter_id = util.non_empty_or(input.encounter_id, M.defaults.encounter_id),
        fixture = util.non_empty_or(input.fixture, M.defaults.fixture),
        dev_tools = dev_tools,
        paused = paused,
        seek_step = seek_step,
        resume_live = resume_live,
        review_only = review_only,
        round_cap = round_cap,
        transition_style = normalize_transition_style(input.transition_style),
        transition_ms = transition_ms,
        aspect_16_9 = aspect_16_9,
        resolution = resolution,
    }
end

--- Spawn the 3D battle scene view (loading its default saved replay unless overridden).
--- Call inside `director.handle_event(event)` when `rp.cmd` is active.
function M.spawn(opts)
    assert(type(rp) == "table" and type(rp.cmd) == "table", "battle_view.spawn requires rp.cmd")
    local spec = M.resolve(opts)
    rp.cmd.spawn_battle_view(spec)
    return spec
end

--- Transition cleanly into `"battle"`, back to `"tabletop"`, or between 3D battle arenas.
--- Call inside `director.handle_event(event)` when `rp.cmd` is active.
function M.transition(opts)
    assert(type(rp) == "table" and type(rp.cmd) == "table", "battle_view.transition requires rp.cmd")
    opts = util.as_table(opts)
    local to = util.lower_str(opts.to or "battle")
    if to ~= "tabletop" then
        to = "battle"
    end
    local spec = M.resolve(opts)
    if to == "tabletop" and not util.non_empty(opts.fixture) then
        spec.fixture = M.defaults.tabletop_fixture
    end
    spec.to = to
    rp.cmd.transition_battle_view(spec)
    return spec
end

--- Reconfigure an already-open 3D battle scene live (replay, preset, pause, seek, resume, framing).
--- Call inside `director.handle_event(event)` when `rp.cmd` is active.
function M.configure(opts)
    assert(type(rp) == "table" and type(rp.cmd) == "table", "battle_view.configure requires rp.cmd")
    local spec = M.resolve(opts)
    rp.cmd.configure_battle_view(spec)
    return spec
end

--- Shorthand to transition out of the 3D battle view back to tabletop roleplay.
function M.close(opts)
    opts = util.as_table(opts)
    local merged = {}
    for k, v in pairs(opts) do
        merged[k] = v
    end
    merged.to = "tabletop"
    return M.transition(merged)
end

return M
