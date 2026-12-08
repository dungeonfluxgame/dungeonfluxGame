-- Casters use cover: a hurt caster in an archer's line of fire steps behind a wall (real 3D grid).
local tactics = require("tactics")
local K = require("rules.tests.classes.kit")
local RH = require("rules.tests.helper")
t.grid{ cols = 12, rows = 9, heights = { { 3, 5, 3 }, { 3, 6, 3 }, { 3, 7, 3 }, { 3, 8, 3 } } }
local T = {}

local function begin(hp)
    K.start{ class = "wizard", level = 5, id = "hero", col = 2, row = 4, hp = 30,
        spellcasting = { ability = "int", attack_bonus = 6, save_dc = 14, slots = { { level = 1, count = 4 } }, spells = {} },
        monsters = { { id = "g", kind = "goblin", col = 9, row = 4 } } }
    RH.patch("hero", "health", { hp = hp })
    RH.activate("hero")
    local pick = tactics.choose("hero", require("rules").legal_actions("hero"), tactics.read_world(), {})
    RH.restore()
    return pick
end

function T.seeded_hurt_caster_steps_to_a_square_the_archer_cannot_see()
    local pick = begin(5)
    t.eq(pick.kind, "move")
    local last = pick.path[#pick.path]
    t.ok(host.grid.cover3d(9, 4, 1.35, last.col, last.row, 0.9) ~= "none", "the caster stopped with no cover from the archer")
end

function T.seeded_healthy_caster_does_not_hide_from_the_archer()
    local pick = begin(30)
    t.ok(pick.kind ~= "move" or pick.path[#pick.path].col >= 2, "a healthy caster retreated")
    t.ok(pick.kind ~= "end_turn")
end

return T
