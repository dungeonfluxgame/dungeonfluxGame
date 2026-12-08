-- Rogue, SRD 5.2.1 pp. 61-64 (Rogue Features table p. 62); Thief p. 64.

return {
    id = "rogue", page = 61, hit_die = 8, saves = { "dex", "int" },
    subclass = { id = "thief", page = 64 },
    columns = {
        sneak_attack = { 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10 },
    },
    features = {
        expertise = 1, sneak_attack = 1, thieves_cant = 1, weapon_mastery = 1, cunning_action = 2,
        steady_aim = 3, cunning_strike = 5, uncanny_dodge = 5, evasion = 7, reliable_talent = 7,
        improved_cunning_strike = 11, devious_strikes = 14, slippery_mind = 15, elusive = 18, stroke_of_luck = 20,
    },
    subclass_features = { fast_hands = 3, second_story_work = 3, supreme_sneak = 9, use_magic_device = 13,
        thiefs_reflexes = 17 },
    -- Cunning Strike effects (p. 63) and Devious Strikes (p. 63), Supreme Sneak (p. 64): die cost,
    -- save ability, and the level they open at.
    cunning_strikes = {
        poison = { cost = 1, save = "con", level = 5 },
        trip = { cost = 1, save = "dex", level = 5 },
        withdraw = { cost = 1, level = 5 },
        stealth_attack = { cost = 1, level = 9, subclass = "thief" },
        daze = { cost = 2, save = "con", level = 14 },
        knock_out = { cost = 6, save = "con", level = 14 },
        obscure = { cost = 3, save = "dex", level = 14 },
    },
    sneak_attack_sides = 6,
    reliable_talent_floor = 10,
    thiefs_reflexes_offset = 10,
}
