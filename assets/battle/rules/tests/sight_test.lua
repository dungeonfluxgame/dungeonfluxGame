-- Who can see whom (SRD 5.2.1 Vision and Light p. 16): Heavily Obscured zones come from any status
-- instance that sets `heavily_obscured` (rules/sight.lua), whatever the spell.
local H = require("rules.tests.helper")
local sight = require("rules.sight")

local function fight()
    H.start({
        heroes = { { id = "hero", col = 1, row = 1 } },
        monsters = { { id = "foe", kind = "bandit", col = 8, row = 1 } },
    })
end

H.test("a heavily obscuring zone of any status hides the creature in it (Stinking Cloud, p. 165)", function()
    fight()
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), true)
    H.give("hero", "stinking_cloud", { source = "hero", col = 8, row = 1, radius = 20, heavily_obscured = true })
    t.eq(sight.obscured(H.ctx(), H.view("foe")), true)
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), false)
    t.eq(sight.obscured(H.ctx(), H.view("hero")), false, "35 ft from the centre")
end)

H.test("a zone given as an area's squares obscures only those squares (Sleet Storm, p. 163)", function()
    fight()
    H.give("hero", "sleet_storm", { source = "hero", heavily_obscured = true,
        squares = { { col = 8, row = 1 }, { col = 8, row = 2 } } })
    t.eq(sight.obscured(H.ctx(), H.view("foe")), true)
    t.eq(sight.obscured(H.ctx(), H.view("hero")), false)
end)

H.test("a zone without heavily_obscured does not hide anyone (limit)", function()
    fight()
    H.give("hero", "spirit_guardians", { source = "hero", col = 8, row = 1, radius = 15 })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), true)
end)

-- A zone status as rules/zones.lua makes it (`zone_<spell>`, `zone = true`, its squares).
local function wall(fields)
    local instance = { source = "hero", zone = true, triggers = {}, squares = { { col = 4, row = 1 } } }
    for key, value in pairs(fields) do instance[key] = value end
    H.give("hero", "zone_test_wall", instance)
end

H.test("a zone that blocks sight between two creatures hides them from each other (Wall of Stone)", function()
    fight()
    wall({ blocks_sight = true })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), false)
    H.place("foe", 8, 5)
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), true, "a line around the wall")
end)

H.test("a zone's cover counts like terrain: half, three-quarters, total", function()
    fight()
    local grid = require("rules.grid")
    local function cover() return grid.cover(H.ctx(), H.view("hero"), H.view("foe"), {}) end
    t.eq(cover(), "none")
    wall({ half_cover = true })
    t.eq(cover(), "half")
    wall({ three_quarters_cover = true })
    t.eq(cover(), "three_quarters")
    wall({ total_cover = true })
    t.eq(cover(), "total")
end)

H.test("Blindsight perceives within its range through darkness, invisibility and Blindness; Truesight sees invisible", function()
    fight()
    H.give("foe", "invisible")
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), false)
    H.patch("hero", "stats", { senses = { truesight = 60 } })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), true)
    H.patch("hero", "stats", { senses = { truesight = 30 } })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), false, "35 ft: out of range")
    H.give("hero", "blinded")
    H.patch("hero", "stats", { senses = { blindsight = 60 } })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), true)
    H.patch("hero", "stats", { senses = { tremorsense = 60 } })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("foe")), false, "Tremorsense is not sight")
end)
