-- Traits first found in Challenge Rating 1/2 stat blocks (SRD 5.2.1). Loaded by rules/features/init.lua.
-- The other traits of this band are data only (data/monsters/cr_1_2.lua): the core runs pack_tactics,
-- regeneration and magic_resistance (rules/features/monsters.lua); the rest have no effect in a fight
-- or wait for the core (requests-cr_1_2.md).

local features = require("rules.features")
local state = require("rules.state")
local sight = require("rules.sight")
local grid = require("rules.grid")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local util = require("rules.util")

-- Blood Frenzy (Sahuagin Warrior p. 321): Advantage on attack rolls against a creature that doesn't
-- have all its Hit Points.
features.define("blood_frenzy", {
    name = "Blood Frenzy", page = 321,
    attack_roll = function(ctx, owner)
        if ctx.attacker.id ~= owner.id then return end
        if ctx.target.health.hp < ctx.target.health.max then
            ctx.advantage[#ctx.advantage + 1] = "blood_frenzy"
        end
    end,
})

-- Sunlight Weakness (Shadow p. 322): Disadvantage on D20 Tests while the encounter's light is sunlight.
local function in_sunlight() return sight.lighting() == "sunlight" end

features.define("sunlight_weakness", {
    name = "Sunlight Weakness", page = 322,
    attack_roll = function(ctx, owner)
        if ctx.attacker.id == owner.id and in_sunlight() then
            ctx.disadvantage[#ctx.disadvantage + 1] = "sunlight_weakness"
        end
    end,
    check_roll = function(ctx, owner)
        if ctx.checker.id == owner.id and in_sunlight() then
            ctx.disadvantage[#ctx.disadvantage + 1] = "sunlight_weakness"
        end
    end,
    save_roll = function(ctx, owner)
        if ctx.saver.id == owner.id and in_sunlight() then
            ctx.disadvantage[#ctx.disadvantage + 1] = "sunlight_weakness"
        end
    end,
})

-- Half of each rolled part, rounded down (a successful save against Death Burst).
local function halved(rolled)
    local out = {}
    for index, part in ipairs(rolled) do
        out[index] = util.copy(part)
        out[index].total = part.total // 2
    end
    return out
end

-- Death Burst (Magmin p. 305; Dust, Ice and Magma Mephit p. 307): when the creature dies, each
-- creature within `radius` feet makes a `ability` save against `dc` and takes `damage` (half on a
-- success). Policy: the burst is set off when the creature is reduced to 0 Hit Points and nothing
-- keeps it up (the reduced_to_zero hook; the core has no death hook), and the burst is rolled once.
features.define("death_burst", {
    name = "Death Burst", page = 307,
    reduced_to_zero = function(ctx, owner, params, rules_ctx)
        if ctx.target.id ~= owner.id or ctx.hp_after > 0 then return end
        local rolled = dice.parts(owner, "damage", params.damage, 1)
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= owner.id and not other.conditions.dead and grid.distance(owner, other) <= params.radius then
                local result = saves.roll(rules_ctx, other, params.ability, params.dc,
                    { reason = "death_burst", source = owner.id })
                local parts = result.success and halved(rolled) or rolled
                damage.apply(rules_ctx, other, parts, { source = owner.id, cause = "death_burst" })
            end
        end
        state.emit(rules_ctx, "death_burst", { who = owner.id, radius = params.radius })
    end,
})

-- Flyby (Giant Wasp p. 354): it doesn't provoke an Opportunity Attack when it moves out of an enemy's
-- reach. Disclosed: the model has no flight yet (Stats carry no Fly Speed), so every move of the wasp
-- is treated as flying.
features.define("flyby", {
    name = "Flyby", page = 354,
    reaction_offers = function(event, list, owner)
        if event.kind ~= "leaving_square" or event.mover.id ~= owner.id then return end
        for index = #list, 1, -1 do
            if list[index].kind == "opportunity" and list[index].target == owner.id then
                table.remove(list, index)
            end
        end
    end,
})
