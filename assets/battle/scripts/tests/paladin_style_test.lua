-- Paladin play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.smites_after_a_critical_hit()
    local me = H.unit("p", "heroes", 2, 3, 30, 30)
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "feature", feature = "divine_smite", target = "g", bonus_action = true },
        { kind = "end_turn" } }
    t.eq(tactics.choose("p", actions, H.world(me, foe), { last_critical = true }).feature, "divine_smite")
end

function T.lays_on_hands_on_a_dying_ally()
    local me = H.unit("p", "heroes", 2, 3, 30, 30)
    local down = H.unit("d", "heroes", 3, 3, 0, 20)
    local foe = H.unit("g", "enemies", 15, 3, 7, 7)
    local actions = { { kind = "feature", feature = "lay_on_hands", target = "d" }, { kind = "end_turn" } }
    t.eq(tactics.choose("p", actions, H.world(me, down, foe), {}).feature, "lay_on_hands")
end

function T.scenario_smite_on_a_crit_and_aura_of_protection()
    H.scenario({ "build:paladin", "divine_smite", "aura_of_protection" }, "paladin scenario", function()
        t.ok(false, "write the seeded scenario when the Paladin features land")
    end)
end

return T
