-- Stat-block actions that force a saving throw (SRD 5.2.1 "Monsters": Saving Throw effects, Recharge
-- X-Y and X/Day, p. 254): breath weapons and other areas (Fire Breath, Luring Song), and effects on
-- one creature within a range (Enthralling Panache, Scare). The data is `actions` in
-- data/monsters/*.lua: { id, name, save = { ability, dc }, area = { shape, size, origin = "self" |
-- "point", range, height, width } or range = feet, damage = parts, half, riders, recharge =
-- "recharge_5_6", per_day = n, bonus_action, excludes = a creature type the area skips (Disrupt
-- Life: "undead"), push_feet (a failed save pushes the target straight away: Repulsion Breath),
-- second_failure = rider (the target repeats the save at the end of its next turn; a second
-- failure gives this rider: Paralyzing Breath), auto_success_after = { minutes } (riders that
-- repeat the save end after that long: "After 1 minute, it succeeds automatically") }. The damage is rolled once for every creature in the
-- area (p. 9 "Areas of Effect"). Riders apply on a failed save (rules/attack.lua apply_riders).
-- Actions with other fields (a spell, a move, forms, swallowing) are not run here: their own
-- feature code offers them (rules/features/monsters/).
--
-- Offers: { kind = "monster_action", action = id, name, toward = square | point = square |
-- target = id, foes = ids, allies = ids, damage (average), damage_type, bonus_action }.

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local sight = require("rules.sight")
local area = require("rules.area")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local features = require("rules.features")

local M = {}

local function hostile(a, b) return a.info.side ~= b.info.side end

-- Whether the core runs this stat-block action.
function M.runnable(entry)
    return entry.save ~= nil and (entry.area ~= nil or entry.range ~= nil) and entry.spell == nil
        and entry.move == nil and entry.attack == nil and entry.forms == nil
end

--- The Resources.uses record for an action with Recharge or X/Day, or nil.
function M.use_record(entry)
    if entry.recharge then return features.use_record(1, entry.recharge) end
    if entry.per_day then return features.use_record(entry.per_day, "long") end
    return nil
end

local function entry_of(view, id)
    for _, entry in ipairs(view.stats.actions or {}) do
        if entry.id == id then return entry end
    end
    return nil
end

local function cost_of(entry) return entry.bonus_action and "bonus_action" or "action" end

-- Whether `view` may use the action now: its Action (or Bonus Action) and a use left.
local function ready(view, entry)
    if M.use_record(entry) and features.left(view, entry.id) <= 0 then
        return false, entry.recharge and "recharging" or "no_uses"
    end
    if (view.res[cost_of(entry)] or 0) <= 0 then return false, "no_" .. cost_of(entry) end
    return true
end

-- The aim of an area action: "self" (an Emanation, or a Sphere on itself), "toward" (Cone, Line,
-- Cube from itself) or "point" (an area placed within `area.range`).
local function aim_of(entry)
    if entry.area.origin == "point" then return "point" end
    local shape = entry.area.shape
    if shape == "cone" or shape == "line" or shape == "cube" then return "toward" end
    return "self"
end

local function spec_of(view, entry, aim, square)
    local spec = { shape = entry.area.shape, size = entry.area.size, height = entry.area.height,
        width = entry.area.width }
    if aim == "point" then spec.origin = square else spec.source = view end
    if aim == "toward" then spec.toward = square end
    return spec
end

local function average(entry)
    local total = 0
    for _, part in ipairs(entry.damage or {}) do
        total = total + (part.bonus or 0) + (part.dice and (part.dice[1] * (part.dice[2] + 1)) // 2 or 0)
    end
    return total
end

--- Append to `out` the ways `view` can aim the runnable action `entry` now, each a copy of `base`
--- plus `toward` | `point` | `target`, `foes`, `allies`, `damage` and `damage_type` (no economy
--- check: rules/legendary.lua uses it too).
function M.aimed(ctx, view, entry, base, out)
    base = util.copy(base)
    base.damage = average(entry)
    base.damage_type = entry.damage and entry.damage[1] and entry.damage[1].type or nil
    if entry.area then
        local aim = aim_of(entry)
        local found = {}
        if aim == "self" then
            local template = area.template(ctx, spec_of(view, entry, aim))
            local affected = template and area.affected(ctx, template, { source = view }) or {}
            local foes, allies = area.sides(view, affected)
            if #foes > 0 then found = { { foes = foes, allies = allies } } end
        else
            found = area.offers(ctx, view, aim, entry.area.range or 0,
                function(square) return spec_of(view, entry, aim, square) end)
        end
        for _, choice in ipairs(found) do
            local option = util.copy(base)
            option[aim] = choice[aim]
            option.foes, option.allies = choice.foes, choice.allies
            out[#out + 1] = option
        end
    else
        for _, target in ipairs(state.all(ctx)) do
            if hostile(view, target) and not target.conditions.dead and not target.info.token
                and grid.distance(view, target) <= entry.range and sight.can_see(ctx, view, target) then
                local option = util.copy(base)
                option.target = target.id
                option.foes, option.allies = { target.id }, {}
                out[#out + 1] = option
            end
        end
    end
end

--- Append the offers of `view`'s runnable stat-block actions to `out`.
function M.offers(ctx, view, out)
    for _, entry in ipairs(view.stats.actions or {}) do
        if M.runnable(entry) and ready(view, entry) then
            M.aimed(ctx, view, entry, { kind = "monster_action", action = entry.id, name = entry.name,
                bonus_action = entry.bonus_action or nil }, out)
        end
    end
end

-- The creatures the action reaches: { {view, cover} }, the area template (or nil), or nil and a reason.
local function reached(ctx, view, entry, action)
    if not entry.area then
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or target.info.token or target.id == view.id then
            return nil, nil, "invalid_target"
        end
        if grid.distance(view, target) > entry.range then return nil, nil, "out_of_range" end
        if not sight.can_see(ctx, view, target) then return nil, nil, "unseen_target" end
        return { { view = target, cover = "none" } }, nil
    end
    local aim = aim_of(entry)
    local square = action[aim]
    if aim ~= "self" and type(square) ~= "table" then return nil, nil, "no_" .. aim end
    if aim == "point" then
        local ok, why = area.point_in_range(ctx, view, square, entry.area.range or 0)
        if not ok then return nil, nil, why end
    end
    local template, why = area.template(ctx, spec_of(view, entry, aim, square))
    if not template then return nil, nil, why end
    return area.affected(ctx, template, { source = view }), template
end

-- Half of each rolled part (a successful save against a "half" effect).
local function halved(rolled)
    local out = {}
    for _, part in ipairs(rolled) do
        local copy = util.copy(part)
        copy.total, copy.halved = part.total // 2, true
        out[#out + 1] = copy
    end
    return out
end

-- The action's riders and its second-failure rider; with `auto_success_after`, each copy carries
-- `stop` (when a rider that repeats the save ends by itself).
local function timed(view, entry)
    local after = entry.auto_success_after
    if not after then return entry.riders, entry.second_failure end
    local stop = { at = "turn_start", of = view.id, turn = (view.res.turn_count or 0) + after.minutes * 10 }
    local function stamp(rider)
        local copy = util.copy(rider)
        copy.stop = stop
        return copy
    end
    local riders = {}
    for index, rider in ipairs(entry.riders or {}) do riders[index] = stamp(rider) end
    return riders, entry.second_failure and stamp(entry.second_failure) or nil
end

--- The stat-block action `id` of `view`, or nil.
M.entry_of = entry_of

--- Resolve the runnable action `entry` aimed by `action` ({ toward | point | target }) with no
--- economy check; `pay()` runs once the aim is valid, before any roll. `event` fields go on the
--- `monster_action` event. Returns true, or false and a reason.
function M.resolve(ctx, view, entry, action, pay, event)
    local affected, template, reason = reached(ctx, view, entry, action)
    if not affected then return false, reason end
    pay()
    local ids = {}
    for _, hit in ipairs(affected) do ids[#ids + 1] = hit.view.id end
    local shown = { who = view.id, action = entry.id, name = entry.name,
        area = template and area.event(template) or nil, targets = ids }
    for key, value in pairs(event or {}) do shown[key] = value end
    state.emit(ctx, "monster_action", shown)
    local rolled = entry.damage and dice.parts(view, "damage", entry.damage) or nil
    local attack = require("rules.attack")
    local riders, second = timed(view, entry)
    for _, hit in ipairs(affected) do
        local target = hit.view
        if not target.conditions.dead and target.stats.creature_type ~= entry.excludes then
            local opts = { reason = entry.id, source = view.id, half = (entry.half and rolled ~= nil) or false }
            if entry.save.ability == "dex" then opts.cover = hit.cover end
            local result = saves.roll(ctx, target, entry.save.ability, entry.save.dc, opts)
            local dealt = 0
            if rolled and #rolled > 0 and result.damage_multiplier > 0 then
                local taken = result.damage_multiplier < 1 and halved(rolled) or rolled
                dealt = damage.apply(ctx, target, taken, { source = view.id, cause = entry.id }).total
            end
            if not result.success then
                if entry.push_feet and not target.conditions.dead then attack.push(ctx, view, target, entry.push_feet) end
                local again = second and { repeat_save = { ability = entry.save.ability, dc = entry.save.dc,
                    fail = { second } }, repeat_turn = (target.res.turn_count or 0) + 1 } or nil
                attack.apply_riders(ctx, view, target, riders, dealt, entry.save, entry.id, again)
            end
        end
    end
    return true
end

--- Use a stat-block action. action = { action = id, toward | point | target }. Returns true, or
--- false and a reason.
function M.take(ctx, view, action)
    local entry = entry_of(view, action.action)
    if not entry or not M.runnable(entry) then return false, "unknown_action" end
    local ok, why = ready(view, entry)
    if not ok then return false, why end
    local cost = cost_of(entry)
    local event = { cost = cost }
    return M.resolve(ctx, view, entry, action, function()
        view.res[cost] = view.res[cost] - 1
        state.put(view, "res")
        if M.use_record(entry) then
            features.spend(view, entry.id)
            event.uses_left = features.left(view, entry.id)
        end
    end, event)
end

return M
