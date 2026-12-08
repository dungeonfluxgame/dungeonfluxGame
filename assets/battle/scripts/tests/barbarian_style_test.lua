-- Barbarian play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
t.grid{ cols = 12, rows = 9 }
local T = {}

local function goblin(col, row, id) return { id = id or "g", kind = "goblin", col = col, row = row } end

local function begin(opts)
    K.start(opts)
    RH.activate(opts.id or "hero")
    RH.constant(15)
end

local function event_with(events, name, field, value)
    for _, e in ipairs(events) do
        if e.name == name and (field == nil or e.payload[field] == value) then return e end
    end
    return nil
end

function T.rages_when_a_foe_is_near_and_not_when_alone()
    local me = H.unit("b", "heroes", 2, 3, 30, 30)
    local foe = H.unit("g", "enemies", 5, 3, 7, 7)
    local actions = { { kind = "feature", feature = "rage", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("b", actions, H.world(me, foe), {}).feature, "rage")
    local far = H.unit("g", "enemies", 18, 3, 7, 7)
    t.eq(tactics.choose("b", actions, H.world(me, far), {}).kind, "end_turn")
end

function T.reckless_attack_only_while_healthy()
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "feature", feature = "reckless_attack" },
        { kind = "attack", weapon = "greataxe", target = "g", damage = 10, damage_type = "slashing" } }
    local healthy = H.unit("b", "heroes", 2, 3, 30, 30)
    t.eq(tactics.choose("b", actions, H.world(healthy, foe), {}).feature, "reckless_attack")
    local weak = H.unit("b", "heroes", 2, 3, 6, 30)
    t.eq(tactics.choose("b", actions, H.world(weak, foe), {}).kind, "attack")
end

function T.seeded_barbarian_rages_closes_in_and_attacks_recklessly()
    begin{ class = "barbarian", level = 5, id = "hero", col = 2, row = 8, monsters = { goblin(4, 8) } }
    local events = H.run_turn("hero")
    RH.restore()
    t.ok(event_with(events, "rage"), "no Rage")
    t.ok(event_with(events, "reckless_attack"), "no Reckless Attack")
    t.ok(event_with(events, "attack_roll", "attacker", "hero"), "no attack")
end

function T.seeded_barbarian_does_not_rage_when_no_foe_is_near()
    begin{ class = "barbarian", level = 5, id = "hero", col = 0, row = 8, monsters = { goblin(11, 0) } }
    local events = H.run_turn("hero")
    RH.restore()
    t.eq(event_with(events, "rage"), nil)
end

return T
