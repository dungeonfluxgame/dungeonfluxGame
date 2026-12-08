-- Wizard, SRD 5.2.1 pp. 77-82 (Wizard Features table p. 77); Evoker p. 82.

local common = require("data.classes.common")

return {
    id = "wizard", page = 77, hit_die = 6, saves = { "int", "wis" }, spellcasting = "int",
    subclass = { id = "evoker", page = 82 },
    columns = {
        slots = common.full_caster_slots,
    },
    features = {
        spellcasting = 1, ritual_adept = 1, arcane_recovery = 1, scholar = 2, memorize_spell = 5,
        spell_mastery = 18, signature_spells = 20,
    },
    subclass_features = { evocation_savant = 3, potent_cantrip = 3, sculpt_spells = 6, empowered_evocation = 10,
        overchannel = 14 },
    arcane_recovery_max_slot = 5,
    overchannel = { max_slot = 5, die = { 2, 12 } },
}
