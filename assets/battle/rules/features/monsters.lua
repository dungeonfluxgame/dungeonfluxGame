-- Monster traits as features (SRD 5.2.1 "Monsters A-Z" pp. 258-343, "Animals" pp. 344-364). A stat
-- block lists its traits in data/monsters/<band>.lua as `traits = { <id> = true | {params} }`;
-- they become Stats.features (requests-F.md R1). The core itself handles pack_tactics,
-- sunlight_sensitivity, undead_fortitude, regeneration and nimble_escape: none is defined here.
-- Traits with no effect in a fight (amphibious, water_breathing, spider_climb, illumination,
-- mimicry, telepathic_bond, training, ...) stay data only.

local features = require("rules.features")
local state = require("rules.state")

-- Magic Resistance (e.g. the Archmage): Advantage on saving throws against spells and other
-- magical effects. Disclosed: "magical effects" here are spells (the save names a spell, by
-- `spell` or by a spell id as its `reason`).
local function against_spell(ctx)
    return ctx.spell ~= nil or (ctx.reason ~= nil and require("data.spells")[ctx.reason] ~= nil)
end

features.define("magic_resistance", {
    name = "Magic Resistance",
    save_roll = function(ctx, owner)
        if ctx.saver == owner and against_spell(ctx) then ctx.advantage[#ctx.advantage + 1] = "magic_resistance" end
    end,
})

-- Legendary Resistance (X/Day, e.g. Aboleth p. 258): if the creature fails a saving throw, it can
-- choose to succeed instead. Policy: it always does while a use is left (disclosed).
features.define("legendary_resistance", {
    name = "Legendary Resistance",
    uses = function(_, params)
        return { max = type(params) == "table" and params.uses or 3, recharge = "long" }
    end,
    save_result = function(ctx, owner, _, rules_ctx)
        if ctx.saver ~= owner or ctx.success then return end
        if not features.spend(owner, "legendary_resistance") then return end
        ctx.success = true
        ctx.changed_by = "legendary_resistance"
        ctx.damage_multiplier = ctx.half and 0.5 or 0
        state.emit(rules_ctx, "legendary_resistance", { who = owner.id, reason = ctx.reason,
            uses_left = features.left(owner, "legendary_resistance") })
    end,
})

-- Traits found in one Challenge Rating band live in rules/features/monsters/<band>.lua (the bands of
-- data/monsters.lua); a trait shared by several bands is defined once, here or in the lowest band
-- that has it. A band file not written yet is skipped.
for _, band in ipairs({ "cr_0", "cr_1_8", "cr_1_4", "cr_1_2", "cr_1", "cr_2", "cr_3_4", "cr_5_8", "cr_9_plus" }) do
    local module = "rules.features.monsters." .. band
    local ok, err = pcall(require, module)
    if not ok and not tostring(err):find("module '" .. module .. "' not found", 1, true) then error(err, 0) end
end
