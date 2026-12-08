-- Fighter, SRD 5.2.1 pp. 47-49 (Fighter Features table p. 47); Champion p. 49.

return {
    id = "fighter", page = 47, hit_die = 10, saves = { "str", "con" },
    subclass = { id = "champion", page = 49 },
    columns = {
        second_wind = { 2, 2, 2, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4 },
        weapon_mastery = { 3, 3, 3, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 5, 5, 6, 6, 6, 6, 6 },
        action_surge = { 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2 },
        indomitable = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3 },
        attacks_per_action = { 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4 },
        -- Improved Critical (3) and Superior Critical (15), Champion p. 49.
        critical_range = { 20, 20, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 18, 18, 18, 18, 18, 18 },
    },
    features = {
        fighting_style = 1, second_wind = 1, weapon_mastery = 1, action_surge = 2, tactical_mind = 2,
        extra_attack = 5, tactical_shift = 5, indomitable = 9, tactical_master = 9, two_extra_attacks = 11,
        studied_attacks = 13, three_extra_attacks = 20,
    },
    subclass_features = { improved_critical = 3, remarkable_athlete = 3, additional_fighting_style = 7,
        heroic_warrior = 10, superior_critical = 15, survivor = 18 },
    tactical_master_options = { "push", "sap", "slow" },
}
