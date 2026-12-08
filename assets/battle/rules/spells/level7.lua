-- Level 7 effects that data alone cannot express (data: data/spells/level7.lua). Spell defs follow
-- rules/spells/all.lua. Divine Word is live; the other fight spells wait on the hooks in
-- artifacts/tmp/battle-splat/requests-level7.md (L7-1 ... L7-14).

local state = require("rules.state")
local conditions = require("rules.conditions")
local damage = require("rules.damage")

-- Divine Word (p. 125): each creature of the caster's choice in range that it can see makes a
-- Charisma save; on a failure, a creature with 50 Hit Points or fewer suffers the effect for its
-- current Hit Points. Disclosed gap: the Celestial, Elemental, Fey and Fiend banishment to its plane
-- for 24 hours is not modelled yet (requests-level7.md, L7-4).
local DIVINE_WORD_EFFECTS = {
    { max_hp = 20, die = true },
    { max_hp = 30, conditions = { "blinded", "deafened", "stunned" }, rounds = 600 },
    { max_hp = 40, conditions = { "blinded", "deafened" }, rounds = 100 },
    { max_hp = 50, conditions = { "deafened" }, rounds = 10 },
}

-- An end at the start of the caster's turn `rounds` turns from now (the shape of rules/spells.lua
-- duration_ends, which is local to that module).
local function ends_after(caster, rounds)
    return { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + rounds }
end

local function divine_word_effect(hp)
    for _, tier in ipairs(DIVINE_WORD_EFFECTS) do
        if hp <= tier.max_hp then return tier end
    end
    return nil
end

local M = {}

M.divine_word = {
    plan = function(ctx, caster, spell, _, action)
        local spells = require("rules.spells")
        local ids = action.targets or (action.target and { action.target }) or {}
        if #ids == 0 then return nil, "no_target" end
        local targets, seen = {}, {}
        for _, id in ipairs(ids) do
            if seen[id] then return nil, "repeated_target" end
            seen[id] = true
            local view = state.get(ctx, id)
            local ok, reason = spells.valid_target(ctx, caster, spell, view)
            if not ok then return nil, reason end
            targets[#targets + 1] = view
        end
        return { kind = "custom", targets = targets }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        for _, target in ipairs(plan.targets) do
            local save = spells.spell_save(ctx, caster, target, spell.id, "cha")
            local effect = not save.success and divine_word_effect(target.health.hp) or nil
            if effect and effect.die then
                damage.die(ctx, target, spell.id)
            elseif effect then
                for _, name in ipairs(effect.conditions) do
                    conditions.add(ctx, target, name, { source = caster.id, spell = spell.id,
                        ends = ends_after(caster, effect.rounds) })
                end
            end
        end
    end,
}

return M
