-- Sorcerer play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.quickens_a_spell_when_the_bonus_action_is_free()
    local me = H.unit("s", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "quickened_spell", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("s", actions, H.world(me, foe), {}).feature, "quickened_spell")
end

function T.scenario_quickened_spell_two_spells_in_a_turn()
    H.scenario({ "build:sorcerer", "quickened_spell" }, "sorcerer scenario", function()
        t.ok(false, "write the seeded scenario when Metamagic lands")
    end)
end

return T
