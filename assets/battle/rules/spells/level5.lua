-- Level 5 spell effects the engine cannot run from data (data: data/spells/level5.lua). Area spells
-- with a save run through the core's area kind (rules/area.lua). The defs below wait for R3
-- (requests-level5.md): until then the core does not call them and their tests print PENDING.

local dice = require("rules.dice")
local damage = require("rules.damage")

local M = {}

-- Mass Cure Wounds (p. 147): up to six creatures chosen in a 30-ft Sphere each regain 5d8 plus the
-- spellcasting ability modifier; +1d8 for each spell slot level above 5. The core's area branch
-- (target = "area") plans the Sphere and passes the chosen creatures as plan.targets.
M.mass_cure_wounds = {
    target = "area",
    area = { shape = "sphere", size = 30, origin = "point" },
    max_targets = 6,
    resolve = function(ctx, caster, spell, slot, plan)
        local casting = require("rules.spells").casting_of(caster, spell.id)
        local count = 5 + spell.upcast.dice * math.max(0, slot - spell.level)
        for _, target in ipairs(plan.targets) do
            local faces = dice.faces(caster, "heal", count, 8)
            local amount = require("rules.util").sum(faces) + casting.modifier
            -- Disciple of Life (Life Domain, p. 40): +2 + the slot's level.
            local disciple = caster.stats.features.disciple_of_life and 2 + slot or 0
            damage.heal(ctx, target, math.max(0, amount + disciple), caster.id,
                { spell = spell.name, faces = faces, modifier = casting.modifier, disciple_of_life = disciple })
        end
    end,
}

return M
