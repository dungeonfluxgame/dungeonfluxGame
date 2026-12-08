-- Wizard features (SRD 5.2.1 pp. 77-79) and the Evoker subclass (p. 82). Numbers come from
-- data/classes/wizard.lua. Spellcasting is read by the core (rules/stats.lua) and is not defined here.
--
-- Done here: Arcane Recovery (a short rest, out of the fight: a feature action with the slot levels
-- to recover); Sculpt Spells and Overchannel (cast_options, with Overchannel's necrotic cost in
-- spell_resolved); Empowered Evocation (cast_options and spell_damage); Spell Mastery and Signature
-- Spells (build marks the chosen spells' free casts). Potent Cantrip is in the core's spell resolution
-- (rules/spells.lua, E's). The rest are named entries: sheet numbers or out-of-fight choices.
-- Open core requests (Sculpt Spells' area check, Overchannel's Immunity, Potent Cantrip through a hook):
-- artifacts/tmp/battle-splat/requests-wizard.md.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local dice = require("rules.dice")
local wizard = require("data.classes.wizard")
local spell_data = require("data.spells")

-- Arcane Recovery (p. 78): when a Short Rest ends, recover expended spell slots whose combined level
-- is at most half the Wizard level (round up), none of level 6 or higher. Once per Long Rest.
-- Action: { kind = "feature", feature = "arcane_recovery", slots = { level, ... } }, one entry per
-- slot regained.
features.define("arcane_recovery", {
    name = "Arcane Recovery", page = 78,
    uses = function() return { max = 1, recharge = "long" } end,
    apply = function(view, action, _, rules_ctx)
        local casting = view.stats.spellcasting
        if not casting then return false, "no_spellcasting" end
        if features.left(view, "arcane_recovery") <= 0 then return false, "no_uses" end
        local slots = action.slots or {}
        if #slots == 0 then return false, "no_slots" end
        local budget = math.ceil(view.stats.level / 2)
        local regain, total = {}, 0
        for _, level in ipairs(slots) do
            if math.type(level) ~= "integer" or level < 1 or level > wizard.arcane_recovery_max_slot then
                return false, "slot_level"
            end
            regain[level] = (regain[level] or 0) + 1
            if (view.res.slots[level] or 0) + regain[level] > (casting.slots_max[level] or 0) then
                return false, "slot_not_expended"
            end
            total = total + level
        end
        if total > budget then return false, "over_budget" end
        for level, count in pairs(regain) do view.res.slots[level] = view.res.slots[level] + count end
        features.spend(view, "arcane_recovery")
        state.put(view, "res")
        state.emit(rules_ctx, "arcane_recovery", { who = view.id, total = total, budget = budget })
        return true
    end,
})

-- Ritual Adept (p. 78): a Ritual spell in the spellbook is cast without a slot. Out of the fight.
features.define("ritual_adept", { name = "Ritual Adept", page = 78 })

-- Scholar (p. 78): Expertise in one skill the Wizard is proficient in; in the sheet's expertise.
features.define("scholar", { name = "Scholar", page = 78 })

-- Memorize Spell (p. 79): after a Short Rest, swap one prepared spell. Out of the fight.
features.define("memorize_spell", { name = "Memorize Spell", page = 79 })

-- Spell Mastery (p. 79): the chosen level 1 and level 2 spells with an action casting time are cast
-- at their lowest level, with no slot and no use limit. Build marks their by_spell entries `at_will`
-- (spellcasting.free_pool in rules/spells.lua reads it). A spell not in the spellbook is skipped.
features.define("spell_mastery", {
    name = "Spell Mastery", page = 79,
    build = function(stats, params)
        local casting = stats.spellcasting
        if type(params) ~= "table" or not casting then return end
        for _, id in ipairs(params.spells or {}) do
            local own, spell = casting.by_spell[id], spell_data[id]
            if own and spell and (spell.level == 1 or spell.level == 2) and spell.cast == "action" then
                own.at_will = true
            end
        end
    end,
})

-- Signature Spells (p. 79): two level 3 spells in the spellbook, each cast once at level 3 with no
-- slot until a Short or Long Rest. Each spell has its own one-use pool `signature_spells_<spell>`
-- (recharge short): build points the spell's free cast at it and defines the pool. The pool's
-- record is made when the combatant's uses start (features.starting_uses).
features.define("signature_spells", {
    name = "Signature Spells", page = 79,
    build = function(stats, params)
        local casting = stats.spellcasting
        if type(params) ~= "table" or not casting then return end
        for _, id in ipairs(params.spells or {}) do
            local own, spell = casting.by_spell[id], spell_data[id]
            if own and spell and spell.level == 3 then
                local pool = "signature_spells_" .. id
                own.free_use = pool
                features.define(pool, {
                    name = spell.name, page = 79,
                    uses = function() return { max = 1, recharge = "short" } end,
                })
                stats.features[pool] = true
            end
        end
    end,
})

-- Evocation Savant (Evoker p. 82): two Evocation spells into the spellbook for free. Out of the fight.
features.define("evocation_savant", { name = "Evocation Savant", page = 82 })

-- Potent Cantrip (Evoker p. 82): in rules/spells.lua (save_against and spell_attack): a cantrip's
-- missed attack or successful save deals half its damage. Read there from stats.features.
features.define("potent_cantrip", { name = "Potent Cantrip", page = 82 })

-- Sculpt Spells (Evoker p. 82): an Evocation spell's chosen creatures succeed on their saves, so they
-- take no damage from a spell that halves damage on a success. The cast names them as
-- `action.sculpt` (a list of creature ids, at most 1 + the spell's level); they go into the cast's
-- `careful` set. Disclosed: the choice is not checked against the spell's area or what the caster
-- sees (requests-wizard.md R1).
features.define("sculpt_spells", {
    name = "Sculpt Spells", page = 82,
    cast_options = function(ctx, me)
        local chosen = ctx.action.sculpt
        if ctx.caster.id ~= me.id or chosen == nil then return end
        if ctx.spell_data.school ~= "evocation" then ctx.refuse = "sculpt_not_evocation" return end
        if type(chosen) ~= "table" then ctx.refuse = "bad_sculpt" return end
        if #chosen > 1 + ctx.spell_data.level then ctx.refuse = "too_many_sculpted" return end
        for _, id in ipairs(chosen) do
            if type(id) ~= "string" then ctx.refuse = "bad_sculpt" return end
        end
        for _, id in ipairs(chosen) do ctx.careful[id] = true end
        ctx.notes[#ctx.notes + 1] = "sculpt_spells"
    end,
})

-- Empowered Evocation (Evoker p. 82, level 10): a Wizard Evocation spell may add the caster's
-- Intelligence modifier to one of its damage rolls. The cast asks for it with `action.empowered`;
-- the first damage roll of that cast takes the bonus (spell_damage runs once per roll).
features.define("empowered_evocation", {
    name = "Empowered Evocation", page = 82,
    cast_options = function(ctx, me)
        if ctx.caster.id ~= me.id or ctx.action.empowered ~= true then return end
        if ctx.spell_data.school ~= "evocation" then ctx.refuse = "empowered_not_evocation" return end
        ctx.data.empowered_evocation = true
    end,
    spell_damage = function(ctx, me, _, rules_ctx)
        local data = ctx.mods.data
        if ctx.caster.id ~= me.id or not data or not data.empowered_evocation then return end
        local part = ctx.rolled[1]
        if not part then return end
        data.empowered_evocation = nil
        local bonus = util.modifier(me.stats.abilities.int)
        part.bonus = (part.bonus or 0) + bonus
        part.total = part.total + bonus
        state.emit(rules_ctx, "empowered_evocation", { who = me.id, spell = ctx.spell, bonus = bonus })
    end,
})

-- Overchannel (Evoker p. 82, level 14): a Wizard spell of slot level 1-5 that deals damage deals its
-- maximum damage (`action.max_damage`). The first use before a Long Rest costs nothing; each further
-- use costs necrotic damage of (uses so far + 1) d12 per slot level, after the spell, ignoring
-- Resistance. Uses are counted on the record `overchannel` (recharge long): left = OVERCHANNEL_COUNT
-- minus the uses taken. Disclosed: the necrotic damage does not ignore Immunity (requests-wizard.md R2).
local OVERCHANNEL_COUNT = 99

features.define("overchannel", {
    name = "Overchannel", page = 82,
    uses = function() return { max = OVERCHANNEL_COUNT, recharge = "long" } end,
    cast_options = function(ctx, me)
        if ctx.caster.id ~= me.id or ctx.action.max_damage ~= true then return end
        local slot = ctx.slot
        if slot < 1 or slot > wizard.overchannel.max_slot or not ctx.spell_data.damage then
            ctx.refuse = "overchannel_spell"
            return
        end
        if features.left(me, "overchannel") <= 0 then ctx.refuse = "no_uses" return end
        local taken = OVERCHANNEL_COUNT - features.left(me, "overchannel")
        local cost = nil
        if taken >= 1 then
            cost = { dice = { (taken + 1) * slot, wizard.overchannel.die[2] }, type = "necrotic" }
        end
        ctx.max_damage = true
        ctx.notes[#ctx.notes + 1] = "overchannel"
        ctx.data.overchannel = { cost = cost }
        ctx.commit[#ctx.commit + 1] = function() features.spend(me, "overchannel") end
    end,
    spell_resolved = function(ctx, me, _, rules_ctx)
        if ctx.caster.id ~= me.id then return end
        local overchannel = ctx.mods.data.overchannel
        if not overchannel or not overchannel.cost then return end
        local rolled = dice.parts(me, "damage", { overchannel.cost }, 1)
        state.emit(rules_ctx, "overchannel", { who = me.id, spell = ctx.spell, slot = ctx.slot,
            dice = overchannel.cost.dice })
        require("rules.damage").apply(rules_ctx, me, rolled, { source = me.id, cause = "overchannel",
            spell = ctx.spell })
    end,
    damage_taken = function(ctx, me)
        if ctx.target.id ~= me.id or ctx.cause ~= "overchannel" then return end
        ctx.ignore_resistance[#ctx.ignore_resistance + 1] = "necrotic"
    end,
})
