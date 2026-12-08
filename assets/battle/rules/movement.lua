-- Movement (SRD 5.2.1 pp. 13-14 "Movement and Position", p. 14 "Moving around Other Creatures",
-- p. 186 Prone, p. 179 Crawling, p. 180 Dash). A move pauses before a step that provokes an
-- Opportunity Attack (p. 15) and after a step that triggers a readied reaction (p. 186); the
-- pause is `battle.turn.pending` and the reactors answer through rules.apply.
--
-- Floor heights (planning/battle-lua.md "Floor heights, walls and pathing"; thresholds in
-- data/movement.lua): a change up to 0.3 m is an ordinary step; a higher rise is a climb, each
-- foot climbed costing 1 extra foot (SRD p. 178), and above 1.5 m only a creature with a climb
-- speed climbs it; a drop up to 1.5 m is a step down, up to 3 m it is climbed down (each foot
-- costs 1 extra), and a bigger drop is a fall no creature takes willingly (only a flyer moves
-- over it). Forced movement over such a drop falls: 1d6 bludgeoning per 10 ft, landing Prone
-- (p. 181). Feet climbed round up. A creature with a climb speed climbs at no extra cost.

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local conditions = require("rules.conditions")
local heights = require("data.movement")

local M = {}

-- Whole feet in `metres`, rounded up.
local function feet_up(metres)
    local centimetres = math.floor(metres * 100 + 0.5)
    return (centimetres * 100 + 3047) // 3048
end

-- Floor height change from one square to the next (metres, + is up), or nil without a floor.
function M.height_change(ctx, from_col, from_row, to_col, to_row)
    local from, to = grid.height(ctx, from_col, from_row), grid.height(ctx, to_col, to_row)
    if from == nil or to == nil then return nil end
    return to - from
end

-- Extra feet a willing step from one square to the next costs `mover` for the height change, or
-- nil and a reason when it can't take the step.
function M.height_cost(ctx, mover, from_col, from_row, to_col, to_row)
    -- A flier is not held to the floor: any height, and squares with no floor.
    if M.flying(mover) then return 0 end
    local change = M.height_change(ctx, from_col, from_row, to_col, to_row)
    if change == nil then return nil, "no_floor" end
    local climber = (mover.stats.climb or 0) > 0
    if change > heights.step_max_m then
        if climber then return 0 end
        if change > heights.climb_max_m then return nil, "too_high" end
        return feet_up(change)
    elseif -change > heights.step_max_m then
        local drop = -change
        if drop <= heights.step_down_max_m then return 0 end
        if drop > heights.fall_min_m then
            if (mover.stats.fly or 0) > 0 then return 0 end
            return nil, "fall"
        end
        if climber then return 0 end
        return feet_up(drop)
    end
    return 0
end

--- The creature's Fly Speed: its Stats' `fly`, or a status instance's `fly_speed` (the Fly spell),
--- whichever is higher; 0 without one.
function M.fly_speed(view)
    local fly = view.stats.fly or 0
    for _, instance in ipairs(conditions.instances_with(view, "fly_speed")) do
        if instance.fly_speed > fly then fly = instance.fly_speed end
    end
    return fly
end

--- Whether the creature moves by flying now: it has a Fly Speed and is not Prone (a Prone creature
--- crawls or stands, p. 186). A flier flies over any floor height and ignores the ground's
--- Difficult Terrain. Altitude is not tracked, so a flier knocked Prone is on the ground.
function M.flying(view)
    return M.fly_speed(view) > 0 and not view.conditions.prone
end

-- Speed after conditions and effects (Exhaustion p. 181, Slow p. 90, Ray of Frost p. 157): the
-- walking Speed, or the Fly Speed when higher and the creature flies (switching speeds, p. 14).
-- Incapacitated alone doesn't stop movement (p. 183); the conditions with Speed 0 do.
function M.speed(view)
    if conditions.speed_zero(view) or view.conditions.dead then return 0 end
    local base = view.stats.speed
    if M.flying(view) and M.fly_speed(view) > base then base = M.fly_speed(view) end
    local speed = require("rules.features").speed(view, base)
    -- Status fields: `speed_zero`, `speed_halved`, `speed_penalty = feet` (monster riders, Slow).
    if conditions.any_instance(view, "speed_zero") then return 0 end
    for _, instance in ipairs(conditions.instances_with(view, "speed_penalty")) do speed = speed - instance.speed_penalty end
    if conditions.any_instance(view, "speed_halved") then speed = speed // 2 end
    speed = speed - 5 * conditions.exhaustion(view)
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

--- Movement a feature grants at once: half the Speed, used before the turn's own movement and
--- lost when the creature does anything other than move. It provokes no Opportunity Attacks unless
--- `opts.provokes` (Instinctive Pounce, p. 29); `opts.feet` replaces the half Speed.
function M.grant_free_move(ctx, view, source, opts)
    opts = opts or {}
    local turn = turn_of(view)
    turn.free_move_ft = opts.feet or (M.speed(view) // 2)
    turn.free_move_source = source
    turn.free_move_provokes = opts.provokes or nil
    turn.free_move_new = true
    M.sync(view)
    state.emit(ctx, "free_move", { who = view.id, feet = turn.free_move_ft, source = source, provokes = opts.provokes })
end

function M.clear_free_move(view)
    local turn = turn_of(view)
    turn.free_move_new = nil
    if (turn.free_move_ft or 0) > 0 then
        turn.free_move_ft = 0
        turn.free_move_source = nil
        turn.free_move_provokes = nil
        M.sync(view)
    end
end

local function hostile(a, b) return a.info.side ~= b.info.side end

--- How many feet each foot of a step into (col, row) costs `mover` in zones (`move_multiplier`:
--- Wall of Thorns and Plant Growth 4); 1 outside them. Replaces Difficult Terrain's 2 when higher.
function M.zone_multiplier(ctx, mover, col, row)
    local width = grid.width(mover.info.size)
    local factor = 1
    for _, rec in ipairs(require("rules.zones").all(ctx)) do
        local multiplier = rec.instance.move_multiplier
        if multiplier and multiplier > factor then
            for _, cell in ipairs(grid.cells(col, row, width)) do
                if rec.set[grid.key(cell.col, cell.row)] then factor = multiplier end
            end
        end
    end
    return factor
end

function M.options(ctx, mover)
    return {
        crawling = mover.conditions.prone ~= nil,
        flying = M.flying(mover),
        hostile = function(other) return hostile(mover, other) end,
        incapacitated = conditions.incapacitated,
        extra = function(col, row) return require("rules.spells").guardian_cost(ctx, mover, col, row) end,
        multiplier = function(col, row) return M.zone_multiplier(ctx, mover, col, row) end,
        height = function(from_col, from_row, to_col, to_row)
            return (M.height_cost(ctx, mover, from_col, from_row, to_col, to_row))
        end,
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
    if M.speed(mover) == 0 then return nil, "speed_zero" end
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
    if remaining <= 0 then return {} end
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
                for _, square in ipairs(path) do square.height = grid.height(ctx, square.col, square.row) end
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
        if M.speed(mover) == 0 or require("rules.outcome").decided(ctx) then break end
        local square = pending.path[pending.next]
        local cost = grid.step_cost(ctx, mover, mover.pos.col, mover.pos.row, square.col, square.row, occupants, opts)
        if not cost or cost > M.remaining(mover) then
            state.emit(ctx, "move_stopped", { who = mover.id, at = mover.pos, reason = cost and "movement" or "blocked" })
            break
        end
        local free = (turn_of(mover).free_move_ft or 0) >= cost and not turn_of(mover).free_move_provokes
        if not skip_trigger and not turn_of(mover).disengaged and not free then
            local offers = reactions.opportunity_offers(ctx, mover, square)
            if #offers > 0 then
                pending.offers = offers
                pending.walked = walked
                turn.pending = pending
                state.set_turn(turn)
                for _, offer in ipairs(offers) do
                    state.emit(ctx, "reaction_offer", { reactor = offer.reactor, reaction = offer.kind, mover = mover.id,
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
        walked[#walked + 1] = { col = square.col, row = square.row, cost = cost,
            height = grid.height(ctx, square.col, square.row) }
        pending.next = pending.next + 1
        spells.guardian_entered(ctx, mover, before)
        local readied = reactions.readied_offers(ctx, mover, before)
        if #readied > 0 and M.speed(mover) > 0 then
            pending.offers = readied
            pending.walked = walked
            pending.after_step = true
            turn.pending = pending
            state.set_turn(turn)
            for _, offer in ipairs(readied) do
                state.emit(ctx, "reaction_offer", { reactor = offer.reactor, reaction = offer.kind, mover = mover.id,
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
    -- An attached creature detaches by spending 5 feet of its movement (Stirge, p. 329).
    if mover.conditions.attached then
        if cost + 5 > M.remaining(mover) then return false, "movement" end
        turn_of(mover).moved_ft = (turn_of(mover).moved_ft or 0) + 5
        M.sync(mover)
        require("rules.attack").detach(ctx, mover, "moved")
    end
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

-- A fall of `metres` (p. 181): 1d6 Bludgeoning per 10 ft fallen (at most 20d6), landing Prone.
-- Before it lands, spell code may react (Feather Fall): setting `soft_landing = true` on the
-- `falling` event means no damage and no Prone.
function M.fall(ctx, view, metres, source)
    local centimetres = math.floor(metres * 100 + 0.5)
    local feet = centimetres * 100 // 3048
    local falling = { kind = "falling", target = view.id, feet = feet }
    require("rules.spells").react(ctx, falling)
    local count = falling.soft_landing and 0 or math.min(heights.fall_max_dice, feet // heights.fall_feet_per_die)
    state.emit(ctx, "fell", { who = view.id, drop_cm = centimetres, feet = feet, dice = count,
        at = { col = view.pos.col, row = view.pos.row }, source = source, soft_landing = falling.soft_landing })
    if falling.soft_landing then return end
    if count > 0 then
        require("rules.damage").roll_and_apply(ctx, nil, view, { { dice = { count, heights.fall_die }, bonus = 0,
            type = "bludgeoning" } }, { source = source, cause = "fall" })
    end
    if not view.conditions.dead and not view.conditions.prone then
        conditions.add(ctx, view, "prone", { source = "fall" })
    end
end

-- Forced movement (Push mastery p. 90, Thunderwave, Shove): up to `feet` straight away from
-- `from`. It stops at a wall, a cut corner, a creature, a missing floor or a rise above a step;
-- pushed over a drop of more than 3 m the creature falls and stops there.
function M.push(ctx, from, target, feet, pull)
    local dc = target.pos.col - from.pos.col
    local dr = target.pos.row - from.pos.row
    dc = dc > 0 and 1 or (dc < 0 and -1 or 0)
    dr = dr > 0 and 1 or (dr < 0 and -1 or 0)
    -- A pull (Merrow Harpoon, Roper Reel) moves the target straight toward `from` instead.
    if pull then dc, dr = -dc, -dr end
    if dc == 0 and dr == 0 then return 0 end
    local width = grid.width(target.info.size)
    local occupants = grid.occupants(target, state.all(ctx))
    local moved, fall = 0, nil
    local start = { col = target.pos.col, row = target.pos.row }
    for _ = 1, feet // 5 do
        local col, row = target.pos.col + dc, target.pos.row + dr
        if grid.occupied(col, row, width, occupants) then break end
        if pull and grid.overlaps(col, row, width, from) then break end
        local rise, drop, clear = -math.huge, 0, true
        for _, cell in ipairs(grid.cells(target.pos.col, target.pos.row, width)) do
            local to_col, to_row = cell.col + dc, cell.row + dr
            local change = grid.step_clear(ctx, cell.col, cell.row, to_col, to_row)
                and M.height_change(ctx, cell.col, cell.row, to_col, to_row)
            if not change then
                clear = false
            else
                rise = math.max(rise, change)
                drop = math.max(drop, -change)
            end
        end
        if not clear or rise > heights.step_max_m then break end
        target.pos = { col = col, row = row }
        moved = moved + 5
        if drop > heights.fall_min_m then
            fall = drop
            break
        end
    end
    if moved > 0 then
        state.put(target, "pos")
        state.emit(ctx, pull and "pulled" or "pushed", { who = target.id, by = from.id, from = start, to = target.pos,
            feet = moved })
    end
    if fall then M.fall(ctx, target, fall, from.id) end
    return moved
end

-- Walk a reachable square's path (from M.reachable) at once, without Opportunity Attacks: a
-- move the rules make for the creature (Command's Approach and Flee). Spirit Guardians still
-- apply on entering.
function M.walk(ctx, view, square, source)
    local spells = require("rules.spells")
    local from = { col = view.pos.col, row = view.pos.row }
    local walked = {}
    for _, step in ipairs(square.path) do
        local before = { col = view.pos.col, row = view.pos.row }
        view.pos = { col = step.col, row = step.row }
        state.put(view, "pos")
        walked[#walked + 1] = { col = step.col, row = step.row, height = grid.height(ctx, step.col, step.row) }
        spells.guardian_entered(ctx, view, before)
        if view.conditions.dead then break end
    end
    spend(view, square.cost)
    M.sync(view)
    state.emit(ctx, "move", { who = view.id, from = from, to = view.pos, path = walked, cost_ft = square.cost,
        remaining_ft = M.remaining(view), forced = source })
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
