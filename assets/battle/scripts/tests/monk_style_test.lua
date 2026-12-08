-- Monk play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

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
    local actions = { { kind = "feature", feature = "patient_defense", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("m", actions, H.world(me, a, b), {}).feature, "patient_defense")
end

function T.scenario_flurry_and_stunning_strike_on_a_caster()
    H.scenario({ "build:monk", "flurry_of_blows", "stunning_strike" }, "monk scenario", function()
        t.ok(false, "write the seeded scenario when the Monk features land")
    end)
end

return T
