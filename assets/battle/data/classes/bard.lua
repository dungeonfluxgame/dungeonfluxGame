-- Bard, SRD 5.2.1 pp. 31-35 (Bard Features table p. 31); College of Lore p. 35.

local common = require("data.classes.common")

return {
    id = "bard", page = 31, hit_die = 8, saves = { "dex", "cha" }, spellcasting = "cha",
    subclass = { id = "lore", page = 35 },
    columns = {
        bardic_die = { 6, 6, 6, 6, 8, 8, 8, 8, 8, 10, 10, 10, 10, 10, 12, 12, 12, 12, 12, 12 },
        slots = common.full_caster_slots,
    },
    features = {
        bardic_inspiration = 1, spellcasting = 1, expertise = 2, jack_of_all_trades = 2,
        font_of_inspiration = 5, countercharm = 7, magical_secrets = 10, superior_inspiration = 18,
        words_of_creation = 20,
    },
    subclass_features = { bonus_proficiencies = 3, cutting_words = 3, magical_discoveries = 6, peerless_skill = 14 },
    inspiration_range_ft = 60,
    countercharm_range_ft = 30,
    superior_inspiration_floor = 2,
}
