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
local features = require("rules.features")
local zones = require("rules.zones")

local M = {}

-- Creature types Dispel Evil and Good turns away (p. 124).
local DISPELLED_TYPES = { "celestial", "elemental", "fey", "fiend", "undead" }

-- Wall of Stone (p. 173): each 10-ft panel is 6 inches thick, so 30 x 6 = 180 Hit Points; AC 15;
-- immune to Poison and Psychic damage.
local STONE_PANEL = { hp = 180, ac = 15, squares_per = 2, immune = { "poison", "psychic" } }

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

-- Dispel Evil and Good (p. 124): while it lasts, the creature types above have Disadvantage on attack
-- rolls against the caster. Dismissal (a Magic action on this status) is not modelled (requests-level5.md R11).
features.define("dispel_evil_and_good", {
    name = "Dispel Evil and Good", page = 124,
    attack_roll = function(ctx, owner)
        if ctx.target ~= owner or not util.contains(DISPELLED_TYPES, ctx.attacker.stats.creature_type) then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "dispel_evil_and_good"
    end,
})

M.dispel_evil_and_good = {
    target = "self",
    resolve = function(ctx, caster, spell)
        conditions.add(ctx, caster, "dispel_evil_and_good", { source = caster.id, spell = spell.id,
            concentration = caster.id })
    end,
}

-- Mislead (p. 150): the caster gains Invisible (from this status) when cast. The Invisible ends right after
-- the caster's own attack roll, or once a spell it cast resolves. The illusory double is not modelled
-- (requests-level5.md R15).
local function end_mislead_invisibility(rules_ctx, owner)
    conditions.remove(rules_ctx, owner, "invisible", "mislead", function(i) return i.source == "mislead" end)
end

features.define("mislead", {
    name = "Mislead", page = 150,
    attack_roll = function(ctx, owner, _, rules_ctx)
        if ctx.attacker ~= owner then return end
        end_mislead_invisibility(rules_ctx, owner)
    end,
    spell_resolved = function(ctx, owner, _, rules_ctx)
        if ctx.spell == "mislead" then return end
        end_mislead_invisibility(rules_ctx, owner)
    end,
})

M.mislead = {
    target = "self",
    resolve = function(ctx, caster, spell)
        conditions.add(ctx, caster, "mislead", { source = caster.id, spell = spell.id, concentration = caster.id })
        conditions.add(ctx, caster, "invisible", { source = "mislead", spell = spell.id, concentration = caster.id })
    end,
}

-- Wall of Stone (p. 173): a 100-ft wall of ten 10-ft panels (the data's line) that blocks movement. Each panel
-- has Hit Points and breaks into a gap at 0. Its AC and the enclosed-creature Reaction are not modelled.
M.wall_of_stone = {
    target = "area",
    resolve = function(ctx, caster, spell, slot, plan)
        zones.create(ctx, caster, spell, slot, plan, { blocks = true, panel = STONE_PANEL })
    end,
}

return M
