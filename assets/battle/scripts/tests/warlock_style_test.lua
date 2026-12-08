-- Warlock play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.hex_goes_up_first_and_only_once()
    local me = H.unit("k", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "hex", bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("k", actions, H.world(me, foe), {}).feature, "hex")
    t.eq(tactics.choose("k", actions, H.world(me, foe), { used = { ["hex:nil"] = true }, marked = true }).kind, "end_turn")
end

function T.eldritch_blast_prefers_the_target_beside_a_ledge()
    -- The runner grid is flat: a ledge needs t.grid with no_floor squares, so this uses a stub.
    local saved = host.grid.height
    host.grid.height = function(col, row) if col == 6 then return nil end return 0 end
    local me = H.unit("k", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local near_edge = H.unit("g1", "enemies", 5, 3, 7, 7)
    local inland = H.unit("g2", "enemies", 4, 5, 7, 7)
    local actions = {
        { kind = "cast", spell = "eldritch_blast", target = "g2", level = 0, damage = 5.5, damage_type = "force" },
        { kind = "cast", spell = "eldritch_blast", target = "g1", level = 0, damage = 5.5, damage_type = "force" },
    }
    local pick = tactics.choose("k", actions, H.world(me, near_edge, inland), {})
    host.grid.height = saved
    t.eq(pick.target, "g1")
end

function T.scenario_repelling_blast_off_a_ledge_makes_the_foe_fall()
    H.scenario({ "build:warlock", "repelling_blast" }, "warlock scenario", function()
        t.ok(false, "write the seeded scenario when Eldritch Invocations land")
    end)
end

return T
