-- Cleric, SRD 5.2.1 pp. 36-40 (Cleric Features table p. 36); Life Domain p. 40.

local common = require("data.classes.common")

return {
    id = "cleric", page = 36, hit_die = 8, saves = { "wis", "cha" }, spellcasting = "wis",
    subclass = { id = "life", page = 40 },
    columns = {
        channel_divinity = { 0, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4 },
        -- Divine Spark (p. 37): d8s by level (2d8 at 7, 3d8 at 13, 4d8 at 18).
        divine_spark_dice = { 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 4, 4, 4 },
        -- Blessed Strikes / Improved Blessed Strikes (pp. 37-38): Divine Strike d8s.
        divine_strike_dice = { 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2 },
        slots = common.full_caster_slots,
    },
    features = {
        spellcasting = 1, divine_order = 1, channel_divinity = 2, divine_spark = 2, turn_undead = 2,
        sear_undead = 5, blessed_strikes = 7, divine_intervention = 10, improved_blessed_strikes = 14,
        greater_divine_intervention = 20,
    },
    subclass_features = { disciple_of_life = 3, life_domain_spells = 3, preserve_life = 3, blessed_healer = 6,
        supreme_healing = 17 },
    channel_range_ft = 30,
    blessed_strikes_options = { "divine_strike", "potent_spellcasting" },
    divine_order_options = { "protector", "thaumaturge" },
}
