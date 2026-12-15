-- Verify the 1v1 duel preset spawns one hero vs one enemy and honors the 5-round cap.
local turns = require("turns")
local encounter = require("encounter")
local T = {}
t.grid{ cols = 12, rows = 12 }

function T.duel_1v1_builds_one_vs_one_with_five_round_cap()
    ecs.set_resource("battle.config", { preset = "duel_1v1", level_id = "fb3b5ed5", scene_id = "ghost_town" })
    local duel = encounter.rebuild()
    t.eq(#duel.heroes, 1)
    t.eq(#duel.monsters, 1)
    t.eq(duel.heroes[1].name, "Kaelen")
    t.eq(duel.monsters[1].name, "Harl")
    t.eq(duel.max_rounds, 5)
    t.ok(host.grid.open(duel.heroes[1].col, duel.heroes[1].row))
    t.ok(host.grid.open(duel.monsters[1].col, duel.monsters[1].row))
    turns.start(duel)
    t.eq(ecs.get_resource("battle.driver").round_cap, 5)
    local ended = false
    for _ = 1, 200 do
        if turns.tick() == "ended" then
            ended = true
            break
        end
    end
    t.ok(ended, "1v1 duel should conclude within 5 rounds")
    local turn = ecs.get_resource("battle.turn")
    t.ok(turn.round <= 6, "turn round should not exceed round cap + 1, got " .. tostring(turn.round))
end

function T.runtime_add_and_remove_combatant_updates_roster_and_turn_order()
    local rules = require("rules")
    ecs.set_resource("battle.config", { preset = "duel_1v1", level_id = "b0ff3cb9" })
    turns.start(encounter.rebuild())
    local added = rules.add_combatant({ id = "guest_archer", name = "Lyra", class = "ranger", level = 5 }, "heroes")
    t.eq(added.id, "guest_archer")
    t.eq(added.side, "heroes")
    t.ok(host.grid.open(added.col, added.row))
    local order_after_add = ecs.get_resource("battle.turn").order
    t.eq(#order_after_add, 3)

    local removed = rules.remove_combatant("guest_archer")
    t.eq(removed.id, "guest_archer")
    t.eq(removed.removed, true)
    local order_after_remove = ecs.get_resource("battle.turn").order
    t.eq(#order_after_remove, 2)
end

return T
