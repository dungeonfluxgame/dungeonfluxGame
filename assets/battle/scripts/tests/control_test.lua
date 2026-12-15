-- Verify Lua-side runtime controls: add/remove players & enemies, claim/release, round cap,
-- live preset switching, and host-level map/replay/pause requests.
local control = require("control")
local turns = require("turns")
local encounter = require("encounter")
local T = {}
t.grid{ cols = 12, rows = 12 }

function T.lua_control_manages_players_presets_and_host_requests()
    ecs.set_resource("battle.config", { preset = "duel_1v1", level_id = "b0ff3cb9" })
    turns.start(encounter.rebuild())

    local hero = control.add_player({ id = "lua_hero", name = "Vex", class = "rogue", level = 5 })
    t.eq(hero.id, "lua_hero")
    t.eq(hero.side, "heroes")

    local foe = control.add_enemy({ id = "lua_foe", name = "Skrit", kind = "goblin" })
    t.eq(foe.id, "lua_foe")
    t.eq(foe.side, "enemies")
    t.eq(#ecs.get_resource("battle.turn").order, 4)

    control.claim("lua_hero")
    t.eq(control.controlled()["lua_hero"], true)
    control.release("lua_hero")
    t.eq(control.controlled()["lua_hero"], nil)

    t.eq(control.set_round_cap(7), 7)
    t.eq(ecs.get_resource("battle.driver").round_cap, 7)

    control.remove_combatant("lua_hero")
    control.remove_combatant("lua_foe")
    t.eq(#ecs.get_resource("battle.turn").order, 2)

    control.switch_preset("spell_duel")
    t.eq(#ecs.get_resource("battle.turn").order, 8)

    control.switch_map("fb3b5ed5", "duel_1v1")
    control.load_replay("replay-1", "fb3b5ed5")
    control.set_paused(true)
    local reqs = ecs.get_resource("battle.control_requests")
    t.eq(#reqs, 3)
    t.eq(reqs[1].kind, "switch_map")
    t.eq(reqs[2].kind, "load_replay")
    t.eq(reqs[3].kind, "set_paused")
end

return T
