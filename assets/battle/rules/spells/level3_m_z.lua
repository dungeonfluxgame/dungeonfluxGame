-- Level 3 spell effects, M to Z, that data alone cannot express (data: data/spells/level3_m_z.lua).
-- Spells the core resolves from their data (Mass Healing Word, Spirit Guardians, the saves of Slow,
-- Sleet Storm, Stinking Cloud and Wind Wall) need no entry here. Statuses are features keyed by the
-- status name (requests-F.md R2); their hooks wait on the core, see requests-level3_m_z.md.

local damage = require("rules.damage")

local M = {}

-- Vampiric Touch (p. 171): one melee spell attack; on a hit the caster regains Hit Points equal to
-- half the Necrotic damage dealt. The attack again on later turns (a Magic action) waits on the core.
M.vampiric_touch = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local result = spells.spell_attack(ctx, caster, plan.targets[1], spell.id, spell, slot)
        if not result or not result.damage then return end
        damage.heal(ctx, caster, result.damage.total // 2, caster.id, { spell = spell.name })
    end,
}

return M
