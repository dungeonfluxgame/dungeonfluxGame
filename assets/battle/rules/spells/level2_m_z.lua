-- Level 2 spell effects, ids M to Z, for what the data (data/spells/level2_m_z.lua) cannot say.
-- Statuses are features keyed by the status name (rules/features/HOOKS.md: a spell slice's
-- definitions are status definitions); spell defs follow rules/spells/all.lua. The statuses that
-- still wait on the core are listed in artifacts/tmp/battle-splat/requests-level2_m_z.md.

local features = require("rules.features")
local conditions = require("rules.conditions")
local state = require("rules.state")
local grid = require("rules.grid")
local dice = require("rules.dice")
local area = require("rules.area")

local M = {}

-- Mirror Image (p. 150): the duplicates a caster starts with.
local DUPLICATES = 3

-- Magic Weapon (p. 146): +1 to attack and damage rolls; +2 from a 3rd to 5th level slot, +3 from a
-- 6th level or higher. The bonus is the status instance's, set when the spell is cast.
local function magic_weapon_bonus(slot)
    if slot >= 6 then return 3 end
    if slot >= 3 then return 2 end
    return 1
end

-- The largest bonus among the status instances on the holder.
local function bonus_of(entry)
    local best = 0
    for _, instance in ipairs(entry.instances) do best = math.max(best, instance.bonus or 0) end
    return best
end

-- Protection from Poison (p. 157): ends the Poisoned condition on each touched creature, and for
-- the duration gives Resistance to Poison damage (the status's `resistance` list) and Advantage on
-- saves against Poisoned (the save_roll hook below).
M.protection_from_poison = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        for _, target in ipairs(plan.targets) do
            conditions.remove(ctx, target, "poisoned", "protection_from_poison")
            conditions.add(ctx, target, spell.effect, { source = caster.id, spell = spell.id,
                resistance = { "poison" },
                ends = { at = "turn_start", of = caster.id,
                    turn = (caster.res.turn_count or 0) + require("rules.spells").rounds_of(ctx, spell) } })
        end
    end,
}

-- Magic Weapon (p. 146): the touched ally's weapons get the bonus of the slot it was cast with.
M.magic_weapon = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        for _, target in ipairs(plan.targets) do
            conditions.add(ctx, target, spell.effect, { source = caster.id, spell = spell.id,
                bonus = magic_weapon_bonus(slot),
                ends = { at = "turn_start", of = caster.id,
                    turn = (caster.res.turn_count or 0) + require("rules.spells").rounds_of(ctx, spell) } })
        end
    end,
}

-- Mirror Image (p. 150): three duplicates on the caster (a Self spell).
M.mirror_image = {
    target = "self",
    resolve = function(ctx, caster, spell)
        conditions.add(ctx, caster, spell.effect, { source = caster.id, spell = spell.id,
            duplicates = DUPLICATES,
            ends = { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + require("rules.spells").rounds_of(ctx, spell) } })
    end,
}

-- Shining Smite (p. 162): a Bonus Action right after a melee hit (the hit window, rules/spells.lua):
-- 2d6 Radiant (+1d6 per slot level above 2) to the struck creature, which then sheds light and is
-- attacked with Advantage until Concentration ends.
M.shining_smite = {
    -- The struck creature (the hit window's target) within melee reach: a Self spell's reach is 0.
    plan = function(ctx, caster, _, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or target.info.side == caster.info.side then
            return nil, "invalid_target"
        end
        if grid.distance(caster, target) > 5 then return nil, "out_of_range" end
        return { targets = { target } }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        for _, target in ipairs(plan.targets) do
            spells.deal(ctx, caster, target, spell.id, spells.damage_parts(caster, spell, slot), { slot = slot })
            conditions.add(ctx, target, "shining_smite", { source = caster.id, spell = spell.id,
                concentration = caster.id })
        end
    end,
}

-- Spiritual Weapon (p. 165): a floating spectral force (the `spiritual_weapon` token of
-- data/monsters/summons.lua) appears in a free space within 60 ft and makes one melee spell attack
-- against a creature within 5 ft of it. It lasts by Concentration. On later turns a Bonus Action
-- commands it (spells.command_token): it moves up to 20 ft and attacks again. The damage is the spell's
-- own (1d8 + spellcasting modifier, +1d8 per slot level above 2).
local SPIRITUAL_WEAPON_RANGE = 60
local SPIRITUAL_WEAPON_REACH = 5

-- The plan of Spiritual Weapon's cast: { point = the free space, targets = { target } }, or nil and why.
local function spiritual_weapon_plan(ctx, caster, _, _, action)
    local point = action.point
    if type(point) ~= "table" or math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then
        return nil, "no_point"
    end
    local ok, reason = area.point_in_range(ctx, caster, point, SPIRITUAL_WEAPON_RANGE)
    if not ok then return nil, reason end
    local occupants = grid.occupants(caster, state.all(ctx))
    if not grid.space_open(ctx, point.col, point.row, 1) or grid.occupied(point.col, point.row, 1, occupants) then
        return nil, "occupied"
    end
    local target = action.target and state.get(ctx, action.target)
    if not target or target.conditions.dead or target.info.token or target.info.side == caster.info.side then
        return nil, "invalid_target"
    end
    if grid.distance_between(point.col, point.row, 1, target.pos.col, target.pos.row, grid.width(target.info.size))
        > SPIRITUAL_WEAPON_REACH then
        return nil, "out_of_reach"
    end
    return { point = { col = point.col, row = point.row }, targets = { target } }
end

M.spiritual_weapon = {
    target = "point",
    plan = spiritual_weapon_plan,
    -- The cast's own choices: each square beside a hostile creature that the cast can reach.
    options = function(ctx, caster, spell, slot)
        local out = {}
        if (caster.res.bonus_action or 0) <= 0 then return out end
        for _, other in ipairs(state.all(ctx)) do
            if not other.conditions.dead and not other.info.token and other.info.side ~= caster.info.side then
                for dr = -1, 1 do
                    for dc = -1, 1 do
                        local action = { kind = "cast", spell = spell.id, target = other.id,
                            point = { col = other.pos.col + dc, row = other.pos.row + dr } }
                        if spiritual_weapon_plan(ctx, caster, spell, slot, action) then out[#out + 1] = action end
                    end
                end
            end
        end
        return out
    end,
    -- The force appears as a token (Concentration), then makes the spell's attack from its space.
    resolve = function(ctx, caster, spell, slot, plan)
        local made = require("rules.summons").create(ctx, caster, { kind = "spiritual_weapon", at = plan.point,
            spell = spell.id, slot = slot, concentration = true })
        assert(#made == 1, "spiritual weapon: the planned space is free")
        require("rules.spells").spell_attack(ctx, caster, plan.targets[1], spell.id, spell, slot, plan.point)
    end,
}

features.define("magic_weapon", {
    name = "Magic Weapon", page = 146,
    attack_roll = function(ctx, owner, entry)
        if ctx.attacker ~= owner or ctx.spell then return end
        ctx.bonus = ctx.bonus + bonus_of(entry)
    end,
    damage_roll = function(ctx, owner, entry)
        local part = ctx.rolled[1]
        if ctx.attacker ~= owner or not part then return end
        local bonus = bonus_of(entry)
        part.bonus = part.bonus + bonus
        part.total = part.total + bonus
    end,
})

-- Whether an attacker sees through Mirror Image: Blinded, Blindsight and Truesight creatures do not.
local function sees_through(attacker)
    local senses = attacker.stats.senses or {}
    return attacker.conditions.blinded or senses.blindsight ~= nil or senses.truesight ~= nil
end

-- Mirror Image (p. 150): each hit on the caster rolls a d6 for each remaining duplicate; if any rolls
-- 3 or higher, one duplicate is hit instead and destroyed. The status ends when all are destroyed.
features.define("mirror_image", {
    name = "Mirror Image", page = 150,
    attack_hit = function(ctx, owner, entry, rules_ctx)
        if ctx.target ~= owner or not ctx.hit or sees_through(ctx.attacker) then return end
        local instance = entry.instances[1]
        if instance.duplicates <= 0 then return end
        local faces = dice.faces(owner, "mirror_image", instance.duplicates, 6)
        local best = 0
        for _, face in ipairs(faces) do best = math.max(best, face) end
        if best < 3 then return end
        instance.duplicates = instance.duplicates - 1
        ctx.hit = false
        state.put(owner, "conditions")
        state.emit(rules_ctx, "mirror_image", { who = owner.id, attacker = ctx.attacker.id, faces = faces,
            duplicates = instance.duplicates })
        if instance.duplicates == 0 then conditions.remove(rules_ctx, owner, "mirror_image", "used") end
    end,
})

-- Warding Bond (p. 173): +1 to AC and to saving throws; Resistance to all damage (the damage types
-- of the hit are resisted). The shared damage and the ends (past 60 ft, at 0 HP) wait on the core.
features.define("warding_bond", {
    name = "Warding Bond", page = 173,
    attack_hit = function(ctx, owner)
        if ctx.target ~= owner or not ctx.hit or ctx.natural == 20 then return end
        if ctx.total < ctx.ac + 1 then ctx.hit = false end
    end,
    save_roll = function(ctx, owner)
        if ctx.saver == owner then ctx.bonus = ctx.bonus + 1 end
    end,
    damage_taken = function(ctx, owner)
        if ctx.target ~= owner then return end
        for _, part in ipairs(ctx.parts) do ctx.resist[#ctx.resist + 1] = part.type end
    end,
})

-- Protection from Poison (p. 157): Advantage on saves against a spell that makes the creature
-- Poisoned (the spell's on_fail effects, from its data).
features.define("protection_from_poison", {
    name = "Protection from Poison", page = 157,
    save_roll = function(ctx, owner)
        if ctx.saver ~= owner or not ctx.spell then return end
        for _, effect in ipairs(require("data.spells")[ctx.spell].on_fail or {}) do
            if effect.condition == "poisoned" then
                ctx.advantage[#ctx.advantage + 1] = "protection_from_poison"
                return
            end
        end
    end,
})

-- Ray of Enfeeblement (p. 157): Disadvantage on Strength checks while enfeebled. (The -1d8 to damage
-- rolls waits on the core: damage_roll has no attack ability.)
features.define("enfeebled", {
    name = "Ray of Enfeeblement", page = 157,
    check_roll = function(ctx, owner)
        if ctx.checker == owner and ctx.ability == "str" then
            ctx.disadvantage[#ctx.disadvantage + 1] = "enfeebled"
        end
    end,
})

-- Shining Smite (p. 162): attack rolls against the struck creature have Advantage.
features.define("shining_smite", {
    name = "Shining Smite", page = 162,
    attack_roll = function(ctx, owner)
        if ctx.target == owner then ctx.advantage[#ctx.advantage + 1] = "shining_smite" end
    end,
})

return M
