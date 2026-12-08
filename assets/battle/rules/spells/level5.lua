-- Level 5 spell effects the engine cannot run from data (data: data/spells/level5.lua). Area spells
-- with a save run through the core's area kind (rules/area.lua). The defs below are the custom
-- kind (rules/spells.lua custom_plan); the tests of the spells without a def print PENDING
-- (requests-level5.md names the missing piece for each).

local dice = require("rules.dice")
local damage = require("rules.damage")
local conditions = require("rules.conditions")
local grid = require("rules.grid")
local state = require("rules.state")
local util = require("rules.util")

local M = {}

-- Greater Restoration (p. 137): the removals the cast may name here. The other options (exhaustion,
-- a curse, a reduced ability score or Hit Point maximum) wait on requests-level5.md R16.
local RESTORATIONS = { "charmed", "petrified" }

-- Telekinesis (p. 167): a failed Strength save moves the creature 30 ft away from the caster and
-- Restrains it. The later Magic actions that move it again are not modelled (requests-level5.md R16).
local TELEKINESIS_ON_FAIL = {
    { kind = "push", ft = 30 },
    { kind = "condition", condition = "restrained" },
}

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

-- Greater Restoration (p. 137): a touched ally (5 ft, self included) ends one of RESTORATIONS.
M.greater_restoration = {
    plan = function(ctx, caster, spell, slot, action)
        if not util.contains(RESTORATIONS, action.choice) then return nil, "no_choice" end
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if target.info.side ~= caster.info.side then return nil, "not_an_ally" end
        if grid.distance(caster, target) > 5 then return nil, "out_of_range" end
        return { targets = { target }, choice = action.choice }
    end,
    resolve = function(ctx, _, spell, _, plan)
        conditions.remove(ctx, plan.targets[1], plan.choice, spell.id)
    end,
}

-- Telekinesis (p. 167): a creature in reach (60 ft, as the data) makes a Strength save; a failed
-- save pushes it 30 ft and Restrains it. A Gargantuan creature cannot be moved. The core's
-- valid_target checks the range and the sight; the data has no `allies`, so only foes are named.
M.telekinesis = {
    plan = function(ctx, caster, spell, slot, action)
        local target = action.target and state.get(ctx, action.target)
        local ok, reason = require("rules.spells").valid_target(ctx, caster, spell, target)
        if not ok then return nil, reason end
        if target.info.size == "gargantuan" then return nil, "too_large" end
        return { targets = { target } }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local result = spells.spell_save(ctx, caster, target, spell.id, "str")
        if not result.success then spells.apply_effects(ctx, caster, target, spell.id, TELEKINESIS_ON_FAIL, plan) end
    end,
}

return M
