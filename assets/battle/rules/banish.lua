-- Leaving the fight for a while (Banishment, Dismissal, Maze, Plane Shift, Etherealness, Gate): a creature
-- is taken off the grid, takes no turns, can be neither targeted nor reached, and comes back to its
-- square (or the nearest free one) when the spell lets it. Owner: agent G; the contract is in
-- rules/features/HOOKS.md, "Spell engines (G)".
--
-- The creature carries the status `banished` (source, spell, `concentration` / `ends` as the spell says)
-- and its square is kept in `Resources.banished`. Whenever the status is gone, `banish.sweep` (called at
-- every turn start and end by rules/spells.lua) puts it back. While away its Position is (OFF, OFF),
-- which is off every grid: distances are huge, nothing sees it, no area holds it.

local state = require("rules.state")
local grid = require("rules.grid")
local conditions = require("rules.conditions")
local summons = require("rules.summons")

local M = {}

M.STATUS = "banished"
M.OFF = -1000

-- When a banishment ends without Concentration: `rounds` turns of the source from now, or `ends_at`:
-- "start_of_source_next_turn" or "end_of_source_next_turn" (Hurl Through Hell).
local function ends_of(spec, caster, source)
    local turns = caster.res.turn_count or 0
    if spec.ends_at == "end_of_source_next_turn" then return { at = "turn_end", of = source, turn = turns + 1 } end
    if spec.ends_at == "start_of_source_next_turn" then return { at = "turn_start", of = source, turn = turns + 1 } end
    if spec.rounds then return { at = "turn_start", of = source, turn = turns + spec.rounds } end
    return nil
end

--- Take `view` out of the fight. spec: { spell, source (default the view), concentration, rounds, ends_at }.
--- Returns true, or false and a reason ("already_banished").
function M.send(ctx, view, spec)
    spec = spec or {}
    if view.res.banished then return false, "already_banished" end
    local source = spec.source or view.id
    local caster = state.get(ctx, source) or view
    view.res.banished = { col = view.pos.col, row = view.pos.row }
    view.pos = { col = M.OFF, row = M.OFF }
    state.put(view, "pos")
    state.put(view, "res")
    conditions.add(ctx, view, M.STATUS, { source = source, spell = spec.spell, quiet = true,
        concentration = spec.concentration and source or nil,
        ends = ends_of(spec, caster, source) })
    require("rules.concentration").stop(ctx, view, "banished")
    state.emit(ctx, "banished", { who = view.id, spell = spec.spell, from = view.res.banished })
    return true
end

--- Bring `view` back to its square, or the nearest free square. Returns the square.
function M.recall(ctx, view, reason)
    local home = view.res.banished
    if not home then return nil end
    view.res.banished = nil
    view.pos = { col = home.col, row = home.row }
    local width = grid.width(view.info.size)
    local col, row = summons.free_square(ctx, home.col, home.row, width, {}, view)
    view.pos = { col = col or home.col, row = row or home.row }
    state.put(view, "pos")
    state.put(view, "res")
    conditions.remove(ctx, view, M.STATUS, reason)
    state.emit(ctx, "returned", { who = view.id, to = view.pos, reason = reason })
    return view.pos
end

--- Whether `view` is away.
function M.away(view)
    return view.res.banished ~= nil
end

--- Recall every creature whose status is gone.
function M.sweep(ctx)
    for _, view in ipairs(state.all(ctx)) do
        if view.res.banished and not view.conditions[M.STATUS] then M.recall(ctx, view, "ended") end
    end
end

return M
