-- Paladin, SRD 5.2.1 pp. 53-56 (Paladin Features table p. 53); Oath of Devotion p. 56.

local common = require("data.classes.common")

return {
    id = "paladin", page = 53, hit_die = 10, saves = { "wis", "cha" }, spellcasting = "cha",
    subclass = { id = "devotion", page = 56 },
    columns = {
        channel_divinity = { 0, 0, 2, 2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3 },
        attacks_per_action = { 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2 },
        aura_ft = { 0, 0, 0, 0, 0, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 30, 30, 30 },
        slots = common.half_caster_slots,
    },
    features = {
        lay_on_hands = 1, spellcasting = 1, weapon_mastery = 1, fighting_style = 2, paladins_smite = 2,
        channel_divinity = 3, divine_sense = 3, extra_attack = 5, faithful_steed = 5, aura_of_protection = 6,
        abjure_foes = 9, aura_of_courage = 10, radiant_strikes = 11, restoring_touch = 14, aura_expansion = 18,
    },
    subclass_features = { oath_of_devotion_spells = 3, sacred_weapon = 3, aura_of_devotion = 7,
        smite_of_protection = 15, holy_nimbus = 20 },
    lay_on_hands_per_level = 5,
    lay_on_hands_condition_cost = 5,
    restoring_touch_conditions = { "blinded", "charmed", "deafened", "frightened", "paralyzed", "stunned" },
    abjure_foes_range_ft = 60,
    holy_nimbus_restore_level = 5,
    radiant_strikes_dice = { 1, 8 },
}
