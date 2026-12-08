-- Summoned creatures (Conjure Animals, Summon Fey ..., Animate Objects, Find Familiar, Conjure
-- Elemental): a creature from data/monsters.lua joins the fight on its summoner's side. Owner:
-- agent G; the contract is in rules/features/HOOKS.md, "Spell engines (G)".
--
-- The summon is a combatant like any other (the tactics play it as a monster of that side). Its turn
-- comes immediately after its summoner's (2024: it shares the summoner's Initiative count), after
-- any summons the same creature made before it. It carries the status `summoned` (source = summoner,
-- spell, and `concentration` or `ends` as the spell says), so it ends by itself with the summoner's
-- Concentration or at its duration: rules/spells.lua calls `summons.sweep` at every turn start and end,
-- and a summon whose status is gone dies ("spell_ended").

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local stats = require("rules.stats")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local monsters = require("data.monsters")

local M = {}

local STATUS = "summoned"
M.STATUS = STATUS

-- The nearest free, open square to (col, row) for a creature of `width` squares: the square itself,
-- then rings outward. `taken` is a set of grid keys the call already used.
local function free_square(ctx, col, row, width, taken, mover)
    local occupants = grid.occupants(mover or { id = "" }, state.all(ctx))
    local cols, rows = host.grid.size()
    for ring = 0, 8 do
        for dr = -ring, ring do
            for dc = -ring, ring do
                if math.max(math.abs(dc), math.abs(dr)) == ring then
                    local c, r = col + dc, row + dr
                    if c >= 0 and r >= 0 and c + width <= cols and r + width <= rows then
                        local clear = grid.space_open(ctx, c, r, width) and not grid.occupied(c, r, width, occupants)
                        for _, cell in ipairs(grid.cells(c, r, width)) do
                            if taken[grid.key(cell.col, cell.row)] then clear = false end
                        end
                        if clear then return c, r end
                    end
                end
            end
        end
    end
    return nil
end

-- A unique combatant id for a summon of `caster`.
M.free_square = free_square

local function next_id(ctx, caster, kind)
    local rules = state.rules_resource()
    local n = 1
    while rules.index[caster.id .. "/" .. kind .. n] do n = n + 1 end
    return caster.id .. "/" .. kind .. n
end

-- Insert `id` into the turn order right after `caster` and the summons it made before.
local function enter_turn_order(ctx, caster, id)
    local turn = state.turn()
    local at = nil
    for index, other in ipairs(turn.order) do
        if other == caster.id then at = index end
    end
    if not at then return end
    while turn.order[at + 1] and state.get(ctx, turn.order[at + 1]).info.summoner == caster.id do at = at + 1 end
    table.insert(turn.order, at + 1, id)
    if at + 1 <= turn.index then turn.index = turn.index + 1 end
    local by = turn.initiative and turn.initiative[caster.id]
    if by then turn.initiative[id] = util.copy(by) end
    state.set_turn(turn)
end

--- Summon creatures for `caster`. spec:
---   kind      a monster id of data/monsters.lua (required);
---   count     how many (default 1);
---   at        { col, row }: they appear on the nearest free squares (default beside the caster);
---   spell     the spell id (the status and the ending name it);
---   concentration  true: they end with the caster's Concentration;
---   rounds    they end after that many of the caster's turns (a duration without Concentration);
---   overrides { hp, ac, name }: a stat block the spell adjusts (a spirit's AC and Hit Points).
--- Returns the list of the new combatants' ids (fewer than `count` when the grid has no room).
function M.create(ctx, caster, spec)
    local source = assert(monsters[spec.kind], "unknown monster kind " .. tostring(spec.kind))
    local at = spec.at or caster.pos
    local overrides = spec.overrides or {}
    local width = grid.width(source.size)
    local made, taken = {}, {}
    for _ = 1, spec.count or 1 do
        local col, row = free_square(ctx, at.col, at.row, width, taken)
        if not col then break end
        for _, cell in ipairs(grid.cells(col, row, width)) do taken[grid.key(cell.col, cell.row)] = true end
        local combatant_stats = stats.monster(spec.kind)
        if overrides.ac then combatant_stats.ac, combatant_stats.base_ac = overrides.ac, overrides.ac end
        local hp = overrides.hp or source.hp
        local id = next_id(ctx, caster, spec.kind)
        local start = stats.starting_resources(combatant_stats, nil, nil, source)
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = id, name = overrides.name or combatant_stats.name or id,
            side = caster.info.side, kind = spec.kind, level = nil, size = combatant_stats.size, player = false,
            summoner = caster.id, spell = spec.spell })
        ecs.set(entity, "Position", { col = col, row = row })
        ecs.set(entity, "Health", { hp = hp, max = hp, temp = 0 })
        ecs.set(entity, "Stats", combatant_stats)
        ecs.set(entity, "DeathSaves", { successes = 0, failures = 0, stable = false })
        ecs.set(entity, "Conditions", {})
        ecs.set(entity, "Resources", { action = 1, bonus_action = 1, reaction = 1, movement_ft = combatant_stats.speed,
            turn_count = 0, turn = {}, uses = start.uses, slots = start.slots, ammunition = start.ammunition,
            thrown = start.thrown })
        local rules = state.rules_resource()
        rules.index[id] = entity
        rules.ids[#rules.ids + 1] = id
        state.set_rules_resource(rules)
        ctx.list, ctx.views[id] = nil, nil
        local view = state.get(ctx, id)
        conditions.add(ctx, view, STATUS, { source = caster.id, spell = spec.spell,
            concentration = spec.concentration and caster.id or nil, quiet = true,
            ends = spec.rounds and { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + spec.rounds }
                or nil })
        enter_turn_order(ctx, caster, id)
        state.emit(ctx, "summoned", { who = id, kind = spec.kind, summoner = caster.id, spell = spec.spell,
            at = { col = col, row = row }, hp = hp })
        made[#made + 1] = id
    end
    return made
end

--- The living summons of `caster` (views), optionally only those of `spell`.
function M.of(ctx, caster, spell)
    local out = {}
    for _, view in ipairs(state.all(ctx)) do
        if view.info.summoner == caster.id and not view.conditions.dead and (spell == nil or view.info.spell == spell) then
            out[#out + 1] = view
        end
    end
    return out
end

--- End `view` (a summon): it dies with the reason and leaves the fight.
function M.dismiss(ctx, view, reason)
    if view.conditions.dead then return end
    state.emit(ctx, "summon_ended", { who = view.id, summoner = view.info.summoner, reason = reason })
    damage.die(ctx, view, "spell_ended")
end

--- Dismiss the summons whose status is gone (Concentration ended, the duration ran out). Called
--- from rules/spells.lua at every turn start and end.
function M.sweep(ctx)
    for _, view in ipairs(state.all(ctx)) do
        if view.info.summoner and not view.conditions.dead and not view.conditions[STATUS] then
            M.dismiss(ctx, view, "ended")
        end
    end
end

return M
