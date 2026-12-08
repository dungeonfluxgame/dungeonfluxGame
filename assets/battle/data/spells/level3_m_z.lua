-- Level 3 spells, ids M to Z (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.
-- Effect code: rules/spells/level3_m_z.lua. Tests: rules/tests/spells/level3_m_z_test.lua.
--
-- Not listed (no use in a fight): Magic Circle (p. 145, 1 minute), Major Image (p. 147, an illusion
-- that deals no damage and causes no condition), Meld into Stone (p. 148), Nondetection (p. 151),
-- Phantom Steed (p. 152, 1 minute), Remove Curse (p. 158), Sending (p. 161), Speak with Dead
-- (p. 164), Speak with Plants (p. 164, terrain edits the engine does not model), Tiny Hut (p. 169,
-- 1 minute), Tongues (p. 169), Water Breathing (p. 173), Water Walk (p. 173).
--
-- Gaps until the core lands the requests in artifacts/tmp/battle-splat/requests-level3_m_z.md:
-- Plant Growth has no `area` here (a sphere without `save` would crash rules/spells.lua RESOLVE.area);
-- Revivify, Protection from Energy and Plant Growth have no kind yet and refuse to be cast.

return {
    mass_healing_word = { name = "Mass Healing Word", level = 3, school = "abjuration", page = 148,
        classes = { "bard", "cleric" },
        cast = "bonus_action", components = { "v" }, duration = "instant", range = 60,
        allies = true, targets = 6, heal = { dice = { 2, 4 }, add_modifier = true }, upcast = { dice = 1 } },
    revivify = { name = "Revivify", level = 3, school = "necromancy", page = 159, cast = "action",
        classes = { "cleric", "druid", "paladin", "ranger" },
        components = { "v", "s", "m" }, duration = "instant", range = "touch" },
    slow = { name = "Slow", level = 3, school = "transmutation", page = 163, cast = "action",
        classes = { "bard", "sorcerer", "wizard" },
        components = { "v", "s", "m" }, duration = "1_minute", range = 120, concentration = true, duration_rounds = 10,
        save = { ability = "wis" }, area = { shape = "cube", size = 40, origin = "point" } },
    sleet_storm = { name = "Sleet Storm", level = 3, school = "conjuration", page = 163, cast = "action",
        classes = { "druid", "sorcerer", "wizard" },
        components = { "v", "s", "m" }, duration = "1_minute", range = 150, concentration = true, duration_rounds = 10,
        area = { shape = "cylinder", size = 20, height = 40, origin = "point" } },
    spirit_guardians = { name = "Spirit Guardians", level = 3, school = "conjuration", page = 164, cast = "action",
        classes = { "cleric" },
        components = { "v", "s", "m" }, duration = "10_minutes", range = "self", concentration = true,
        duration_rounds = 100, effect = "spirit_guardians", save = { ability = "wis", half = true },
        area = { shape = "emanation", size = 15, origin = "self" },
        damage = { { dice = { 3, 8 }, type = "radiant" } }, upcast = { dice = 1 } },
    stinking_cloud = { name = "Stinking Cloud", level = 3, school = "conjuration", page = 165, cast = "action",
        classes = { "bard", "sorcerer", "wizard" },
        components = { "v", "s", "m" }, duration = "1_minute", range = 90, concentration = true, duration_rounds = 10,
        save = { ability = "con" }, area = { shape = "sphere", size = 20, origin = "point" } },
    vampiric_touch = { name = "Vampiric Touch", level = 3, school = "necromancy", page = 171, cast = "action",
        classes = { "sorcerer", "warlock", "wizard" },
        components = { "v", "s" }, duration = "1_minute", range = "touch", concentration = true, duration_rounds = 10,
        attack = "melee", damage = { { dice = { 3, 6 }, type = "necrotic" } }, upcast = { dice = 1 } },
    wind_wall = { name = "Wind Wall", level = 3, school = "evocation", page = 174, cast = "action",
        classes = { "druid", "ranger" },
        components = { "v", "s", "m" }, duration = "1_minute", range = 120, concentration = true, duration_rounds = 10,
        save = { ability = "str", half = true }, damage = { { dice = { 4, 8 }, type = "bludgeoning" } },
        area = { shape = "line", size = 50, width = 5, origin = "point" } },
    protection_from_energy = { name = "Protection from Energy", level = 3, school = "abjuration", page = 157,
        classes = { "cleric", "druid", "ranger", "sorcerer", "wizard" },
        cast = "action", components = { "v", "s" }, duration = "1_hour", range = "touch", concentration = true,
        duration_rounds = 600, allies = true, damage_types = { "acid", "cold", "fire", "lightning", "thunder" } },
    plant_growth = { name = "Plant Growth", level = 3, school = "transmutation", page = 153, cast = "action",
        classes = { "bard", "druid", "ranger" },
        components = { "v", "s" }, duration = "instant", range = 150,
        area = { shape = "sphere", size = 100, origin = "point" } },
}
