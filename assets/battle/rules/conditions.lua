-- Conditions (SRD 5.2.1 Rules Glossary pp. 177-191) and the other timed states kept in the
-- Conditions component: { [name] = { source, ends, instances = { {source, ends, ...}, ... } } }.
-- `ends` is nil (until removed) or { at = "turn_start" | "turn_end", of = <combatant id>,
-- turn = <that combatant's turn number> }. An instance may also carry `concentration = <caster>`
-- (it ends with that caster's Concentration) and `save = { ability, dc }` (repeated at the end
-- of the bearer's turns).

local util = require("rules.util")
local state = require("rules.state")
local data = require("data.conditions")

local M = {}

M.DEFINITIONS = data.conditions

-- Condition names in a fixed order: Lua's table order is not stable between runs, and the
-- order shows in events and in which condition is named first.
M.NAMES = {}
for name in pairs(data.conditions) do M.NAMES[#M.NAMES + 1] = name end
table.sort(M.NAMES)

-- The names present in a Conditions component, sorted.
function M.present(view)
    local names = {}
    for name in pairs(view.conditions) do names[#names + 1] = name end
    table.sort(names)
    return names
end

-- The turn that is "next" for `view`: its Resources.turn_count counts the turns it has started.
function M.next_turn(view, at)
    return { at = at, of = view.id, turn = (view.res.turn_count or 0) + 1 }
end

-- The current turn of `view` (for "until the end of this turn").
function M.this_turn(view, at)
    return { at = at, of = view.id, turn = view.res.turn_count or 0 }
end

-- Whether `view` has the condition, directly or implied (Paralyzed, Petrified, Stunned and
-- Unconscious include Incapacitated).
function M.has(view, name)
    if view.conditions[name] then return true end
    if name == "incapacitated" then
        for _, other in ipairs(M.NAMES) do
            if view.conditions[other] and util.contains(data.conditions[other].implies, "incapacitated") then
                return true
            end
        end
    end
    return false
end

function M.incapacitated(view)
    return view.conditions.dead ~= nil or M.has(view, "incapacitated")
end

function M.exhaustion(view)
    local entry = view.conditions.exhaustion
    return entry and entry.level or 0
end

-- Speed 0 from a condition (Grappled, Paralyzed, Petrified, Restrained, Unconscious).
function M.speed_zero(view)
    for _, name in ipairs(M.NAMES) do
        if data.conditions[name].speed_zero and view.conditions[name] then return true end
    end
    return false
end

-- Whether `view` is immune to condition `name`: its stat block or sheet, Petrified (Poisoned), a
-- status instance with `condition_immunity = { names }` (Mindless Rage while it lasts), or, with a
-- rules context, a feature or aura in the hook condition_immunity (Aura of Courage).
function M.immune(view, name, ctx, source)
    local immune = view.stats.defenses and view.stats.defenses.condition_immunities or {}
    if util.contains(immune, name) then return true end
    if name == "poisoned" and view.conditions.petrified then return true end
    for _, status in pairs(view.conditions or {}) do
        for _, instance in ipairs(type(status) == "table" and status.instances or {}) do
            if util.contains(instance.condition_immunity or {}, name) then return true end
        end
    end
    if ctx then
        state.adopt(ctx, view)
        local hooked = require("rules.features").run("condition_immunity", ctx, { target = view, condition = name,
            source = source, immune = false }, { view }, { view })
        if hooked.immune then return true end
    end
    return false
end

local function mirror(entry)
    local first = entry.instances[1]
    entry.source = first and first.source or nil
    entry.ends = first and first.ends or nil
end

-- Add a condition or status instance. Returns false when the creature is immune.
-- opts: { source, ends, concentration, save, quiet, ... (extra fields kept on the instance) }.
function M.add(ctx, view, name, opts)
    opts = opts or {}
    if data.conditions[name] and M.immune(view, name, ctx, opts.source and state.get(ctx, opts.source) or nil) then
        state.emit(ctx, "condition_immune", { who = view.id, condition = name, source = opts.source })
        return false
    end
    local entry = view.conditions[name] or { instances = {} }
    local instance = {}
    for key, value in pairs(opts) do
        if key ~= "quiet" then instance[key] = value end
    end
    entry.instances[#entry.instances + 1] = instance
    if name == "exhaustion" then entry.level = (entry.level or 0) + (opts.levels or 1) end
    mirror(entry)
    local fresh = view.conditions[name] == nil
    view.conditions[name] = entry
    state.put(view, "conditions")
    if not opts.quiet then
        state.emit(ctx, "condition_added", { who = view.id, condition = name, source = opts.source, ends = opts.ends,
            level = entry.level, sides = opts.sides })
    end
    -- Unconscious: the creature also has the Prone condition, and stays Prone after (p. 190).
    if name == "unconscious" and not view.conditions.prone then
        M.add(ctx, view, "prone", { source = opts.source })
    end
    if data.conditions[name] and (name == "incapacitated"
        or util.contains(data.conditions[name].implies, "incapacitated")) then
        if fresh then require("rules.concentration").stop(ctx, view, "incapacitated") end
        M.source_ended(ctx, view.id, "incapacitated")
    end
    if name == "exhaustion" and entry.level >= data.conditions.exhaustion.dies_at then
        require("rules.damage").die(ctx, view, "exhaustion")
    end
    return true
end

-- Whether any status instance on `view` sets `field` (rules/features/HOOKS.md "Status fields":
-- `no_reactions` Shocking Grasp, `no_healing` Chill Touch).
function M.any_instance(view, field)
    for _, status in pairs(view.conditions or {}) do
        for _, instance in ipairs(type(status) == "table" and status.instances or {}) do
            if instance[field] then return true end
        end
    end
    return false
end

--- Every status instance on `view` that has `field` (any order).
function M.instances_with(view, field)
    local out = {}
    for _, status in pairs(view.conditions or {}) do
        for _, instance in ipairs(type(status) == "table" and status.instances or {}) do
            if instance[field] then out[#out + 1] = instance end
        end
    end
    return out
end

-- Remove a condition entirely, or only the instances for which `keep_if_false(instance)` is true.
function M.remove(ctx, view, name, reason, predicate)
    local entry = view.conditions[name]
    if not entry then return false end
    local kept, removed = {}, 0
    for _, instance in ipairs(entry.instances or {}) do
        if predicate == nil or predicate(instance) then removed = removed + 1 else kept[#kept + 1] = instance end
    end
    if predicate ~= nil and removed == 0 then return false end
    local ended = {}
    if name == "grappled" then
        for _, instance in ipairs(entry.instances or {}) do
            if predicate == nil or predicate(instance) then ended[#ended + 1] = instance.source end
        end
    end
    if #kept == 0 then
        view.conditions[name] = nil
    else
        entry.instances = kept
        mirror(entry)
    end
    state.put(view, "conditions")
    if not view.conditions[name] then
        state.emit(ctx, "condition_removed", { who = view.id, condition = name, reason = reason })
    end
    -- What lasts until a grapple ends (`with_grapple = <grappler id>`) ends with it.
    for _, source in ipairs(ended) do
        if source and not M.from(view, "grappled", source) then
            for _, other in ipairs(M.present(view)) do
                M.remove(ctx, view, other, "grapple_ended", function(i) return i.with_grapple == source end)
            end
        end
    end
    return true
end

-- Remove every instance, on every combatant, whose `ends` matches (at, of) and is due by `turn`.
function M.expire(ctx, at, of, turn)
    for _, view in ipairs(state.all(ctx)) do
        for _, name in ipairs(M.present(view)) do
            M.remove(ctx, view, name, "expired", function(instance)
                local ends = instance.ends
                return ends ~= nil and ends.at == at and ends.of == of and ends.turn <= turn
            end)
        end
    end
end

--- Remove every instance whose source is `source_id` and whose `ends_on_source` lists `why`
--- ("incapacitated" or "dead": Turn Undead p. 37 ends when the Cleric is Incapacitated or dies).
function M.source_ended(ctx, source_id, why)
    for _, view in ipairs(state.all(ctx)) do
        for _, name in ipairs(M.present(view)) do
            M.remove(ctx, view, name, "source_" .. why, function(instance)
                return instance.source == source_id and util.contains(instance.ends_on_source or {}, why)
            end)
        end
    end
end

-- Remove every instance tied to `caster`'s Concentration (p. 179).
function M.drop_concentration(ctx, caster_id)
    for _, view in ipairs(state.all(ctx)) do
        for _, name in ipairs(M.present(view)) do
            M.remove(ctx, view, name, "concentration_ended", function(instance)
                return instance.concentration == caster_id
            end)
        end
    end
end

-- Instances of `name` on `view` whose source is `source`.
function M.from(view, name, source)
    local entry = view.conditions[name]
    if not entry then return nil end
    for _, instance in ipairs(entry.instances or {}) do
        if instance.source == source then return instance end
    end
    return nil
end

return M
