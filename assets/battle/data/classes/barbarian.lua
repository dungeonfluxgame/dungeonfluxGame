-- Barbarian, SRD 5.2.1 pp. 28-30 (Barbarian Features table p. 28); Path of the Berserker p. 30.
-- columns[name][level]; features = { id = level gained }.

return {
    id = "barbarian", page = 28, hit_die = 12, saves = { "str", "con" },
    subclass = { id = "berserker", page = 30 },
    columns = {
        rages = { 2, 2, 3, 3, 3, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 5, 6, 6, 6, 6 },
        rage_damage = { 2, 2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4 },
        weapon_mastery = { 2, 2, 2, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4 },
        attacks_per_action = { 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2 },
        -- Brutal Strike (p. 29): extra d10s and effects per use (2d10 and two effects at 17).
        brutal_strike_dice = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2 },
    },
    features = {
        rage = 1, unarmored_defense = 1, weapon_mastery = 1, danger_sense = 2, reckless_attack = 2,
        primal_knowledge = 3, extra_attack = 5, fast_movement = 5, feral_instinct = 7, instinctive_pounce = 7,
        brutal_strike = 9, relentless_rage = 11, improved_brutal_strike = 13, persistent_rage = 15,
        indomitable_might = 18, epic_boon = 19, primal_champion = 20,
    },
    subclass_features = { frenzy = 3, mindless_rage = 6, retaliation = 10, intimidating_presence = 14 },
    brutal_strike_effects = { forceful_blow = 9, hamstring_blow = 9, staggering_blow = 13, sundering_blow = 13 },
    relentless_rage = { dc = 10, step = 5 },
    fast_movement_ft = 10,
    intimidating_presence_ft = 30,
    -- Brutal Strike effect numbers (p. 29-30): Forceful Blow pushes, Hamstring Blow cuts Speed,
    -- Sundering Blow adds to the next attack roll against the target.
    forceful_blow_ft = 15,
    hamstring_blow_ft = 15,
    sundering_blow_bonus = 5,
    -- Primal Knowledge (p. 29): these skills may use Strength while the Rage is active.
    primal_knowledge_skills = { "acrobatics", "intimidation", "perception", "stealth", "survival" },
}
