-- Pack Tactics: a wolf with a packmate beside a hero bites that hero (Advantage), and a lone wolf
-- has no preference it should invent. Fighter scenarios live in fight_kinds_test.lua.
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
local H = require("tests.style_helper")
t.grid{ cols = 12, rows = 9 }
local T = {}

local function wolf(id, col, row) return { id = id, kind = "wolf", col = col, row = row } end

local function first_bite(events, who)
    for _, e in ipairs(events) do
        if e.name == "attack_roll" and e.payload.attacker == who then return e end
    end
    return nil
end

function T.seeded_wolf_bites_the_hero_its_packmate_stands_beside()
    K.start{ class = "fighter", level = 3, id = "a", col = 5, row = 3,
        allies = { { class = "fighter", level = 3, id = "b", col = 5, row = 5 } },
        monsters = { wolf("w1", 6, 3), wolf("w2", 5, 4) } }
    RH.activate("w2")
    RH.constant(15)
    local events = H.run_turn("w2")
    RH.restore()
    local bite = first_bite(events, "w2")
    t.ok(bite ~= nil, "the wolf did not bite")
    t.eq(bite.payload.target, "a")
end

function T.seeded_lone_wolf_still_attacks_without_moving_away()
    K.start{ class = "fighter", level = 3, id = "a", col = 5, row = 3, monsters = { wolf("w1", 5, 4) } }
    RH.activate("w1")
    RH.constant(15)
    local events = H.run_turn("w1")
    RH.restore()
    t.ok(first_bite(events, "w1") ~= nil, "the lone wolf did not bite")
    t.eq(H.named(events, "move")[1], nil)
end

return T
