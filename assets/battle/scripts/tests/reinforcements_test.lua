local rules = require("rules")
local state = require("rules.state")
local grid = require("rules.grid")
local encounter = require("encounter")
local T = {}

t.grid{ cols = 12, rows = 12, no_floor = { { 10, 4 }, { 11, 8 } }, walls = { { 10, 6, 11, 6 } } }

local function pass_round()
    local round = state.turn().round
    local acted = {}
    for _ = 1, #state.turn().order do
        local active = state.turn().active
        t.ok(not acted[active], "duplicate turn for " .. active)
        acted[active] = true
        local ok, events = rules.end_turn(active)
        t.ok(ok)
        if state.turn().round > round then return events, acted end
    end
    error("initiative never wrapped")
end

function T.five_enemies_join_once_at_round_three_without_resetting_the_original_twenty()
    ecs.set_resource("battle.config", { preset = "warband" })
    rules.begin(encounter.rebuild())
    pass_round()
    local before = state.turn()
    t.eq(#before.order, 20)
    local used, ctx = {}, state.new_ctx()
    local wounded = state.get(ctx, "hero_fighter")
    wounded.health.hp = 17
    state.put(wounded, "health")
    for _, view in ipairs(state.all(ctx)) do
        for _, square in ipairs(grid.space(view)) do used[grid.key(square.col, square.row)] = true end
    end
    local events = pass_round()
    local after = state.turn()
    t.eq(after.round, 3)
    t.eq(#after.order, 25)
    t.eq(after.active, after.order[1])
    t.eq(after.acting, after.active)
    t.eq(state.get(state.new_ctx(), wounded.id).health.hp, 17)
    local preserved, arrived, rolls, paths = {}, {}, 0, 0
    for _, id in ipairs(after.order) do
        if before.initiative[id] then
            t.eq(after.initiative[id], before.initiative[id])
            preserved[#preserved + 1] = id
        end
    end
    t.eq(preserved, before.order)
    for _, e in ipairs(events) do
        local p = e.payload
        if e.name == "initiative" then
            rolls = rolls + 1
            t.ok(not before.initiative[p.who])
            t.eq(after.order[p.position], p.who)
        elseif e.name == "reinforcement" then
            t.ok(not arrived[p.who] and p.text)
            arrived[p.who] = true
            local view = state.get(state.new_ctx(), p.who)
            t.eq(view.info.side, "enemies")
            t.eq(view.pos, p.at)
            t.ok(p.at.col >= 6)
            for _, point in ipairs(p.path or { p.at }) do
                local key = grid.key(point.col, point.row)
                t.ok(not used[key] and grid.open(ctx, point.col, point.row))
                used[key] = true
            end
            if p.path then
                paths = paths + 1
                t.eq(p.path[2], p.at)
                t.ok(grid.step_clear(ctx, p.path[1].col, p.path[1].row, p.at.col, p.at.row))
            end
        end
    end
    t.eq(rolls, 5)
    t.eq(paths, 5)
    local _, acted = pass_round()
    for _, id in ipairs(after.order) do
        t.ok(acted[id])
        if not before.initiative[id] then t.ok(arrived[id]) end
    end
    t.eq(#state.turn().order, 25)
end

return T
