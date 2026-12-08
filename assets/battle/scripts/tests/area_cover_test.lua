-- Aiming areas, line of fire, cover and Lightning Bolt lines. Unit tests drive tactics with
-- offers shaped like C's area offers (`foes` and `allies` id lists) and a stubbed cover query;
-- the seeded scenarios use C's area offers; cover scenarios are in cover_style_test.lua.
local tactics = require("tactics")
local H = require("tests.style_helper")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
local T = {}

local function with_cover(fn, body)
    local saved, saved3d = host.grid.cover, host.grid.cover3d
    host.grid.cover = fn
    host.grid.cover3d = function(fc, fr, _, tc, tr) return fn(fc, fr, tc, tr) end
    local ok, err = pcall(body)
    host.grid.cover, host.grid.cover3d = saved, saved3d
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

local function wizard_with(spell_ids, monsters, allies_extra)
    local spells = {}
    for _, id in ipairs(spell_ids) do spells[#spells + 1] = { id = id, level = id == "fireball" and 3 or 1, prepared = true } end
    local allies = allies_extra or {}
    K.start{ class = "wizard", level = 5, id = "hero", col = 1, row = 4, hp = 30,
        spellcasting = { ability = "int", attack_bonus = 6, save_dc = 14,
            slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } }, spells = spells },
        allies = allies, monsters = monsters }
    RH.activate("hero")
    return require("rules").legal_actions("hero")
end

local function gob(id, col, row) return { id = id, kind = "goblin", col = col, row = row } end

function T.seeded_fireball_is_placed_to_catch_most_foes_and_no_allies()
    local actions = wizard_with({ "fireball" }, { gob("g1", 9, 4), gob("g2", 10, 4), gob("g3", 9, 5), gob("far", 3, 0) },
        { { class = "fighter", level = 3, id = "ally", col = 9, row = 7 } })
    local pick = tactics.choose("hero", actions, tactics.read_world(), {})
    RH.restore()
    t.eq(pick.spell, "fireball")
    t.ok(#pick.foes >= 3, "the Fireball caught " .. #pick.foes .. " foes")
    t.eq(#pick.allies, 0)
end

function T.seeded_fireball_is_not_cast_at_a_lone_foe_beside_an_ally()
    local actions = wizard_with({ "fireball" }, { gob("g1", 9, 4) },
        { { class = "fighter", level = 3, id = "ally", col = 9, row = 5 } })
    local pick = tactics.choose("hero", actions, tactics.read_world(), {})
    RH.restore()
    t.ok(pick.spell ~= "fireball" or #(pick.allies or {}) == 0, "Fireball would have caught the ally")
end

function T.seeded_cone_is_aimed_at_the_foes_and_not_the_ally()
    local actions = wizard_with({ "burning_hands" }, { gob("g1", 3, 4), gob("g2", 3, 5), gob("g3", 4, 4) },
        { { class = "fighter", level = 3, id = "ally", col = 1, row = 7 } })
    local pick = tactics.choose("hero", actions, tactics.read_world(), {})
    RH.restore()
    t.eq(pick.spell, "burning_hands")
    t.ok(#pick.foes >= 2, "the cone caught " .. #pick.foes .. " foes")
    t.eq(#pick.allies, 0)
end

return T
