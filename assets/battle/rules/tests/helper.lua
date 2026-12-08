-- Shared setup for the rules tests (the runner runs only *_test.lua files). Dice are rigged per
-- test: each host.roll or player draw takes the next list of faces and must match its count.

local state = require("rules.state")

local H = {}

local real = {
    roll = host.roll, request_draw = host.request_draw, draw_result = host.draw_result,
    open = host.grid.open, cover = host.grid.cover, line_of_sight = host.grid.line_of_sight,
    difficult = host.grid.difficult, height = host.grid.height, wall = host.grid.wall,
    cover3d = host.grid.cover3d, sight3d = host.grid.sight3d,
}

local queue, answers, serial = nil, {}, 0

local function next_faces(count, sides)
    local faces = queue and table.remove(queue, 1)
    if faces == nil then error("unexpected roll of " .. count .. "d" .. sides, 0) end
    if #faces ~= count then
        error("rigged roll has " .. #faces .. " faces; the rules rolled " .. count .. "d" .. sides, 0)
    end
    for _, face in ipairs(faces) do
        if face < 1 or face > sides then error("face " .. face .. " is not on a d" .. sides, 0) end
    end
    return faces
end

-- Rig the dice: `list` holds one list of faces per roll, in order.
function H.rig(list)
    queue = {}
    for index, faces in ipairs(list) do queue[index] = faces end
    host.roll = function(count, sides) return next_faces(count, sides) end
    host.request_draw = function(_, _, spec)
        serial = serial + 1
        local id = "rigged_" .. serial
        answers[id] = next_faces(spec.count, spec.sides)
        return id
    end
    host.draw_result = function(id) return answers[id] end
end

-- Rolls rigged but not yet made.
function H.left() return queue and #queue or 0 end

-- Every die shows `face` (or its highest side).
function H.constant(face)
    local function faces(count, sides)
        local out = {}
        for i = 1, count do out[i] = math.min(face, sides) end
        return out
    end
    host.roll = faces
    host.request_draw = function(_, _, spec)
        serial = serial + 1
        local id = "constant_" .. serial
        answers[id] = faces(spec.count, spec.sides)
        return id
    end
    host.draw_result = function(id) return answers[id] end
end

function H.restore()
    host.roll, host.request_draw, host.draw_result = real.roll, real.request_draw, real.draw_result
    host.grid.open, host.grid.cover, host.grid.line_of_sight = real.open, real.cover, real.line_of_sight
    host.grid.difficult, host.grid.height, host.grid.wall = real.difficult, real.height, real.wall
    host.grid.cover3d, host.grid.sight3d = real.cover3d, real.sight3d
    queue = nil
end

-- Replace host.grid functions for one test: { open, cover, line_of_sight, difficult, height, wall,
-- cover3d, sight3d }. A 2D `cover` or `line_of_sight` stub also answers the 3D query (heights
-- ignored) unless the test gives that one too.
function H.grid(fields)
    for key, fn in pairs(fields) do host.grid[key] = fn end
    if fields.cover and not fields.cover3d then
        host.grid.cover3d = function(fc, fr, _, tc, tr) return fields.cover(fc, fr, tc, tr) end
    end
    if fields.line_of_sight and not fields.sight3d then
        host.grid.sight3d = function(fc, fr, _, tc, tr) return fields.line_of_sight(fc, fr, tc, tr) end
    end
end

-- A test whose host stubs are always restored.
function H.test(name, fn)
    t.test(name, function()
        local ok, err = pcall(fn)
        H.restore()
        if not ok then error(err, 0) end
    end)
end

-- Start a battle with every die showing 10 (initiative then follows the bonuses and the input
-- order). Entries need id, col, row; heroes default to a level 3 melee fighter.
function H.start(encounter)
    for _, hero in ipairs(encounter.heroes or {}) do
        hero.class = hero.class or "fighter"
        hero.level = hero.level or 3
    end
    H.constant(10)
    require("rules").begin(encounter)
    H.restore()
end

-- Make `id` the active combatant and start its turn (resources refresh).
function H.activate(id)
    local turn = state.turn()
    for index, other in ipairs(turn.order) do
        if other == id then turn.index = index end
    end
    turn.active = id
    turn.pending = nil
    state.set_turn(turn)
    require("rules.turn").begin(state.new_ctx(), id)
end

function H.ctx() return state.new_ctx() end

-- A fresh view of a combatant (read from the ECS now).
function H.view(id) return state.get(state.new_ctx(), id) end

-- Merge `fields` into one component of a combatant: H.patch("hero", "health", { hp = 3 }).
function H.patch(id, field, fields)
    local view = H.view(id)
    for key, value in pairs(fields) do view[field][key] = value end
    state.put(view, field)
end

-- Give a combatant a condition or status (one plain instance), or take it away.
function H.give(id, name, instance)
    local view = H.view(id)
    view.conditions[name] = { instances = { instance or {} } }
    if instance then view.conditions[name].source = instance.source end
    state.put(view, "conditions")
end

function H.drop(id, name)
    local view = H.view(id)
    view.conditions[name] = nil
    state.put(view, "conditions")
end

-- Give a combatant feature `name` (Stats.features[name] = params, or true) after the battle began:
-- its `build` runs and its limited uses start full, as if the combatant had been built with it.
function H.feature(id, name, params)
    local features = require("rules.features")
    local def = assert(features.get(name), "feature " .. name .. " is not defined")
    local view = H.view(id)
    view.stats.features[name] = params or true
    if def.build then def.build(view.stats, view.stats.features[name]) end
    state.put(view, "stats")
    if def.uses then
        local spec = def.uses(view.stats, view.stats.features[name])
        if spec then
            view.res.uses = view.res.uses or {}
            view.res.uses[name] = features.use_record(spec.max, spec.recharge)
            state.put(view, "res")
        end
    end
end

-- Put a combatant on a square.
function H.place(id, col, row) H.patch(id, "pos", { col = col, row = row }) end

-- The payloads of the events named `name`.
function H.named(events, name)
    local out = {}
    for _, event in ipairs(events or {}) do
        if event.name == name then out[#out + 1] = event.payload end
    end
    return out
end

-- The first legal action matching every field of `wanted`.
function H.find(list, wanted)
    for _, action in ipairs(list) do
        local match = true
        for key, value in pairs(wanted) do
            if action[key] ~= value then match = false end
        end
        if match then return action end
    end
    return nil
end

return H
