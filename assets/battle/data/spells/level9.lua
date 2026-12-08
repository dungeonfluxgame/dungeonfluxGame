-- Level 9 spells (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.
-- Not listed (no use in a fight: cast over a minute or an hour): Astral Projection (p. 111),
-- Foresight (p. 134), Imprisonment (p. 142), True Resurrection (p. 170).
-- Effect code without a core kind (rules/spells/level9.lua): Meteor Swarm, Power Word Kill,
-- Power Word Heal, Mass Heal. Gate, Prismatic Wall, Shapechange, Time Stop, True Polymorph and Wish
-- wait on core hooks (artifacts/tmp/battle-splat/requests-level9.md) and are refused until then.
-- True Polymorph's Wisdom save is left out of the data for the same reason: a `save` field would
-- resolve it as a plain save with no transformation.

return {
    gate = { name = "Gate", level = 9, school = "conjuration", page = 135, cast = "action",
        components = { "v", "s", "m" }, duration = "1_minute", range = 60, concentration = true,
        duration_rounds = 10 },
    meteor_swarm = { name = "Meteor Swarm", level = 9, school = "evocation", page = 149, cast = "action",
        components = { "v", "s" }, duration = "instant", range = 5280,
        area = { shape = "sphere", size = 40, origin = "point" }, save = { ability = "dex", half = true },
        damage = { { dice = { 20, 6 }, type = "fire" }, { dice = { 20, 6 }, type = "bludgeoning" } } },
    mass_heal = { name = "Mass Heal", level = 9, school = "abjuration", page = 147, cast = "action",
        components = { "v", "s" }, duration = "instant", range = 60, allies = true },
    power_word_heal = { name = "Power Word Heal", level = 9, school = "enchantment", page = 154, cast = "action",
        components = { "v" }, duration = "instant", range = 60, any_creature = true },
    power_word_kill = { name = "Power Word Kill", level = 9, school = "enchantment", page = 154, cast = "action",
        components = { "v" }, duration = "instant", range = 60, any_creature = true,
        damage = { { dice = { 12, 12 }, type = "psychic" } } },
    prismatic_wall = { name = "Prismatic Wall", level = 9, school = "abjuration", page = 155, cast = "action",
        components = { "v", "s" }, duration = "10_minutes", range = 60, duration_rounds = 100 },
    shapechange = { name = "Shapechange", level = 9, school = "transmutation", page = 161, cast = "action",
        components = { "v", "s", "m" }, duration = "1_hour", range = "self", concentration = true,
        duration_rounds = 600 },
    storm_of_vengeance = { name = "Storm of Vengeance", level = 9, school = "conjuration", page = 165,
        cast = "action", components = { "v", "s" }, duration = "1_minute", range = 5280, concentration = true,
        duration_rounds = 10, area = { shape = "sphere", size = 300, origin = "point" },
        save = { ability = "con" }, damage = { { dice = { 2, 6 }, type = "thunder" } },
        on_fail = { { kind = "condition", condition = "deafened", duration = true } } },
    time_stop = { name = "Time Stop", level = 9, school = "transmutation", page = 169, cast = "action",
        components = { "v" }, duration = "instant", range = "self" },
    true_polymorph = { name = "True Polymorph", level = 9, school = "transmutation", page = 170, cast = "action",
        components = { "v", "s", "m" }, duration = "1_hour", range = 30, concentration = true,
        duration_rounds = 600 },
    weird = { name = "Weird", level = 9, school = "illusion", page = 174, cast = "action",
        components = { "v", "s" }, duration = "1_minute", range = 120, concentration = true, duration_rounds = 10,
        area = { shape = "sphere", size = 30, origin = "point" }, save = { ability = "wis", half = true },
        damage = { { dice = { 10, 10 }, type = "psychic" } }, choose_hostile = true,
        on_fail = { { kind = "condition", condition = "frightened", repeat_save = "end_of_turn" } } },
    wish = { name = "Wish", level = 9, school = "conjuration", page = 175, cast = "action", components = { "v" },
        duration = "instant", range = "self" },
}
