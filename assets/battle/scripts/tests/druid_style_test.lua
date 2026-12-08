-- Druid play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.wild_shapes_when_hurt_not_when_healthy()
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "wild_shape", bonus_action = true }, { kind = "end_turn" } }
    local hurt = H.unit("d", "heroes", 2, 3, 4, 20)
    t.eq(tactics.choose("d", actions, H.world(hurt, foe), {}).feature, "wild_shape")
    local well = H.unit("d", "heroes", 2, 3, 20, 20)
    t.eq(tactics.choose("d", actions, H.world(well, foe), {}).kind, "end_turn")
end

function T.scenario_wild_shape_second_pool_of_hit_points()
    H.scenario({ "build:druid", "wild_shape" }, "druid scenario", function()
        t.ok(false, "write the seeded scenario when Wild Shape lands")
    end)
end

return T
