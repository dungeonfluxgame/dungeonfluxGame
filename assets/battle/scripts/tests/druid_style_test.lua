-- Druid play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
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

function T.wild_shapes_when_hurt_not_when_healthy()
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "wild_shape", bonus_action = true }, { kind = "end_turn" } }
    local hurt = H.unit("d", "heroes", 2, 3, 4, 20)
    t.eq(tactics.choose("d", actions, H.world(hurt, foe), {}).feature, "wild_shape")
    local well = H.unit("d", "heroes", 2, 3, 20, 20)
    t.eq(tactics.choose("d", actions, H.world(well, foe), {}).kind, "end_turn")
end

function T.seeded_hurt_druid_wild_shapes_and_a_healthy_one_does_not()
    local caster = { ability = "wis", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = {} }
    begin{ class = "druid", level = 5, id = "hero", col = 2, row = 8, hp = 40, spellcasting = caster,
        monsters = { goblin(3, 8) } }
    RH.feature("hero", "wild_shape", { forms = { "wolf" } })
    RH.patch("hero", "health", { hp = 6 })
    local hurt = H.run_turn("hero")
    RH.restore()
    t.ok(event_with(hurt, "wild_shape"), "the hurt druid did not Wild Shape")
    begin{ class = "druid", level = 5, id = "hero", col = 2, row = 8, hp = 40, spellcasting = caster,
        monsters = { goblin(3, 8) } }
    RH.feature("hero", "wild_shape", { forms = { "wolf" } })
    local well = H.run_turn("hero")
    RH.restore()
    t.eq(event_with(well, "wild_shape"), nil)
end

return T
