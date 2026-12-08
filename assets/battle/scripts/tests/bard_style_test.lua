-- Bard play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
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

function T.inspires_an_ally_not_itself()
    local me = H.unit("b", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local ally = H.unit("a", "heroes", 3, 3, 20, 20)
    local foe = H.unit("g", "enemies", 9, 3, 7, 7)
    local actions = { { kind = "feature", feature = "bardic_inspiration", target = "b", bonus_action = true },
        { kind = "feature", feature = "bardic_inspiration", target = "a", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("b", actions, H.world(me, ally, foe), {}).target, "a")
end

function T.cutting_words_reaction_is_taken()
    local me = H.unit("b", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local pick = tactics.choose("b", { { kind = "feature", feature = "cutting_words", reaction = true },
        { kind = "decline", reaction = true } }, H.world(me, foe), {})
    t.eq(pick.feature, "cutting_words")
end

function T.seeded_bard_inspires_an_ally_before_the_fight()
    begin{ class = "bard", level = 5, id = "hero", col = 2, row = 8, spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = {} },
        allies = { { class = "fighter", level = 3, id = "ally", col = 3, row = 8 } }, monsters = { goblin(9, 8) } }
    local events = H.run_turn("hero")
    RH.restore()
    local inspired = event_with(events, "bardic_inspiration")
    t.ok(inspired, "no Bardic Inspiration")
    t.eq(inspired.payload.target, "ally")
end

function T.seeded_bard_alone_inspires_nobody()
    begin{ class = "bard", level = 5, id = "hero", col = 2, row = 8, spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = {} }, monsters = { goblin(9, 8) } }
    local events = H.run_turn("hero")
    RH.restore()
    t.eq(event_with(events, "bardic_inspiration"), nil)
end

function T.seeded_cutting_words_turns_a_hit_into_a_miss_and_not_a_miss()
    begin{ class = "bard", level = 5, id = "hero", col = 2, row = 8, spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = {} },
        allies = { { class = "fighter", level = 3, id = "ally", col = 5, row = 8 } }, monsters = { goblin(6, 8) } }
    RH.activate("g")
    RH.constant(12)
    local hit_turn = H.run_turn("g")
    RH.restore()
    t.ok(event_with(hit_turn, "cutting_words"), "no Cutting Words on a hit")
    begin{ class = "bard", level = 5, id = "hero", col = 2, row = 8, spellcasting = { ability = "cha", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = {} },
        allies = { { class = "fighter", level = 3, id = "ally", col = 5, row = 8 } }, monsters = { goblin(6, 8) } }
    RH.activate("g")
    RH.constant(2)
    local miss_turn = H.run_turn("g")
    RH.restore()
    t.eq(event_with(miss_turn, "cutting_words"), nil)
end

return T
