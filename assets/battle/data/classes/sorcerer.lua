-- Sorcerer, SRD 5.2.1 pp. 64-69 (Sorcerer Features table p. 65); Metamagic Options pp. 66-67;
-- Draconic Sorcery pp. 69-70. Numbers by level are columns; feature ids are the sheet's keys.

local common = require("data.classes.common")

return {
    id = "sorcerer", page = 64, hit_die = 6, saves = { "con", "cha" }, spellcasting = "cha",
    subclass = { id = "draconic", page = 69 },
    columns = {
        sorcery_points = { 0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20 },
        metamagic_known = { 0, 2, 2, 2, 2, 2, 2, 2, 2, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 6 },
        slots = common.full_caster_slots,
    },
    features = {
        spellcasting = 1, innate_sorcery = 1, font_of_magic = 2, metamagic = 2, sorcerous_restoration = 5,
        sorcery_incarnate = 7, arcane_apotheosis = 20,
    },
    subclass_features = { draconic_resilience = 3, draconic_spells = 3, elemental_affinity = 6, dragon_wings = 14,
        dragon_companion = 18 },
    -- Innate Sorcery (p. 65): 2 uses per Long Rest, 1 minute (10 rounds) per use.
    innate_sorcery_uses = 2,
    innate_sorcery_turns = 10,
    -- Sorcery Incarnate (p. 66): Innate Sorcery without a use costs 2 Sorcery Points.
    sorcery_incarnate_cost = 2,
    -- Creating Spell Slots (p. 66): slot level -> { Sorcery Point cost, minimum Sorcerer level }.
    create_slot = { { cost = 2, level = 2 }, { cost = 3, level = 3 }, { cost = 5, level = 5 },
        { cost = 6, level = 7 }, { cost = 7, level = 9 } },
    -- Metamagic Options (pp. 66-67) by feature id: Sorcery Point cost; `stacks` options do not count
    -- against the one-option-per-spell limit (Empowered Spell, Seeking Spell).
    metamagic = {
        careful_spell = { cost = 1 }, distant_spell = { cost = 1 }, empowered_spell = { cost = 1, stacks = true },
        extended_spell = { cost = 1 }, heightened_spell = { cost = 2 }, quickened_spell = { cost = 2 },
        seeking_spell = { cost = 1, stacks = true }, subtle_spell = { cost = 1 }, transmuted_spell = { cost = 1 },
        twinned_spell = { cost = 1 },
    },
    transmuted_types = { "acid", "cold", "fire", "lightning", "poison", "thunder" },
    -- Draconic Sorcery (p. 69): Draconic Resilience gives 3 Hit Points at level 3 and 1 more per level.
    draconic_resilience = { hp_first = 3, ac_base = 10 },
    -- Draconic Spells (p. 70): always prepared from the Sorcerer level shown.
    draconic_spells = {
        { level = 3, spells = { "alter_self", "chromatic_orb", "command", "dragons_breath" } },
        { level = 5, spells = { "fear", "fly" } },
        { level = 7, spells = { "arcane_eye", "charm_monster" } },
        { level = 9, spells = { "legend_lore", "summon_dragon" } },
    },
    elemental_affinity_types = { "acid", "cold", "fire", "lightning", "poison" },
    -- Dragon Wings (p. 70): Fly Speed 60 ft for 1 hour; a use is restored for 3 Sorcery Points.
    dragon_wings = { fly_ft = 60, restore_cost = 3, turns = 600 },
}
