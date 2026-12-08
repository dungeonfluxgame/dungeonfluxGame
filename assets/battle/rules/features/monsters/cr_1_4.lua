-- Challenge Rating 1/4 trait code (SRD 5.2.1 pp. 281-346). Loaded by rules/features/monsters.lua.
-- Traits that change a fight are defined here; the others are data only, or PENDING (see
-- artifacts/tmp/battle-splat/requests-cr_1_4.md).
local features = require("rules.features")
local conditions = require("rules.conditions")
local area = require("rules.area")
local grid = require("rules.grid")
local movement = require("rules.movement")
local saves = require("rules.saves")
local state = require("rules.state")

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

-- Fetid Cloud (Dretch, p. 281; 1/Day): each other creature within `radius` feet makes a CON save
-- against `dc`; a failure Poisons it until the end of its next turn. While Poisoned it can take
-- either an action or a Bonus Action on its turn, not both, and it can't take Reactions.
local POISONED_LIMITS = {
    { kind = "condition", condition = "poisoned", ends = "end_of_target_next_turn" },
    { kind = "one_action_or_bonus_action", ends = "end_of_target_next_turn" },
    { kind = "no_reactions", ends = "end_of_target_next_turn" },
}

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
        local attack = require("rules.attack")
        local affected = {}
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= me.id and not other.conditions.dead and grid.distance(me, other) <= params.radius then
                local save = saves.roll(rules_ctx, other, "con", params.dc, { reason = "fetid_cloud", source = me.id })
                if not save.success then
                    attack.apply_riders(rules_ctx, me, other, POISONED_LIMITS, 0, nil, "fetid_cloud")
                end
                affected[#affected + 1] = other.id
            end
        end
        state.emit(rules_ctx, "fetid_cloud", { who = me.id, dc = params.dc, radius = params.radius,
            creatures = affected })
        return true
    end,
})

-- Teleport (Blink Dog p. 266; Bonus Action, Recharge 4-6): the dog teleports up to `range` feet to an
-- unoccupied space it can see. The action names the square: { kind = "feature", feature = "blink_teleport",
-- point = { col, row } }; the range and sight are checked by area.point_in_range, the space by movement.
features.define("blink_teleport", {
    name = "Teleport", page = 266,
    uses = function() return { max = 1, recharge = "recharge_4_6" } end,
    offers = function(me, list)
        if (me.res.bonus_action or 0) <= 0 or features.left(me, "blink_teleport") <= 0 then return end
        list[#list + 1] = { kind = "feature", feature = "blink_teleport", bonus_action = true, uses = 1 }
    end,
    apply = function(me, action, params, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "blink_teleport") <= 0 then return false, "no_uses" end
        if not action.point then return false, "no_point" end
        local ok, reason = area.point_in_range(rules_ctx, me, action.point, params.range)
        if not ok then return false, reason end
        ok, reason = movement.teleport(rules_ctx, me, action.point.col, action.point.row, "blink_teleport")
        if not ok then return false, reason end
        features.spend(me, "blink_teleport")
        me.res.bonus_action = me.res.bonus_action - 1
        state.put(me, "res")
        return true
    end,
})
