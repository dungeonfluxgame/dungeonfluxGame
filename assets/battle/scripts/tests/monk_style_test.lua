-- Monk play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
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

function T.flurry_after_the_attack_action()
    local me = H.unit("m", "heroes", 2, 3, 20, 20)
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "feature", feature = "flurry_of_blows", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("m", actions, H.world(me, foe), {}).kind, "end_turn")
    t.eq(tactics.choose("m", actions, H.world(me, foe), { attacked = true }).feature, "flurry_of_blows")
end

function T.stunning_strike_on_a_caster()
    local me = H.unit("m", "heroes", 2, 3, 20, 20)
    local mage = H.unit("w", "enemies", 3, 3, 9, 9, { spellcasting = {} })
    local grunt = H.unit("g", "enemies", 3, 4, 7, 7)
    local actions = { { kind = "feature", feature = "stunning_strike", target = "w" },
        { kind = "feature", feature = "stunning_strike", target = "g" }, { kind = "end_turn" } }
    t.eq(tactics.choose("m", actions, H.world(me, mage, grunt), {}).target, "w")
end

function T.patient_defense_when_surrounded()
    local me = H.unit("m", "heroes", 2, 3, 20, 20)
    local a, b = H.unit("g1", "enemies", 3, 3, 7, 7), H.unit("g2", "enemies", 1, 3, 7, 7)
    local actions = { { kind = "feature", feature = "patient_defense", option = "dodge", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("m", actions, H.world(me, a, b), {}).feature, "patient_defense")
end

function T.seeded_monk_flurries_after_attacking()
    begin{ class = "monk", level = 5, id = "hero", col = 2, row = 8, monsters = { { id = "g", kind = "ogre", col = 3, row = 8 } } }
    local events = H.run_turn("hero")
    RH.restore()
    t.ok(event_with(events, "flurry_of_blows"), "no Flurry of Blows")
end

function T.seeded_monk_uses_patient_defense_when_surrounded_and_not_when_alone()
    begin{ class = "monk", level = 5, id = "hero", col = 2, row = 8, monsters = { goblin(3, 8, "g1"), goblin(1, 8, "g2") } }
    local surrounded = H.run_turn("hero")
    RH.restore()
    t.ok(event_with(surrounded, "patient_defense"), "no Patient Defense when surrounded")
    begin{ class = "monk", level = 5, id = "hero", col = 2, row = 8, monsters = { goblin(3, 8) } }
    local alone = H.run_turn("hero")
    RH.restore()
    t.eq(event_with(alone, "patient_defense"), nil)
end

return T
