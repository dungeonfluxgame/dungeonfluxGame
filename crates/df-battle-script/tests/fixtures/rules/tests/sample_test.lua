-- The runner's fixture: passes, a failure at line 27, a no-check failure, a pending, a returned test.
t.test("rolls are seeded", function()
    local first = host.roll(5, 20)
    t.eq(#first, 5)
    for _, face in ipairs(first) do
        t.ok(face >= 1 and face <= 20, "a d20 face")
    end
    t.fails(function() host.roll(0, 6) end, "dice count")
end)

t.test("rules load through require", function()
    local rules = require("rules")
    rules.begin(require("encounter"))
    t.eq(#ecs.query({ "Combatant" }), 2)
    t.eq(host.grid.cover(0, 0, 3, 3), "none")
    t.eq(host.grid.open(-1, 0), false)
end)

t.test("each test starts empty", function()
    t.eq(#ecs.query({ "Combatant" }), 0)
    t.eq(ecs.get_resource("battle.config").level_id, "lua_test")
end)

t.test("a wrong total fails", function()
    local total = 2 + 2

    t.eq(total, 5)
end)

t.test("a test with no check fails", function() end)

t.test("a test that prints PENDING waits", function()
    print("PENDING: waits on a missing piece")
end)

return {
    returned_tests_run_too = function()
        t.ok(host.request_draw("attack", "hero", { count = 1, sides = 20 }))
    end,
}
