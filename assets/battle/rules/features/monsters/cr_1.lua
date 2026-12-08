-- Traits of Challenge Rating 1 stat blocks that change a fight (SRD 5.2.1 p. 327). Loaded by
-- rules/features/monsters.lua; the other traits of this band are data only (rules/features/HOOKS.md).
local features = require("rules.features")
local conditions = require("rules.conditions")
local state = require("rules.state")

-- Burst of Ingenuity (Sphinx of Wonder p. 327): a Reaction, 2/Day. While the sphinx or a creature within
-- 30 feet makes an ability check or a saving throw, the sphinx adds 2 to the roll. Policy (disclosed): the
-- sphinx helps only itself and its allies, never on an Initiative roll, and uses its Reaction on the first
-- such roll while a use is left and it has its Reaction.
features.define("burst_of_ingenuity", {
    name = "Burst of Ingenuity",
    page = 327,
    uses = function(_, params)
        return { max = type(params) == "table" and params.uses or 2, recharge = "long" }
    end,
    aura = function(holder, _, rules_ctx)
        if conditions.incapacitated(holder) then return nil end
        local function add_bonus(ctx, owner)
            if ctx.initiative or (owner.res.reaction or 0) <= 0 then return end
            if not features.spend(owner, "burst_of_ingenuity") then return end
            owner.res.reaction = owner.res.reaction - 1
            state.put(owner, "res")
            ctx.bonus = ctx.bonus + 2
            local roller = ctx.saver or ctx.checker
            state.emit(rules_ctx, "burst_of_ingenuity", { who = owner.id, roller = roller.id,
                uses_left = features.left(owner, "burst_of_ingenuity") })
        end
        return {
            range = 30,
            affects = "allies",
            check_roll = function(ctx, owner) add_bonus(ctx, owner) end,
            save_roll = function(ctx, owner) add_bonus(ctx, owner) end,
        }
    end,
})
