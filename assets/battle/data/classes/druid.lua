-- Druid, SRD 5.2.1 pp. 41-45 (Druid Features table p. 41); Circle of the Land p. 46.

local common = require("data.classes.common")

return {
    id = "druid", page = 41, hit_die = 8, saves = { "int", "wis" }, spellcasting = "wis",
    subclass = { id = "land", page = 46 },
    columns = {
        wild_shape = { 0, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4 },
        -- Beast Shapes table (p. 42): known Beast forms, the highest Challenge Rating and whether a Fly
        -- Speed is allowed.
        known_forms = { 0, 4, 4, 6, 6, 6, 6, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8 },
        beast_max_cr = { 0, 0.25, 0.25, 0.5, 0.5, 0.5, 0.5, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 },
        beast_fly = { false, false, false, false, false, false, false, true, true, true, true, true, true, true,
            true, true, true, true, true, true },
        -- Land's Aid (p. 45): d6s of damage and of healing (3d6 at 10, 4d6 at 14).
        lands_aid_dice = { 0, 0, 2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4 },
        slots = common.full_caster_slots,
    },
    features = {
        spellcasting = 1, druidic = 1, primal_order = 1, wild_shape = 2, wild_companion = 2,
        wild_resurgence = 5, elemental_fury = 7, improved_elemental_fury = 15, beast_spells = 18, archdruid = 20,
    },
    subclass_features = { circle_of_the_land_spells = 3, lands_aid = 3, natural_recovery = 6, natures_ward = 10,
        natures_sanctuary = 14 },
    elemental_fury_options = { "potent_spellcasting", "primal_strike" },
    primal_strike_types = { "cold", "fire", "lightning", "thunder" },
    -- Nature's Ward (p. 45): the Resistance by land type.
    natures_ward = { arid = "fire", polar = "cold", temperate = "lightning", tropical = "poison" },
    lands_aid_radius_ft = 10,
    lands_aid_range_ft = 60,
}
