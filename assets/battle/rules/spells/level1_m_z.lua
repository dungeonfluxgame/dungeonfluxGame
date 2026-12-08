-- Effect code for the level 1 spells M to Z (data: data/spells/level1_m_z.lua). Most resolve through
-- the core's kinds (darts, attack, save, area, buff, Shield's reaction); this file holds what the data
-- cannot say. Pending, not written: Mage Armor (base AC) and Searing Smite (its after-hit cast and
-- turn-start damage), see artifacts/tmp/battle-splat/requests-level1_m_z.md.

local features = require("rules.features")

-- The creature types Protection from Evil and Good names (p. 157).
local WARDED_AGAINST = { aberration = true, celestial = true, elemental = true, fey = true, fiend = true,
    undead = true }

-- Protection from Evil and Good (p. 157): attack rolls by those creature types against the warded
-- creature have Disadvantage. Not yet: the charm and fright immunity and the Advantage on saves.
features.define("protection_from_evil_and_good", {
    name = "Protection from Evil and Good", page = 157,
    attack_roll = function(ctx, owner)
        if ctx.target.id ~= owner.id or not WARDED_AGAINST[ctx.attacker.stats.creature_type] then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "protection_from_evil_and_good"
    end,
})

return {}
