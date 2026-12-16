-- Runtime battle control API for Lua scripts: add/remove players and enemies, claim/release/act
-- on any combatant, adjust round caps, switch presets live, and queue host-level map/replay/pause
-- requests through ECS resources.
local rules = require("rules")
local turns = require("turns")
local encounter = require("encounter")

local M = {}

local CONTROL_REQUESTS_RESOURCE = "battle.control_requests"

local function push_host_request(request)
    local queue = ecs.get_resource(CONTROL_REQUESTS_RESOURCE) or {}
    queue[#queue + 1] = request
    ecs.set_resource(CONTROL_REQUESTS_RESOURCE, queue)
    return request
end

--- Spawn a combatant (`side` = "heroes" | "enemies") into the running battle.
function M.add_combatant(entry, side)
    return rules.add_combatant(entry, side)
end

--- Spawn a hero/player into the running battle.
function M.add_player(entry)
    return rules.add_combatant(entry, "heroes")
end

--- Spawn an enemy into the running battle.
function M.add_enemy(entry)
    return rules.add_combatant(entry, "enemies")
end

--- Remove any combatant by id from the running battle.
function M.remove_combatant(id)
    return rules.remove_combatant(id)
end

--- Claim a hero for manual control (pauses AI autopilot on their turn).
function M.claim(hero_id)
    assert(type(hero_id) == "string" and hero_id ~= "", "claim needs a hero_id")
    local hand = ecs.get_resource("battle.hand") or {}
    hand.controlled = hand.controlled or {}
    hand.controlled[hero_id] = true
    ecs.set_resource("battle.hand", hand)
    return true
end

--- Release a hero back to AI autopilot.
function M.release(hero_id)
    assert(type(hero_id) == "string" and hero_id ~= "", "release needs a hero_id")
    local hand = ecs.get_resource("battle.hand") or {}
    if type(hand.controlled) == "table" then
        hand.controlled[hero_id] = nil
    end
    ecs.set_resource("battle.hand", hand)
    return true
end

--- Return the table of currently claimed hero ids (`{ [id] = true }`).
function M.controlled()
    local hand = ecs.get_resource("battle.hand") or {}
    return hand.controlled or {}
end

--- Return legal actions for `id` right now.
function M.legal_actions(id)
    return rules.legal_actions(id)
end

--- Apply a rule action directly for `id` and publish the updated view.
function M.act(id, action)
    local ok, result = rules.apply(id, action)
    if ok then rules.publish() end
    return ok, result
end

--- End `id`'s turn and publish the updated view.
function M.end_turn(id)
    local ok, result = rules.end_turn(id)
    if ok then rules.publish() end
    return ok, result
end

--- Change the active round cap for the current battle (e.g. 5 for a 5-round duel).
function M.set_round_cap(rounds)
    assert(type(rounds) == "number" and rounds >= 1, "round cap must be >= 1")
    local driver = ecs.get_resource("battle.driver") or {}
    driver.round_cap = math.floor(rounds)
    ecs.set_resource("battle.driver", driver)
    return driver.round_cap
end

--- Switch the encounter preset and restart the fight immediately in Lua.
function M.switch_preset(preset_name)
    assert(type(preset_name) == "string" and preset_name ~= "", "switch_preset needs a preset name")
    local config = ecs.get_resource("battle.config") or {}
    config.preset = preset_name
    ecs.set_resource("battle.config", config)
    return turns.start(encounter.rebuild())
end

--- Request the host to switch the active map (and optional preset) at runtime.
function M.switch_map(level_id, preset_name)
    assert(type(level_id) == "string" and level_id ~= "", "switch_map needs a level_id")
    return push_host_request({ kind = "switch_map", level = level_id, preset = preset_name })
end

--- Request the host to load a saved test replay by id.
function M.load_replay(replay_id, level_id)
    assert(type(replay_id) == "string" and replay_id ~= "", "load_replay needs a replay_id")
    return push_host_request({ kind = "load_replay", id = replay_id, level = level_id })
end

--- Request the host to pause or resume paced ticks.
function M.set_paused(paused)
    return push_host_request({ kind = "set_paused", paused = not not paused })
end

--- Configure the active 3D battle scene in one declarative Lua call: optional map switch,
--- saved replay load, encounter preset switch, round cap, pause/resume, and combatant edits.
function M.configure_scene(opts)
    assert(type(opts) == "table", "configure_scene needs an options table")
    local applied = {}
    if type(opts.level) == "string" and opts.level ~= "" then
        applied.switch_map = M.switch_map(opts.level, opts.preset)
    elseif type(opts.preset) == "string" and opts.preset ~= "" then
        applied.preset = M.switch_preset(opts.preset)
    end
    if type(opts.replay_id) == "string" and opts.replay_id ~= "" then
        applied.replay = M.load_replay(opts.replay_id, opts.level)
    end
    if type(opts.round_cap) == "number" and opts.round_cap >= 1 then
        applied.round_cap = M.set_round_cap(opts.round_cap)
    end
    if type(opts.remove_ids) == "table" then
        for _, id in ipairs(opts.remove_ids) do
            M.remove_combatant(id)
        end
    end
    if type(opts.add_heroes) == "table" then
        for _, entry in ipairs(opts.add_heroes) do
            M.add_player(entry)
        end
    end
    if type(opts.add_enemies) == "table" then
        for _, entry in ipairs(opts.add_enemies) do
            M.add_enemy(entry)
        end
    end
    if type(opts.paused) == "boolean" then
        applied.paused = M.set_paused(opts.paused)
    end
    return applied
end

--- Transition the 3D battle arena to a target map/preset or saved replay.
function M.transition_scene(opts)
    assert(type(opts) == "table", "transition_scene needs an options table")
    return M.configure_scene(opts)
end

return M
