-- Skirmishers in a large formation need a clear shot and space to withdraw.
-- Choose among the paths the rules actually offered. After any move, the
-- turn loop gets fresh actions, including any reactions along that path.
local grid = require("rules.grid")
local spells = require("data.spells")
local M = {}

local function reach(me)
    local spell = spells[me.stats.duel_spell]
    if spell then
        if type(spell.range) == "number" then return spell.range end
        if spell.area then return spell.area.size end
    end
    -- Both prepared casters can control a foe at this range.
    if me.stats.class == "wizard" or me.stats.class == "warlock" then return spells.hold_person.range end
    local ranged, melee, normal = 0, 0, nil
    for _, attack in ipairs(me.stats.attacks or {}) do
        local value = attack.damage_avg or 0
        if attack.melee then
            melee = math.max(melee, value)
        elseif attack.ranged and attack.range and value >= ranged
            and (not attack.ammunition or ((me.resources.ammunition or {})[attack.ammunition] or 0) > 0) then
            ranged, normal = value, attack.range[1]
        end
    end
    if ranged >= melee then return normal end
end

function M.skirmisher(me)
    return reach(me) ~= nil
end

local function distance(at, me, foe)
    return grid.distance_between(at.col, at.row, grid.width(me.size), foe.col, foe.row, grid.width(foe.size))
end

local function nearest(at, me, foes)
    local target, gap = nil, math.huge
    for _, foe in ipairs(foes) do
        local d = distance(at, me, foe)
        if d < gap then target, gap = foe, d end
    end
    return target, gap
end

-- Incoming pressure is separate from outgoing cover. A short step to
-- the corner can open a shot and leave the exposed side behind a wall.
local function rank(at, me, target, range, gap)
    if gap <= 5 then return -math.huge end
    local from = { pos = at, info = me }
    local to = { pos = target, info = target }
    if grid.distance(from, to) > range or not grid.line_of_sight(from, to) then return -math.huge end
    local function cover(a, b)
        return grid.COVER_RANK[grid.terrain_cover(a.pos.col, a.pos.row, grid.eye_m(a),
            b.pos.col, b.pos.row, grid.body_m(b))]
    end
    local obstruction = cover(from, to)
    if obstruction == 3 then return -math.huge end
    local shelter = cover(to, from)
    return math.min(gap, 20) + shelter * 10 - obstruction * 12
end

-- Do not spend an action disengaging if nobody can take the reaction.
-- Probe leaving the current threats' reach. A first step around an
-- opponent can still be in reach before the second step leaves it.
local function withdrawal(me, path, actions, ctx)
    if ctx.disengaged or me.resources.turn and me.resources.turn.disengaged then return nil end
    local state = require("rules.state")
    local check = state.new_ctx()
    local actor = state.get(check, me.id)
    if not actor then return nil end
    local count = 0
    for _, offer in ipairs(require("rules.reactions").opportunity_offers(check, actor, path[#path])) do
        if offer.kind == "opportunity" then count = count + 1 end
    end
    if count == 0 then return nil end
    local leave
    for _, action in ipairs(actions) do
        if action.kind == "disengage" then
            if action.bonus_action then return action end
            leave = action
        end
    end
    if count > 1 or me.hp <= me.max / 2 then return leave end
end

function M.position(me, foes, actions, ctx)
    if ctx.moved or ctx.attacked or #foes == 0 then return nil end
    if me.resources.action == 0 and not ctx.disengaged then return nil end
    local range = reach(me)
    local target, gap = nearest(me, me, foes)
    if not range then
        if gap <= 5 or me.hp <= me.max / 2 then return nil end
        -- Press a reachable archer or spellcaster instead of throwing
        -- from the starting rank. Never charge through a wall or a fall.
        local priority = {}
        for _, foe in ipairs(foes) do
            if reach(foe) and not foe.conditions.hidden then priority[#priority + 1] = foe end
        end
        if #priority == 0 then return nil end
        local check = require("rules.state").new_ctx()
        local best, score
        for _, move in ipairs(actions) do
            if move.kind == "move" and move.path and #move.path > 0 and not move.fall_ft then
                local at = move.path[#move.path]
                local victim, distance_ft = nearest(at, me, priority)
                if distance_ft <= 5 and grid.adjacent_reachable(check, { pos = at, info = me },
                    { pos = victim, info = victim }) then
                    local value = (victim.conditions.concentrating and 40 or 0) - (move.cost or 5 * #move.path)
                    if not best or value > score then best, score = move, value end
                end
            end
        end
        return best
    end
    local score = rank(me, me, target, range, gap)
    local best
    for _, move in ipairs(actions) do
        if move.kind == "move" and move.path and #move.path > 0 and not move.fall_ft then
            local at = move.path[#move.path]
            local _, clearance = nearest(at, me, foes)
            local value = rank(at, me, target, range, clearance) - (move.cost or 5 * #move.path) / 2
            if value > score then best, score = move, value end
        end
    end
    if best and gap <= 5 then return withdrawal(me, best.path, actions, ctx) or best end
    return best
end

return M
