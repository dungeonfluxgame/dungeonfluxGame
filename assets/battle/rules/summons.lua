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

-- The stat block of a `summon` entry (data/monsters/summons.lua) at the cast's slot level and form, with
-- the caster's numbers in place of "spell_attack", "spell_dc", add_level, add_modifier, upcast_dice and
-- the chosen damage type. An ordinary monster entry comes back as it is.
local function by_id(list, entry)
    for index, other in ipairs(list) do
        if other.id == entry.id then
            list[index] = entry
            return
        end
    end
    list[#list + 1] = entry
end

local function resolve_parts(parts, level, block, casting, chosen)
    for _, part in ipairs(parts or {}) do
        part.bonus = (part.bonus or 0) + (part.add_level and level or 0) + (part.add_modifier and casting.modifier or 0)
        part.dice = { part.dice[1] + (part.upcast_dice or 0) * math.max(0, level - block.level), part.dice[2] }
        if part.type == "chosen" then part.type = chosen end
        part.add_level, part.add_modifier, part.upcast_dice = nil, nil, nil
    end
end

local function resolve_entries(list, level, block, casting, chosen)
    for _, entry in ipairs(list or {}) do
        if entry.to_hit == "spell_attack" then entry.to_hit = casting.attack end
        if entry.save and entry.save.dc == "spell_dc" then entry.save.dc = casting.dc end
        resolve_parts(entry.damage, level, block, casting, chosen)
        if entry.heal then resolve_parts({ entry.heal }, level, block, casting, chosen) end
    end
end

local function resolve_source(source, caster, spec)
    local block = source.summon
    if not block then return source end
    local out = util.copy(source)
    local level = spec.slot or block.level
    local casting = require("rules.spells").casting_of(caster, spec.spell)
    local form = spec.form and source.forms and source.forms[spec.form]
    if spec.form and not form then return nil, "unknown_form" end
    for key, value in pairs(util.copy(form or {})) do
        if key == "attacks" or key == "actions" then
            out[key] = out[key] or {}
            for _, entry in ipairs(value) do by_id(out[key], entry) end
        else
            out[key] = value
        end
    end
    out.forms = nil
    if block.ac then out.ac = block.ac.base + block.ac.per_level * (level - block.ac.above) end
    if block.hp then out.hp = block.hp.base + block.hp.per_level * (level - block.hp.above) end
    if block.multiattack == "half_level" and out.multiattack then out.multiattack.count = level // 2 end
    if block.fly and level >= block.fly.from_level then out.fly = block.fly.ft end
    local chosen = spec.damage_type or (out.damage_types and out.damage_types[1])
    resolve_entries(out.attacks, level, block, casting, chosen)
    resolve_entries(out.actions, level, block, casting, chosen)
    return out
end

--- Summon creatures for `caster`. spec:
---   kind      a monster id of data/monsters.lua (required);
---   count     how many (default 1);
---   at        { col, row }: they appear on the nearest free squares (default beside the caster);
---   spell     the spell id (the status and the ending name it);
---   concentration  true: they end with the caster's Concentration;
---   rounds    they end after that many of the caster's turns (a duration without Concentration);
---   overrides { hp, ac, name }: a stat block the spell adjusts (a spirit's AC and Hit Points);
---   slot, form, damage_type  for a stat block with a `summon` block: the slot level, the form chosen at
---            the cast and the damage type the block leaves "chosen" (see data/monsters/summons.lua).
--- A stat block with `token = { ... }` makes a spell token (Spiritual Weapon, Arcane Sword): see M.token.
--- Returns the list of the new combatants' ids (fewer than `count` when the grid has no room), or an empty
--- list and "unknown_form".
function M.create(ctx, caster, spec)
    assert(monsters[spec.kind], "unknown monster kind " .. tostring(spec.kind))
    local source, reason = resolve_source(monsters[spec.kind], caster, spec)
    if not source then return {}, reason end
    local at = spec.at or caster.pos
    local overrides = spec.overrides or {}
    local width = grid.width(source.size)
    local made, taken = {}, {}
    for _ = 1, spec.count or 1 do
        -- A token occupies no space: it appears exactly at `at` (the caster's own square by default).
        local col, row
        if source.token then
            col, row = at.col, at.row
        else
            col, row = free_square(ctx, at.col, at.row, width, taken)
        end
        if not col then break end
        for _, cell in ipairs(grid.cells(col, row, width)) do taken[grid.key(cell.col, cell.row)] = true end
        local combatant_stats = stats.monster(spec.kind, source)
        if source.summon and source.summon.proficiency == "summoner" then
            combatant_stats.proficiency = caster.stats.proficiency
        end
        if overrides.ac then combatant_stats.ac, combatant_stats.base_ac = overrides.ac, overrides.ac end
        -- A token with `targetable` (Arcane Hand: an object with AC and Hit Points) is attacked and
        -- destroyed at 0; its `hp` is a number or "caster_max" (the summoner's Hit Point maximum).
        local hp = overrides.hp or source.hp or 1
        if source.token and source.token.targetable then
            hp = source.token.hp == "caster_max" and caster.health.max or source.token.hp or hp
            if source.token.ac then combatant_stats.ac, combatant_stats.base_ac = source.token.ac, source.token.ac end
        end
        local id = next_id(ctx, caster, spec.kind)
        local start = stats.starting_resources(combatant_stats, nil, nil, source)
        local entity = ecs.spawn()
        ecs.set(entity, "Combatant", { id = id, name = overrides.name or combatant_stats.name or id,
            side = caster.info.side, kind = spec.kind, level = nil, size = combatant_stats.size, player = false,
            summoner = caster.id, spell = spec.spell, token = source.token and true or nil,
            targetable = source.token and source.token.targetable or nil })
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
        conditions.add(ctx, view, STATUS, { source = caster.id, spell = spec.spell, slot = spec.slot,
            made = require("rules.spells").stamp(),
            concentration = spec.concentration and caster.id or nil, quiet = true,
            ends = spec.rounds and { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + spec.rounds }
                or nil })
        if not source.token then enter_turn_order(ctx, caster, id) end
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
        -- A destroyed targetable token (Arcane Hand) ends its spell: the summoner's Concentration on it.
        if view.info.targetable and view.conditions.dead then
            local summoner = state.get(ctx, view.info.summoner)
            local entry = summoner and summoner.conditions.concentrating
            if entry and entry.instances[1].spell == view.info.spell then
                require("rules.concentration").stop(ctx, summoner, "token_destroyed")
            end
        end
        if view.info.summoner and not view.conditions.dead and not view.conditions[STATUS] then
            M.dismiss(ctx, view, "ended")
        end
    end
end

return M
