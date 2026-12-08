-- Shared pieces of the play-style tests: a fake world for tactics, and PENDING for features the
-- rules do not have yet (the test prints why it is skipped and passes; it turns on by itself
-- when `rules.features` defines the feature).
local H = {}

function H.unit(id, side, col, row, hp, max, stats)
    return { id = id, side = side, col = col, row = row, hp = hp, max = max,
        stats = stats or {}, death = {}, conditions = {}, resources = {} }
end

function H.world(...)
    local world = { by_id = {}, list = {} }
    for _, c in ipairs({ ... }) do world.by_id[c.id] = c; world.list[#world.list + 1] = c end
    return world
end

--- Whether `rules.features` defines `id` (false while the module or the feature is missing).
function H.has_feature(id)
    local ok, features = pcall(require, "rules.features")
    if not ok or type(features) ~= "table" then return false end
    for _, name in ipairs({ "has", "defined", "get" }) do
        if type(features[name]) == "function" then
            local good, found = pcall(features[name], id)
            if good and found then return true end
        end
    end
    for _, name in ipairs({ "defs", "registry", "features" }) do
        if type(features[name]) == "table" and features[name][id] then return true end
    end
    return false
end

--- Whether the spell `id` has its data and effect code (data.spells, rules.spells.all or a named effect).
function H.has_spell(id)
    local ok, spells = pcall(require, "data.spells")
    local entry = ok and type(spells) == "table" and (spells[id] or (spells.spells and spells.spells[id]))
    if not entry then return false end
    local good, defs = pcall(require, "rules.spells.all")
    return entry.effect ~= nil or (good and defs[id] ~= nil)
end

--- Run `body` when every feature in `ids` exists; otherwise print PENDING and pass.
function H.has_build(class)
    local ok, heroes = pcall(require, "data.heroes")
    return ok and heroes.builds ~= nil and heroes.builds[class] ~= nil
end

function H.scenario(ids, name, body)
    for _, id in ipairs(ids) do
        local build = id:match("^build:(.+)$")
        local spell = id:match("^spell:(.+)$")
        if spell and not H.has_spell(spell) then
            print("PENDING " .. name .. ": spell '" .. spell .. "' has no effect code yet")
            return
        elseif build and not H.has_build(build) then
            print("PENDING " .. name .. ": no '" .. build .. "' hero build in data/heroes.lua yet")
            return
        elseif not build and not spell and not H.has_feature(id) then
            print("PENDING " .. name .. ": feature '" .. id .. "' is not defined in rules.features yet")
            return
        end
    end
    body()
end

--- Tick the turn loop until `who`'s turn ends; returns every feed event of that turn.
function H.run_turn(who, max_ticks)
    local turns = require("turns")
    local events, seen = {}, 0
    for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do if e.seq > seen then seen = e.seq end end
    for _ = 1, max_ticks or 60 do
        turns.tick()
        local done = false
        for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do
            if e.seq > seen then
                seen = e.seq
                events[#events + 1] = e
                if e.name == "turn_end" and e.payload.who == who then done = true end
            end
        end
        if done then break end
    end
    return events
end

function H.named(events, name)
    local out = {}
    for _, e in ipairs(events) do if e.name == name then out[#out + 1] = e end end
    return out
end

return H
