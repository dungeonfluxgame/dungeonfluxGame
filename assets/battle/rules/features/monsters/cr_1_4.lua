-- Challenge Rating 1/4 trait code (SRD 5.2.1 pp. 281-346). Loaded by rules/features/monsters.lua.
-- Traits that change a fight are defined here; the others are data only, or PENDING (see
-- artifacts/tmp/battle-splat/requests-cr_1_4.md).
local features = require("rules.features")
local conditions = require("rules.conditions")
local grid = require("rules.grid")
local saves = require("rules.saves")
local state = require("rules.state")

-- Bloodied (p. 16): at or below half of the Hit Point maximum.
local function bloodied(view)
    return view.health.hp * 2 <= view.health.max
end

-- Blurred Form (Steam Mephit, p. 308): attack rolls against the mephit have Disadvantage unless it
-- has the Incapacitated condition.
features.define("blurred_form", {
    name = "Blurred Form", page = 308,
    attack_roll = function(ctx, owner)
        if ctx.target.id ~= owner.id or ctx.attacker.id == owner.id then return end
        if conditions.incapacitated(owner) then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "blurred_form"
    end,
})

-- Bloodied Fury (Boar, p. 346): while Bloodied, the boar has Advantage on its attack rolls.
features.define("bloodied_fury", {
    name = "Bloodied Fury", page = 346,
    attack_roll = function(ctx, owner)
        if ctx.attacker.id ~= owner.id or not bloodied(owner) then return end
        ctx.advantage[#ctx.advantage + 1] = "bloodied_fury"
    end,
})

-- Fetid Cloud (Dretch, p. 281; 1/Day): each other creature within `radius` feet makes a CON save
-- against `dc`; a failure leaves it Poisoned until the end of its next turn. The Dretch's limit on
-- its Poisoned creatures' actions is PENDING (requests-cr_1_4.md).
features.define("fetid_cloud", {
    name = "Fetid Cloud", page = 281,
    uses = function(_, params) return { max = params.per_day, recharge = "long" } end,
    offers = function(me, list, params)
        if (me.res.action or 0) <= 0 or features.left(me, "fetid_cloud") <= 0 then return end
        list[#list + 1] = { kind = "feature", feature = "fetid_cloud", action = true, uses = 1 }
    end,
    apply = function(me, _, params, rules_ctx)
        if (me.res.action or 0) <= 0 then return false, "no_action" end
        if not features.spend(me, "fetid_cloud") then return false, "no_uses" end
        me.res.action = me.res.action - 1
        state.put(me, "res")
        local affected = {}
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= me.id and not other.conditions.dead and grid.distance(me, other) <= params.radius then
                local save = saves.roll(rules_ctx, other, "con", params.dc, { reason = "fetid_cloud", source = me.id })
                if not save.success then
                    conditions.add(rules_ctx, other, "poisoned",
                        { source = me.id, ends = conditions.next_turn(other, "turn_end") })
                end
                affected[#affected + 1] = other.id
            end
        end
        state.emit(rules_ctx, "fetid_cloud", { who = me.id, dc = params.dc, radius = params.radius,
            creatures = affected })
        return true
    end,
})
