-- Traits of the Challenge Rating 9 and up stat blocks (data/monsters/cr_9_plus.lua; SRD 5.2.1). Loaded by
-- rules/features/monsters.lua. Traits with no effect in a fight, and traits whose hook is not in the core yet
-- (Death Throes, Heat Aura, Divine Awareness, the Restoration traits, ...) stay data only:
-- see artifacts/tmp/battle-splat/requests-cr_9_plus.md.

local features = require("rules.features")
local state = require("rules.state")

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
