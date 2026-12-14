local H = require("tests.style_helper")
local rules = require("rules")
local tactics = require("tactics")
local turns = require("turns")
local T = {}
t.grid{ cols = 12, rows = 12 }

local function move(col, row)
    return { kind = "move", path = { { col = col, row = row } } }
end

function T.a_clear_lane_in_range_beats_cover_with_no_view_and_exposed_ground()
    local me = H.unit("a", "heroes", 2, 4, 20, 20, { attacks = {
        { id = "sling", ranged = true, range = { 30, 120 }, damage_avg = 6 },
    } })
    local foe = H.unit("b", "enemies", 8, 4, 20, 20, { spellcasting = {} })
    local world = H.world(me, foe)
    world.warband = true
    local game = require("rules.tests.helper")
    game.grid({
        line_of_sight = function(_, row) return row ~= 4 end,
        cover = function(col, row, _, target_row)
            if col == 8 and target_row == 5 then return "half" end
            return "none"
        end,
    })
    local lane = move(2, 5)
    local choice = tactics.choose("a", { move(1, 5), move(2, 3), lane, move(3, 4) }, world, {})
    game.restore()
    t.eq(choice, lane)
end

local function skirmish(archer, hurt, spent)
    ecs.set_resource("battle.config", { preset = "warband" })
    turns.start({ heroes = {
        { id = "a", name = "Scout", class = archer, level = 5, col = 5, row = 5 },
    }, monsters = {
        { id = "b", name = "Guard", kind = "guard", col = 6, row = 5 },
    } })
    if ecs.get_resource("battle.turn").active == "b" then t.ok(rules.end_turn("b")) end
    local state = require("rules.state")
    local ctx = state.new_ctx()
    if hurt then
        local scout = state.get(ctx, "a")
        scout.health.hp = 9
        state.put(scout, "health")
    end
    if spent then
        local guard = state.get(ctx, "b")
        guard.res.reaction = 0
        state.put(guard, "res")
    end
    return H.run_turn("a")
end

function T.a_healthy_archer_risks_one_reaction_to_recover_a_clear_shot()
    local events = skirmish("ranger")
    t.eq(#H.named(events, "opportunity_attack"), 1)
    local shot = false
    for _, e in ipairs(H.named(events, "attack_roll")) do
        if e.payload.attacker == "a" and e.payload.attack == "longbow" then shot = true end
    end
    t.ok(shot, "the archer shoots after the reaction")
end

function T.a_rogue_can_disengage_before_retreating_without_spending_the_attack()
    local events = skirmish("rogue")
    t.eq(#H.named(events, "disengage"), 1)
    t.eq(#H.named(events, "opportunity_attack"), 0)
    t.ok(#H.named(events, "move") > 0 and #H.named(events, "attack_roll") > 0)
end

function T.a_wounded_archer_disengages_only_when_the_reaction_is_available()
    local covered = skirmish("ranger", true)
    t.eq(#H.named(covered, "disengage"), 1)
    t.eq(#H.named(covered, "opportunity_attack"), 0)
    t.ok(#H.named(covered, "move") > 0)
    local free = skirmish("ranger", true, true)
    t.eq(#H.named(free, "disengage"), 0)
    t.eq(#H.named(free, "opportunity_attack"), 0)
    t.ok(#H.named(free, "move") > 0)
end

return T
