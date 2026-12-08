-- Level 3 spells, ids A to L (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.

return {
    fireball = { name = "Fireball", level = 3, school = "evocation", page = 131, cast = "action", range = 150,
        area = { shape = "sphere", size = 20 }, save = { ability = "dex", half = true },
        damage = { { dice = { 8, 6 }, type = "fire" } }, upcast = { dice = 1 } },
    lightning_bolt = { name = "Lightning Bolt", level = 3, school = "evocation", page = 144, cast = "action",
        range = "self", area = { shape = "line", size = 100 }, save = { ability = "dex", half = true },
        damage = { { dice = { 8, 6 }, type = "lightning" } }, upcast = { dice = 1 } },
}
