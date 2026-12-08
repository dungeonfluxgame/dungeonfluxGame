-- Level 3 spells, ids M to Z (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.

return {
    spirit_guardians = { name = "Spirit Guardians", level = 3, school = "conjuration", page = 164, cast = "action",
        range = "self", area = { shape = "emanation", size = 15 }, concentration = true, duration_rounds = 100,
        effect = "spirit_guardians", save = { ability = "wis", half = true },
        damage = { { dice = { 3, 8 }, type = "radiant" } }, upcast = { dice = 1 } },
}
