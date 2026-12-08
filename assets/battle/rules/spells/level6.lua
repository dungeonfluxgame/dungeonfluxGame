-- Level 6 effects that data alone cannot express (data: data/spells/level6.lua). Spell defs follow
-- rules/spells/all.lua; the core calls them once it runs spell defs (requests-F.md R3).

local state = require("rules.state")
local conditions = require("rules.conditions")
local saves = require("rules.saves")
local damage = require("rules.damage")
local grid = require("rules.grid")
local sight = require("rules.sight")
local spells = require("rules.spells")
local zones = require("rules.zones")
local area = require("rules.area")
local summons = require("rules.summons")

-- Eyebite (p. 129): the chosen effect on one creature within 60 ft that the caster can see, after
-- a Wisdom save. Disclosed gap: the Magic action that moves the eyes to another target later is not
-- modelled yet.
local EYEBITE_RANGE = 60
local EYEBITE_EFFECTS = { asleep = "unconscious", panicked = "frightened", sickened = "poisoned" }

-- Heal (p. 139): 70 Hit Points, plus 10 for each slot level above 6, and the Blinded, Deafened and
-- Poisoned conditions end.
local HEAL_RANGE = 60
local HEAL_CURES = { "blinded", "deafened", "poisoned" }

local M = {}

M.eyebite = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if target.info.side == caster.info.side then return nil, "invalid_target" end
        if not EYEBITE_EFFECTS[action.mode] then return nil, "no_mode" end
        if grid.distance(caster, target) > EYEBITE_RANGE then return nil, "out_of_range" end
        if not sight.can_see(ctx, caster, target) then return nil, "unseen_target" end
        return { kind = "custom", targets = { target }, mode = action.mode }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        local result = saves.roll(ctx, target, "wis", require("rules.spells").casting_of(caster, spell.id).dc,
            { reason = spell.id, source = caster.id, spell = spell.id })
        if result.success then return end
        conditions.add(ctx, target, EYEBITE_EFFECTS[plan.mode], { source = caster.id, spell = spell.id,
            concentration = caster.id })
    end,
}

M.heal = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if grid.distance(caster, target) > HEAL_RANGE then return nil, "out_of_range" end
        return { kind = "custom", targets = { target } }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local target = plan.targets[1]
        damage.heal(ctx, target, 70 + 10 * (slot - spell.level), caster.id, { spell = spell.name })
        for _, name in ipairs(HEAL_CURES) do conditions.remove(ctx, target, name, "healed") end
    end,
}

-- Conjure Fey (p. 118): a Medium fey spirit (data/monsters/summons.lua `fey_spirit`, a spell token)
-- appears in an unoccupied space the caster can see within 60 ft. When it appears the caster may make
-- one melee spell attack against a creature within 5 ft of it: 3d12 Psychic plus the spellcasting
-- modifier, and a hit Frightens the target until the start of the caster's next turn. Concentration
-- ends the spirit. Later Bonus Actions teleport it: the core's token command (data `token`).
-- Disclosed gaps (requests-level6.md): the core's token command does not refuse a command on the turn
-- the spirit appears, and it moves the spirit to the first free square beside the target only.
local FEY_RANGE = 60
local FEY_REACH = 5

local function fey_plan(ctx, caster, spell, slot, action)
    local point = action.point
    if type(point) ~= "table" or math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then
        return nil, "no_point"
    end
    local ok, reason = area.point_in_range(ctx, caster, point, FEY_RANGE)
    if not ok then return nil, reason end
    local occupants = grid.occupants(caster, state.all(ctx))
    if not grid.space_open(ctx, point.col, point.row, 1) or grid.occupied(point.col, point.row, 1, occupants) then
        return nil, "occupied"
    end
    local plan = { point = { col = point.col, row = point.row }, targets = {} }
    if action.target then
        local target = state.get(ctx, action.target)
        local valid, why = spells.valid_target(ctx, caster, spell, target)
        if not valid then return nil, why end
        if grid.distance_between(point.col, point.row, 1, target.pos.col, target.pos.row, grid.width(target.info.size))
            > FEY_REACH then
            return nil, "out_of_reach"
        end
        plan.targets = { target }
    end
    return plan
end

M.conjure_fey = {
    plan = fey_plan,
    options = function(ctx, caster, spell, slot)
        local out = {}
        local function offer(point, target)
            local action = { kind = "cast", spell = spell.id, level = slot, cast = spell.cast, point = point,
                target = target }
            if fey_plan(ctx, caster, spell, slot, action) then out[#out + 1] = action end
        end
        for _, other in ipairs(state.all(ctx)) do
            if other.info.side ~= caster.info.side and not other.conditions.dead then
                local col, row = summons.free_square(ctx, other.pos.col, other.pos.row, 1, {})
                if col then offer({ col = col, row = row }, other.id) end
            end
        end
        local col, row = summons.free_square(ctx, caster.pos.col, caster.pos.row, 1, {})
        if col then offer({ col = col, row = row }, nil) end
        return out
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local made = summons.create(ctx, caster, { kind = "fey_spirit", count = 1, at = plan.point, spell = spell.id,
            slot = slot, concentration = true })
        local target = plan.targets[1]
        if #made > 0 and target and not target.conditions.dead then
            spells.spell_attack(ctx, caster, target, spell.id, spell, slot, plan.point)
        end
    end,
}

-- Chain Lightning (p. 114): the first target within range, then up to three more, each within 30 ft
-- of the first. Each target makes a Dexterity save against one roll of the damage.
-- Disclosed gap: the other targets must also be within the spell's range of the caster (valid_target).
local CHAIN_LEAP = 30

M.chain_lightning = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local ids = action.targets or {}
        if #ids == 0 then return nil, "no_target" end
        if #ids > spells.target_count(ctx, spell, slot) then return nil, "too_many_targets" end
        local views = {}
        for index, id in ipairs(ids) do
            local view = state.get(ctx, id)
            local ok, reason = spells.valid_target(ctx, caster, spell, view)
            if not ok then return nil, reason end
            for _, earlier in ipairs(views) do
                if earlier.id == view.id then return nil, "repeated_target" end
            end
            if index > 1 and grid.distance(views[1], view) > CHAIN_LEAP then return nil, "too_far_from_first" end
            views[#views + 1] = view
        end
        return { kind = "custom", targets = views }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, spells.damage_parts(caster, spell, slot), 1)
        for _, target in ipairs(plan.targets) do
            if not target.conditions.dead then spells.save_against(ctx, caster, target, spell.id, spell, rolled, nil, plan) end
        end
    end,
}

-- Harm (p. 139): 14d6 Necrotic on a failed Constitution save, half on a success. The target's Hit
-- Point maximum falls by the damage it takes.
M.harm = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local target = plan.targets[1]
        local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, spells.damage_parts(caster, spell, slot), 1)
        local result = spells.save_against(ctx, caster, target, spell.id, spell, rolled, nil, plan)
        if result.damage and result.damage.total > 0 then
            damage.reduce_max(ctx, target, result.damage.total, caster.id)
        end
    end,
}

-- Blade Barrier (p. 113): a straight wall 100 ft long, 5 ft thick, Difficult Terrain (the ringed wall
-- and its Three-Quarters Cover wait on the wall engine). Each creature in its space makes a Dexterity
-- save when the wall appears, and again when it enters the space or ends its turn there (once per
-- turn): 6d10 Force on a failed save, half on a success.
local BLADE_WALL = { shape = "line", size = 100, width = 5, origin = "point" }
-- The ringed form (`form = "ring"`): up to 60 ft across, 20 ft high, a ring of squares at the edge.
local BLADE_RING = { shape = "sphere", size = 30, origin = "point" }

M.blade_barrier = {
    target = "area",
    area = BLADE_WALL,
    area_forms = { wall = BLADE_WALL, ring = BLADE_RING },
    resolve = function(ctx, caster, spell, slot, plan)
        local wall = setmetatable({ area = plan.area_form or BLADE_WALL }, { __index = spell })
        local rec = zones.create(ctx, caster, wall, slot, plan, { parts = spells.damage_parts(caster, spell, slot),
            save = { ability = "dex", half = true }, triggers = { enter = true, turn_end = true }, affects = "all",
            difficult = true, shell = plan.area_form == BLADE_RING or nil })
        for _, view in ipairs(zones.occupants(ctx, rec)) do
            if view.id ~= caster.id then zones.trigger(ctx, rec, view, "cast") end
        end
    end,
}

-- Wall of Ice (p. 172): a flat wall of ten 10-ft panels (a 100-ft line) that blocks movement. Each
-- creature in its space makes a Dexterity save when the wall appears: 10d6 Cold on a failed save,
-- half on a success, 2d6 more per slot level above 6. Each panel has AC 12 and 30 Hit Points and is
-- Immune to Cold, Poison and Psychic damage. Disclosed gaps: the dome and globe forms, pushing a
-- creature to one side of the wall, Vulnerability to Fire (damage_wall takes no damage type
-- modifier), and the sheet of frigid air a breached panel leaves (PENDING).
local ICE_WALL = { shape = "line", size = 100, width = 5, origin = "point" }
local ICE_SAVE = { ability = "dex", half = true }
local ICE_PANEL = { hp = 30, ac = 12, squares_per = 2, immune = { "cold", "poison", "psychic" } }

M.wall_of_ice = {
    target = "area",
    area = ICE_WALL,
    resolve = function(ctx, caster, spell, slot, plan)
        local wall = setmetatable({ area = ICE_WALL, save = ICE_SAVE }, { __index = spell })
        if #plan.inside > 0 then
            local dice_count = 10 + 2 * (slot - spell.level)
            local cold = { { dice = { dice_count, 6 }, type = "cold" } }
            local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, cold, 1)
            for _, entry in ipairs(plan.inside) do
                if not entry.view.conditions.dead then
                    spells.save_against(ctx, caster, entry.view, spell.id, wall, rolled, entry.cover, plan)
                end
            end
        end
        zones.create(ctx, caster, wall, slot, plan, { blocks = true, panel = ICE_PANEL, affects = "all" })
    end,
}

-- Wall of Thorns (p. 173): a straight wall 60 ft long, 5 ft thick (the ringed wall and its movement
-- cost wait on the wall engine). Each creature in its area makes a Dexterity save when the wall
-- appears, 7d8 Piercing on a failed save, half on a success. A creature that enters the wall or ends
-- its turn in it makes the save again (once per turn): 7d8 Slashing. Both grow by 1d8 per slot level
-- above 6.
local THORNS_WALL = { shape = "line", size = 60, width = 5, origin = "point" }
local THORNS_SAVE = { ability = "dex", half = true }

M.wall_of_thorns = {
    target = "area",
    area = THORNS_WALL,
    resolve = function(ctx, caster, spell, slot, plan)
        local dice_count = 7 + (slot - spell.level)
        local wall = setmetatable({ area = THORNS_WALL, save = THORNS_SAVE }, { __index = spell })
        if #plan.inside > 0 then
            local piercing = { { dice = { dice_count, 8 }, type = "piercing" } }
            local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, piercing, 1)
            for _, entry in ipairs(plan.inside) do
                if not entry.view.conditions.dead then
                    spells.save_against(ctx, caster, entry.view, spell.id, wall, rolled, entry.cover, plan)
                end
            end
        end
        zones.create(ctx, caster, wall, slot, plan, { parts = { { dice = { dice_count, 8 }, type = "slashing" } },
            save = THORNS_SAVE, triggers = { enter = true, turn_end = true }, affects = "all" })
    end,
}

return M
