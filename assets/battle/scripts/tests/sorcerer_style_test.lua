-- Sorcerer play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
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

function T.quickens_a_spell_when_the_bonus_action_is_free()
    local me = H.unit("s", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "quickened_spell", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("s", actions, H.world(me, foe), {}).feature, "quickened_spell")
end

function T.seeded_sorcerer_enters_innate_sorcery_with_a_foe_near_and_not_alone()
    begin{ class = "sorcerer", level = 5, id = "hero", col = 2, row = 8, spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = {} },
        monsters = { goblin(8, 8) } }
    local near = H.run_turn("hero")
    RH.restore()
    t.ok(event_with(near, "innate_sorcery"), "no Innate Sorcery")
    local me = H.unit("s", "heroes", 0, 0, 30, 30, { spellcasting = {} })
    local far = H.unit("g", "enemies", 19, 0, 7, 7)
    local actions = { { kind = "feature", feature = "innate_sorcery", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("s", actions, H.world(me, far), {}).kind, "end_turn")
end

function T.scenario_quickened_spell_two_spells_in_a_turn()
    print("PENDING quickened spell: the cast_options hook exists but no Metamagic feature (Quickened Spell) uses it yet (rules/features/sorcerer.lua)")
end

return T
