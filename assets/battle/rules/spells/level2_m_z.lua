-- Level 2 spells, ids M to Z: effect code that data alone cannot say (data: data/spells/level2_m_z.lua).
-- Everything else resolves through the core by the data's shape (save, area, zone, buff, summon,
-- teleport, attack). The status hooks of the other statuses (Mirror Image's duplicates, Enfeebled,
-- Warding Bond, See Invisibility, ...) wait on the core's status hooks (requests-level2_m_z.md).

local conditions = require("rules.conditions")

local M = {}

-- Protection from Poison (p. 157): ends the Poisoned condition on each touched creature, and for
-- the duration gives Advantage on saves against Poisoned and Resistance to Poison damage (the
-- Resistance waits on the damage hook).
M.protection_from_poison = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        for _, target in ipairs(plan.targets) do
            conditions.remove(ctx, target, "poisoned", "protection_from_poison")
            conditions.add(ctx, target, spell.effect, { source = caster.id, spell = spell.id,
                ends = { at = "turn_start", of = caster.id,
                    turn = (caster.res.turn_count or 0) + spell.duration_rounds } })
        end
    end,
}

return M
