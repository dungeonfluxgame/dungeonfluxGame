-- Aiming areas, line of fire, cover and Lightning Bolt lines. Unit tests drive tactics with
-- offers shaped like C's area offers (`foes` and `allies` id lists) and a stubbed cover query;
-- the seeded scenarios wait for C's area and cover API (PENDING until it lands).
local tactics = require("tactics")
local H = require("tests.style_helper")
local T = {}

local function with_cover(fn, body)
    local saved = host.grid.cover
    host.grid.cover = fn
    local ok, err = pcall(body)
    host.grid.cover = saved
    if not ok then error(err, 0) end
end

local function mage(extra) return H.unit("w", "heroes", 2, 5, 10, 10, { spellcasting = {}, features = extra or {} }) end

local function fireball(point, foes, allies)
    return { kind = "cast", spell = "fireball", level = 3, point = point, foes = foes, allies = allies,
        damage = 28, damage_type = "fire" }
end

function T.fireball_origin_catches_the_most_foe_hit_points()
    local me = mage()
    local g1, g2, g3 = H.unit("g1", "enemies", 9, 5, 7, 7), H.unit("g2", "enemies", 9, 6, 7, 7),
        H.unit("g3", "enemies", 14, 5, 28, 28)
    local actions = {
        fireball({ col = 14, row = 5 }, { "g3" }, {}),
        fireball({ col = 9, row = 5 }, { "g1", "g2" }, {}),
        { kind = "end_turn" },
    }
    t.eq(tactics.choose("w", actions, H.world(me, g1, g2, g3), {}).point.col, 14)
    g3.hp = 7
    t.eq(tactics.choose("w", actions, H.world(me, g1, g2, g3), {}).point.col, 9)
end

function T.fireball_never_catches_allies_unless_sculpt_spells()
    local me = mage()
    local ally = H.unit("a", "heroes", 9, 6, 20, 20)
    local g1, g2 = H.unit("g1", "enemies", 9, 5, 7, 7), H.unit("g2", "enemies", 9, 4, 7, 7)
    local actions = {
        fireball({ col = 9, row = 5 }, { "g1", "g2" }, { "a" }),
        { kind = "end_turn" },
    }
    t.eq(tactics.choose("w", actions, H.world(me, ally, g1, g2), {}).kind, "end_turn")
    me.stats.features = { sculpt_spells = true }
    t.eq(tactics.choose("w", actions, H.world(me, ally, g1, g2), {}).spell, "fireball")
end

function T.ranged_attacker_steps_to_a_square_with_a_clear_line_of_fire()
    local archer = H.unit("a", "heroes", 2, 5, 20, 20, { attacks = { { id = "longbow", ranged = true } } })
    local foe = H.unit("g", "enemies", 10, 5, 7, 7)
    local actions = {
        { kind = "attack", weapon = "longbow", target = "g", ranged = true, damage = 6, damage_type = "piercing",
          cover = "three_quarters" },
        { kind = "move", path = { { col = 2, row = 4 } } },
        { kind = "end_turn" },
    }
    with_cover(function(fc, fr, tc, tr)
        if fc == 2 and fr == 5 then return "three_quarters" end
        return "none"
    end, function()
        t.eq(tactics.choose("a", actions, H.world(archer, foe), {}).kind, "move")
    end)
end

function T.attack_without_cover_beats_attack_with_cover()
    local archer = H.unit("a", "heroes", 2, 5, 20, 20, { attacks = { { id = "longbow", ranged = true } } })
    local covered, open = H.unit("g1", "enemies", 10, 5, 7, 7), H.unit("g2", "enemies", 10, 7, 7, 7)
    local actions = {
        { kind = "attack", weapon = "longbow", target = "g1", ranged = true, damage = 6, cover = "half" },
        { kind = "attack", weapon = "longbow", target = "g2", ranged = true, damage = 6, cover = "none" },
    }
    t.eq(tactics.choose("a", actions, H.world(archer, covered, open), {}).target, "g2")
end

function T.hurt_creature_stands_behind_cover_from_a_ranged_foe()
    local me = H.unit("h", "heroes", 2, 5, 3, 20)
    local archer = H.unit("g", "enemies", 12, 5, 7, 7, { attacks = { { id = "shortbow", ranged = true } } })
    local actions = {
        { kind = "move", path = { { col = 2, row = 6 } } },
        { kind = "move", path = { { col = 2, row = 4 } } },
        { kind = "end_turn" },
    }
    with_cover(function(fc, fr, tc, tr)
        if tc == 2 and tr == 6 then return "three_quarters" end
        return "none"
    end, function()
        local pick = tactics.choose("h", actions, H.world(me, archer), {})
        t.eq(pick.kind, "move")
        t.eq(pick.path[1].row, 6)
    end)
end

function T.does_not_stand_in_a_line_with_allies_in_front_of_a_foe_caster()
    local me = H.unit("h", "heroes", 6, 5, 20, 20)
    local ally = H.unit("a", "heroes", 5, 5, 20, 20)
    local caster = H.unit("m", "enemies", 2, 5, 9, 9, { spellcasting = {} })
    local actions = {
        { kind = "move", path = { { col = 6, row = 6 } } },
        { kind = "move", path = { { col = 7, row = 5 } } },
        { kind = "attack", weapon = "sling", target = "m", ranged = true, damage = 3 },
    }
    t.eq(tactics.choose("h", actions, H.world(me, ally, caster), {}).path[1].row, 6)
end

function T.scenario_area_and_cover_with_the_rules_api()
    print("PENDING area/cover scenarios: waiting for C's area offers (foes/allies lists) and cover3d")
end

return T
