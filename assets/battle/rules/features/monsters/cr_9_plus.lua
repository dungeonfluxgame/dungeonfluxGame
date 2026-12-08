-- Traits of the Challenge Rating 9 and up stat blocks (data/monsters/cr_9_plus.lua; SRD 5.2.1). Loaded by
-- rules/features/monsters.lua. Traits with no effect in a fight, and traits whose hook is not in the core yet
-- (Death Throes, Heat Aura, Divine Awareness, the Restoration traits, ...) stay data only:
-- see artifacts/tmp/battle-splat/requests-cr_9_plus.md.

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")

-- Greater Magic Resistance (Rakshasa p. 317): automatic success on a saving throw against a spell or other
-- magical effect, and a spell's attack roll automatically misses. Disclosed: spells only (`ctx.spell`).
features.define("greater_magic_resistance", {
    name = "Greater Magic Resistance",
    page = 317,
    save_result = function(ctx, owner)
        if ctx.saver.id ~= owner.id or ctx.spell == nil then return end
        ctx.success = true
        ctx.damage_multiplier = ctx.half and 0.5 or 0
        ctx.changed_by = "greater_magic_resistance"
    end,
    attack_hit = function(ctx, owner)
        if ctx.target.id ~= owner.id or ctx.spell == nil then return end
        ctx.hit = false
    end,
})

-- Absorption of one damage type (Clay Golem p. 274 acid, Iron Golem p. 302 fire): the creature takes none of
-- that damage and regains as many Hit Points as it would have taken, never above its maximum.
local function absorption(id, name, page, damage_type)
    features.define(id, {
        name = name,
        page = page,
        damage_taken = function(ctx, owner, _, rules_ctx)
            if ctx.target.id ~= owner.id then return end
            local absorbed = 0
            for _, part in ipairs(ctx.parts) do
                if part.type == damage_type then
                    absorbed = absorbed + part.total
                    part.total = 0
                end
            end
            if absorbed == 0 then return end
            owner.health.hp = math.min(owner.health.max, owner.health.hp + absorbed)
            state.put(owner, "health")
            state.emit(rules_ctx, id, { who = owner.id, absorbed = absorbed })
        end,
    })
end

absorption("acid_absorption", "Acid Absorption", 274, "acid")
absorption("fire_absorption", "Fire Absorption", 302, "fire")

-- Whirlwind of Sand (Mummy Lord p. 309): a Reaction when the mummy is hit by an attack roll, +2 AC against
-- that attack (possibly a miss). Disclosed: its teleport and the Blinded creatures around the destination are
-- not modelled yet (requests-cr_9_plus.md R5); only the AC part and the Reaction are here.
features.define("whirlwind_of_sand", {
    name = "Whirlwind of Sand",
    page = 309,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.target.id ~= me.id or not ctx.hit or ctx.natural == 20 then return end
        if (me.res.reaction or 0) < 1 or conditions.incapacitated(me) then return end
        local bonus = type(params) == "table" and params.ac_bonus or 2
        if ctx.total >= ctx.ac + bonus then return end
        ctx.hit = false
        me.res.reaction = me.res.reaction - 1
        state.put(me, "res")
        state.emit(rules_ctx, "whirlwind_of_sand", { who = me.id, attacker = ctx.attacker.id, total = ctx.total,
            ac = ctx.ac + bonus })
    end,
})
