-- Traits first found in Challenge Rating 1/2 stat blocks (SRD 5.2.1). Loaded by rules/features/init.lua.
-- The other traits of this band are data only (data/monsters/cr_1_2.lua): the core runs pack_tactics,
-- regeneration and magic_resistance (rules/features/monsters.lua); the rest have no effect in a fight
-- or wait for the core (requests-cr_1_2.md).

local features = require("rules.features")
local sight = require("rules.sight")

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
