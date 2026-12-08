-- Level 2 spells, ids A to L (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.

return {
    aid = { name = "Aid", level = 2, school = "abjuration", page = 107, cast = "action", range = 30, targets = 3,
        allies = true, hp_bonus = 5, upcast = { hp = 5 } },
    hold_person = { name = "Hold Person", level = 2, school = "enchantment", page = 141, cast = "action", range = 60,
        creature_types = { "humanoid" }, save = { ability = "wis" }, concentration = true, duration_rounds = 10,
        on_fail = { { kind = "condition", condition = "paralyzed", repeat_save = "end_of_turn" } },
        upcast = { targets = 1 } },
}
