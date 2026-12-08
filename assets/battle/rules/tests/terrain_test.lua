-- Floor heights, walls and pathing (planning/battle-lua.md "Floor heights, walls and pathing";
-- SRD 5.2.1 Climbing p. 178, Falling p. 181). host.grid.height and host.grid.wall are stubbed.
local H = require("rules.tests.helper")
local rules = require("rules")
local movement = require("rules.movement")
local stats = require("rules.stats")
local attack = require("rules.attack")

local function start(heroes, monsters)
    H.start({ heroes = heroes, monsters = monsters or { { id = "far", kind = "bandit", col = 19, row = 19 } } })
    H.activate(heroes[1].id)
end

local function move(id, squares)
    local path = {}
    for _, square in ipairs(squares) do path[#path + 1] = { col = square[1], row = square[2] } end
    return rules.apply(id, { kind = "move", path = path })
end

-- Floor heights from a table keyed "col,row"; every other square is at 0 m.
local function floor(map)
    H.grid({ height = function(col, row) return map[col .. "," .. row] or 0 end })
end

-- A wall along the line between columns 2 and 3, rows 0 to 3.
local function wall_between_2_and_3(from_col, from_row, to_col, to_row)
    return math.min(from_col, to_col) == 2 and math.max(from_col, to_col) == 3
        and math.max(from_row, to_row) <= 3
end

H.test("a wall between two squares forces a detour", function()
    start({ { id = "hero", col = 1, row = 0 } })
    H.grid({ wall = wall_between_2_and_3 })
    local refused, reason = move("hero", { { 2, 0 }, { 3, 0 } })
    t.eq(refused, false)
    t.eq(reason, "blocked")
    local path, cost = movement.path_to(H.ctx(), H.view("hero"), 4, 0)
    t.ok(cost > 15, "the detour is longer than the straight line")
    local lowest = 0
    for _, square in ipairs(path) do lowest = math.max(lowest, square.row) end
    t.eq(lowest, 4, "the path goes round the end of the wall")
end)

H.test("a diagonal may not cut a corner past a wall", function()
    start({ { id = "hero", col = 2, row = 1 } })
    H.grid({ wall = function(fc, fr, tc, tr) return math.min(fc, tc) == 2 and math.max(fc, tc) == 3 and fr == 1 and tr == 1 end })
    local refused, reason = move("hero", { { 3, 2 } })
    t.eq(refused, false)
    t.eq(reason, "blocked")
    t.ok(move("hero", { { 2, 2 }, { 3, 2 } }))
end)

H.test("a 1 m step up costs extra feet; stepping down 1 m does not", function()
    start({ { id = "hero", col = 1, row = 1 } })
    floor({ ["3,1"] = 1.0 })
    local ok, events = move("hero", { { 2, 1 }, { 3, 1 }, { 4, 1 } })
    t.ok(ok, tostring(events))
    local walked = H.named(events, "move")[1].path
    t.eq(walked[2].cost, 5 + 4, "1 m is 3.3 ft, rounded up to 4 extra feet")
    t.eq(walked[2].height, 1.0)
    t.eq(walked[3].cost, 5)
end)

H.test("a 2 m ledge can't be climbed without a climb speed", function()
    start({ { id = "hero", col = 1, row = 1 } }, { { id = "rat", kind = "giant_rat", col = 1, row = 5 } })
    floor({ ["2,1"] = 2.0, ["2,5"] = 2.0 })
    local refused, reason = move("hero", { { 2, 1 } })
    t.eq(refused, false)
    t.eq(reason, "blocked")
    H.activate("rat")
    local ok, events = move("rat", { { 2, 5 } })
    t.ok(ok, "a giant rat climbs")
    t.eq(H.named(events, "move")[1].cost_ft, 5)
end)

H.test("a 4 m drop is a move that ends in a fall; a path on past it is refused", function()
    start({ { id = "hero", col = 1, row = 1 } }, { { id = "foe", kind = "bandit", col = 2, row = 1 } })
    local map = {}
    for col = 0, 2 do for row = 0, 19 do map[col .. "," .. row] = 4.0 end end
    floor(map)
    local off = 0
    for _, action in ipairs(rules.legal_actions("hero")) do
        if action.kind == "move" and action.col > 2 then
            off = off + 1
            t.eq(action.col, 3, "the fall ends the path at the foot of the drop")
            t.eq(action.fall_ft, 13, "4 m is 13 whole feet")
        end
    end
    t.ok(off > 0, "dropping off the plateau is offered")
    local refused, reason = move("hero", { { 1, 2 }, { 2, 2 }, { 3, 2 }, { 4, 2 } })
    t.eq(refused, false)
    t.eq(reason, "fall_ends_move")
end)

H.test("stepping off a 4 m ledge costs no extra feet, falls 1d6 and lands Prone", function()
    start({ { id = "hero", col = 1, row = 1 } })
    floor({ ["1,1"] = 4.0 })
    H.rig({ { 5 } })
    local ok, events = move("hero", { { 2, 1 } })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "move")[1].cost_ft, 5)
    local fell = H.named(events, "fell")[1]
    t.eq(fell.feet, 13)
    t.eq(fell.dice, 1)
    local hero = H.view("hero")
    t.eq(hero.pos, { col = 2, row = 1 })
    t.ok(hero.conditions.prone ~= nil, "lands Prone")
    t.eq(hero.health.hp, hero.health.max - 5)
    t.eq(H.left(), 0)
end)

H.test("a fall of 70 ft is 7d6; the dice stop at 20d6", function()
    for _, case in ipairs({ { 21.4, 70, 7 }, { 100.0, 328, 20 } }) do
        start({ { id = "hero", col = 1, row = 1 } })
        floor({ ["1,1"] = case[1] })
        H.constant(1)
        local ok, events = move("hero", { { 2, 1 } })
        H.restore()
        t.ok(ok, tostring(events))
        local fell = H.named(events, "fell")[1]
        t.eq(fell.feet, case[2])
        t.eq(fell.dice, case[3])
    end
end)

H.test("a creature with a Climb Speed climbs down a 4 m drop without falling", function()
    start({ { id = "hero", col = 1, row = 1 } }, { { id = "rat", kind = "giant_rat", col = 1, row = 5 } })
    floor({ ["1,5"] = 4.0 })
    H.activate("rat")
    local ok, events = move("rat", { { 2, 5 }, { 3, 5 } })
    t.ok(ok, tostring(events))
    t.eq(#H.named(events, "fell"), 0)
    t.eq(H.view("rat").conditions.prone, nil)
end)

H.test("a 2 m drop costs nothing extra and is no fall", function()
    start({ { id = "hero", col = 1, row = 1 } })
    floor({ ["1,1"] = 2.0 })
    local ok, events = move("hero", { { 2, 1 }, { 3, 1 } })
    t.ok(ok)
    t.eq(H.named(events, "move")[1].cost_ft, 10)
    t.eq(#H.named(events, "fell"), 0)
    t.eq(H.view("hero").conditions.prone, nil)
end)

H.test("a legal move marks the squares it climbs into with the extra feet", function()
    start({ { id = "hero", col = 1, row = 1 } })
    floor({ ["2,1"] = 1.0 })
    local action = H.find(rules.legal_actions("hero"), { kind = "move", col = 2, row = 1 })
    t.eq(action.cost, 9)
    t.eq(action.path[1].climb_ft, 4)
    t.eq(H.find(rules.legal_actions("hero"), { kind = "move", col = 1, row = 2 }).path[1].climb_ft, nil)
end)

H.test("a melee attack reaches a foe on a 3 m ledge only with a 10-ft reach", function()
    start({ { id = "hero", col = 2, row = 1 } }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    floor({ ["3,1"] = 3.0 })
    local hero, foe = H.view("hero"), H.view("foe")
    t.eq(require("rules.grid").distance(hero, foe), 10, "3 m up is 9.8 ft, rounded to 10")
    local ok, reason = attack.check(H.ctx(), hero, stats.attack(hero.stats, "greatsword"), foe, "melee")
    t.eq(ok, false)
    t.eq(reason, "out_of_reach")
end)

H.test("a square with no floor is impassable", function()
    start({ { id = "hero", col = 1, row = 1 } })
    H.grid({ height = function(col, row) if col == 2 and row == 1 then return nil end return 0 end })
    local refused, reason = move("hero", { { 2, 1 } })
    t.eq(refused, false)
    t.eq(reason, "blocked")
end)

H.test("a Large creature can't path through a one-square gap", function()
    start({ { id = "hero", col = 1, row = 8 } }, { { id = "ogre", kind = "ogre", col = 1, row = 1 } })
    H.grid({ open = function(col, row) return col ~= 4 or row == 2 end })
    t.eq(movement.path_to(H.ctx(), H.view("ogre"), 7, 1), nil)
    local path = movement.path_to(H.ctx(), H.view("hero"), 7, 2)
    t.ok(path ~= nil, "a Medium creature fits through")
end)

H.test("a melee attack can't reach across a wall", function()
    start({ { id = "hero", col = 2, row = 1 } }, { { id = "foe", kind = "bandit", col = 3, row = 1 } })
    H.grid({ wall = wall_between_2_and_3 })
    local hero = H.view("hero")
    local ok, reason = attack.check(H.ctx(), hero, stats.attack(hero.stats, "greatsword"), H.view("foe"), "melee")
    t.eq(ok, false)
    t.eq(reason, "blocked")
end)

H.test("legal moves carry each square's floor height", function()
    start({ { id = "hero", col = 1, row = 1 } })
    floor({ ["2,1"] = 0.2 })
    local action = H.find(rules.legal_actions("hero"), { kind = "move", col = 2, row = 1 })
    t.eq(action.cost, 5)
    t.eq(action.path[1].height, 0.2)
end)
