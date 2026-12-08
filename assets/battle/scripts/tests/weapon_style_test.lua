-- Weapon play styles: how an archer, a reach fighter, a thrower, a dual wielder, a mastery user,
-- a crossbow user and an archer with an empty quiver use their weapons. Unit tests drive tactics
-- with synthetic offers; the last test is a seeded fight. Each style has a "not when wrong" test.
local tactics = require("tactics")
local H = require("tests.style_helper")
local RH = require("rules.tests.helper")
t.grid{ cols = 12, rows = 9 }
local T = {}

local function archer_at(col, row, extra)
    local stats = { attacks = { { id = "longbow", ranged = true, melee = false, ammunition = "arrow", damage_avg = 8 },
        { id = "shortsword", melee = true, damage_avg = 5 } } }
    for k, v in pairs(extra or {}) do stats[k] = v end
    local unit = H.unit("a", "heroes", col, row, 20, 20, stats)
    unit.resources = { ammunition = { arrow = 10 } }
    return unit
end

local function shot(target, extra)
    local a = { kind = "attack", weapon = "longbow", target = target, ranged = true, mode = "ranged", damage = 8,
        damage_type = "piercing" }
    for k, v in pairs(extra or {}) do a[k] = v end
    return a
end

-- Archer ------------------------------------------------------------------------------------

function T.archer_beside_a_foe_steps_back_rather_than_shoot_at_disadvantage()
    local me, foe = archer_at(2, 3), H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { shot("g", { disadvantage = true }),
        { kind = "move", path = { { col = 1, row = 3 } } }, { kind = "move", path = { { col = 0, row = 3 } } },
        { kind = "end_turn" } }
    local pick = tactics.choose("a", actions, H.world(me, foe), {})
    t.eq(pick.kind, "move")
end

function T.archer_with_a_bonus_disengage_uses_it_first()
    local me, foe = archer_at(2, 3), H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { shot("g", { disadvantage = true }), { kind = "disengage", bonus_action = true },
        { kind = "move", path = { { col = 1, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("a", actions, H.world(me, foe), {}).kind, "disengage")
end

function T.archer_at_range_just_shoots_and_does_not_step_back()
    local me, foe = archer_at(2, 3), H.unit("g", "enemies", 8, 3, 7, 7)
    local actions = { shot("g"), { kind = "move", path = { { col = 1, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("a", actions, H.world(me, foe), {}).kind, "attack")
end

function T.archer_beside_a_foe_without_disadvantage_still_shoots()
    local me, foe = archer_at(2, 3), H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { shot("g"), { kind = "move", path = { { col = 1, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("a", actions, H.world(me, foe), {}).kind, "attack")
end

function T.hurt_archer_stands_behind_cover_from_a_foe_archer()
    local me = archer_at(2, 5)
    me.hp = 4
    local foe = H.unit("g", "enemies", 10, 5, 7, 7, { attacks = { { id = "bow", ranged = true } } })
    local actions = { { kind = "move", path = { { col = 2, row = 6 } } }, { kind = "move", path = { { col = 2, row = 4 } } },
        { kind = "end_turn" } }
    local saved, saved3d = host.grid.cover, host.grid.cover3d
    host.grid.cover = function(_, _, tc, tr) return (tc == 2 and tr == 6) and "three_quarters" or "none" end
    host.grid.cover3d = function(_, _, _, tc, tr) return host.grid.cover(0, 0, tc, tr) end
    local pick = tactics.choose("a", actions, H.world(me, foe), {})
    host.grid.cover, host.grid.cover3d = saved, saved3d
    t.eq(pick.path[1].row, 6)
end

-- Reach fighter -----------------------------------------------------------------------------

local function reach_fighter(col, row)
    return H.unit("r", "heroes", col, row, 30, 30, { attacks = { { id = "glaive", melee = true, reach = 10,
        damage_avg = 11 } } })
end

function T.reach_fighter_attacks_from_ten_feet_without_closing()
    local me, foe = reach_fighter(2, 3), H.unit("g", "enemies", 4, 3, 7, 7)
    local actions = { { kind = "attack", weapon = "glaive", target = "g", damage = 11, reach = 10, distance = 10 },
        { kind = "move", path = { { col = 3, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("r", actions, H.world(me, foe), {}).kind, "attack")
end

function T.reach_fighter_takes_the_opportunity_attack_as_a_foe_closes()
    local me, foe = reach_fighter(2, 3), H.unit("g", "enemies", 4, 3, 7, 7)
    local actions = { { kind = "opportunity", attack = "glaive", weapon = "glaive", target = "g", damage = 11,
        reaction = true }, { kind = "decline", reaction = true } }
    t.eq(tactics.choose("r", actions, H.world(me, foe), {}).kind, "opportunity")
end

function T.reach_fighter_out_of_reach_walks_up()
    local me, foe = reach_fighter(2, 3), H.unit("g", "enemies", 9, 3, 7, 7)
    local actions = { { kind = "move", path = { { col = 3, row = 3 }, { col = 4, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("r", actions, H.world(me, foe), {}).kind, "move")
end

-- Thrower -----------------------------------------------------------------------------------

local function javelin_thrower()
    return H.unit("j", "heroes", 2, 3, 20, 20, { attacks = { { id = "javelin", melee = true, ranged = true,
        thrown = true, damage_avg = 6.5 } } })
end

local function throw(target)
    return { kind = "attack", weapon = "javelin", target = target, mode = "ranged", ranged = true, damage = 6.5,
        damage_type = "piercing" }
end

function T.thrower_throws_javelins_from_range()
    local me, foe = javelin_thrower(), H.unit("g", "enemies", 7, 3, 7, 7)
    local actions = { throw("g"), { kind = "move", path = { { col = 3, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("j", actions, H.world(me, foe), {}).kind, "attack")
end

function T.thrower_with_no_javelins_left_closes_to_melee()
    local me, foe = javelin_thrower(), H.unit("g", "enemies", 7, 3, 7, 7)
    local actions = { { kind = "move", path = { { col = 3, row = 3 }, { col = 4, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("j", actions, H.world(me, foe), {}).kind, "move")
end

function T.a_greatsword_fighter_does_not_throw_a_spare_javelin()
    local me = H.unit("f", "heroes", 2, 3, 30, 30, { attacks = {
        { id = "greatsword", melee = true, damage_avg = 10 },
        { id = "javelin", melee = true, ranged = true, thrown = true, damage_avg = 6.5 } } })
    local foe = H.unit("g", "enemies", 7, 3, 7, 7)
    local actions = { throw("g"), { kind = "move", path = { { col = 3, row = 3 } } }, { kind = "end_turn" } }
    t.eq(tactics.choose("f", actions, H.world(me, foe), {}).kind, "move")
end

-- Dual wielder ------------------------------------------------------------------------------

function T.dual_wielder_makes_the_light_extra_attack()
    local me, foe = H.unit("d", "heroes", 2, 3, 20, 20), H.unit("g", "enemies", 3, 3, 7, 7)
    local actions = { { kind = "attack", weapon = "shortsword", target = "g", damage = 5, light = true,
        bonus_action = true }, { kind = "end_turn" } }
    t.eq(tactics.choose("d", actions, H.world(me, foe), { attacked = true }).light, true)
end

function T.dual_wielder_does_not_attack_when_the_light_attack_is_not_offered()
    local me, foe = H.unit("d", "heroes", 2, 3, 20, 20), H.unit("g", "enemies", 3, 3, 7, 7)
    t.eq(tactics.choose("d", { { kind = "end_turn" } }, H.world(me, foe), { attacked = true }).kind, "end_turn")
end

-- Masteries ---------------------------------------------------------------------------------

local function two_weapons(first_mastery, second_mastery, per_action)
    return H.unit("m", "heroes", 2, 3, 30, 30, { attacks_per_action = per_action or 2, attacks = {
        { id = "w1", melee = true, mastery = first_mastery, damage_avg = 7 },
        { id = "w2", melee = true, mastery = second_mastery, damage_avg = 7 } } })
end

local function melee(weapon, target) return { kind = "attack", weapon = weapon, target = target, damage = 7 } end

function T.topple_first_then_the_foe_is_prone()
    local me, foe = two_weapons("topple", "sap"), H.unit("g", "enemies", 3, 3, 30, 30)
    local pick = tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(me, foe), {})
    t.eq(pick.weapon, "w1")
    foe.conditions.prone = {}
    t.eq(tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(me, foe), {}).weapon, "w2")
end

function T.vex_leads_a_chain_of_attacks_and_not_a_single_one()
    local me, foe = two_weapons("vex", "sap"), H.unit("g", "enemies", 3, 3, 30, 30)
    t.eq(tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(me, foe), {}).weapon, "w1")
    local single = two_weapons("vex", nil, 1)
    t.eq(tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(single, foe), {}).weapon, "w2")
end

function T.graze_against_a_high_armour_class_only()
    local me = two_weapons("graze", nil, 1)
    local armoured = H.unit("g", "enemies", 3, 3, 30, 30, { ac = 18 })
    t.eq(tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(me, armoured), {}).weapon, "w1")
    local soft = H.unit("g", "enemies", 3, 3, 30, 30, { ac = 11 })
    t.eq(tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(me, soft), {}).weapon, "w2")
end

function T.push_mastery_shoves_a_foe_off_a_ledge_and_not_on_flat_ground()
    local me, foe = two_weapons("push", nil, 1), H.unit("g", "enemies", 3, 3, 30, 30)
    local saved = host.grid.height
    host.grid.height = function(col) if col >= 5 then return nil end return 0 end
    local pick = tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(me, foe), {})
    host.grid.height = saved
    t.eq(pick.weapon, "w1")
    t.eq(pick.push, true)
    local flat = tactics.choose("m", { melee("w2", "g"), melee("w1", "g") }, H.world(me, foe), {})
    t.eq(flat.push, nil)
end

-- Crossbow ----------------------------------------------------------------------------------

function T.crossbow_user_does_not_try_a_second_shot_of_extra_attack()
    local me = H.unit("c", "heroes", 2, 3, 20, 20, { attacks_per_action = 2, attacks = {
        { id = "light_crossbow", ranged = true, ammunition = "bolt", damage_avg = 6 } } })
    me.resources = { ammunition = { bolt = 10 } }
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    local bolt = { kind = "attack", weapon = "light_crossbow", target = "g", mode = "ranged", ranged = true, damage = 6 }
    t.eq(tactics.choose("c", { bolt, { kind = "end_turn" } }, H.world(me, foe), {}).weapon, "light_crossbow")
    t.eq(tactics.choose("c", { bolt, { kind = "end_turn" } }, H.world(me, foe), { attacked = true }).kind, "end_turn")
end

function T.a_longbow_archer_may_repeat_its_shot_with_extra_attack()
    local me = archer_at(2, 3, { attacks_per_action = 2 })
    local foe = H.unit("g", "enemies", 8, 3, 7, 7)
    t.eq(tactics.choose("a", { shot("g"), { kind = "end_turn" } }, H.world(me, foe), { attacked = true }).kind, "attack")
end

-- Out of ammunition -------------------------------------------------------------------------

function T.archer_out_of_arrows_closes_to_melee()
    local me, foe = archer_at(2, 3), H.unit("g", "enemies", 9, 3, 7, 7)
    me.resources = { ammunition = { arrow = 0 } }
    local actions = { { kind = "move", path = { { col = 3, row = 3 }, { col = 4, row = 3 }, { col = 5, row = 3 },
        { col = 6, row = 3 }, { col = 7, row = 3 }, { col = 8, row = 3 } } }, { kind = "end_turn" } }
    local pick = tactics.choose("a", actions, H.world(me, foe), {})
    t.eq(pick.kind, "move")
    t.eq(pick.path[#pick.path].col, 8)
end

function T.archer_with_arrows_does_not_walk_up_to_melee()
    local me, foe = archer_at(2, 3), H.unit("g", "enemies", 12, 3, 7, 7)
    local actions = { { kind = "move", path = { { col = 3, row = 3 }, { col = 4, row = 3 }, { col = 5, row = 3 },
        { col = 6, row = 3 }, { col = 7, row = 3 }, { col = 8, row = 3 }, { col = 9, row = 3 },
        { col = 10, row = 3 }, { col = 11, row = 3 } } }, { kind = "end_turn" } }
    local pick = tactics.choose("a", actions, H.world(me, foe), {})
    t.ok(pick.kind == "move" or pick.kind == "end_turn", "unexpected action " .. tostring(pick.kind))
    -- It may close to shooting range but never to melee reach (5 ft).
    if pick.kind == "move" then
        t.ok(math.abs(pick.path[#pick.path].col - foe.col) > 1, "walked into melee reach")
    end
end

function T.seeded_archer_with_an_empty_quiver_fights_in_melee()
    RH.start({ heroes = { { id = "archer", class = "fighter", build = "longbow", level = 3, col = 2, row = 4 } },
        monsters = { { id = "g", kind = "goblin", col = 8, row = 4 } } })
    RH.patch("archer", "res", { ammunition = { arrow = 0 } })
    RH.activate("archer")
    RH.constant(15)
    local melee_swing = false
    for _ = 1, 4 do
        for _, e in ipairs(H.run_turn("archer")) do
            if e.name == "attack_roll" and e.payload.attacker == "archer" and e.payload.mode == "melee" then
                melee_swing = true
            end
        end
        if melee_swing then break end
        RH.activate("archer")
    end
    RH.restore()
    t.ok(melee_swing, "the archer with no arrows never swung a melee weapon")
end

return T
