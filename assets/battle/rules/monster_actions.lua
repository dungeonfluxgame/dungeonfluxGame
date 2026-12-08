-- Stat-block actions that force a saving throw (SRD 5.2.1 "Monsters": Saving Throw effects, Recharge
-- X-Y and X/Day, p. 254): breath weapons and other areas (Fire Breath, Luring Song), and effects on
-- one creature within a range (Enthralling Panache, Scare). The data is `actions` in
-- data/monsters/*.lua: { id, name, save = { ability, dc }, area = { shape, size, origin = "self" |
-- "point", range, height, width } or range = feet, damage = parts, half, riders, recharge =
-- "recharge_5_6", per_day = n, bonus_action, max_size (only creatures that size or smaller),
-- excludes = a creature type the area skips (Disrupt
-- Life: "undead"), push_feet (a failed save pushes the target straight away: Repulsion Breath),
-- second_failure = rider (the target repeats the save at the end of its next turn; a second
-- failure gives this rider: Paralyzing Breath), auto_success_after = { minutes } (riders that
-- repeat the save end after that long: "After 1 minute, it succeeds automatically"),
-- push_feet_on_success (a successful save pushes the target that far: Bulette Deadly Leap),
-- enemies_only ("each enemy" in the area: Holy Burst, the Sphinx of Valor's roars),
-- requires_trait (the monster must have that trait: Erinyes Entangling Rope needs its Magic Rope),
-- target_condition = conditions (the target must have one of them: Vampire Bite's "Grappled,
-- Incapacitated, or Restrained"; a willing target is not modelled), kills_at_or_below = hp (a failed
-- save kills a target with that many Hit Points or fewer instead of damaging it: Solar Slaying
-- Bow), drain_type = damage type (the target's Hit Point maximum drops by the damage of that type
-- it took and the monster regains as much: Vampire Bite), teleport_feet (the monster first
-- teleports up to that far to the `point` it chose, an unoccupied space it sees; the area is
-- around it there: Solar Radiant Teleport), multiattack_uses = n (the Multiattack is n uses of
-- this action instead of its attacks: Planetar "uses Holy Burst twice") }, a pull of the creatures
-- it Grapples: { id, name, pull_ft } (Roper Reel), or a sequence: { id, name, per_day, sequence =
-- action ids } (each use runs the next action of the list, from the first after a Long Rest: the
-- Sphinx of Valor's Roar; the listed actions are not offered alone). An action listed in
-- `multiattack.also` is used once per turn as part of the Multiattack (the Roper's "uses Reel");
-- one listed in `multiattack.replace_one` replaces one attack of the Multiattack (or starts it, one
-- attack fewer). A rider with `ends = "action_reused"` lasts until the monster uses that action
-- again (Entangling Rope). A runnable action with any other field is not run: its fields are
-- reported at spawn as a data failure (M.unknown_fields, rules/stats.lua). An action with
-- `needs = "<what the core lacks>"` is known data the core does not run yet (Djinni Create
-- Whirlwind, Kraken Toxic Ink): it is neither run nor reported. The damage is rolled once for every
-- creature in the area (p. 9 "Areas of Effect"). Riders apply on a failed save (rules/attack.lua
-- apply_riders). Actions with other fields (a spell, a move, forms, swallowing) are not run here:
-- their own feature code offers them (rules/features/monsters/).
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

-- The fields of the stat-block actions the core runs (`cost` is a legendary action's).
M.FIELDS = util.set({ "id", "name", "save", "area", "range", "damage", "half", "riders", "recharge", "per_day",
    "bonus_action", "excludes", "push_feet", "push_feet_on_success", "second_failure", "auto_success_after",
    "repeat_save", "pull_ft", "cost", "max_size", "sequence", "enemies_only", "requires_trait", "target_condition",
    "kills_at_or_below", "drain_type", "teleport_feet", "multiattack_uses" })

-- Whether `target` is small enough for the action (`max_size`: "one Medium or smaller creature").
local function fits(entry, target)
    return entry.max_size == nil
        or (util.SIZE_RANK[target.info.size] or 2) <= (util.SIZE_RANK[entry.max_size] or 2)
end

-- Whether the target has one of the conditions the action needs (`target_condition`).
local function held(entry, target)
    if entry.target_condition == nil then return true end
    for _, name in ipairs(entry.target_condition) do
        if require("rules.conditions").has(target, name) then return true end
    end
    return false
end

-- Whether the action is of a shape the core runs: a save with an area or a range, a pull or a
-- sequence; never one marked `needs`.
local function core_shape(entry)
    if entry.needs ~= nil or entry.spell ~= nil or entry.move ~= nil or entry.attack ~= nil or entry.forms ~= nil then
        return false
    end
    return (entry.save ~= nil and (entry.area ~= nil or entry.range ~= nil)) or entry.pull_ft ~= nil
        or entry.sequence ~= nil
end

--- The fields of a stat-block action of a shape the core runs that the core doesn't know (sorted;
--- empty when it has none or is not such an action). `repeat_save = true` is known only when every
--- rider repeats the save (`ends = "repeat_save"`).
function M.unknown_fields(entry)
    local out = {}
    if not core_shape(entry) then return out end
    for key in pairs(entry) do
        if not M.FIELDS[key] then out[#out + 1] = key end
    end
    if entry.repeat_save ~= nil then
        for _, rider in ipairs(entry.riders or {}) do
            if rider.ends ~= "repeat_save" then out[#out + 1] = "repeat_save"; break end
        end
    end
    table.sort(out)
    return out
end

-- Whether the core runs this stat-block action (of its shape and with no unknown field).
function M.runnable(entry)
    return core_shape(entry) and #M.unknown_fields(entry) == 0
end

--- Report every runnable-shaped action of the stat block `kind` (`source`) with unknown fields as a
--- data failure (log `data_slice_failed` and the feed event the page's data badge shows). Such an
--- action is never run.
function M.report_unknown(kind, source)
    local lists = { source.actions or {}, source.legendary and source.legendary.actions or {} }
    for _, list in ipairs(lists) do
        for _, entry in ipairs(list) do
            local unknown = M.unknown_fields(entry)
            if #unknown > 0 then
                local file = "data/monsters.lua:" .. kind .. "." .. tostring(entry.id)
                local message = "action " .. tostring(entry.id) .. " of " .. kind .. " has fields the core does not run: "
                    .. table.concat(unknown, ", ")
                host.log("data_slice_failed", { file = file, error = message })
                host.event("data_slice_failed", { kind = "data_slice_failed", file = file, error = message })
            end
        end
    end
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

-- Whether the action is part of the Multiattack (`multiattack.also`: "and uses Reel").
local function in_multiattack(view, entry)
    local multiattack = view.stats.multiattack
    return multiattack ~= nil and util.contains(multiattack.also or {}, entry.id)
end

-- The sequence action that lists `entry` (the Sphinx of Valor's Roar lists First Roar), or nil.
local function sequence_of(view, entry)
    for _, other in ipairs(view.stats.actions or {}) do
        if other.sequence and util.contains(other.sequence, entry.id) then return other end
    end
    return nil
end

-- The action the next use of the sequence `entry` runs ("in sequence", reset by a Long Rest), or nil.
local function step_of(view, entry)
    local used = entry.per_day - features.left(view, entry.id)
    local id = entry.sequence[used + 1]
    return id and entry_of(view, id) or nil
end

-- Whether the action replaces one attack of the Multiattack (`multiattack.replace_one`).
local function replaces_one(view, entry)
    local multiattack = view.stats.multiattack
    return multiattack ~= nil and util.contains(multiattack.replace_one or {}, entry.id)
end

local function cost_of(view, entry)
    if in_multiattack(view, entry) then return "multiattack" end
    if entry.multiattack_uses then return "multiattack_uses" end
    if replaces_one(view, entry) then return "replace_one" end
    return entry.bonus_action and "bonus_action" or "action"
end

-- Whether `view` may use the action now: its Action (or Bonus Action) and a use left. A Multiattack
-- action is used once per turn, during the Multiattack or by starting it with the Action; an action
-- that replaces one attack replaces one of a Multiattack in progress, or starts it; an action used
-- n times as the Multiattack takes the Action for its first use.
local function ready(view, entry)
    if M.use_record(entry) and features.left(view, entry.id) <= 0 then
        return false, entry.recharge and "recharging" or "no_uses"
    end
    if entry.requires_trait and not view.stats.features[entry.requires_trait] then
        return false, "missing_trait"
    end
    local cost = cost_of(view, entry)
    local turn = view.res.turn or {}
    if cost == "multiattack" then
        if turn.also_used and turn.also_used[entry.id] then return false, "already_used" end
        if turn.attack_group ~= "multiattack" and (view.res.action or 0) <= 0 then return false, "no_action" end
        return true
    end
    if cost == "multiattack_uses" then
        local uses = turn.action_uses
        if uses and uses.id == entry.id and uses.left > 0 then return true end
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        return true
    end
    if cost == "replace_one" then
        if turn.attack_group == "multiattack" and (turn.attacks_left or 0) > 0 then
            if turn.replaced then return false, "already_replaced" end
            return true
        end
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        return true
    end
    if (view.res[cost] or 0) <= 0 then return false, "no_" .. cost end
    return true
end

-- The creatures `view` Grapples, living, in turn order.
local function grappled_by(ctx, view)
    local out = {}
    for _, other in ipairs(state.all(ctx)) do
        if not other.conditions.dead and require("rules.conditions").from(other, "grappled", view.id) then
            out[#out + 1] = other
        end
    end
    return out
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
    if entry.sequence then
        local step = step_of(view, entry)
        if step then
            base.name = step.name
            M.aimed(ctx, view, step, base, out)
        end
        return
    end
    if entry.teleport_feet then
        local before = #out
        M.teleport_aims(ctx, view, entry, base, out)
        for index = before + 1, #out do
            if entry.enemies_only then out[index].allies = {} end
        end
        return
    end
    if entry.pull_ft then
        local ids = {}
        for _, target in ipairs(grappled_by(ctx, view)) do ids[#ids + 1] = target.id end
        if #ids > 0 then
            base.targets, base.foes, base.allies = ids, ids, {}
            out[#out + 1] = base
        end
        return
    end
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
            option.foes, option.allies = choice.foes, entry.enemies_only and {} or choice.allies
            out[#out + 1] = option
        end
    else
        for _, target in ipairs(state.all(ctx)) do
            if hostile(view, target) and not target.conditions.dead and not target.info.token and fits(entry, target)
                and held(entry, target) and grid.distance(view, target) <= entry.range
                and sight.can_see(ctx, view, target) then
                local option = util.copy(base)
                option.target = target.id
                option.foes, option.allies = { target.id }, {}
                out[#out + 1] = option
            end
        end
    end
end

-- The destination of a teleporting action (`teleport_feet`): an unoccupied space within that many
-- feet that the monster sees. Returns true, or false and a reason.
local function destination_ok(ctx, view, entry, point)
    if type(point) ~= "table" or math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then
        return false, "no_point"
    end
    local ok, why = area.point_in_range(ctx, view, point, entry.teleport_feet)
    if not ok then return false, why end
    local width = grid.width(view.info.size)
    if not grid.space_open(ctx, point.col, point.row, width)
        or grid.occupied(point.col, point.row, width, grid.occupants(view, state.all(ctx))) then
        return false, "occupied"
    end
    return true
end

-- The area of a teleporting action around the monster at its destination `point`.
local function teleport_template(ctx, view, entry, point)
    return area.template(ctx, { shape = entry.area.shape, size = entry.area.size,
        source = { id = view.id, pos = point, info = view.info } })
end

--- Append to `out` the destinations of the teleporting action `entry` (`teleport_feet`) from which
--- its area catches a foe: for each foe, the space beside it that catches the most foes (copies of
--- `base` with `point`, `foes`, `allies`, `damage`, `damage_type`).
function M.teleport_aims(ctx, view, entry, base, out)
    local width = grid.width(view.info.size)
    for _, foe in ipairs(state.all(ctx)) do
        if hostile(view, foe) and not foe.conditions.dead and not foe.info.token then
            local best = nil
            local foe_width = grid.width(foe.info.size)
            for row = foe.pos.row - width, foe.pos.row + foe_width do
                for col = foe.pos.col - width, foe.pos.col + foe_width do
                    local point = { col = col, row = row }
                    if destination_ok(ctx, view, entry, point) then
                        local template = teleport_template(ctx, view, entry, point)
                        local foes, allies = area.sides(view,
                            template and area.affected(ctx, template, { source = view }) or {})
                        if #foes > 0 and (best == nil or #foes > #best.foes) then
                            best = { point = point, foes = foes, allies = allies }
                        end
                    end
                end
            end
            if best then
                local option = util.copy(base)
                option.point, option.foes, option.allies = best.point, best.foes, best.allies
                option.damage = average(entry)
                option.damage_type = entry.damage and entry.damage[1] and entry.damage[1].type or nil
                out[#out + 1] = option
            end
        end
    end
end

--- Append the offers of `view`'s runnable stat-block actions to `out` (an action listed in a
--- sequence is offered through the sequence).
function M.offers(ctx, view, out)
    for _, entry in ipairs(view.stats.actions or {}) do
        if M.runnable(entry) and not sequence_of(view, entry) and ready(view, entry) then
            M.aimed(ctx, view, entry, { kind = "monster_action", action = entry.id, name = entry.name,
                bonus_action = entry.bonus_action or nil, multiattack = in_multiattack(view, entry) or nil }, out)
        end
    end
end

-- The creatures the action reaches: { {view, cover} }, the area template (or nil), or nil and a reason.
local function reached(ctx, view, entry, action)
    if entry.teleport_feet then
        local ok, why = destination_ok(ctx, view, entry, action.point)
        if not ok then return nil, nil, why end
        local template, reason = teleport_template(ctx, view, entry, action.point)
        if not template then return nil, nil, reason end
        return area.affected(ctx, template, { source = view }), template
    end
    if not entry.area then
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or target.info.token or target.id == view.id then
            return nil, nil, "invalid_target"
        end
        if grid.distance(view, target) > entry.range then return nil, nil, "out_of_range" end
        if not fits(entry, target) then return nil, nil, "target_too_large" end
        if not held(entry, target) then return nil, nil, "target_lacks_condition" end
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
    if entry.sequence then
        local step = step_of(view, entry)
        if not step then return false, "no_uses" end
        local shown = { sequence = entry.id }
        for key, value in pairs(event or {}) do shown[key] = value end
        return M.resolve(ctx, view, step, action, pay, shown)
    end
    if entry.pull_ft then
        -- Reel (Roper p. 320): each creature it Grapples is pulled up to `pull_ft` straight toward it.
        local targets = grappled_by(ctx, view)
        if #targets == 0 then return false, "no_grappled_creature" end
        pay()
        local ids = {}
        for _, target in ipairs(targets) do ids[#ids + 1] = target.id end
        local shown = { who = view.id, action = entry.id, name = entry.name, targets = ids }
        for key, value in pairs(event or {}) do shown[key] = value end
        state.emit(ctx, "monster_action", shown)
        local attack = require("rules.attack")
        for _, target in ipairs(targets) do attack.push(ctx, view, target, entry.pull_ft, true) end
        return true
    end
    local affected, template, reason = reached(ctx, view, entry, action)
    if not affected then return false, reason end
    pay()
    if entry.teleport_feet then
        require("rules.movement").teleport(ctx, view, action.point.col, action.point.row, entry.id)
    end
    -- A rider that lasts until the action is used again (Entangling Rope) ends now.
    for _, rider in ipairs(entry.riders or {}) do
        if rider.ends == "action_reused" then
            local conditions = require("rules.conditions")
            for _, other in ipairs(state.all(ctx)) do
                for _, name in ipairs(conditions.present(other)) do
                    conditions.remove(ctx, other, name, "action_reused", function(i)
                        return i.source == view.id and i.reused_by == entry.id
                    end)
                end
            end
            break
        end
    end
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
        local skipped = entry.enemies_only and not hostile(view, target)
        if not skipped and not target.conditions.dead and target.stats.creature_type ~= entry.excludes
            and fits(entry, target) then
            local opts = { reason = entry.id, source = view.id, half = (entry.half and rolled ~= nil) or false }
            if entry.save.ability == "dex" then opts.cover = hit.cover end
            local result = saves.roll(ctx, target, entry.save.ability, entry.save.dc, opts)
            local dealt = 0
            local slain = not result.success and entry.kills_at_or_below ~= nil
                and target.health.hp <= entry.kills_at_or_below
            if slain then
                damage.die(ctx, target, entry.id)
            elseif rolled and #rolled > 0 and result.damage_multiplier > 0 then
                local taken = result.damage_multiplier < 1 and halved(rolled) or rolled
                local shown = damage.apply(ctx, target, taken, { source = view.id, cause = entry.id })
                dealt = shown.total
                if entry.drain_type then
                    -- Vampire Bite: the maximum drops by the damage of that type taken; the monster regains it.
                    local drained = 0
                    for _, part in ipairs(shown.parts) do
                        if part.type == entry.drain_type then drained = drained + (part.taken or 0) end
                    end
                    if drained > 0 then
                        damage.reduce_max(ctx, target, drained, view.id)
                        damage.heal(ctx, view, drained, view.id, { cause = entry.id })
                    end
                end
            end
            if result.success and entry.push_feet_on_success and not target.conditions.dead then
                attack.push(ctx, view, target, entry.push_feet_on_success)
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
    if sequence_of(view, entry) then return false, "part_of_sequence" end
    local ok, why = ready(view, entry)
    if not ok then return false, why end
    local cost = cost_of(view, entry)
    local event = { cost = cost }
    return M.resolve(ctx, view, entry, action, function()
        if cost == "multiattack" then
            -- Starting the Multiattack spends the Action (rules/actions.lua tracks its attacks).
            view.res.turn = view.res.turn or {}
            local turn = view.res.turn
            if turn.attack_group ~= "multiattack" then
                view.res.action = view.res.action - 1
                turn.attacks_left, turn.attack_group = view.stats.multiattack.count, "multiattack"
                turn.replaced, turn.loaded = false, {}
            end
            turn.also_used = turn.also_used or {}
            turn.also_used[entry.id] = true
        elseif cost == "multiattack_uses" then
            -- "Uses Holy Burst twice": the first use takes the Action and is the Multiattack.
            view.res.turn = view.res.turn or {}
            local turn = view.res.turn
            local uses = turn.action_uses
            if uses and uses.id == entry.id and uses.left > 0 then
                uses.left = uses.left - 1
            else
                view.res.action = view.res.action - 1
                turn.action_uses = { id = entry.id, left = entry.multiattack_uses - 1 }
                turn.attacks_left, turn.attack_group = 0, "multiattack"
            end
        elseif cost == "replace_one" then
            view.res.turn = view.res.turn or {}
            local turn = view.res.turn
            if turn.attack_group ~= "multiattack" or (turn.attacks_left or 0) <= 0 then
                view.res.action = view.res.action - 1
                turn.attacks_left, turn.attack_group = view.stats.multiattack.count, "multiattack"
                turn.loaded = {}
            end
            turn.attacks_left = turn.attacks_left - 1
            turn.replaced = true
        else
            view.res[cost] = view.res[cost] - 1
        end
        state.put(view, "res")
        if M.use_record(entry) then
            features.spend(view, entry.id)
            event.uses_left = features.left(view, entry.id)
        end
    end, event)
end

return M
