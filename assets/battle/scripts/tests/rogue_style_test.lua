-- Rogue play styles. Unit tests drive tactics with synthetic offers; scenario tests are seeded
-- fights that turn on when the features land in rules.features (PENDING until then).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

function T.hides_with_cunning_action_before_attacking()
    local me = H.unit("r", "heroes", 2, 3, 20, 20, { features = { sneak_attack = { dice = "2d6" } } })
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { { kind = "feature", feature = "cunning_action", option = "hide", bonus_action = true },
        { kind = "end_turn" } }
    t.eq(tactics.choose("r", actions, H.world(me, foe), {}).option, "hide")
    t.eq(tactics.choose("r", actions, H.world(me, foe), { hid = true, used = { ["cunning_action:hide"] = true } }).kind,
        "end_turn")
end

function T.prefers_the_target_an_ally_is_beside_for_sneak_attack()
    local me = H.unit("r", "heroes", 2, 3, 20, 20, { features = { sneak_attack = { dice = "2d6" } } })
    local ally = H.unit("a", "heroes", 4, 4, 20, 20)
    local lone = H.unit("g1", "enemies", 3, 2, 7, 7)
    local flanked = H.unit("g2", "enemies", 3, 4, 7, 7)
    local actions = {
        { kind = "attack", weapon = "shortsword", target = "g1", damage = 5.5, damage_type = "piercing" },
        { kind = "attack", weapon = "shortsword", target = "g2", damage = 5.5, damage_type = "piercing" },
    }
    t.eq(tactics.choose("r", actions, H.world(me, ally, lone, flanked), {}).target, "g2")
end

function T.hurt_rogue_beside_a_foe_disengages_with_cunning_action()
    local me = H.unit("r", "heroes", 2, 3, 4, 20)
    local foe = H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "feature", feature = "cunning_action", option = "disengage", bonus_action = true },
        { kind = "end_turn" } }
    t.eq(tactics.choose("r", actions, H.world(me, foe), {}).option, "disengage")
end

function T.scenario_sneak_attack_from_hiding_and_uncanny_dodge()
    H.scenario({ "build:rogue", "sneak_attack", "cunning_action", "uncanny_dodge" }, "rogue scenario", function()
        t.ok(false, "write the seeded scenario when the Rogue features land")
    end)
end

function T.scenario_evasion_takes_nothing_from_a_fireball_save_success()
    H.scenario({ "build:rogue", "evasion" }, "evasion scenario", function()
        t.ok(false, "write the seeded scenario when Evasion lands")
    end)
end

return T
