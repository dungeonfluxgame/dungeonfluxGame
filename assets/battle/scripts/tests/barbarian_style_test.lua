-- Barbarian play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.rages_when_a_foe_is_near_and_not_when_alone()
    local me = H.unit("b", "heroes", 2, 3, 30, 30)
    local foe = H.unit("g", "enemies", 5, 3, 7, 7)
    local actions = { { kind = "feature", feature = "rage", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("b", actions, H.world(me, foe), {}).feature, "rage")
    local far = H.unit("g", "enemies", 18, 3, 7, 7)
    t.eq(tactics.choose("b", actions, H.world(me, far), {}).kind, "end_turn")
end

function T.reckless_attack_only_while_healthy()
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "feature", feature = "reckless_attack" },
        { kind = "attack", weapon = "greataxe", target = "g", damage = 10, damage_type = "slashing" } }
    local healthy = H.unit("b", "heroes", 2, 3, 30, 30)
    t.eq(tactics.choose("b", actions, H.world(healthy, foe), {}).feature, "reckless_attack")
    local weak = H.unit("b", "heroes", 2, 3, 6, 30)
    t.eq(tactics.choose("b", actions, H.world(weak, foe), {}).kind, "attack")
end

function T.scenario_rage_then_reckless_attack_and_relentless_rage()
    H.scenario({ "build:barbarian", "rage", "reckless_attack", "relentless_rage" }, "barbarian scenario", function()
        t.ok(false, "write the seeded scenario when the Barbarian features land")
    end)
end

return T
