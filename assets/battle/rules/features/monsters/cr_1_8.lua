-- Traits and reactions of Challenge Rating 1/8 stat blocks (data/monsters/cr_1_8.lua). Loaded by
-- rules/features/monsters.lua.
local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")

-- Parry (Noble p. 312, a Reaction): when a melee attack roll hits the noble, it adds `ac_bonus` to its
-- AC against that attack, possibly causing a miss. Shield-like (HOOKS.md: attack_hit). Disclosed policy:
-- the noble always holds its weapon; a natural 20 still hits; no Reaction is spent unless the
-- bonus turns the hit into a miss.
features.define("noble_parry", {
    name = "Parry", page = 312,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.target.id ~= me.id or ctx.mode ~= "melee" or not ctx.hit or ctx.natural == 20 then return end
        if conditions.incapacitated(me) or me.res.reaction <= 0 then return end
        local bonus = type(params) == "table" and params.ac_bonus or 2
        if ctx.total >= ctx.ac + bonus then return end
        ctx.hit = false
        me.res.reaction = me.res.reaction - 1
        state.put(me, "res")
        state.emit(rules_ctx, "parry", { who = me.id, attacker = ctx.attacker.id, ac = ctx.ac + bonus })
    end,
})
