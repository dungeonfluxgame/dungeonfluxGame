-- Level 4 effect code that data alone cannot express (data: data/spells/level4.lua). Statuses are
-- features keyed by the status name (requests-F.md R2); spell defs follow rules/spells/all.lua.
-- Waiting on the core (requests in artifacts/tmp/battle-splat/requests-level4.md): Conjure Minor
-- Elementals and Conjure Woodland Beings' enter/turn-end saves, Aura of Life, Confusion, Compulsion's
-- movement, Freedom of Movement, Resilient Sphere, Phantasmal Killer's repeat damage, Polymorph's
-- beast form, Control Water, Wall of Fire, Giant Insect and Faithful Hound.

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local util = require("rules.util")

local function duration_ends(caster, rounds)
    return { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + rounds }
end

-- Death Ward (p. 122): the first drop to 0 Hit Points instead drops the target to 1, and the ward ends.
features.define("death_ward", {
    name = "Death Ward", page = 122,
    reduced_to_zero = function(ctx, owner, _, rules_ctx)
        if ctx.target.id ~= owner.id then return end
        ctx.hp_after = 1
        ctx.kept_up_by = owner.id
        conditions.remove(rules_ctx, owner, "death_ward", "used")
    end,
})

-- Stoneskin (p. 165): Resistance to Bludgeoning, Piercing and Slashing damage.
features.define("stoneskin", {
    name = "Stoneskin", page = 165,
    damage_taken = function(ctx, owner)
        if ctx.target.id ~= owner.id then return end
        for _, damage_type in ipairs({ "bludgeoning", "piercing", "slashing" }) do
            ctx.resist[#ctx.resist + 1] = damage_type
        end
    end,
})

-- Fire Shield (p. 132): the warm shield (fire) resists Cold and burns a melee attacker; the chill
-- shield (cold) resists Fire and chills it. The chosen type is the cast's damage_type.
local OPPOSITE = { fire = "cold", cold = "fire" }
features.define("fire_shield", {
    name = "Fire Shield", page = 132,
    damage_taken = function(ctx, owner)
        local entry = owner.conditions.fire_shield
        if ctx.target.id ~= owner.id or not entry then return end
        ctx.resist[#ctx.resist + 1] = OPPOSITE[entry.instances[1].damage_type]
    end,
    attack_hit = function(ctx, owner, _, rules_ctx)
        local entry = owner.conditions.fire_shield
        if ctx.target.id ~= owner.id or ctx.mode ~= "melee" or not ctx.hit or not entry then return end
        local kind = entry.instances[1].damage_type
        local attacker_id = ctx.attacker.id
        ctx.after_damage[#ctx.after_damage + 1] = function()
            local attacker = state.get(rules_ctx, attacker_id)
            if attacker.conditions.dead then return end
            local faces = dice.faces(owner, "damage", 2, 8)
            damage.apply(rules_ctx, attacker, { { type = kind, sides = 8, faces = faces, bonus = 0,
                total = util.sum(faces) } }, { source = owner.id, cause = "spell", spell = "fire_shield" })
        end
    end,
})

-- Phantasmal Killer (p. 152): Disadvantage on the target's ability checks and attack rolls while
-- the spell lasts.
features.define("phantasmal_killer", {
    name = "Phantasmal Killer", page = 152,
    attack_roll = function(ctx, owner)
        if ctx.attacker.id ~= owner.id then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "phantasmal_killer"
    end,
    check_roll = function(ctx, owner)
        if ctx.checker.id ~= owner.id then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "phantasmal_killer"
    end,
})

-- Vitriolic Sphere (p. 172): a target that failed its save takes 5d4 Acid at the end of its next turn.
features.define("vitriolic_sphere", {
    name = "Vitriolic Sphere", page = 172,
    turn_end = function(me, _, rules_ctx)
        local entry = me.conditions.vitriolic_sphere
        if not entry or me.conditions.dead then return end
        local source = entry.instances[1].source
        local faces = dice.faces(me, "damage", 5, 4)
        conditions.remove(rules_ctx, me, "vitriolic_sphere", "burst")
        damage.apply(rules_ctx, me, { { type = "acid", sides = 4, faces = faces, bonus = 0,
            total = util.sum(faces) } }, { source = source, cause = "spell", spell = "vitriolic_sphere" })
    end,
})

local M = {}

-- Guardian of Faith (p. 137): a spectral guardian at a point within 30 ft, 10 ft reach, with 60
-- total damage before it vanishes. Its Dexterity saves (20 Radiant) wait on the core's movement hook.
M.guardian_of_faith = {
    target = "point",
    resolve = function(ctx, caster, spell, _, plan)
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        conditions.add(ctx, caster, "guardian_of_faith", { source = caster.id, spell = spell.id,
            col = plan.point.col, row = plan.point.row, radius = 10, dc = dc, damage_left = 60,
            ends = duration_ends(caster, spell.duration_rounds) })
    end,
}

-- Polymorph (p. 153): a Wisdom save; on a failure the target takes a Beast form (the form's stat
-- block waits on the core), for as long as Concentration lasts.
M.polymorph = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        local result = saves.roll(ctx, target, "wis", dc, { reason = "polymorph", source = caster.id,
            spell = spell.id })
        if result.success then return end
        conditions.add(ctx, target, "polymorphed", { source = caster.id, spell = spell.id,
            concentration = caster.id })
    end,
}

return M
