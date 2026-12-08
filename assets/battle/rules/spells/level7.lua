-- Level 7 effects that data alone cannot express (data: data/spells/level7.lua). Spell defs follow
-- rules/spells/all.lua; statuses are features keyed by the status name (rules/features/HOOKS.md).
-- Live: Finger of Death (with its Zombie), Conjure Celestial (Searing Light), Divine Word, Fire Storm,
-- Delayed Blast Fireball and Arcane Sword (a spell token, data `token`). The other fight spells wait on the hooks in
-- artifacts/tmp/battle-splat/requests-level7.md (L7-1 ... L7-14).

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local damage = require("rules.damage")

local RISE = "finger_zombie"
local DAY_ROUNDS = 14400
-- Arcane Sword (p. 110): the melee spell attack reaches 5 feet of the sword.
local SWORD_REACH_FT = 5

-- Divine Word (p. 125): each creature of the caster's choice in range that it can see makes a
-- Charisma save; on a failure, a creature with 50 Hit Points or fewer suffers the effect for its
-- current Hit Points, and a Celestial, Elemental, Fey or Fiend is sent back to its plane for 24 hours
-- (banish.send). Disclosed: a creature that dies at 0-20 Hit Points is not sent anywhere.
local DIVINE_WORD_EFFECTS = {
    { max_hp = 20, die = true },
    { max_hp = 30, conditions = { "blinded", "deafened", "stunned" }, rounds = 600 },
    { max_hp = 40, conditions = { "blinded", "deafened" }, rounds = 100 },
    { max_hp = 50, conditions = { "deafened" }, rounds = 10 },
}
local DIVINE_WORD_PLANES = { celestial = true, elemental = true, fey = true, fiend = true }

local function divine_word_effect(hp)
    for _, tier in ipairs(DIVINE_WORD_EFFECTS) do
        if hp <= tier.max_hp then return tier end
    end
    return nil
end

-- Fire Storm (p. 132): up to ten 10-ft Cubes, each contiguous with at least one other; one 7d10 Fire
-- roll for every creature in the storm, Dexterity save half. Disclosed: flammable objects don't burn.
local STORM_CUBE_FT = 10
local STORM_RANGE = 150
local STORM_MAX_CUBES = 10

local function touches(cube, other)
    for _, a in ipairs(cube.squares) do
        for _, b in ipairs(other.squares) do
            if math.abs(a.col - b.col) + math.abs(a.row - b.row) == 1 then return true end
        end
    end
    return false
end

-- Delayed Blast Fireball (p. 122): the bead's base is 12d6 Fire, +1d6 at the end of each caster turn
-- while the spell lasts (the status carries that growth). Its burst is a 20-ft Sphere on the bead,
-- Dexterity save half, when the spell ends (spells.on_end). Disclosed gap: a creature touching the
-- bead, and throwing it 40 ft (L7-3), is not modelled; the spell ends only by Concentration.
local BEAD_BASE_DICE = 12
local BEAD_BURST_FT = 20

-- Finger of Death (p. 131): a Humanoid it kills rises as a Zombie at the start of the caster's next
-- turn (L7-6). The zombie is the caster's summon; it stays until it is destroyed.
features.define(RISE, {
    name = "Finger of Death", page = 131,
    turn_start = function(me, entry, rules_ctx)
        local summons = require("rules.summons")
        local risen = { table.unpack(entry.instances) }
        conditions.remove(rules_ctx, me, RISE, "risen")
        for _, instance in ipairs(risen) do
            summons.create(rules_ctx, me, { kind = "zombie", count = 1, at = instance.at, spell = "finger_of_death" })
        end
    end,
})

features.define("pending_delayed_blast_fireball", {
    name = "Delayed Blast Fireball", page = 122,
    turn_end = function(bearer, _, rules_ctx)
        local pending = bearer.res.on_end and bearer.res.on_end.delayed_blast_fireball
        if not pending then return end
        pending.record.dice = pending.record.dice + 1
        state.put(bearer, "res")
    end,
})

local M = {}

M.divine_word = {
    plan = function(ctx, caster, spell, _, action)
        local spells = require("rules.spells")
        local ids = action.targets or (action.target and { action.target }) or {}
        if #ids == 0 then return nil, "no_target" end
        local targets, seen = {}, {}
        for _, id in ipairs(ids) do
            if seen[id] then return nil, "repeated_target" end
            seen[id] = true
            local view = state.get(ctx, id)
            local ok, reason = spells.valid_target(ctx, caster, spell, view)
            if not ok then return nil, reason end
            targets[#targets + 1] = view
        end
        return { kind = "custom", targets = targets }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        local banish = require("rules.banish")
        for _, target in ipairs(plan.targets) do
            local save = spells.spell_save(ctx, caster, target, spell.id, "cha")
            if not save.success then
                local effect = divine_word_effect(target.health.hp)
                if effect and effect.die then
                    damage.die(ctx, target, spell.id)
                elseif effect then
                    for _, name in ipairs(effect.conditions) do
                        conditions.add(ctx, target, name, { source = caster.id, spell = spell.id,
                            ends = spells.duration_ends(caster, effect.rounds) })
                    end
                end
                local now = state.get(ctx, target.id)
                if DIVINE_WORD_PLANES[now.stats.creature_type] and not now.conditions.dead then
                    banish.send(ctx, now, { spell = spell.id, source = caster.id, rounds = DAY_ROUNDS })
                end
            end
        end
    end,
}

-- Arcane Sword (p. 110): the sword hovers on `point` (in range, an open square) and, when it appears,
-- makes one melee spell attack against a target within 5 feet of it (4d12 + modifier Force on a hit).
-- It is a spell token (data `token`): the later turns' Bonus Action moves it (command_token in
-- rules/spells.lua). It ends with Concentration. Disclosed: the 2024 "later turns" rule (no command on
-- the turn it was made) is the core's to refuse (requests-level7.md).
M.arcane_sword = {
    plan = function(ctx, caster, spell, _, action)
        local area = require("rules.area")
        local grid = require("rules.grid")
        local spells = require("rules.spells")
        local summons = require("rules.summons")
        local point = action.point
        if type(point) ~= "table" or math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then
            return nil, "no_point"
        end
        local ok, reason = area.point_in_range(ctx, caster, point, spells.reach_of(spell, caster, ctx))
        if not ok then return nil, reason end
        -- The sword is placed on the point itself, so a taken point refuses the cast.
        local col, row = summons.free_square(ctx, point.col, point.row, 1, {})
        if col ~= point.col or row ~= point.row then return nil, "occupied" end
        local target = action.target and state.get(ctx, action.target)
        local valid, why = spells.valid_target(ctx, caster, spell, target)
        if not valid then return nil, why end
        local apart = grid.distance_between(point.col, point.row, 1, target.pos.col, target.pos.row,
            grid.width(target.info.size))
        if apart > SWORD_REACH_FT then return nil, "out_of_reach" end
        return { kind = "custom", targets = { target }, point = { col = point.col, row = point.row } }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local summons = require("rules.summons")
        local spells = require("rules.spells")
        summons.create(ctx, caster, { kind = "arcane_sword", count = 1, at = plan.point, spell = spell.id,
            slot = slot, concentration = true })
        spells.spell_attack(ctx, caster, plan.targets[1], spell.id, spell, slot, plan.point)
    end,
}

M.finger_of_death = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local parts = spells.damage_parts(caster, spell, slot)
        local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, parts, 1)
        spells.save_against(ctx, caster, target, spell.id, spell, rolled, nil, plan)
        local now = state.get(ctx, target.id)
        if now.conditions.dead and now.stats.creature_type == "humanoid" then
            conditions.add(ctx, caster, RISE, { source = caster.id, spell = spell.id, quiet = true,
                at = { col = now.pos.col, row = now.pos.row } })
        end
    end,
}

M.fire_storm = {
    plan = function(ctx, caster, spell, _, action)
        local area = require("rules.area")
        local spells = require("rules.spells")
        local points = action.points or {}
        if #points == 0 then return nil, "no_point" end
        if #points > STORM_MAX_CUBES then return nil, "too_many_cubes" end
        local cubes = {}
        for index, point in ipairs(points) do
            if math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then return nil, "no_point" end
            local ok, reason = area.point_in_range(ctx, caster, point, STORM_RANGE)
            if not ok then return nil, reason end
            local cube, cube_reason = area.template(ctx, { shape = "cube", size = STORM_CUBE_FT, origin = point })
            if not cube then return nil, cube_reason end
            cubes[index] = cube
        end
        for index, cube in ipairs(cubes) do
            local linked = false
            for other_index, other in ipairs(cubes) do
                if other_index ~= index and touches(cube, other) then linked = true break end
            end
            if not linked then return nil, "not_contiguous" end
        end
        local inside, seen = {}, {}
        for _, cube in ipairs(cubes) do
            for _, entry in ipairs(area.affected(ctx, cube, {})) do
                if not seen[entry.view.id] then
                    seen[entry.view.id] = true
                    inside[#inside + 1] = entry
                end
            end
        end
        return { kind = "custom", targets = {}, inside = inside, points = points }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local parts = { { dice = { 7, 10 }, bonus = 0, type = "fire" } }
        local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, parts, 1)
        local storm = setmetatable({ save = { ability = "dex", half = true } }, { __index = spell })
        for _, entry in ipairs(plan.inside) do
            if not entry.view.conditions.dead then
                spells.save_against(ctx, caster, entry.view, spell.id, storm, rolled, entry.cover, plan)
            end
        end
    end,
}

M.delayed_blast_fireball = {
    target = "point",
    resolve = function(ctx, caster, spell, slot, plan)
        require("rules.spells").on_end(ctx, caster, spell.id,
            { point = { col = plan.point.col, row = plan.point.row }, dice = BEAD_BASE_DICE + (slot - spell.level),
                slot = slot }, { concentration = true })
    end,
    on_end = function(ctx, caster, record)
        local area = require("rules.area")
        local spells = require("rules.spells")
        local spell = require("data.spells").delayed_blast_fireball
        local burst = area.template(ctx, { shape = "sphere", size = BEAD_BURST_FT, origin = record.point })
        local rolled = spells.roll_damage(ctx, caster, spell.id, spell, record.slot,
            { { dice = { record.dice, 6 }, bonus = 0, type = "fire" } }, 1)
        local burst_spell = setmetatable({ save = { ability = "dex", half = true } }, { __index = spell })
        for _, entry in ipairs(area.affected(ctx, burst)) do
            spells.save_against(ctx, caster, entry.view, spell.id, burst_spell, rolled, entry.cover, {})
        end
    end,
}

return M
