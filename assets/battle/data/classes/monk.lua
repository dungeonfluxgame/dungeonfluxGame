-- Monk, SRD 5.2.1 pp. 49-52 (Monk Features table p. 50); Warrior of the Open Hand p. 52.

return {
    id = "monk", page = 49, hit_die = 8, saves = { "str", "dex" },
    subclass = { id = "open_hand", page = 52 },
    columns = {
        martial_arts_die = { 6, 6, 6, 6, 8, 8, 8, 8, 8, 8, 10, 10, 10, 10, 10, 10, 12, 12, 12, 12 },
        focus_points = { 0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20 },
        unarmored_movement = { 0, 10, 10, 10, 10, 15, 15, 15, 15, 20, 20, 20, 20, 25, 25, 25, 25, 30, 30, 30 },
        attacks_per_action = { 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2 },
    },
    features = {
        martial_arts = 1, unarmored_defense = 1, monks_focus = 2, flurry_of_blows = 2, patient_defense = 2,
        step_of_the_wind = 2, unarmored_movement = 2, uncanny_metabolism = 2, deflect_attacks = 3, slow_fall = 4,
        extra_attack = 5, stunning_strike = 5, empowered_strikes = 6, evasion = 7, acrobatic_movement = 9,
        heightened_focus = 10, self_restoration = 10, deflect_energy = 13, disciplined_survivor = 14,
        perfect_focus = 15, superior_defense = 18, body_and_mind = 20,
    },
    subclass_features = { open_hand_technique = 3, wholeness_of_body = 6, fleet_step = 11, quivering_palm = 17 },
    deflect_redirect_ft = { melee = 5, ranged = 60 },
    perfect_focus_floor = 4,
    superior_defense_cost = 3,
    quivering_palm = { cost = 4, dice = { 10, 12 } },
    open_hand_push_ft = 15,
    self_restoration = { "charmed", "frightened", "poisoned" },
}
