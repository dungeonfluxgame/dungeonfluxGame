-- Wizard play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.shield_and_counterspell_reactions_are_taken_a_cleric_can_decline_others()
    local me = H.unit("w", "heroes", 2, 3, 10, 10, { spellcasting = {} })
    local foe = H.unit("g", "enemies", 6, 3, 7, 7)
    local world = H.world(me, foe)
    local pick = tactics.choose("w", { { kind = "cast", spell = "shield", reaction = true, target = "w" },
        { kind = "decline", reaction = true } }, world, {})
    t.eq(pick.spell, "shield")
    local counter = tactics.choose("w", { { kind = "feature", feature = "counterspell", reaction = true },
        { kind = "decline", reaction = true } }, world, {})
    t.eq(counter.feature, "counterspell")
end

function T.sculpt_spells_lets_a_fireball_ignore_nearby_allies()
    local me = H.unit("w", "heroes", 2, 3, 10, 10, { spellcasting = {}, features = { sculpt_spells = true } })
    local ally = H.unit("a", "heroes", 8, 3, 20, 20)
    local foe = H.unit("g", "enemies", 9, 3, 7, 7)
    local actions = { { kind = "cast", spell = "fireball", target = "g", point = { col = 9, row = 3 }, level = 3,
        damage = 28, damage_type = "fire" }, { kind = "end_turn" } }
    t.eq(tactics.choose("w", actions, H.world(me, ally, foe), {}).spell, "fireball")
    me.stats.features = {}
    t.eq(tactics.choose("w", actions, H.world(me, ally, foe), {}).kind, "end_turn")
end

function T.scenario_shield_counterspell_sculpt()
    H.scenario({ "build:wizard", "sculpt_spells", "counterspell" }, "wizard scenario", function()
        t.ok(false, "write the seeded scenario when the Wizard features land")
    end)
end

return T
