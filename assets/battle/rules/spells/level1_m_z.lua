-- Effect code for the level 1 spells M to Z (data: data/spells/level1_m_z.lua). Most resolve through
-- the core's kinds (darts, attack, save, area, buff, Shield's reaction); this file holds what the data
-- cannot say. Mage Armor sets a base AC formula; Searing Smite's status runs at the start of the
-- target's turns. Mage Armor does not end when the target dons armor (see requests-level1_m_z.md).

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local grid = require("rules.grid")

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

-- Searing Smite (p. 160): at the start of each of the target's turns it takes 1d6 Fire damage and then
-- makes a Constitution save (DC from the caster); a success ends the spell. Each instance keeps its own
-- damage parts (the upcast dice) and its caster.
features.define("searing_smite", {
    name = "Searing Smite", page = 160,
    turn_start = function(owner, status, rules_ctx)
        for _, instance in ipairs(status.instances) do
            local caster = state.get(rules_ctx, instance.source)
            if caster then
                damage.apply(rules_ctx, owner, dice.parts(caster, "damage", instance.parts, 1),
                    { source = caster.id, cause = "spell", spell = "searing_smite" })
                local save = require("rules.spells").spell_save(rules_ctx, caster, owner, "searing_smite", "con")
                if save.success then
                    conditions.remove(rules_ctx, owner, "searing_smite", "saved", function(candidate)
                        return candidate == instance
                    end)
                end
            end
        end
    end,
})

-- Searing Smite: a Bonus Action right after the caster's melee hit on `target` (the smite window, which
-- the cast takes from the hit). The hit's extra 1d6 Fire is dealt now; the status carries the turn damage.
local M = {}

M.searing_smite = {
    target = "creatures",
    plan = function(ctx, caster, _, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or target.info.side == caster.info.side then
            return nil, "invalid_target"
        end
        return { kind = "custom", targets = { target } }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local parts = spells.damage_parts(caster, spell, slot)
        spells.deal(ctx, caster, target, spell.id, parts, { slot = slot })
        if target.conditions.dead then return end
        conditions.add(ctx, target, "searing_smite", { source = caster.id, spell = spell.id, parts = parts,
            ends = spells.duration_ends(caster, require("rules.spells").rounds_of(ctx, spell)) })
    end,
}

-- Mage Armor (p. 145): a willing creature touched has base AC 13 + Dexterity while it wears no armor
-- (the base_ac formula: a Shield still adds its +2). The spell lasts 8 hours.
local TOUCH_FT = 5

M.mage_armor = {
    target = "creatures",
    plan = function(ctx, caster, _, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if target.info.side ~= caster.info.side then return nil, "not_an_ally" end
        if grid.distance(caster, target) > TOUCH_FT then return nil, "out_of_range" end
        return { kind = "custom", targets = { target } }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        conditions.add(ctx, plan.targets[1], "mage_armor", { source = caster.id, spell = spell.id,
            base_ac = { base = 13, ability = "dex", unarmored = true },
            ends = spells.duration_ends(caster, require("rules.spells").rounds_of(ctx, spell)) })
    end,
}

return M
