-- Cleric play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.spirit_guardians_once_two_foes_are_close()
    local me = H.unit("c", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local a, b = H.unit("g1", "enemies", 4, 3, 7, 7), H.unit("g2", "enemies", 4, 4, 7, 7)
    local actions = { { kind = "feature", feature = "spirit_guardians" }, { kind = "end_turn" } }
    t.eq(tactics.choose("c", actions, H.world(me, a, b), {}).feature, "spirit_guardians")
    t.eq(tactics.choose("c", actions, H.world(me, a), {}).kind, "end_turn")
end

function T.scenario_spirit_guardians_kept_up_and_concentration_protected()
    H.scenario({ "build:cleric", "spirit_guardians" }, "cleric scenario", function()
        t.ok(false, "write the seeded scenario when the Cleric features land")
    end)
end

return T
