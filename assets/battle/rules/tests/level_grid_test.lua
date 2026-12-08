-- The pathing rules over the runtime's own grid (t.grid: B's host.grid.height and host.grid.wall),
-- not stubs: a wall between columns 2 and 3 (rows 0-3) and a 4 m plateau on rows 9-11.
local H = require("rules.tests.helper")
local rules = require("rules")
local movement = require("rules.movement")

local walls, heights = {}, {}
for row = 0, 3 do walls[#walls + 1] = { 2, row, 3, row } end
for row = 9, 11 do for col = 0, 11 do heights[#heights + 1] = { col, row, 4.0 } end end
t.grid({ cols = 12, rows = 12, walls = walls, heights = heights })

local function start(heroes, monsters)
    H.start({ heroes = heroes, monsters = monsters or { { id = "far", kind = "bandit", col = 11, row = 5 } } })
    H.activate(heroes[1].id)
end

H.test("the level's wall forces a detour round its end", function()
    start({ { id = "hero", col = 1, row = 0 } })
    local refused, reason = rules.apply("hero", { kind = "move", path = { { col = 2, row = 0 }, { col = 3, row = 0 } } })
    t.eq(refused, false)
    t.eq(reason, "blocked")
    local path, cost = movement.path_to(H.ctx(), H.view("hero"), 4, 0)
    t.ok(path ~= nil and cost > 15, "a longer way round")
end)

H.test("a move off the 4 m plateau ends in a fall at its foot; a shove off it falls", function()
    start({ { id = "hero", col = 5, row = 10 } }, { { id = "foe", kind = "bandit", col = 5, row = 9 } })
    for _, action in ipairs(rules.legal_actions("hero")) do
        if action.kind == "move" and action.row < 9 then
            t.eq(action.row, 8, "the fall ends the move at the foot of the plateau")
            t.eq(action.fall_ft, 13)
        elseif action.kind == "move" then
            t.eq(action.fall_ft, nil, "no fall on the plateau")
        end
    end
    H.rig({ { 1 }, { 2 } })
    local ok, events = rules.apply("hero", { kind = "shove", target = "foe", shove = "push" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "fell")[1].dice, 1)
    t.eq(H.view("foe").pos, { col = 5, row = 8 })
    t.ok(H.view("foe").conditions.prone ~= nil, "Prone")
end)
