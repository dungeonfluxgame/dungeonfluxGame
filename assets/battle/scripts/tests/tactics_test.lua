-- Tactics tests over a hand-built world and offer list (no rules module needed).
local tactics = require("tactics")

local function combatant(id, side, col, row, hp, max, stats)
    return { id = id, side = side, col = col, row = row, hp = hp, max = max,
        stats = stats or {}, death = {}, conditions = {}, resources = {} }
end

local function world_of(...)
    local world = { by_id = {}, list = {} }
    for _, c in ipairs({ ... }) do world.by_id[c.id] = c; world.list[#world.list + 1] = c end
    return world
end

local T = {}

function T.fighter_picks_bludgeoning_against_a_skeleton()
    local skeleton = combatant("skel", "enemies", 3, 3, 13, 13,
        { damage_defenses = { vulnerabilities = { "bludgeoning" }, immunities = { "poison" } } })
    local fighter = combatant("fighter", "heroes", 2, 3, 28, 28)
    local actions = {
        { kind = "attack", weapon = "longsword", target = "skel", damage = "1d8+3", damage_type = "slashing" },
        { kind = "attack", weapon = "warhammer", target = "skel", damage = "1d8+3", damage_type = "bludgeoning" },
        { kind = "attack", weapon = "dagger", target = "skel", damage = "1d4+3", damage_type = "piercing" },
        { kind = "end_turn" },
    }
    local pick = tactics.choose("fighter", actions, world_of(fighter, skeleton), {})
    assert(pick.weapon == "warhammer", "expected warhammer, got " .. tostring(pick.weapon))
end

function T.avoids_a_resisted_damage_type()
    local target = combatant("t", "enemies", 3, 3, 20, 20, { damage_defenses = { resistances = { "slashing" } } })
    local me = combatant("me", "heroes", 2, 3, 20, 20)
    local actions = {
        { kind = "attack", weapon = "axe", target = "t", damage = "1d8+3", damage_type = "slashing" },
        { kind = "attack", weapon = "mace", target = "t", damage = "1d6+3", damage_type = "bludgeoning" },
    }
    assert(tactics.choose("me", actions, world_of(me, target), {}).weapon == "mace")
end

function T.melee_wolf_stays_after_biting()
    local wolf = combatant("wolf", "enemies", 4, 4, 11, 11)
    local hero = combatant("hero", "heroes", 3, 4, 28, 28)
    local actions = {
        { kind = "move", path = { { col = 5, row = 4 }, { col = 6, row = 4 } } },
        { kind = "move", path = { { col = 4, row = 5 } } },
        { kind = "dash" },
        { kind = "end_turn" },
    }
    local pick = tactics.choose("wolf", actions, world_of(wolf, hero), { attacked = true })
    assert(pick.kind == "end_turn", "wolf should stay, chose " .. pick.kind)
end

function T.focus_fire_on_the_wounded()
    local me = combatant("me", "heroes", 2, 3, 20, 20)
    local fresh = combatant("a", "enemies", 3, 3, 7, 7)
    local wounded = combatant("b", "enemies", 3, 4, 2, 7)
    local actions = {
        { kind = "attack", weapon = "sword", target = "a", damage = "1d8+3", damage_type = "slashing" },
        { kind = "attack", weapon = "sword", target = "b", damage = "1d8+3", damage_type = "slashing" },
    }
    assert(tactics.choose("me", actions, world_of(me, fresh, wounded), {}).target == "b")
end

function T.archer_does_not_shoot_in_melee_when_a_melee_weapon_works()
    local archer = combatant("archer", "heroes", 2, 3, 20, 20, { attacks = { { id = "longbow", ranged = true } } })
    local foe = combatant("g", "enemies", 3, 3, 7, 7)
    local actions = {
        { kind = "attack", weapon = "longbow", target = "g", ranged = true, damage = "1d8+2", damage_type = "piercing" },
        { kind = "attack", weapon = "shortsword", target = "g", damage = "1d6+2", damage_type = "piercing" },
    }
    assert(tactics.choose("archer", actions, world_of(archer, foe), {}).weapon == "shortsword")
end

function T.uses_second_wind_when_hurt()
    local me = combatant("me", "heroes", 2, 3, 8, 28)
    local foe = combatant("g", "enemies", 9, 3, 7, 7)
    local pick = tactics.choose("me", { { kind = "second_wind" }, { kind = "end_turn" } }, world_of(me, foe), {})
    assert(pick.kind == "second_wind")
end

function T.dying_hero_rolls_death_save_and_ally_helps()
    local down = combatant("down", "heroes", 2, 3, 0, 20)
    local pick = tactics.choose("down", { { kind = "death_save" } }, world_of(down), {})
    assert(pick.kind == "death_save")
    local helper = combatant("helper", "heroes", 3, 3, 20, 20)
    local foe = combatant("g", "enemies", 9, 9, 7, 7)
    local help = tactics.choose("helper",
        { { kind = "medicine", target = "down" }, { kind = "end_turn" } }, world_of(down, helper, foe), {})
    assert(help.kind == "medicine")
end

local function cleric(id, col, row, hp, max)
    return combatant(id, "heroes", col, row, hp, max, { spellcasting = { cantrips = {}, prepared = {} } })
end

function T.cleric_heals_a_dying_ally_with_healing_word_first()
    local me = cleric("wren", 2, 3, 10, 10)
    local down = combatant("down", "heroes", 6, 3, 0, 20)
    local foe = combatant("g", "enemies", 12, 3, 7, 7)
    local actions = {
        { kind = "cast", spell = "cure_wounds", target = "down", level = 1 },
        { kind = "cast", spell = "healing_word", target = "down", level = 1, bonus_action = true },
        { kind = "cast", spell = "spare_the_dying", target = "down", level = 0 },
        { kind = "end_turn" },
    }
    t.eq(tactics.choose("wren", actions, world_of(me, down, foe), {}).spell, "healing_word")
end

function T.cleric_spares_the_dying_when_no_slot_is_left()
    local me = cleric("wren", 2, 3, 10, 10)
    local down = combatant("down", "heroes", 3, 3, 0, 20)
    local foe = combatant("g", "enemies", 12, 3, 7, 7)
    local actions = {
        { kind = "cast", spell = "spare-the-dying", target = "down", level = 0 },
        { kind = "end_turn" },
    }
    t.eq(tactics.choose("wren", actions, world_of(me, down, foe), {}).spell, "spare-the-dying")
end

function T.cleric_opens_with_guiding_bolt_at_range()
    local me = cleric("wren", 2, 3, 10, 10)
    local foe = combatant("g", "enemies", 9, 3, 7, 7)
    local actions = {
        { kind = "cast", spell = "sacred_flame", target = "g", level = 0, damage = 4.5, damage_type = "radiant" },
        { kind = "cast", spell = "guiding_bolt", target = "g", level = 1, damage = 14, damage_type = "radiant" },
        { kind = "end_turn" },
    }
    t.eq(tactics.choose("wren", actions, world_of(me, foe), {}).spell, "guiding_bolt")
end

function T.cleric_steps_out_of_melee_instead_of_swinging_a_mace()
    local me = cleric("wren", 2, 3, 10, 10)
    local foe = combatant("g", "enemies", 3, 3, 7, 7)
    local actions = {
        { kind = "attack", weapon = "mace", target = "g", damage = 5.5, damage_type = "bludgeoning" },
        { kind = "move", path = { { col = 1, row = 3 }, { col = 0, row = 3 } } },
        { kind = "move", path = { { col = 1, row = 3 } } },
        { kind = "end_turn" },
    }
    local pick = tactics.choose("wren", actions, world_of(me, foe), {})
    t.eq(pick.kind, "move")
    t.eq(#pick.path, 1)
end

return T
