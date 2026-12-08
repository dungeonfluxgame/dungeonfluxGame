-- Cleric play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
t.grid{ cols = 12, rows = 9 }
local T = {}

local CASTER = { ability = "wis", attack_bonus = 6, save_dc = 14,
    slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } },
    spells = { { id = "spirit_guardians", level = 3, prepared = true }, { id = "guiding_bolt", level = 1, prepared = true } } }

local function begin(monsters)
    K.start{ class = "cleric", level = 5, id = "hero", col = 2, row = 4, spellcasting = CASTER, monsters = monsters }
    RH.activate("hero")
    RH.constant(15)
end

function T.spirit_guardians_once_two_foes_are_close()
    local me = H.unit("c", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local a, b = H.unit("g1", "enemies", 4, 3, 7, 7), H.unit("g2", "enemies", 4, 4, 7, 7)
    local actions = { { kind = "feature", feature = "spirit_guardians" }, { kind = "end_turn" } }
    t.eq(tactics.choose("c", actions, H.world(me, a, b), {}).feature, "spirit_guardians")
    t.eq(tactics.choose("c", actions, H.world(me, a), {}).kind, "end_turn")
end

function T.seeded_cleric_casts_spirit_guardians_when_two_foes_are_close()
    begin({ { id = "g1", kind = "goblin", col = 4, row = 4 }, { id = "g2", kind = "goblin", col = 4, row = 5 } })
    local events = H.run_turn("hero")
    RH.restore()
    t.ok(H.named(events, "spell_cast")[1] and H.named(events, "spell_cast")[1].payload.spell == "spirit_guardians",
        "no Spirit Guardians")
end

function T.seeded_cleric_does_not_cast_spirit_guardians_at_one_foe()
    begin({ { id = "g1", kind = "goblin", col = 4, row = 4 } })
    local events = H.run_turn("hero")
    RH.restore()
    local casts = H.named(events, "spell_cast")
    t.ok(#casts >= 1, "the cleric cast nothing")
    for _, e in ipairs(casts) do t.ok(e.payload.spell ~= "spirit_guardians", "cast it at one foe") end
    t.eq(casts[1].payload.spell, "guiding_bolt")
end

return T
