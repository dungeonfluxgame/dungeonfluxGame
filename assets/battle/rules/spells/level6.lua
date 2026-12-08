-- Level 6 effects that data alone cannot express (data: data/spells/level6.lua). Spell defs follow
-- rules/spells/all.lua; the core calls them once it runs spell defs (requests-F.md R3).

local state = require("rules.state")
local conditions = require("rules.conditions")
local saves = require("rules.saves")
local damage = require("rules.damage")
local grid = require("rules.grid")
local sight = require("rules.sight")

-- Eyebite (p. 129): the chosen effect on one creature within 60 ft that the caster can see, after
-- a Wisdom save. Disclosed gap: the Magic action that moves the eyes to another target later is not
-- modelled yet.
local EYEBITE_RANGE = 60
local EYEBITE_EFFECTS = { asleep = "unconscious", panicked = "frightened", sickened = "poisoned" }

-- Heal (p. 139): 70 Hit Points, plus 10 for each slot level above 6, and the Blinded, Deafened and
-- Poisoned conditions end.
local HEAL_RANGE = 60
local HEAL_CURES = { "blinded", "deafened", "poisoned" }

local M = {}

M.eyebite = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if target.info.side == caster.info.side then return nil, "invalid_target" end
        if not EYEBITE_EFFECTS[action.mode] then return nil, "no_mode" end
        if grid.distance(caster, target) > EYEBITE_RANGE then return nil, "out_of_range" end
        if not sight.can_see(ctx, caster, target) then return nil, "unseen_target" end
        return { kind = "custom", targets = { target }, mode = action.mode }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        local result = saves.roll(ctx, target, "wis", require("rules.spells").casting_of(caster, spell.id).dc,
            { reason = spell.id, source = caster.id, spell = spell.id })
        if result.success then return end
        conditions.add(ctx, target, EYEBITE_EFFECTS[plan.mode], { source = caster.id, spell = spell.id,
            concentration = caster.id })
    end,
}

M.heal = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if grid.distance(caster, target) > HEAL_RANGE then return nil, "out_of_range" end
        return { kind = "custom", targets = { target } }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local target = plan.targets[1]
        damage.heal(ctx, target, 70 + 10 * (slot - spell.level), caster.id, { spell = spell.name })
        for _, name in ipairs(HEAL_CURES) do conditions.remove(ctx, target, name, "healed") end
    end,
}

return M
