-- Seeded opening on the compact TV board. Keep this separate from the
-- obstacle fixture so it starts with its own initiative rolls.
t.grid{ cols = 12, rows = 12 }
local T = {}

function T.the_front_line_can_provoke_a_real_reaction_and_another_fighter_can_disengage()
    ecs.set_resource("battle.config", { preset = "warband" })
    local turns = require("turns")
    turns.start(require("encounter").rebuild())
    local reaction, disengage, struck, seen = nil, false, false, 0
    for _ = 1, 105 do
        turns.tick()
        for _, e in ipairs(ecs.get_resource("battle.feed") or {}) do
            if e.seq > seen then
                seen = e.seq
                if e.name == "disengage" then disengage = true end
                if e.name == "opportunity_attack" then reaction = e.payload end
                if reaction and e.name == "attack_roll" and e.payload.attacker == reaction.reactor
                    and e.payload.target == reaction.target then struck = true end
            end
        end
        if struck and disengage then break end
    end
    t.ok(disengage, "a unit takes Disengage")
    t.ok(struck, "a different exchange resolves an opportunity attack roll")
end

return T
