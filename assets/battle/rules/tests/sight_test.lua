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
