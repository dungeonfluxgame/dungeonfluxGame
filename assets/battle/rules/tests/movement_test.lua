-- Movement on the 5-foot grid (SRD 5.2.1 pp. 13-14; Prone p. 186; Crawling p. 179; Dash p. 180;
-- Frightened p. 182; Exhaustion p. 181), through rules.apply and rules.legal_actions.
local H = require("rules.tests.helper")
local rules = require("rules")
local movement = require("rules.movement")
local grid = require("rules.grid")

local function start(heroes, monsters)
    H.start({ heroes = heroes, monsters = monsters or { { id = "far", kind = "bandit", col = 19, row = 19 } } })
    H.activate(heroes[1].id)
end

local function move(id, squares)
    local path = {}
    for _, square in ipairs(squares) do path[#path + 1] = { col = square[1], row = square[2] } end
    return rules.apply(id, { kind = "move", path = path })
end

local function moved(events)
    return H.named(events, "move")[1]
end

H.test("a diagonal step costs 5 ft; Speed limits the move (p. 13)", function()
    start({ { id = "hero", col = 1, row = 1 } })
    local ok, events = move("hero", { { 2, 2 }, { 3, 3 }, { 4, 3 } })
    t.ok(ok, tostring(events))
    t.eq(moved(events).cost_ft, 15)
    t.eq(moved(events).remaining_ft, 15)
    local refused, reason = move("hero", { { 5, 3 }, { 6, 3 }, { 7, 3 }, { 8, 3 } })
    t.eq(refused, false)
    t.eq(reason, "not_enough_movement")
end)

H.test("a move can be split around other actions", function()
    start({ { id = "hero", col = 1, row = 1 } })
    t.ok(move("hero", { { 2, 1 }, { 3, 1 } }))
    t.ok(rules.apply("hero", { kind = "dodge" }))
    local ok, events = move("hero", { { 4, 1 }, { 5, 1 }, { 6, 1 }, { 7, 1 } })
    t.ok(ok)
    t.eq(moved(events).remaining_ft, 0)
end)

H.test("Difficult Terrain costs 5 extra feet per square (p. 14)", function()
    start({ { id = "hero", col = 1, row = 1 } })
    H.grid({ difficult = function(col, row) return col == 2 and row == 1 end })
    local ok, events = move("hero", { { 2, 1 }, { 3, 1 } })
    t.ok(ok)
    t.eq(moved(events).cost_ft, 15)
    t.eq(moved(events).path[1].cost, 10)
end)

H.test("an ally's space is Difficult Terrain and can't be the end of a move", function()
    start({ { id = "hero", col = 1, row = 1 }, { id = "ally", col = 2, row = 1 } })
    local refused, reason = move("hero", { { 2, 1 } })
    t.eq(refused, false)
    t.eq(reason, "occupied")
    local ok, events = move("hero", { { 2, 1 }, { 3, 1 } })
    t.ok(ok)
    t.eq(moved(events).cost_ft, 15)
end)

H.test("a hostile space blocks unless it is two sizes apart or Incapacitated (p. 14)", function()
    start({ { id = "hero", col = 1, row = 1 } }, { { id = "foe", kind = "bandit", col = 2, row = 1 } })
    local refused, reason = move("hero", { { 2, 1 }, { 3, 1 } })
    t.eq(refused, false)
    t.eq(reason, "blocked")
    H.give("foe", "incapacitated")
    t.ok(move("hero", { { 2, 1 }, { 3, 1 } }), "an incapacitated creature can be passed")
    start({ { id = "hero", col = 1, row = 1 } }, { { id = "giant", kind = "hill_giant", col = 2, row = 0 } })
    t.ok(rules.apply("hero", { kind = "dash" }))
    local ok, events = move("hero", { { 2, 1 }, { 3, 1 }, { 4, 1 }, { 5, 1 } })
    t.ok(ok, tostring(events))
end)

H.test("a diagonal step can't cut a blocked corner (p. 13)", function()
    start({ { id = "hero", col = 1, row = 1 } })
    H.grid({ open = function(col, row) return not (col == 2 and row == 1) end })
    local refused, reason = move("hero", { { 2, 2 } })
    t.eq(refused, false)
    t.eq(reason, "blocked")
end)

H.test("crawling costs 5 extra feet; standing costs half Speed (pp. 179, 186)", function()
    start({ { id = "hero", col = 1, row = 1 } })
    H.give("hero", "prone")
    local ok, events = move("hero", { { 2, 1 } })
    t.ok(ok)
    t.eq(moved(events).cost_ft, 10)
    ok, events = rules.apply("hero", { kind = "stand" })
    t.ok(ok)
    t.eq(H.named(events, "stand")[1].cost_ft, 15)
    t.eq(movement.remaining(H.view("hero")), 5)
    t.eq(H.view("hero").conditions.prone, nil)
end)

H.test("Dash adds a second Speed of movement (p. 180)", function()
    start({ { id = "hero", col = 1, row = 1 } })
    t.ok(rules.apply("hero", { kind = "dash" }))
    t.eq(movement.remaining(H.view("hero")), 60)
    local path = {}
    for col = 2, 13 do path[#path + 1] = { col, 1 } end
    t.ok(move("hero", path))
    t.eq(movement.remaining(H.view("hero")), 0)
end)

H.test("Speed 0 conditions leave no moves; Exhaustion takes 5 ft per level", function()
    start({ { id = "hero", col = 1, row = 1 } })
    H.give("hero", "restrained")
    t.eq(H.find(rules.legal_actions("hero"), { kind = "move" }), nil)
    H.drop("hero", "restrained")
    H.patch("hero", "conditions", { exhaustion = { level = 2, instances = { {} } } })
    t.eq(movement.speed(H.view("hero")), 20)
end)

H.test("a Frightened creature can't move closer to the source of its fear (p. 182)", function()
    start({ { id = "hero", col = 5, row = 5 } }, { { id = "foe", kind = "bandit", col = 10, row = 5 } })
    H.give("hero", "frightened", { source = "foe" })
    local refused, reason = move("hero", { { 6, 5 } })
    t.eq(refused, false)
    t.eq(reason, "frightened")
    t.ok(move("hero", { { 4, 5 } }))
    for _, action in ipairs(rules.legal_actions("hero")) do
        if action.kind == "move" then
            t.ok(grid.distance_between(action.col, action.row, 1, 10, 5, 1) >= 30, "every offered move keeps away")
        end
    end
end)

H.test("legal moves list every reachable square with its path", function()
    start({ { id = "hero", col = 0, row = 0 } })
    local count = 0
    for _, action in ipairs(rules.legal_actions("hero")) do
        if action.kind == "move" then
            count = count + 1
            local last = action.path[#action.path]
            t.eq({ last.col, last.row }, { action.col, action.row })
        end
    end
    t.eq(count, 7 * 7 - 1)
end)

H.test("a flier moves at its Fly Speed over Difficult Terrain and any floor height; Prone, it crawls (pp. 14, 186)", function()
    H.start({ heroes = { { id = "hero", col = 20, row = 20 } }, monsters = { { id = "stirge", kind = "stirge", col = 1, row = 1 } } })
    H.activate("stirge")
    local stirge = H.view("stirge")
    t.eq({ stirge.stats.speed, stirge.stats.fly }, { 10, 40 })
    t.eq(movement.speed(stirge), 40)
    H.grid({ difficult = function(col, row) return col == 2 and row == 1 end,
        height = function(col, row) return (col == 3 and row == 1) and 4.0 or 0 end })
    local ok, events = move("stirge", { { 2, 1 }, { 3, 1 }, { 4, 1 } })
    t.ok(ok, tostring(events))
    t.eq(moved(events).cost_ft, 15)
    H.give("stirge", "prone")
    t.eq(movement.speed(H.view("stirge")), 10, "Prone: no flying")
    t.eq(movement.flying(H.view("stirge")), false)
end)

H.test("a status's fly_speed gives a walker flight (the Fly spell)", function()
    start({ { id = "hero", col = 1, row = 1 } })
    local walk = movement.speed(H.view("hero"))
    H.give("hero", "flying", { source = "hero", fly_speed = 60 })
    t.eq(movement.speed(H.view("hero")), 60)
    t.ok(walk < 60)
end)

H.test("a zone's move_multiplier makes each foot cost more (Wall of Thorns: 4), replacing Difficult Terrain", function()
    start({ { id = "hero", col = 1, row = 1 } })
    H.give("hero", "zone_test_thorns", { source = "hero", zone = true, move_multiplier = 4, triggers = {},
        squares = { { col = 2, row = 1 } } })
    H.grid({ difficult = function(col, row) return col == 2 and row == 1 end })
    local ok, events = move("hero", { { 2, 1 }, { 3, 1 } })
    t.ok(ok, tostring(events))
    t.eq(moved(events).path[1].cost, 20)
    t.eq(moved(events).cost_ft, 25)
end)
