local rules = require("rules")
local state = require("rules.state")
local T = {}

-- Three available cells on the eastern bank. The existing guard takes one.
t.grid{ cols = 4, rows = 3, no_floor = { { 2, 0 }, { 3, 0 }, { 3, 2 } } }

function T.a_blocked_wave_waits_then_gives_up_the_approach_to_fit_everyone()
    rules.begin{
        heroes = { { id = "fighter", class = "fighter", col = 0, row = 0 } },
        monsters = { { id = "guard", kind = "guard", col = 2, row = 2 } },
        reinforcements = { round = 2, enemies = {
            { id = "first", kind = "goblin" },
            { id = "second", kind = "bandit" },
            { id = "third", kind = "skeleton" },
        } },
    }
    for _ = 1, 2 do t.ok(rules.end_turn(state.turn().active)) end
    t.eq(state.turn().round, 2)
    t.eq(#state.turn().order, 2)
    t.eq(#state.all(state.new_ctx()), 2)
    local guard = state.get(state.new_ctx(), "guard")
    guard.pos.col = 1
    state.put(guard, "pos")
    for _ = 1, 2 do t.ok(rules.end_turn(state.turn().active)) end
    t.eq(state.turn().round, 3)
    t.eq(#state.turn().order, 5)
    t.eq(#state.all(state.new_ctx()), 5)
end

return T
