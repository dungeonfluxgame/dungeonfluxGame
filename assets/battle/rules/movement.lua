-- Movement (SRD 5.2.1 pp. 13-14 "Movement and Position", p. 14 "Moving around Other Creatures",
-- p. 186 Prone, p. 179 Crawling, p. 180 Dash). A move pauses before a step that provokes an
-- Opportunity Attack (p. 15) and after a step that triggers a readied reaction (p. 186); the
-- pause is `battle.turn.pending` and the reactors answer through rules.apply.

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local conditions = require("rules.conditions")

local M = {}

-- Speed after conditions and effects (Exhaustion p. 181, Slow p. 90, Ray of Frost p. 157).
function M.speed(view)
    if conditions.speed_zero(view) or conditions.incapacitated(view) then return 0 end
    local speed = view.stats.speed - 5 * conditions.exhaustion(view)
    if view.conditions.slowed then speed = speed - 10 end
    if view.conditions.chilled then speed = speed - 10 end
    return math.max(0, speed)
end

local function turn_of(view)
    view.res.turn = view.res.turn or {}
    return view.res.turn
end

-- Movement left this turn: Speed for each move (one plus one per Dash) less what was spent,
-- plus movement a feature grants without provoking (Tactical Shift, Remarkable Athlete).
function M.remaining(view)
    local turn = turn_of(view)
    local normal = math.max(0, M.speed(view) * (1 + (turn.dashes or 0)) - (turn.moved_ft or 0))
    return normal + (turn.free_move_ft or 0), normal, turn.free_move_ft or 0
end

function M.sync(view)
    view.res.movement_ft = M.remaining(view)
    state.put(view, "res")
end

function M.grant_free_move(ctx, view, source)
    local turn = turn_of(view)
    turn.free_move_ft = M.speed(view) // 2
    turn.free_move_source = source
    turn.free_move_new = true
    M.sync(view)
    state.emit(ctx, "free_move", { who = view.id, feet = turn.free_move_ft, source = source })
end

function M.clear_free_move(view)
    local turn = turn_of(view)
    turn.free_move_new = nil
    if (turn.free_move_ft or 0) > 0 then
        turn.free_move_ft = 0
        turn.free_move_source = nil
        M.sync(view)
    end
end

local function hostile(a, b) return a.info.side ~= b.info.side end

function M.options(ctx, mover)
    return {
        crawling = mover.conditions.prone ~= nil,
        hostile = function(other) return hostile(mover, other) end,
        incapacitated = conditions.incapacitated,
        extra = function(col, row) return require("rules.spells").guardian_cost(ctx, mover, col, row) end,
    }
end

-- Normalize a path of {col=,row=} or {c, r} squares.
function M.normalize(path)
    local out = {}
    for _, square in ipairs(path or {}) do
        out[#out + 1] = { col = square.col or square[1], row = square.row or square[2] }
    end
    return out
end

-- Validate a whole path for `mover` now. Returns cost or nil, reason.
function M.validate(ctx, mover, path)
    if conditions.incapacitated(mover) then return nil, "incapacitated" end
    if #path == 0 then return nil, "empty_path" end
    if #path > 1024 then return nil, "path_too_long" end
    local occupants = grid.occupants(mover, state.all(ctx))
    local opts = M.options(ctx, mover)
    local col, row = mover.pos.col, mover.pos.row
    local cost = 0
    local feared = nil
    if mover.conditions.frightened and mover.conditions.frightened.source then
        feared = state.get(ctx, mover.conditions.frightened.source)
    end
    for _, square in ipairs(path) do
        if math.type(square.col) ~= "integer" or math.type(square.row) ~= "integer" then return nil, "bad_square" end
        local step = grid.step_cost(ctx, mover, col, row, square.col, square.row, occupants, opts)
        if not step then return nil, "blocked" end
        -- Frightened (p. 182): can't willingly move closer to the source of fear.
        if feared and grid.distance_from(mover, square.col, square.row, feared)
            < grid.distance_from(mover, col, row, feared) then
            return nil, "frightened"
        end
        cost = cost + step
        col, row = square.col, square.row
    end
    if grid.occupied(col, row, grid.width(mover.info.size), occupants) then return nil, "occupied" end
    if cost > M.remaining(mover) then return nil, "not_enough_movement" end
    return cost
end

-- Every square the mover can end its move in, with the cheapest path to it.
function M.reachable(ctx, mover)
    local remaining = M.remaining(mover)
    if remaining <= 0 or conditions.incapacitated(mover) then return {} end
    local occupants = grid.occupants(mover, state.all(ctx))
    local nodes = grid.search(ctx, mover, occupants, M.options(ctx, mover), remaining)
    local width = grid.width(mover.info.size)
    local keys = {}
    for k in pairs(nodes) do keys[#keys + 1] = k end
    table.sort(keys)
    -- The search already prices every step; only Frightened adds a rule it does not know.
    local frightened = mover.conditions.frightened ~= nil
    local out = {}
    for _, k in ipairs(keys) do
        local node = nodes[k]
        if node.parent and not grid.occupied(node.col, node.row, width, occupants) then
            local path = grid.path_to(nodes, k)
            if not frightened or M.validate(ctx, mover, path) then
                out[#out + 1] = { col = node.col, row = node.row, cost = node.cost, path = path }
            end
        end
    end
    return out
end

-- Cheapest path to a square regardless of this turn's movement (for planning).
function M.path_to(ctx, mover, col, row)
    local occupants = grid.occupants(mover, state.all(ctx))
    local goal = grid.key(col, row)
    local nodes = grid.search(ctx, mover, occupants, M.options(ctx, mover), nil, goal)
    if not nodes[goal] then return nil end
    return grid.path_to(nodes, goal), nodes[goal].cost
end

local function spend(mover, cost)
    local turn = turn_of(mover)
    local free = math.min(cost, turn.free_move_ft or 0)
    turn.free_move_ft = (turn.free_move_ft or 0) - free
    turn.moved_ft = (turn.moved_ft or 0) + cost - free
    return free == cost
end

-- Walk the pending move until it ends or pauses. `skip_trigger` skips the Opportunity Attack check
-- of the first step (its offers were just answered).
function M.continue(ctx, skip_trigger)
    local turn = state.turn()
    local pending = turn.pending
    if not pending or pending.kind ~= "move" then return end
    local reactions = require("rules.reactions")
    local spells = require("rules.spells")
    local mover = state.get(ctx, pending.mover)
    local occupants = grid.occupants(mover, state.all(ctx))
    local opts = M.options(ctx, mover)
    local walked = pending.walked or {}
    while pending.next <= #pending.path do
        if conditions.incapacitated(mover) or require("rules.outcome").decided(ctx) then break end
        local square = pending.path[pending.next]
        local cost = grid.step_cost(ctx, mover, mover.pos.col, mover.pos.row, square.col, square.row, occupants, opts)
        if not cost or cost > M.remaining(mover) then
            state.emit(ctx, "move_stopped", { who = mover.id, at = mover.pos, reason = cost and "movement" or "blocked" })
            break
        end
        local free = (turn_of(mover).free_move_ft or 0) >= cost
        if not skip_trigger and not turn_of(mover).disengaged and not free then
            local offers = reactions.opportunity_offers(ctx, mover, square)
            if #offers > 0 then
                pending.offers = offers
                pending.walked = walked
                turn.pending = pending
                state.set_turn(turn)
                for _, offer in ipairs(offers) do
                    state.emit(ctx, "reaction_offer", { reactor = offer.reactor, kind = offer.kind, mover = mover.id,
                        attacks = offer.attacks, at = mover.pos, leaving_to = square })
                end
                return "paused"
            end
        end
        skip_trigger = false
        local before = { col = mover.pos.col, row = mover.pos.row }
        spend(mover, cost)
        mover.pos = { col = square.col, row = square.row }
        state.put(mover, "pos")
        M.sync(mover)
        walked[#walked + 1] = { col = square.col, row = square.row, cost = cost }
        pending.next = pending.next + 1
        spells.guardian_entered(ctx, mover, before)
        local readied = reactions.readied_offers(ctx, mover, before)
        if #readied > 0 and not conditions.incapacitated(mover) then
            pending.offers = readied
            pending.walked = walked
            pending.after_step = true
            turn.pending = pending
            state.set_turn(turn)
            for _, offer in ipairs(readied) do
                state.emit(ctx, "reaction_offer", { reactor = offer.reactor, kind = offer.kind, mover = mover.id,
                    attacks = offer.attacks, at = mover.pos })
            end
            return "paused"
        end
    end
    turn.pending = nil
    state.set_turn(turn)
    local cost = 0
    for _, step in ipairs(walked) do cost = cost + step.cost end
    state.emit(ctx, "move", { who = mover.id, from = pending.from, to = mover.pos, path = walked, cost_ft = cost,
        remaining_ft = M.remaining(mover) })
    return "done"
end

-- The Move action of rules.apply.
function M.move(ctx, mover, path)
    path = M.normalize(path)
    local cost, reason = M.validate(ctx, mover, path)
    if not cost then return false, reason end
    local turn = state.turn()
    turn.pending = { kind = "move", mover = mover.id, path = path, next = 1, from = { col = mover.pos.col, row = mover.pos.row } }
    state.set_turn(turn)
    M.continue(ctx, false)
    return true
end

-- Stand up: half Speed, rounded down (p. 186); not with Speed 0.
function M.stand(ctx, view)
    if not view.conditions.prone then return false, "not_prone" end
    local speed = M.speed(view)
    if speed == 0 then return false, "speed_zero" end
    local cost = speed // 2
    if cost > M.remaining(view) then return false, "not_enough_movement" end
    spend(view, cost)
    M.sync(view)
    conditions.remove(ctx, view, "prone", "stood_up")
    state.emit(ctx, "stand", { who = view.id, cost_ft = cost, remaining_ft = M.remaining(view) })
    return true
end

function M.drop_prone(ctx, view)
    if view.conditions.prone then return false, "already_prone" end
    conditions.add(ctx, view, "prone", { source = view.id })
    return true
end

-- Move a creature to a square directly (teleport, Misty Step).
function M.teleport(ctx, view, col, row, source)
    local occupants = grid.occupants(view, state.all(ctx))
    local width = grid.width(view.info.size)
    if not grid.space_open(ctx, col, row, width) or grid.occupied(col, row, width, occupants) then
        return false, "occupied"
    end
    local from = { col = view.pos.col, row = view.pos.row }
    view.pos = { col = col, row = row }
    state.put(view, "pos")
    state.emit(ctx, "teleport", { who = view.id, from = from, to = view.pos, source = source })
    return true
end

M.turn_of = turn_of
M.hostile = hostile

return M
