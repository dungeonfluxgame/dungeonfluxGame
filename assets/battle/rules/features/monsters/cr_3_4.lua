-- Monster traits of Challenge Ratings 3 and 4 (data/monsters/cr_3_4.lua; tests rules/tests/monsters/cr_3_4_test.lua).
-- Shared traits (magic_resistance, legendary_resistance, parry, corrosive_form) are in rules/features/monsters.lua;
-- the core itself implements pack_tactics and sunlight_sensitivity. Traits with no fight effect (amphibious,
-- spider_climb, hold_breath, ...) stay data only. Gaps the core cannot run yet:
-- artifacts/tmp/battle-splat/requests-cr_3_4.md.

local features = require("rules.features")
local conditions = require("rules.conditions")

-- Aura of Authority (Hobgoblin Captain p. 299): in a 10-foot Emanation from the hobgoblin, it and its allies
-- have Advantage on attack rolls and saving throws, while the hobgoblin is not Incapacitated.
features.define("aura_of_authority", {
    name = "Aura of Authority", page = 299,
    aura = function(me)
        if conditions.incapacitated(me) then return nil end
        return {
            range = 10, affects = "allies",
            attack_roll = function(ctx, _, _, _, subject)
                if ctx.attacker.id == subject.id then ctx.advantage[#ctx.advantage + 1] = "aura_of_authority" end
            end,
            save_roll = function(ctx, _, _, _, subject)
                if ctx.saver.id == subject.id then ctx.advantage[#ctx.advantage + 1] = "aura_of_authority" end
            end,
        }
    end,
})
