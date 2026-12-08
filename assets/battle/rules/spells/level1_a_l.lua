-- Level 1 spells A to L: effect code (data: data/spells/level1_a_l.lua). Statuses are features keyed
-- by the status name (requests-F.md R2); spell defs follow rules/spells/all.lua. Every def here waits
-- on the core calling spell defs (R3), and every status waits on status hooks (R2).

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local grid = require("rules.grid")
local sight = require("rules.sight")
local util = require("rules.util")

local ABILITIES = { "str", "dex", "con", "int", "wis", "cha" }

-- Guiding Bolt (p. 138): the next attack roll made against the marked creature has Advantage.
features.define("guided", {
    name = "Guiding Bolt", page = 138,
    attack_roll = function(ctx, owner, _, rules_ctx)
        if ctx.target ~= owner then return end
        ctx.advantage[#ctx.advantage + 1] = "guided"
        conditions.remove(rules_ctx, owner, "guided", "used")
    end,
})

-- Faerie Fire (p. 129): attack rolls against an outlined creature have Advantage if the attacker sees it.
features.define("faerie_fire", {
    name = "Faerie Fire", page = 129,
    attack_roll = function(ctx, owner, _, rules_ctx)
        if ctx.target ~= owner or not sight.can_see(rules_ctx, ctx.attacker, owner) then return end
        ctx.advantage[#ctx.advantage + 1] = "faerie_fire"
    end,
})

-- Longstrider (p. 145): Speed +10 feet while the spell lasts.
features.define("longstrider", {
    name = "Longstrider", page = 145,
    speed = function(_, ctx) ctx.speed = ctx.speed + 10 end,
})

-- Heroism (p. 140): Temporary Hit Points equal to the caster's spellcasting modifier at the start of
-- each turn (they do not stack). Immunity to Frightened is not modelled yet (requests-level1_a_l.md).
features.define("heroism", {
    name = "Heroism", page = 140,
    turn_start = function(owner, _, rules_ctx)
        local instance = owner.conditions.heroism and owner.conditions.heroism.instances[1]
        local caster = instance and state.get(rules_ctx, instance.source)
        if not caster then return end
        local modifier = require("rules.spells").casting_of(caster, "heroism").modifier
        damage.grant_temp(rules_ctx, owner, modifier, caster.id)
    end,
})

-- Hex (p. 140): the caster's hits on the cursed creature deal the extra Necrotic damage; the ability
-- the caster chose has Disadvantage on its ability checks.
features.define("hex", {
    name = "Hex", page = 140,
    attack_hit = function(ctx, owner)
        local instance = owner.conditions.hex and owner.conditions.hex.instances[1]
        if not instance or ctx.target ~= owner or ctx.attacker.id ~= instance.source or not ctx.hit then return end
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 1, 6 }, bonus = 0, type = "necrotic" }
    end,
    check_roll = function(ctx, owner)
        local instance = owner.conditions.hex and owner.conditions.hex.instances[1]
        if not instance or ctx.checker ~= owner or ctx.ability ~= instance.ability then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "hex"
    end,
})

-- Divine Favor (p. 125): the caster's weapon attacks deal an extra 1d4 Radiant on a hit.
features.define("divine_favor", {
    name = "Divine Favor", page = 125,
    attack_hit = function(ctx, owner)
        if ctx.attacker ~= owner or ctx.spell or not ctx.entry or not ctx.hit then return end
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 1, 4 }, bonus = 0, type = "radiant" }
    end,
})

local M = {}

-- Whether a face shows on two or more of the rolled dice.
local function doubled(faces)
    local seen = {}
    for _, face in ipairs(faces) do
        if seen[face] then return true end
        seen[face] = true
    end
    return false
end

-- Chromatic Orb (p. 115): a ranged spell attack for 3d8 of the chosen type. Each time two or more d8s
-- show the same number, the orb leaps to another creature within 30 feet (action.leaps, the caster's
-- choice) that it has not hit yet, up to the slot's level of leaps. action: { target, damage_type, leaps }.
M.chromatic_orb = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or target.info.side == caster.info.side then
            return nil, "invalid_target"
        end
        if grid.distance(caster, target) > spell.range then return nil, "out_of_range" end
        if not util.contains(spell.damage_types, action.damage_type) then return nil, "no_damage_type" end
        local leaps = action.leaps or {}
        if #leaps > slot then return nil, "too_many_leaps" end
        return { kind = "custom", targets = { target }, damage_type = action.damage_type, leaps = leaps }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local count = spells.damage_parts(caster, spell, slot)[1].dice[1]
        local struck, leaps_made = {}, 0
        local target = plan.targets[1]
        while target do
            struck[target.id] = true
            local result = spells.spell_attack_roll(ctx, caster, target, spell.id, spell)
            local next_target = nil
            if result and result.hit then
                local faces = dice.faces(caster, "damage", count * (result.critical and 2 or 1), 8)
                damage.apply(ctx, target, { { type = plan.damage_type, sides = 8, faces = faces, bonus = 0,
                    total = util.sum(faces) } }, { source = caster.id, critical = result.critical, cause = "spell",
                    spell = spell.id, attack_roll = true })
                if doubled(faces) and leaps_made < slot then
                    leaps_made = leaps_made + 1
                    local chosen = plan.leaps[leaps_made] and state.get(ctx, plan.leaps[leaps_made])
                    if chosen and not struck[chosen.id] and not chosen.conditions.dead
                        and grid.distance(target, chosen) <= 30 then
                        next_target = chosen
                    else
                        state.emit(ctx, "spell_effect", { caster = caster.id, spell = spell.id, leap = "refused" })
                    end
                end
            end
            target = next_target
        end
    end,
}

-- Ice Knife (p. 141): a ranged spell attack for 1d10 Piercing; hit or miss, the shard explodes: the
-- target and each creature within 5 feet make a Dexterity save or take 2d6 Cold (1d6 more per slot
-- level above 1). The explosion's dice roll once.
M.ice_knife = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or target.info.side == caster.info.side then
            return nil, "invalid_target"
        end
        if grid.distance(caster, target) > spell.range then return nil, "out_of_range" end
        return { kind = "custom", targets = { target } }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local result = spells.spell_attack_roll(ctx, caster, target, spell.id, spell)
        if result and result.hit then
            local faces = dice.faces(caster, "damage", 1, 10)
            damage.apply(ctx, target, { { type = "piercing", sides = 10, faces = faces, bonus = 0,
                total = util.sum(faces) } }, { source = caster.id, critical = result.critical, cause = "spell",
                spell = spell.id, attack_roll = true })
        end
        local blast = spell.explode
        local count = blast.dice[1] + blast.upcast * (slot - spell.level)
        local faces = dice.faces(caster, "damage", count, blast.dice[2])
        local dc = spells.casting_of(caster, spell.id).dc
        for _, view in ipairs(state.all(ctx)) do
            if not view.conditions.dead and grid.distance(target, view) <= blast.radius then
                local save = require("rules.saves").roll(ctx, view, blast.save.ability, dc,
                    { reason = spell.id, source = caster.id, spell = spell.id })
                if not save.success then
                    damage.apply(ctx, view, { { type = blast.type, sides = blast.dice[2], faces = faces, bonus = 0,
                        total = util.sum(faces) } }, { source = caster.id, cause = "spell", spell = spell.id })
                end
            end
        end
    end,
}

-- False Life (p. 129): 2d4 + 4 Temporary Hit Points, 5 more per slot level above 1 (not stacking).
M.false_life = {
    target = "self",
    resolve = function(ctx, caster, spell, slot)
        local amount = util.sum(dice.faces(caster, "heal", spell.temp_hp.dice[1], spell.temp_hp.dice[2]))
            + spell.temp_hp.bonus + spell.temp_hp.upcast * (slot - spell.level)
        damage.grant_temp(ctx, caster, amount, caster.id)
    end,
}

-- Divine Favor (p. 125): the status the caster holds for the duration (features above).
M.divine_favor = {
    target = "self",
    resolve = function(ctx, caster, spell)
        conditions.add(ctx, caster, "divine_favor", { source = caster.id, spell = spell.id,
            ends = { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + spell.duration_rounds } })
    end,
}

-- Hex (p. 140): a curse on one creature within 90 ft; the caster chooses the ability (action.ability).
M.hex = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or target.info.side == caster.info.side then
            return nil, "invalid_target"
        end
        if grid.distance(caster, target) > spell.range then return nil, "out_of_range" end
        if not util.contains(ABILITIES, action.ability) then return nil, "no_ability" end
        return { kind = "custom", targets = { target }, ability = action.ability }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        conditions.add(ctx, plan.targets[1], "hex", { source = caster.id, spell = spell.id,
            concentration = caster.id, ability = plan.ability })
    end,
}

-- Ensnaring Strike, Divine Smite, Expeditious Retreat, Feather Fall and Jump need a rider the core
-- does not offer yet (after a weapon hit, a Reaction, a bonus Dash, a movement grant). Their data is
-- here; their casting waits on requests-level1_a_l.md. Listed as waiting in the spell tests.

return M
