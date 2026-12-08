-- Ranger, SRD 5.2.1 pp. 57-61 (Ranger Features table p. 58); Hunter p. 61.

local common = require("data.classes.common")

return {
    id = "ranger", page = 57, hit_die = 10, saves = { "str", "dex" }, spellcasting = "wis",
    subclass = { id = "hunter", page = 61 },
    columns = {
        favored_enemy = { 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6 },
        attacks_per_action = { 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2 },
        slots = common.half_caster_slots,
    },
    features = {
        spellcasting = 1, favored_enemy = 1, weapon_mastery = 1, deft_explorer = 2, fighting_style = 2,
        extra_attack = 5, roving = 6, expertise = 9, tireless = 10, relentless_hunter = 13, natures_veil = 14,
        precise_hunter = 17, feral_senses = 18, foe_slayer = 20,
    },
    subclass_features = { hunters_lore = 3, hunters_prey = 3, defensive_tactics = 7, superior_hunters_prey = 11,
        superior_hunters_defense = 15 },
    hunters_prey_options = { "colossus_slayer", "horde_breaker" },
    defensive_tactics_options = { "escape_the_horde", "multiattack_defense" },
    colossus_slayer_dice = { 1, 8 },
    foe_slayer_dice = { 1, 10 },
    roving_ft = 10,
    feral_senses_blindsight_ft = 30,
    superior_hunters_prey_ft = 30,
}
