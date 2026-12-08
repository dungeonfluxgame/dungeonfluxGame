-- Level 8 effect code (data: data/spells/level8.lua). Statuses are features keyed by the status
-- name (requests-F.md R2); spell defs follow rules/spells/all.lua. Lazy requires keep the core
-- modules' load order unchanged.

local features = require("rules.features")
local conditions = require("rules.conditions")

-- Holy Aura (p. 141): in the 30-ft Emanation, allies have Advantage on saving throws and attacks
-- against them have Disadvantage; a Fiend or Undead that hits one in melee must succeed on a
-- Constitution save or be Blinded until the end of its next turn. Disclosed: the caster's
-- "creatures of your choice" is approximated as the caster's allies.
features.define("holy_aura", {
    name = "Holy Aura", page = 141,
    aura = function(holder)
        local dc = require("rules.spells").casting_of(holder, "holy_aura").dc
        return { range = 30, affects = "allies",
            save_roll = function(ctx, _, _, _, subject)
                if ctx.saver == subject then ctx.advantage[#ctx.advantage + 1] = "holy_aura" end
            end,
            attack_roll = function(ctx, _, _, _, subject)
                if ctx.target == subject and ctx.attacker.info.side ~= subject.info.side then
                    ctx.disadvantage[#ctx.disadvantage + 1] = "holy_aura"
                end
            end,
            attack_hit = function(ctx, holder_view, _, rules_ctx, subject)
                if not ctx.hit or ctx.mode ~= "melee" or ctx.target ~= subject then return end
                local kind = ctx.attacker.stats.creature_type
                if kind ~= "fiend" and kind ~= "undead" then return end
                local result = require("rules.saves").roll(rules_ctx, ctx.attacker, "con", dc,
                    { reason = "holy_aura", source = holder_view.id })
                if not result.success then
                    conditions.add(rules_ctx, ctx.attacker, "blinded", { source = holder_view.id, spell = "holy_aura",
                        ends = conditions.next_turn(ctx.attacker, "turn_end") })
                end
            end,
        }
    end,
})

-- Mind Blank (p. 149): the touched creature has Immunity to Psychic damage. Disclosed: its
-- Charmed immunity needs a condition-immunity hook (requests-level8.md).
features.define("mind_blank", {
    name = "Mind Blank", page = 149,
    damage_taken = function(ctx, owner)
        if ctx.target ~= owner then return end
        for index = #ctx.parts, 1, -1 do
            if ctx.parts[index].type == "psychic" then table.remove(ctx.parts, index) end
        end
    end,
})

local M = {}

-- Power Word Stun (p. 154): a creature with 150 Hit Points or fewer is Stunned and repeats its
-- Constitution save at the end of each of its turns. Disclosed: the Speed 0 branch (above 150
-- Hit Points, until the start of the caster's next turn) waits on a Speed 0 condition
-- (requests-level8.md).
M.power_word_stun = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        if target.health.hp > 150 then return end
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        conditions.add(ctx, target, "stunned", { source = caster.id, spell = spell.id,
            save = { ability = "con", dc = dc, at = "turn_end" } })
    end,
}

return M
