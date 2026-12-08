-- Wizard features (SRD 5.2.1 pp. 77-79) and the Evoker subclass (p. 82). Numbers come from
-- data/classes/wizard.lua. Spellcasting is read by the core (rules/stats.lua) and is not defined here.
--
-- Done here: Arcane Recovery (a short rest, out of the fight: a feature action with the slot levels
-- to recover). Potent Cantrip is in the core's spell resolution (rules/spells.lua, E's). The rest are
-- named entries: sheet numbers or out-of-fight choices. Sculpt Spells, Empowered Evocation,
-- Overchannel, Spell Mastery and Signature Spells need core capabilities; see
-- artifacts/tmp/battle-splat/requests-wizard.md. Their ids are defined so the sheet shows them.

local features = require("rules.features")
local state = require("rules.state")
local wizard = require("data.classes.wizard")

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

-- Spell Mastery (p. 79): needs an at-will free cast of two chosen spells at their lowest level
-- (requests-wizard.md R3).
features.define("spell_mastery", { name = "Spell Mastery", page = 79 })

-- Signature Spells (p. 79): needs a free cast pool per chosen spell (requests-wizard.md R4).
features.define("signature_spells", { name = "Signature Spells", page = 79 })

-- Evocation Savant (Evoker p. 82): two Evocation spells into the spellbook for free. Out of the fight.
features.define("evocation_savant", { name = "Evocation Savant", page = 82 })

-- Potent Cantrip (Evoker p. 82): in rules/spells.lua (save_against and spell_attack): a cantrip's
-- missed attack or successful save deals half its damage. Read there from stats.features.
features.define("potent_cantrip", { name = "Potent Cantrip", page = 82 })

-- Sculpt Spells (Evoker p. 82): needs the chosen creatures of the evocation's area (requests-wizard.md R1).
features.define("sculpt_spells", { name = "Sculpt Spells", page = 82 })

-- Empowered Evocation (Evoker p. 82): needs a damage-roll hook for spells (requests-wizard.md R2).
features.define("empowered_evocation", { name = "Empowered Evocation", page = 82 })

-- Overchannel (Evoker p. 82): needs max damage and the necrotic repeat cost on a spell cast
-- (requests-wizard.md R2).
features.define("overchannel", { name = "Overchannel", page = 82 })
