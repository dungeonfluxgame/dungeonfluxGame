-- Level 2 spells, ids M to Z (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.

return {
    misty_step = { name = "Misty Step", level = 2, school = "conjuration", page = 150, cast = "bonus_action",
        range = "self", teleport = 30 },
    scorching_ray = { name = "Scorching Ray", level = 2, school = "evocation", page = 159, cast = "action",
        range = 120, attack = "ranged", rays = 3, damage = { { dice = { 2, 6 }, type = "fire" } }, upcast = { rays = 1 } },
    shatter = { name = "Shatter", level = 2, school = "evocation", page = 161, cast = "action", range = 60,
        area = { shape = "sphere", size = 10 }, save = { ability = "con", half = true },
        damage = { { dice = { 3, 8 }, type = "thunder" } }, upcast = { dice = 1 } },
    spiritual_weapon = { name = "Spiritual Weapon", level = 2, school = "evocation", page = 165, cast = "bonus_action",
        range = 60, concentration = true, duration_rounds = 10, attack = "melee", summon = "spiritual_weapon",
        summon_move = 20, damage = { { dice = { 1, 8 }, type = "force", add_modifier = true } }, upcast = { dice = 1 } },
}
