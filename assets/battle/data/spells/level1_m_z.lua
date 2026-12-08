-- Level 1 spells, ids M to Z (SRD 5.2.1 "Spell Descriptions", pp. 107-175). Fields: data/spells.lua.
-- Not listed (no use in a fight): Purify Food and Drink (a ritual cleanser), Silent Image (an image
-- with no rule the engine resolves), Speak with Animals (conversation), Unseen Servant (a helper
-- that cannot attack).
-- Pending (no effect code yet; see artifacts/tmp/battle-splat/requests-level1_m_z.md): Mage Armor
-- (base AC) and Searing Smite (its after-hit cast and turn-start damage).

return {
    mage_armor = { name = "Mage Armor", level = 1, school = "abjuration", page = 145, cast = "action",
        components = { "v", "s", "m" }, duration = "8_hours", range = "touch", duration_rounds = 4800 },
    magic_missile = { name = "Magic Missile", level = 1, school = "evocation", page = 146, cast = "action",
        components = { "v", "s" }, duration = "instant",
        range = 120, darts = 3, damage = { { dice = { 1, 4 }, bonus = 1, type = "force" } }, upcast = { darts = 1 } },
    protection_from_evil_and_good = { name = "Protection from Evil and Good", level = 1, school = "abjuration",
        page = 157, cast = "action", components = { "v", "s", "m" }, duration = "10_minutes", range = "touch",
        allies = true, concentration = true, duration_rounds = 100, effect = "protection_from_evil_and_good" },
    ray_of_sickness = { name = "Ray of Sickness", level = 1, school = "necromancy", page = 158, cast = "action",
        components = { "v", "s" }, duration = "instant", range = 60, attack = "ranged",
        damage = { { dice = { 2, 8 }, type = "poison" } }, upcast = { dice = 1 },
        on_hit = { { kind = "condition", condition = "poisoned", ends = "end_of_caster_next_turn" } } },
    sanctuary = { name = "Sanctuary", level = 1, school = "abjuration", page = 159, cast = "bonus_action",
        components = { "v", "s", "m" }, duration = "1_minute",
        range = 30, any_creature = true, effect = "sanctuary", duration_rounds = 10, ward_save = "wis" },
    searing_smite = { name = "Searing Smite", level = 1, school = "evocation", page = 160, cast = "bonus_action",
        components = { "v" }, duration = "1_minute", range = "self", duration_rounds = 10,
        damage = { { dice = { 1, 6 }, type = "fire" } }, upcast = { dice = 1 }, after_hit = true },
    shield = { name = "Shield", level = 1, school = "abjuration", page = 161, cast = "reaction",
        components = { "v", "s" }, duration = "1_round",
        trigger = "hit_by_attack", range = "self", effect = "shielded", ac_bonus = 5,
        ends = "start_of_caster_next_turn" },
    shield_of_faith = { name = "Shield of Faith", level = 1, school = "abjuration", page = 162, cast = "bonus_action",
        components = { "v", "s", "m" }, duration = "10_minutes",
        range = 60, allies = true, concentration = true, duration_rounds = 100, effect = "shield_of_faith", ac_bonus = 2 },
    sleep = { name = "Sleep", level = 1, school = "enchantment", page = 163, cast = "action", range = 60,
        components = { "v", "s", "m" }, duration = "1_minute",
        area = { shape = "sphere", size = 5, origin = "point" }, save = { ability = "wis" }, concentration = true,
        duration_rounds = 10, immune_condition = "exhaustion", choose_hostile = true,
        on_fail = { { kind = "condition", condition = "incapacitated", ends = "end_of_target_next_turn",
                      then_save = { condition = "unconscious" }, ends_on_damage = true } } },
    thunderwave = { name = "Thunderwave", level = 1, school = "evocation", page = 169, cast = "action",
        components = { "v", "s" }, duration = "instant",
        range = "self", area = { shape = "cube", size = 15, origin = "self" }, save = { ability = "con", half = true },
        damage = { { dice = { 2, 8 }, type = "thunder" } }, on_fail = { { kind = "push", ft = 10 } },
        upcast = { dice = 1 } },
}
