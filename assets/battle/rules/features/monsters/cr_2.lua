-- Traits first found in Challenge Rating 2 stat blocks (data/monsters/cr_2.lua). Loaded by
-- rules/features/monsters.lua. Only the traits that change a fight with an existing hook are defined
-- here; the others of the band (amphibious, tunneler, spider_climb, flyby, ...) stay data only.
local features = require("rules.features")
local conditions = require("rules.conditions")

-- Bloodied (SRD p. 177): Hit Points at or below half of the maximum.
local function bloodied(view)
    return view.health.hp * 2 <= view.health.max
end

-- Bloodied Frenzy (Berserker p. 263): Advantage on attack rolls and saving throws while Bloodied.
features.define("bloodied_frenzy", {
    name = "Bloodied Frenzy", page = 263,
    attack_roll = function(ctx, me)
        if ctx.attacker.id == me.id and bloodied(me) then ctx.advantage[#ctx.advantage + 1] = "bloodied_frenzy" end
    end,
    save_roll = function(ctx, me)
        if ctx.saver.id == me.id and bloodied(me) then ctx.advantage[#ctx.advantage + 1] = "bloodied_frenzy" end
    end,
})

-- Wounded Prey (Hunter Shark p. 356): Advantage on the named attack against a target that does not
-- have all its Hit Points.
features.define("wounded_prey", {
    name = "Wounded Prey", page = 356,
    attack_roll = function(ctx, me, params)
        local attack = type(params) == "table" and params.attack
        if not attack or ctx.attacker.id ~= me.id or not ctx.entry or ctx.entry.id ~= attack then return end
        if ctx.target.health.hp < ctx.target.health.max then ctx.advantage[#ctx.advantage + 1] = "wounded_prey" end
    end,
})

-- Grappler's Advantage (Ankheg p. 259, Mimic p. 308): Advantage on the named attack against a creature
-- the monster is Grappling.
features.define("grapple_advantage", {
    name = "Grappler's Advantage", page = 259,
    attack_roll = function(ctx, me, params)
        local attack = type(params) == "table" and params.attack
        if not attack or ctx.attacker.id ~= me.id or not ctx.entry or ctx.entry.id ~= attack then return end
        if conditions.from(ctx.target, "grappled", me.id) then ctx.advantage[#ctx.advantage + 1] = "grapple_advantage" end
    end,
})
