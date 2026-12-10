-- The feature hook dispatcher (planning/battle-lua.md "Hooks: how features plug into the core";
-- every hook's exact context is in rules/features/HOOKS.md).
--
-- A feature module calls `features.define(id, def)`. A combatant has a feature when
-- `Stats.features[id]` is set: `true`, or a table of the feature's parameters. The core calls
-- `features.run(hook, ...)` at fixed points; each hook may change only the context fields
-- HOOKS.md lists for it. Hooks run in a fixed order: the owners the core names, in that order,
-- each owner's features sorted by id; then the auras that reach the subjects.
--
-- Limited uses live in Resources.uses[id] = { left, max, recharge }, recharge one of "short",
-- "short_one" (one use back on a Short Rest, all on a Long Rest: Channel Divinity), "long", "dawn" (not in a fight), "turn" (back to max at the start of the owner's turn) or a
-- stat block's Recharge X-6 (SRD p. 254): "recharge_4_6", "recharge_5_6", "recharge_6" (a d6 at the
-- start of the owner's turn; X or higher restores it).
--
-- Feature modules are found by name (the battle runtime cannot list a folder): every name in
-- MODULES is loaded as rules/features/<name>.lua when that file exists.

local M = {}

M.HOOKS = { "offers", "apply", "attack_roll", "attack_hit", "damage_roll", "damage_taken", "save_roll",
    "save_result", "check_roll", "turn_start", "turn_end", "round_start", "reaction_offers", "reduced_to_zero",
    "speed", "aura", "cast_options", "spell_damage", "spell_resolved", "check_result", "death_save",
    "condition_immunity", "action_done", "damage_dice", "heal_roll", "concentration",
    "initiative_order", "slot_spend", "spell_hit" }
-- Fields of a definition that are not hooks: `name`, `page` (SRD page), `uses(stats, params)` (the
-- starting { max, recharge } of its limited uses, or nil) and `build(stats, params)` (changes the
-- Stats when a combatant is built: Extra Attack's attacks per action, an AC formula) and
-- `status = true` (a status of the same name carries the hooks: see `carried`; every definition
-- made in a spell slice, rules/spells/, is one).
M.META = { "name", "page", "uses", "build", "status" }

M.MODULES = { "barbarian", "bard", "cleric", "druid", "fighter", "monk", "paladin", "ranger", "rogue", "sorcerer",
    "warlock", "wizard", "species", "feats", "monsters" }

-- The lowest d6 face that restores a Recharge use.
M.RECHARGE_FACE = { recharge_4_6 = 4, recharge_5_6 = 5, recharge_6 = 6 }
M.RECHARGES = { short = true, short_one = true, long = true, dawn = true, turn = true, recharge_4_6 = true, recharge_5_6 = true,
    recharge_6 = true }

local allowed = {}
for _, name in ipairs(M.HOOKS) do allowed[name] = true end
for _, name in ipairs(M.META) do allowed[name] = true end

local defs = {}
local files = {} -- files[id] = the file that defined it
local status_defs = {} -- status_defs[id] = true when a status of that name carries the hooks
local loaded = false

-- The file of the function that called `define` (the battle runtime has no debug library: an
-- error raised up the call stack carries that file's chunk name and line; level 5 accounts for
-- the sandboxed `pcall` wrapper around `error`).
local function caller_file()
    local _, where = pcall(error, "", 5)
    return (tostring(where):match("^(.-):%d+:")) or "?"
end

--- Define feature `id`. The same file defining it again replaces it (a live reload of that file);
--- another file defining the same id is an error.
function M.define(id, def)
    assert(type(id) == "string" and id ~= "", "a feature needs a string id")
    assert(type(def) == "table", "feature " .. id .. " needs a definition table")
    local file = caller_file()
    if defs[id] ~= nil and files[id] ~= file then
        error("feature " .. id .. " is defined twice: in " .. files[id] .. " and in " .. file, 2)
    end
    for key, value in pairs(def) do
        assert(allowed[key], "feature " .. id .. ": unknown field " .. tostring(key))
        if key == "status" then
            assert(value == true, "feature " .. id .. ": status must be true")
        elseif key ~= "name" and key ~= "page" then
            assert(type(value) == "function", "feature " .. id .. ": " .. key .. " must be a function")
        end
    end
    defs[id] = def
    files[id] = file
    -- A spell slice defines the statuses its spells leave.
    if file:gsub("\\", "/"):find("rules/spells/", 1, true) then status_defs[id] = true else status_defs[id] = def.status end
end

--- Load the feature modules (once per runtime; a file not written yet is skipped).
function M.load()
    if loaded then return end
    loaded = true
    for _, name in ipairs(M.MODULES) do
        local module = "rules.features." .. name
        local ok, err = pcall(require, module)
        if not ok and not tostring(err):find("module '" .. module .. "' not found", 1, true) then
            error(err, 0)
        end
    end
    -- Spell slices define the statuses their spells leave (Vicious Mockery, Faerie Fire); a slice
    -- that fails to load is skipped and reported by data/slices.lua.
    local ok, err = pcall(require, "rules.spells.all")
    if not ok then error(err, 0) end
end

--- The definition of feature `id`, or nil.
function M.get(id)
    M.load()
    return defs[id]
end

--- Whether `view` (or Stats) has feature `id`; returns its parameters.
function M.has(view, id)
    local features = (view.stats or view).features
    local params = features and features[id]
    if params then return params end
    return nil
end

-- The defined features `stats` has, sorted.
local function owned(stats)
    M.load()
    local list = {}
    for id, params in pairs(stats.features or {}) do
        if params and defs[id] then list[#list + 1] = id end
    end
    table.sort(list)
    return list
end

-- The statuses on `view` whose definition of the same name is a status definition (`status = true`,
-- or made in a spell slice: a spell's effect on its target), sorted; not one that is also a Stats
-- feature of `view`. This keeps a status from running a feature that only shares its name (the
-- Ranger's `superior_defense` status and the Monk's Superior Defense feature).
local function carried(view)
    M.load()
    local list = {}
    for name, entry in pairs(view.conditions or {}) do
        if type(entry) == "table" and status_defs[name] and not (view.stats.features or {})[name] then
            list[#list + 1] = name
        end
    end
    table.sort(list)
    return list
end

-- What `view` holds now: { id, params } for each feature it owns, then each status that carries
-- hooks (params = the status entry, read live: a status removed by an earlier hook is skipped).
local function held(view)
    local out = {}
    for _, id in ipairs(owned(view.stats)) do out[#out + 1] = { id = id, params = view.stats.features[id] } end
    for _, name in ipairs(carried(view)) do out[#out + 1] = { id = name, status = true } end
    return out
end

local function params_of(view, item)
    if item.status then return view.conditions[item.id] end
    return item.params
end

local function call_auras(hook, rules_ctx, ctx, subjects)
    local state = require("rules.state")
    local grid = require("rules.grid")
    for _, holder in ipairs(state.all(rules_ctx)) do
        if not holder.conditions.dead then
            for _, item in ipairs(held(holder)) do
                local id = item.id
                local def = defs[id]
                local params = params_of(holder, item)
                if def.aura and params then
                    local aura = def.aura(holder, params, rules_ctx)
                    if aura and aura[hook] then
                        for _, subject in ipairs(subjects) do
                            local same = holder.info.side == subject.info.side
                            local affects = aura.affects or "allies"
                            local fits = affects == "all" or (affects == "allies" and same)
                                or (affects == "enemies" and not same)
                            if fits and (holder.id == subject.id or grid.distance(holder, subject) <= aura.range) then
                                ctx.feature = id
                                aura[hook](ctx, holder, params, rules_ctx, subject)
                            end
                        end
                    end
                end
            end
        end
    end
end

--- Run a context hook (attack_roll, attack_hit, damage_roll, damage_taken, save_roll, save_result,
--- check_roll, reduced_to_zero) for the features of each view in `owners`, then for the auras
--- that reach each view in `subjects`. `ctx.feature` names the feature running.
function M.run(hook, rules_ctx, ctx, owners, subjects)
    local seen = {}
    for _, owner in ipairs(owners) do
        if owner and not seen[owner.id] then
            seen[owner.id] = true
            for _, item in ipairs(held(owner)) do
                local fn = defs[item.id][hook]
                local params = params_of(owner, item)
                if fn and params then
                    ctx.feature = item.id
                    fn(ctx, owner, params, rules_ctx)
                end
            end
        end
    end
    if subjects and rules_ctx then call_auras(hook, rules_ctx, ctx, subjects) end
    ctx.feature = nil
    return ctx
end

--- turn_start, turn_end and round_start for one combatant's features.
function M.run_turn(hook, rules_ctx, view)
    for _, item in ipairs(held(view)) do
        local fn = defs[item.id][hook]
        local params = params_of(view, item)
        if fn and params then fn(view, params, rules_ctx) end
    end
end

--- The actions `view`'s features and hook-carrying statuses offer now (appended to `list`).
function M.offers(rules_ctx, view, list)
    for _, item in ipairs(held(view)) do
        local fn = defs[item.id].offers
        local params = params_of(view, item)
        if fn and params then fn(view, list, params, rules_ctx) end
    end
end

--- Resolve a feature action { kind = "feature", feature = id, ... } of a feature `view` has or of a
--- hook-carrying status it bears (Flame Blade). Returns ok, reason.
function M.apply(rules_ctx, view, action)
    local id = action.feature
    local params = type(id) == "string" and M.has(view, id)
    if not params and type(id) == "string" and status_defs[id] and type(view.conditions[id]) == "table" then
        params = view.conditions[id]
    end
    local def = params and M.get(id)
    if not def or not def.apply then return false, "unknown_feature" end
    return def.apply(view, action, params, rules_ctx)
end

--- Offers of every combatant's features for a reaction `event` (appended to `list`).
function M.reaction_offers(rules_ctx, event, list)
    local state = require("rules.state")
    for _, view in ipairs(state.all(rules_ctx)) do
        if not view.conditions.dead then
            for _, item in ipairs(held(view)) do
                local fn = defs[item.id].reaction_offers
                local params = params_of(view, item)
                if fn and params then fn(event, list, view, params, rules_ctx) end
            end
        end
    end
end

--- Speed after the features of `view` (no rules context: a speed hook reads only the view).
function M.speed(view, speed)
    local ctx = { speed = speed, base = view.stats.speed }
    for _, item in ipairs(held(view)) do
        local fn = defs[item.id].speed
        local params = params_of(view, item)
        if fn and params then fn(view, ctx, params) end
    end
    return ctx.speed
end

--- Apply each feature's `build` to freshly built Stats.
function M.build(stats)
    for _, id in ipairs(owned(stats)) do
        if defs[id].build then defs[id].build(stats, stats.features[id]) end
    end
end

--- The starting Resources.uses of a combatant's features.
function M.starting_uses(stats, uses)
    for _, id in ipairs(owned(stats)) do
        if defs[id].uses then
            local spec = defs[id].uses(stats, stats.features[id])
            if spec and spec.max then uses[id] = M.use_record(spec.max, spec.recharge) end
        end
    end
    return uses
end

--- A limited-use record.
function M.use_record(max, recharge)
    recharge = recharge or "long"
    assert(M.RECHARGES[recharge], "unknown recharge " .. tostring(recharge))
    return { left = max, max = max, recharge = recharge }
end

-- The use record of `id`, or nil. A use that is not a record is a broken contract, not "no uses".
local function record_of(view, id)
    local record = view.res.uses and view.res.uses[id]
    if record ~= nil and (type(record) ~= "table" or math.type(record.left) ~= "integer") then
        error("Resources.uses." .. tostring(id) .. " of " .. tostring(view.id)
            .. " must be a record { left, max, recharge } (rules/features/HOOKS.md), got " .. tostring(record), 2)
    end
    return record
end

--- Uses left of `id` (0 when the combatant has none).
function M.left(view, id)
    local record = record_of(view, id)
    return record and record.left or 0
end

--- Spend `count` (default 1) uses of `id`. Returns false when too few are left.
function M.spend(view, id, count)
    count = count or 1
    local record = record_of(view, id)
    if not record or record.left < count then return false end
    record.left = record.left - count
    require("rules.state").put(view, "res")
    return true
end

--- Finish a rest out of the fight (`kind` "short" or "long", SRD p. 186): "short" uses refill and
--- "short_one" uses regain one; a Long Rest refills those, "long", "dawn", "turn" and Recharge X-6
--- uses. A record with `long_rests = n` (set by its feature: Greater Divine Intervention's 2d4) stays
--- spent until n more Long Rests have finished.
function M.rest(view, kind)
    for _, record in pairs(view.res.uses or {}) do
        if kind == "long" and record.long_rests then
            record.long_rests = record.long_rests > 1 and record.long_rests - 1 or nil
        elseif kind == "long" then
            record.left = record.max
        elseif record.recharge == "short" then
            record.left = record.max
        elseif record.recharge == "short_one" then
            record.left = math.min(record.max, record.left + 1)
        end
    end
    require("rules.state").put(view, "res")
end

--- Recharge at the start of `view`'s turn: "turn" uses refill; a Recharge X-6 use rolls a d6.
function M.recharge(rules_ctx, view)
    local state = require("rules.state")
    local ids = {}
    for id in pairs(view.res.uses or {}) do ids[#ids + 1] = id end
    table.sort(ids)
    for _, id in ipairs(ids) do
        local record = view.res.uses[id]
        if record.left < record.max then
            if record.recharge == "turn" then
                record.left = record.max
                state.put(view, "res")
            elseif M.RECHARGE_FACE[record.recharge] then
                local face = require("rules.dice").faces(nil, "recharge", 1, 6)[1]
                local back = face >= M.RECHARGE_FACE[record.recharge]
                if back then record.left = record.max end
                state.put(view, "res")
                state.emit(rules_ctx, "recharge", { who = view.id, use = id, faces = { face }, recharged = back })
            end
        end
    end
end

return M
