-- Warlock, SRD 5.2.1 pp. 70-76 (Warlock Features table p. 71); Eldritch Invocation Options
-- pp. 72-74; Fiend Patron p. 76.

local common = require("data.classes.common")

return {
    id = "warlock", page = 70, hit_die = 8, saves = { "wis", "cha" }, spellcasting = "cha",
    subclass = { id = "fiend", page = 76 },
    columns = {
        invocations = { 1, 3, 3, 3, 5, 5, 6, 6, 7, 7, 7, 8, 8, 8, 9, 9, 9, 10, 10, 10 },
        pact_slots = common.pact_slots,
    },
    features = {
        eldritch_invocations = 1, pact_magic = 1, magical_cunning = 2, contact_patron = 9, mystic_arcanum = 11,
        eldritch_master = 20,
    },
    subclass_features = { dark_ones_blessing = 3, fiend_spells = 3, dark_ones_own_luck = 6, fiendish_resilience = 10,
        hurl_through_hell = 14 },
    -- Invocation prerequisites (pp. 72-74): Warlock level and other invocation.
    invocations = {
        agonizing_blast = { level = 2 }, armor_of_shadows = { level = 1 }, ascendant_step = { level = 5 },
        devils_sight = { level = 2 }, devouring_blade = { level = 12, requires = "thirsting_blade" },
        eldritch_mind = { level = 1 }, eldritch_smite = { level = 5, requires = "pact_of_the_blade" },
        eldritch_spear = { level = 2 }, fiendish_vigor = { level = 2 }, gaze_of_two_minds = { level = 5 },
        gift_of_the_depths = { level = 5 }, gift_of_the_protectors = { level = 9, requires = "pact_of_the_tome" },
        investment_of_the_chain_master = { level = 5, requires = "pact_of_the_chain" },
        lessons_of_the_first_ones = { level = 2 }, lifedrinker = { level = 9, requires = "pact_of_the_blade" },
        mask_of_many_faces = { level = 2 }, master_of_myriad_forms = { level = 5 }, misty_visions = { level = 2 },
        one_with_shadows = { level = 5 }, otherworldly_leap = { level = 2 }, pact_of_the_blade = { level = 1 },
        pact_of_the_chain = { level = 1 }, pact_of_the_tome = { level = 1 }, repelling_blast = { level = 2 },
        thirsting_blade = { level = 5, requires = "pact_of_the_blade" }, visions_of_distant_realms = { level = 9 },
        whispers_of_the_grave = { level = 7 }, witch_sight = { level = 15 },
    },
    pact_weapon_types = { "necrotic", "psychic", "radiant" },
    repelling_blast_ft = 10,
    eldritch_spear_ft_per_level = 30,
    devils_sight_ft = 120,
    dark_ones_blessing_ft = 10,
    hurl_through_hell = { dice = { 8, 10 }, type = "psychic" },
    dark_ones_own_luck_dice = { 1, 10 },
}
