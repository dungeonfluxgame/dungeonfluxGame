-- Monster archetype play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.pack_tactics_wolf_picks_the_flanked_target()
    local wolf = H.unit("w", "enemies", 5, 5, 11, 11, { traits = { pack_tactics = true } })
    local mate = H.unit("w2", "enemies", 3, 4, 11, 11)
    local lone = H.unit("h1", "heroes", 6, 5, 20, 20)
    local flanked = H.unit("h2", "heroes", 4, 4, 20, 20)
    local actions = {
        { kind = "attack", weapon = "bite", target = "h1", damage = 7, damage_type = "piercing" },
        { kind = "attack", weapon = "bite", target = "h2", damage = 7, damage_type = "piercing" },
    }
    t.eq(tactics.choose("w", actions, H.world(wolf, mate, lone, flanked), {}).target, "h2")
end

function T.dragon_breathes_when_two_foes_are_in_range_and_it_has_recharged()
    local dragon = H.unit("d", "enemies", 10, 5, 100, 100)
    local a, b = H.unit("h1", "heroes", 5, 5, 20, 20), H.unit("h2", "heroes", 5, 6, 20, 20)
    local actions = { { kind = "feature", feature = "breath_weapon", point = { col = 5, row = 5 } },
        { kind = "end_turn" } }
    t.eq(tactics.choose("d", actions, H.world(dragon, a, b), {}).feature, "breath_weapon")
end

function T.ranged_kiter_steps_away_with_a_bonus_disengage()
    local archer = H.unit("a", "heroes", 2, 3, 10, 10, { attacks = { { id = "longbow", ranged = true } } })
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = {
        { kind = "attack", weapon = "longbow", target = "g", ranged = true, damage = 5, damage_type = "piercing" },
        { kind = "disengage", bonus_action = true },
        { kind = "move", path = { { col = 1, row = 3 }, { col = 0, row = 3 } } },
    }
    t.eq(tactics.choose("a", actions, H.world(archer, foe), {}).kind, "disengage")
end

function T.scenario_dragon_legendary_actions_and_breath_recharge()
    H.scenario({ "legendary_actions", "breath_weapon" }, "dragon scenario", function()
        t.ok(false, "write the seeded scenario when the Dragon stat block lands")
    end)
end

return T
