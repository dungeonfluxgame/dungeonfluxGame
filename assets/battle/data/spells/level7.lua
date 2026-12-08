-- Level 7 spells (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.
-- Not listed (no use in a fight): Magnificent Mansion, Mirage Arcane, Regenerate, Resurrection,
-- Sequester, Simulacrum.
-- Entries marked WAITING carry identity only: their mechanics need core hooks not built yet
-- (artifacts/tmp/battle-splat/requests-level7.md, L7-1 ... L7-14). The core refuses them
-- (unsupported_spell) rather than resolve them wrongly. Their SRD numbers are in the comments.

return {
    arcane_sword = { name = "Arcane Sword", level = 7, school = "evocation", page = 110, cast = "action",
        classes = { "bard", "wizard" },
        components = { "v", "s", "m" }, duration = "1_minute", range = 90, concentration = true,
        duration_rounds = 10, attack = "melee", damage = { { dice = { 4, 12 }, type = "force", add_modifier = true } },
        token = { cost = "bonus_action", move = 30 }, custom = true },
        -- The token `arcane_sword` (data/monsters/summons.lua) attacks at the cast and on each command.
    conjure_celestial = { name = "Conjure Celestial", level = 7, school = "conjuration", page = 118, cast = "action",
        classes = { "cleric" },
        components = { "v", "s" }, duration = "10_minutes", range = 90, concentration = true,
        duration_rounds = 100, area = { shape = "cylinder", size = 10, height = 40, origin = "point" },
        save = { ability = "dex", half = true }, damage = { { dice = { 6, 12 }, type = "radiant" } },
        upcast = { dice = 1 }, choose_hostile = true },
        -- Searing Light only. WAITING L7-1: Healing Light (4d12 + mod, +1d12 per level above 7) and
        -- moving the Cylinder 30 ft with bathing on entry or turn end.
    delayed_blast_fireball = { name = "Delayed Blast Fireball", level = 7, school = "evocation", page = 122,
        classes = { "sorcerer", "wizard" },
        cast = "action", components = { "v", "s", "m" }, duration = "1_minute", range = 150,
        concentration = true, duration_rounds = 10 }, -- WAITING L7-3: 12d6 Fire in a 20-ft Sphere at the end
    divine_word = { name = "Divine Word", level = 7, school = "evocation", page = 125, cast = "bonus_action",
        classes = { "cleric" },
        components = { "v" }, duration = "instant", range = 30 }, -- effect code: CHA save, HP thresholds
    etherealness = { name = "Etherealness", level = 7, school = "conjuration", page = 128, cast = "action",
        classes = { "bard", "cleric", "sorcerer", "warlock", "wizard" },
        components = { "v", "s" }, duration = "8_hours", range = "self", duration_rounds = 4800 }, -- WAITING L7-5
    finger_of_death = { name = "Finger of Death", level = 7, school = "necromancy", page = 131, cast = "action",
        classes = { "sorcerer", "warlock", "wizard" },
        components = { "v", "s" }, duration = "instant", range = 60,
        save = { ability = "con", half = true }, damage = { { dice = { 7, 8 }, bonus = 30, type = "necrotic" } },
        -- A Humanoid it kills rises as a Zombie at the start of the caster's next turn (WAITING L7-6).
    },
    fire_storm = { name = "Fire Storm", level = 7, school = "evocation", page = 132, cast = "action",
        classes = { "cleric", "druid", "sorcerer" },
        components = { "v", "s" }, duration = "instant", range = 150 }, -- WAITING L7-7: up to ten 10-ft Cubes, 7d10 Fire
    forcecage = { name = "Forcecage", level = 7, school = "evocation", page = 134, cast = "action",
        classes = { "bard", "warlock", "wizard" },
        components = { "v", "s", "m" }, duration = "1_hour", range = 100, concentration = true,
        duration_rounds = 600 }, -- WAITING L7-8: a 20-ft cage or 10-ft box; Charisma save to teleport out
    plane_shift = { name = "Plane Shift", level = 7, school = "conjuration", page = 153, cast = "action",
        classes = { "cleric", "druid", "sorcerer", "warlock", "wizard" },
        components = { "v", "s", "m" }, duration = "instant", range = "touch" }, -- WAITING L7-9
    prismatic_spray = { name = "Prismatic Spray", level = 7, school = "evocation", page = 154, cast = "action",
        classes = { "bard", "sorcerer", "wizard" },
        components = { "v", "s" }, duration = "instant", range = "self" }, -- WAITING L7-10: 60-ft Cone, 1d8 rays
    project_image = { name = "Project Image", level = 7, school = "illusion", page = 156, cast = "action",
        classes = { "bard", "wizard" },
        components = { "v", "s", "m" }, duration = "1_day", range = 2640000, concentration = true,
        duration_rounds = 14400 }, -- WAITING L7-11: 500 miles; the copy vanishes when it takes damage
    reverse_gravity = { name = "Reverse Gravity", level = 7, school = "transmutation", page = 159, cast = "action",
        classes = { "druid", "sorcerer", "wizard" },
        components = { "v", "s", "m" }, duration = "1_minute", range = 100, concentration = true,
        duration_rounds = 10 }, -- WAITING L7-12: 50-ft radius, 100-ft high Cylinder; creatures fall upward
    symbol = { name = "Symbol", level = 7, school = "abjuration", page = 167, cast = "minute",
        classes = { "bard", "cleric", "druid", "wizard" },
        components = { "v", "s", "m" }, duration = "until_dispelled", range = "touch" }, -- WAITING L7-13
    teleport = { name = "Teleport", level = 7, school = "conjuration", page = 168, cast = "action",
        classes = { "bard", "sorcerer", "wizard" },
        components = { "v" }, duration = "instant", range = 10 }, -- WAITING L7-14: familiarity table, 3d10 Force mishap
}
