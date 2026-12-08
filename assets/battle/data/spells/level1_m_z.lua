-- Level 1 spells, ids M to Z (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.

return {
    magic_missile = { name = "Magic Missile", level = 1, school = "evocation", page = 146, cast = "action",
        range = 120, darts = 3, damage = { { dice = { 1, 4 }, bonus = 1, type = "force" } }, upcast = { darts = 1 } },
    sanctuary = { name = "Sanctuary", level = 1, school = "abjuration", page = 159, cast = "bonus_action",
        range = 30, any_creature = true, effect = "sanctuary", duration_rounds = 10, ward_save = "wis" },
    shield = { name = "Shield", level = 1, school = "abjuration", page = 161, cast = "reaction",
        trigger = "hit_by_attack", range = "self", effect = "shielded", ac_bonus = 5,
        ends = "start_of_caster_next_turn" },
    shield_of_faith = { name = "Shield of Faith", level = 1, school = "abjuration", page = 162, cast = "bonus_action",
        range = 60, allies = true, concentration = true, duration_rounds = 100, effect = "shield_of_faith", ac_bonus = 2 },
    sleep = { name = "Sleep", level = 1, school = "enchantment", page = 163, cast = "action", range = 60,
        area = { shape = "sphere", size = 5 }, save = { ability = "wis" }, concentration = true, duration_rounds = 10,
        immune_condition = "exhaustion", choose_hostile = true,
        on_fail = { { kind = "condition", condition = "incapacitated", ends = "end_of_target_next_turn",
                      then_save = { condition = "unconscious" }, ends_on_damage = true } } },
    thunderwave = { name = "Thunderwave", level = 1, school = "evocation", page = 169, cast = "action",
        range = "self", area = { shape = "cube", size = 15 }, save = { ability = "con", half = true },
        damage = { { dice = { 2, 8 }, type = "thunder" } }, on_fail = { { kind = "push", ft = 10 } },
        upcast = { dice = 1 } },
}
