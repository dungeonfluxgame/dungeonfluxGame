-- Line of fire and areas of effect (planning/battle-lua.md "Line of fire and areas of effect";
-- SRD 5.2.1 Cover p. 15, Area of Effect p. 177 and the shapes pp. 179-187). The file's grid has a
-- wall between columns 11 and 12 on rows 0-3 (a room east of it) and two ledges at columns 15-19:
-- rows 10-14 at 6 m and rows 15-19 at 7 m.
local H = require("rules.tests.helper")
local rules = require("rules")
local area = require("rules.area")
local attack = require("rules.attack")
local saves = require("rules.saves")
local grid = require("rules.grid")
local stats = require("rules.stats")
local state = require("rules.state")

local heights, walls = {}, {}
for col = 15, 19 do
    for row = 10, 19 do heights[#heights + 1] = { col, row, row <= 14 and 6.0 or 7.0 } end
end
for row = 0, 3 do
    for dr = -1, 1 do
        if row + dr >= 0 then walls[#walls + 1] = { 11, row, 12, row + dr } end
    end
end
t.grid({ cols = 20, rows = 20, heights = heights, walls = walls })

local function start(heroes, monsters)
    H.start({ heroes = heroes, monsters = monsters })
    H.activate(heroes[1].id)
end

local function wizard(col, row) return { id = "wizard", class = "wizard", level = 5, col = col, row = row } end
local function bandit(id, col, row) return { id = id, kind = "bandit", col = col, row = row } end

local function set(squares)
    local out = {}
    for _, square in ipairs(squares) do out[square.col .. "," .. square.row] = true end
    return out
end

local function ids(affected)
    local out = {}
    for _, entry in ipairs(affected) do out[#out + 1] = entry.view.id end
    table.sort(out)
    return out
end

H.test("Fireball's 20 ft Sphere covers the 9 by 9 squares around its point; the wall keeps it out of the room", function()
    start({ wizard(2, 8) }, { bandit("foe", 19, 19) })
    local open = area.template(H.ctx(), { shape = "sphere", size = 20, origin = { col = 5, row = 6 } })
    t.eq(#open.squares, 81)
    local inside = set(open.squares)
    t.ok(inside["1,2"] and inside["9,10"] and inside["5,6"], "corners and the point of origin")
    t.ok(not inside["0,6"] and not inside["10,6"], "25 ft away")
    local walled = area.template(H.ctx(), { shape = "sphere", size = 20, origin = { col = 10, row = 1 } })
    inside = set(walled.squares)
    t.ok(inside["11,1"], "this side of the wall")
    for _, square in ipairs(walled.squares) do t.ok(square.col <= 11 or square.row >= 5, "inside the room: " .. square.col) end
    t.ok(inside["9,5"] and inside["11,3"], "this side of the wall")
end)

H.test("a 15 ft Cone from each of the 8 directions: 7 squares straight, 6 on a diagonal, never the caster", function()
    start({ wizard(5, 6) }, { bandit("foe", 19, 0) })
    local caster = H.view("wizard")
    local counts = {}
    for _, d in ipairs({ { 1, 0 }, { 1, 1 }, { 0, 1 }, { -1, 1 }, { -1, 0 }, { -1, -1 }, { 0, -1 }, { 1, -1 } }) do
        local cone = area.template(H.ctx(), { shape = "cone", size = 15, source = caster,
            toward = { col = 5 + 3 * d[1], row = 6 + 3 * d[2] } })
        counts[#counts + 1] = #cone.squares
        t.ok(not set(cone.squares)["5,6"], "the caster's square")
    end
    t.eq(counts, { 7, 6, 7, 6, 7, 6, 7, 6 })
    local east = set(area.template(H.ctx(), { shape = "cone", size = 15, source = caster, toward = { col = 8, row = 6 } }).squares)
    for _, key in ipairs({ "6,6", "7,5", "7,6", "7,7", "8,5", "8,6", "8,7" }) do t.ok(east[key], key) end
end)

H.test("a 100 ft Line stops at the wall; a Line is 5 ft wide along its length", function()
    start({ wizard(2, 1) }, { bandit("foe", 19, 19) })
    local line = area.template(H.ctx(), { shape = "line", size = 100, source = H.view("wizard"), toward = { col = 3, row = 1 } })
    t.eq(#line.squares, 9, "columns 3 to 11")
    for _, square in ipairs(line.squares) do t.eq(square.row, 1) end
    local open = area.template(H.ctx(), { shape = "line", size = 30, source = H.view("wizard"), toward = { col = 2, row = 7 } })
    t.eq(#open.squares, 6)
end)

H.test("an Emanation surrounds its source, leaves out the source's space and moves with it", function()
    start({ wizard(5, 6) }, { bandit("foe", 19, 0) })
    local around = area.template(H.ctx(), { shape = "emanation", size = 15, source = H.view("wizard") })
    t.eq(#around.squares, 7 * 7 - 1)
    t.ok(not set(around.squares)["5,6"], "not the source")
    H.place("wizard", 7, 6)
    local moved = set(area.template(H.ctx(), { shape = "emanation", size = 15, source = H.view("wizard") }).squares)
    t.ok(moved["10,6"] and not moved["3,6"], "it follows the caster")
end)

H.test("a Fireball reaches a creature on a 6 m ledge only when the Sphere includes its height", function()
    start({ wizard(2, 12) }, { bandit("low", 15, 12), bandit("high", 15, 16) })
    local sphere = area.template(H.ctx(), { shape = "sphere", size = 20, origin = { col = 12, row = 14 } })
    t.eq(ids(area.affected(H.ctx(), sphere, { source = H.view("wizard") })), { "low" },
        "6 m is 19.7 ft up; 7 m is 23 ft")
    t.eq(grid.distance(H.view("wizard"), H.view("low")), 65)
    t.eq(grid.distance_between(14, 12, 1, 15, 12, 1), 20, "the ledge's height is the larger distance")
end)

H.test("a creature is affected by any square of its space; the caster only when the spell says so", function()
    start({ wizard(5, 6) }, { { id = "ogre", kind = "ogre", col = 9, row = 6 } })
    local sphere = area.template(H.ctx(), { shape = "sphere", size = 20, origin = { col = 5, row = 6 } })
    t.eq(ids(area.affected(H.ctx(), sphere, { source = H.view("wizard") })), { "ogre" }, "one of its 4 squares")
    t.eq(ids(area.affected(H.ctx(), sphere, { source = H.view("wizard"), include_source = true })), { "ogre", "wizard" })
end)

H.test("Fireball through rules.apply: the event carries the area; offers list the foes and allies caught", function()
    start({ wizard(2, 14), { id = "ally", col = 9, row = 16 } },
        { bandit("b1", 9, 14), bandit("b2", 10, 14), bandit("far", 19, 0) })
    local list = rules.legal_actions("wizard")
    local caught = nil
    for _, option in ipairs(list) do
        if option.spell == "fireball" and option.point.col == 9 and option.point.row == 14 then caught = option end
    end
    t.ok(caught ~= nil, "a Fireball on b1")
    t.eq(caught.foes, { "b1", "b2" })
    t.eq(caught.allies, { "ally" })
    H.constant(1)
    local ok, events = rules.apply("wizard", { kind = "cast", spell = "fireball", point = { col = 9, row = 14 } })
    H.restore()
    t.ok(ok, tostring(events))
    local cast = H.named(events, "spell_cast")[1]
    t.eq(cast.area.shape, "sphere")
    t.eq(cast.area.origin, { col = 9, row = 14, h = 0 })
    t.eq(cast.area.size_ft, 20)
    t.eq(#cast.area.squares, 81)
    t.eq(#H.named(events, "saving_throw"), 3)
end)

H.test("Fireball needs a point the caster sees within 150 ft", function()
    start({ wizard(10, 1) }, { bandit("foe", 14, 1) })
    local _, reason = rules.apply("wizard", { kind = "cast", spell = "fireball", point = { col = 14, row = 1 } })
    t.eq(reason, "no_line_of_sight", "behind the wall")
end)

---------------------------------------------------------------- line of fire

H.test("a wall blocks sight: Total Cover refuses the target", function()
    start({ { id = "hero", col = 10, row = 1 } }, { bandit("foe", 13, 1) })
    t.eq(grid.line_of_sight(H.view("hero"), H.view("foe")), false)
    local hero = H.view("hero")
    local ok, reason = attack.check(H.ctx(), hero, stats.attack(hero.stats, "javelin") or hero.stats.attacks[1],
        H.view("foe"), "ranged")
    t.eq(ok, false)
    t.ok(reason == "total_cover" or reason == "not_ranged", tostring(reason))
    t.eq(grid.cover(H.ctx(), hero, H.view("foe"), state.all(H.ctx())), "total")
end)

H.test("a creature between attacker and target gives Half Cover: +2 AC (corner method)", function()
    start({ { id = "hero", col = 2, row = 8 } }, { bandit("foe", 6, 8), bandit("between", 4, 8), bandit("aside", 4, 10) })
    local hero, foe = H.view("hero"), H.view("foe")
    t.eq(grid.cover(H.ctx(), hero, foe, state.all(H.ctx())), "half")
    t.eq(attack.armor_class(foe, "half"), foe.stats.ac + 2)
    H.place("between", 3, 10)
    t.eq(grid.cover(H.ctx(), H.view("hero"), H.view("foe"), state.all(H.ctx())), "none", "off the lines")
end)

H.test("Three-Quarters Cover gives +5 to a Dexterity save", function()
    start({ { id = "hero", col = 2, row = 8 } }, { bandit("foe", 6, 8) })
    H.rig({ { 10 } })
    local result = saves.roll(H.ctx(), H.view("foe"), "dex", 15, { cover = "three_quarters" })
    t.eq(result.cover_bonus, 5)
    t.eq(result.total, 10 + H.view("foe").stats.saves.dex + 5)
end)

H.test("long range gives Disadvantage; beyond long range the attack is not offered", function()
    start({ { id = "hero", col = 0, row = 19 } }, { bandit("foe", 13, 19) })
    local hero = H.view("hero")
    local javelin = stats.attack(hero.stats, "javelin")
    t.eq(javelin.range, { 30, 120 })
    local _, disadvantage = attack.reasons(H.ctx(), hero, H.view("foe"), { mode = "ranged", range = javelin.range })
    t.eq(disadvantage, { "long_range" })
    local list = rules.legal_actions("hero")
    t.eq(H.find(list, { kind = "attack", weapon = "javelin", target = "foe" }).disadvantage, true, "65 ft: long range")
    t.eq(H.find(list, { kind = "attack", weapon = "spear", target = "foe" }), nil, "a 20/60 spear can't reach 65 ft")
end)

H.test("a Cube placed at a point (no aim) is centred on it and covers size/5 squares a side", function()
    start({ wizard(1, 8) }, { bandit("foe", 19, 0) })
    local cube = area.template(H.ctx(), { shape = "cube", size = 30, origin = { col = 5, row = 8 } })
    t.eq(#cube.squares, 36)
    local inside = set(cube.squares)
    t.ok(inside["3,6"] and inside["8,11"] and not inside["2,8"] and not inside["9,8"], "columns 3-8, rows 6-11")
    t.eq(#area.template(H.ctx(), { shape = "cube", size = 40, origin = { col = 5, row = 8 } }).squares, 64)
end)
