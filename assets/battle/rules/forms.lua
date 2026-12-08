-- Changing shape (Polymorph, True Polymorph, Shapechange, Wild Shape): a creature's game statistics
-- are replaced by a monster's stat block from data/monsters.lua while it keeps its Hit Points under
-- the form's Temporary Hit Points (SRD 5.2.1 Polymorph p. 155; Wild Shape p. 43). Owner: agent G;
-- the contract is in rules/features/HOOKS.md, "Spell engines (G)".
--
-- The original Stats and size are kept in `Resources.form`, and the creature carries the status
-- `shapechanged` (source, spell, `concentration` / `ends` as the spell says). Whenever the status is
-- gone (Concentration ended, the duration ran out) or the form's Temporary Hit Points are used up,
-- `forms.sweep` puts the creature back; rules/spells.lua calls it at every turn start and end.

local state = require("rules.state")
local stats = require("rules.stats")
local conditions = require("rules.conditions")
local util = require("rules.util")

local M = {}

local STATUS = "shapechanged"
M.STATUS = STATUS

--- Give `view` the stat block of monster `kind`. spec: { spell, source (the caster's id; default the
--- view's), concentration (true: the form ends with the source's Concentration), rounds (it ends after
--- that many of the source's turns), keep (Stats fields the creature keeps: { "features", "level" },
--- Wild Shape keeps its class features), hit_points (default the stat block's: Temporary Hit Points) }.
--- Returns true, or false and a reason.
function M.assume(ctx, view, kind, spec)
    spec = spec or {}
    if view.res.form then return false, "already_in_form" end
    local entry = require("data.monsters")[kind]
    if not entry then return false, "unknown_form" end
    if entry.summon then return false, "not_a_shape" end
    local form = stats.monster(kind)
    for _, field in ipairs(spec.keep or {}) do form[field] = util.copy(view.stats[field]) end
    local source = spec.source or view.id
    view.res.form = { stats = util.copy(view.stats), size = view.info.size, kind = kind }
    view.stats = form
    view.info.size = form.size
    view.health.temp = spec.hit_points or require("data.monsters")[kind].hp
    state.put(view, "stats")
    state.put(view, "info")
    state.put(view, "health")
    state.put(view, "res")
    local caster = state.get(ctx, source) or view
    conditions.add(ctx, view, STATUS, { source = source, spell = spec.spell, kind = kind, quiet = true,
        concentration = spec.concentration and source or nil,
        ends = spec.rounds and { at = "turn_start", of = source, turn = (caster.res.turn_count or 0) + spec.rounds }
            or nil })
    require("rules.movement").sync(view)
    state.emit(ctx, "shapechanged", { who = view.id, kind = kind, spell = spec.spell, hp = view.health.temp })
    return true
end

--- Put `view` back in its own shape (its Hit Points are what they were; the form's Temporary Hit Points
--- are gone).
function M.revert(ctx, view, reason)
    local form = view.res.form
    if not form then return false end
    view.stats = form.stats
    view.info.size = form.size
    view.res.form = nil
    view.health.temp = 0
    state.put(view, "stats")
    state.put(view, "info")
    state.put(view, "health")
    state.put(view, "res")
    conditions.remove(ctx, view, STATUS, reason)
    require("rules.movement").sync(view)
    state.emit(ctx, "reverted", { who = view.id, reason = reason })
    return true
end

--- Revert every creature whose form has ended: the status is gone, or its Temporary Hit Points are used up.
function M.sweep(ctx)
    for _, view in ipairs(state.all(ctx)) do
        if view.res.form then
            if not view.conditions[STATUS] then
                M.revert(ctx, view, "ended")
            elseif (view.health.temp or 0) <= 0 then
                M.revert(ctx, view, "form_hit_points_gone")
            end
        end
    end
end

return M
