-- An encounter may schedule a reserve group at a round boundary. All five-foot
-- squares of an existing creature (including the fallen) stay clear. The approach
-- is a presentation cue only. The new combatant starts at its destination.
local grid = require("rules.grid")
local state = require("rules.state")
local initiative = require("rules.initiative")
local monsters = require("data.monsters")
local heroes = require("data.heroes")
local M = {}

local function footprint(entry)
    if entry.kind then return monsters[entry.kind] end
    local build = heroes.builds[entry.class][entry.build or heroes.default_build[entry.class]]
    return heroes.species[build.species]
end

local function placement(ctx, used, entry, info, approach)
    local cols, rows = host.grid.size()
    local width = grid.width(info.size)
    local lane = rows // 2 + (entry.lane or 0)
    local function free(col, row)
        return grid.space_open(ctx, col, row, width) and not grid.occupied(col, row, width, used)
    end
    local best, start, score
    for col = cols - width, cols // 2, -1 do
        for row = 0, rows - width do
            if free(col, row) then
                -- Walk west one square when a level approach from the rim is open.
                local walk = approach and width == 1 and col + 1 < cols and free(col + 1, row)
                    and grid.step_clear(ctx, col + 1, row, col, row)
                    and math.abs(grid.floor_m(col + 1, row) - grid.floor_m(col, row)) <= 0.35
                local cost = 2 * (cols - 2 - col)^2 + (lane - row)^2 + (walk and 0 or 20)
                if not score or cost < score then
                    score, best = cost, { col = col, row = row }
                    start = walk and { col = col + 1, row = row } or nil
                end
            end
        end
    end
    return best, start
end

-- Insert only new rolls. Earlier combatants keep their order (including an
-- Initiative Swap) and precede new combatants on a tie. Report final positions.
local function insert_rolls(ctx, turn, arrivals)
    local order, rolled
    local events = state.after(function()
        order, rolled = initiative.roll(ctx, arrivals, {})
    end)
    local at = 1
    for _, id in ipairs(order) do
        while turn.order[at] and turn.initiative[turn.order[at]].total >= rolled[id].total do at = at + 1 end
        table.insert(turn.order, at, id)
        turn.initiative[id] = rolled[id]
        at = at + 1
    end
    local position = {}
    for i, id in ipairs(turn.order) do position[id] = i end
    for _, event in ipairs(events) do
        if event.name == "initiative" then event.payload.position = position[event.payload.who] end
    end
    state.release(events)
end

local function plan_wave(ctx, entries, approach)
    local used, plans = {}, {}
    for _, view in ipairs(state.all(ctx)) do used[#used + 1] = view end
    -- Reserve every footprint first. A blocked group retries next round without
    -- creating partial teams, changing initiative, or consuming dice.
    for i, entry in ipairs(entries) do
        local info = footprint(entry)
        local at, start = placement(ctx, used, entry, info, approach)
        if not at then return end
        used[#used + 1] = { pos = at, info = info }
        if start then used[#used + 1] = { pos = start, info = info } end
        plans[i] = { who = entry.id, at = at, path = start and { start, at } or nil,
            position = i, count = #entries }
    end
    return plans
end

function M.arrive(ctx, turn, entries)
    -- A narrow entrance can fit the whole squad but no extra approach
    -- squares. Keep the positions authoritative and omit the walk in that case.
    local plans = plan_wave(ctx, entries, true) or plan_wave(ctx, entries, false)
    if not plans then return end
    local roster = state.rules_resource()
    local claimed = {}
    for _, entry in ipairs(entries) do
        assert(not roster.index[entry.id] and not claimed[entry.id], "duplicate reinforcement id " .. entry.id)
        claimed[entry.id] = true
    end
    local rules = require("rules")
    for i, entry in ipairs(entries) do
        entry.col, entry.row = plans[i].at.col, plans[i].at.row
        roster.index[entry.id] = rules.spawn(entry, "enemies")
        roster.ids[#roster.ids + 1] = entry.id
    end
    state.set_rules_resource(roster)
    ctx.list = nil
    ecs.set_resource("battle.reinforcements", {})
    local arrivals = {}
    for i, plan in ipairs(plans) do
        arrivals[i] = state.get(ctx, plan.who)
        plan.round = turn.round
        state.emit(ctx, "reinforcement", plan)
    end
    insert_rolls(ctx, turn, arrivals)
end

return M
