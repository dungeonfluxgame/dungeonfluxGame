-- Monk features (SRD 5.2.1 pp. 49-52) and the Warrior of the Open Hand (p. 52): each with its effect
-- in numbers and its limit. The hero is a sheet Monk (STR 10, DEX 16, CON 14, WIS 12); the target is an
-- Ogre (AC 11, 68 HP, STR save +4, DEX save -1, CON save +3) standing beside it. Most rigged d20s of
-- 15 hit the Ogre with the Monk's bonuses. The Martial Arts die is d6 to level 4, d8 to 10, d10 to 16
-- and d12 from 17.
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local features = require("rules.features")
local state = require("rules.state")
local damage = require("rules.damage")
local conditions = require("rules.conditions")
local movement = require("rules.movement")
local saves = require("rules.saves")
local turn = require("rules.turn")
local sheet = require("rules.sheet")
local util = require("rules.util")
local reactions = require("rules.reactions")
local pending = require("rules.tests.spells.kit").pending

local function start(opts)
    opts.class = "monk"
    opts.monsters = opts.monsters or { { id = "ogre", kind = "ogre", col = 1, row = 0 } }
    K.start(opts)
    H.activate("hero")
end

-- Set one Limited Use's left count, or a Resources field, on the hero.
local function set_left(feature, left)
    local view = H.view("hero")
    view.res.uses[feature].left = left
    state.put(view, "res")
end

local function set_res(field, value)
    local view = H.view("hero")
    view.res[field] = value
    state.put(view, "res")
end

local function focus_left() return H.view("hero").res.uses.monks_focus.left end
local function ogre_hp() return H.view("ogre").health.hp end
local function hero_hp() return H.view("hero").health.hp end

-- The hero's action with `id` (an attack, a feature or a named action), with extra fields merged in.
local function use(action, extra)
    for key, value in pairs(extra or {}) do action[key] = value end
    return rules.apply("hero", action)
end

local function attack_with(weapon, extra)
    return use({ kind = "attack", attack = weapon, target = "ogre" }, extra)
end

local function feature(id, fields)
    return use({ kind = "feature", feature = id, target = "ogre" }, fields)
end

-- Run the Initiative check hook for the hero (Uncanny Metabolism, Perfect Focus).
local function initiative()
    local view = H.view("hero")
    return features.run("check_roll", H.ctx(), { checker = view, ability = "dex", initiative = true,
        reason = "initiative", advantage = {}, disadvantage = {}, bonus = 0 }, { view }, { view })
end

local function listed_in_battle(level, id)
    local combatant = sheet.combatant(K.sheet({ class = "monk", level = level }))
    return util.contains(combatant.stats.sheet_features.in_battle, id)
end

---------------------------------------------------------------- Martial Arts (p. 50)

H.test("martial_arts_unarmed_strike_die_and_dexterity", function()
    start({ level = 5 })
    -- Unarmed Strike to hit: PB 3 + DEX 3 (in place of STR 0) with the d20 15 = 21; the Martial Arts
    -- d8 (Level 5) rolled 5 + DEX 3 = 8 damage.
    H.rig({ { 15 }, { 5 } })
    t.ok(attack_with("unarmed_strike"))
    t.eq(ogre_hp(), 60)
    t.eq(H.left(), 0)
end)

H.test("martial_arts_not_for_a_non_monk_weapon", function()
    start({ level = 5, attacks = { K.attack("longsword", "melee", 6, "1d8+3", "slashing", "str") } })
    -- A Longsword (martial, not Light) keeps its own 1d8+3: 4 + 3 = 7.
    H.rig({ { 15 }, { 4 } })
    t.ok(attack_with("longsword"))
    t.eq(ogre_hp(), 61)
end)

H.test("martial_arts_die_replaces_a_monk_weapons_die", function()
    start({ level = 5 })
    -- Shortsword (Monk weapon): d20 15 + PB 3 + DEX 3 = 21 hits AC 11; the Martial Arts d8 in place of
    -- the shortsword's d6: 5 + DEX 3 = 8 damage.
    H.rig({ { 15 }, { 5 } })
    t.ok(attack_with("shortsword"))
    t.eq(ogre_hp(), 60)
    t.eq(H.left(), 0)
end)

H.test("martial_arts_die_not_for_a_monk_weapon_in_armour", function()
    start({ level = 5 })
    H.patch("hero", "stats", { armor = "light" })
    -- Worn armour: the shortsword keeps its own d6: 4 + DEX 3 = 7 damage.
    H.rig({ { 15 }, { 4 } })
    t.ok(attack_with("shortsword"))
    t.eq(ogre_hp(), 61)
    t.eq(H.left(), 0)
end)

H.test("martial_arts_bonus_unarmed_strike_is_a_bonus_action", function()
    start({ level = 1 })
    -- PB 2 + DEX 3 with d20 15 = 20; the d6 3 + DEX 3 = 6.
    H.rig({ { 15 }, { 3 } })
    t.ok(feature("martial_arts"))
    t.eq(ogre_hp(), 62)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("martial_arts_bonus_unarmed_strike_needs_the_bonus_action", function()
    start({ level = 1 })
    H.rig({ { 15 }, { 3 } })
    feature("martial_arts")
    local ok, reason = feature("martial_arts")
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

---------------------------------------------------------------- Monk's Focus (p. 50)

H.test("monks_focus_points_follow_the_level", function()
    start({ level = 5 })
    local record = H.view("hero").res.uses.monks_focus
    t.eq(record.max, 5)
    t.eq(record.left, 5)
    t.eq(record.recharge, "short")
end)

H.test("monks_focus_none_at_level_1", function()
    start({ level = 1 })
    t.eq(features.left(H.view("hero"), "monks_focus"), 0)
end)

---------------------------------------------------------------- Flurry of Blows (p. 50)

H.test("flurry_of_blows_two_strikes_for_a_focus_point", function()
    start({ level = 2 })
    -- Each strike: d20 15 + PB 2 + DEX 3 = 20 hits AC 11; the d6 4 + DEX 3 = 7 damage.
    H.rig({ { 15 }, { 4 }, { 15 }, { 4 } })
    t.ok(feature("flurry_of_blows"))
    t.eq(ogre_hp(), 68 - 14)
    t.eq(focus_left(), 1)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("flurry_of_blows_needs_a_focus_point", function()
    start({ level = 2 })
    set_left("monks_focus", 0)
    local ok, reason = feature("flurry_of_blows")
    t.eq(ok, false)
    t.eq(reason, "no_focus")
end)

H.test("heightened_focus_flurry_makes_three_strikes_at_level_10", function()
    start({ level = 10 })
    -- Level 10: PB 4 + DEX 3 = 7 to hit with d20 15 = 22; the d8 5 + DEX 3 = 8 damage each.
    H.rig({ { 15 }, { 5 }, { 15 }, { 5 }, { 15 }, { 5 } })
    t.ok(feature("flurry_of_blows"))
    t.eq(ogre_hp(), 68 - 24)
    t.eq(focus_left(), 9)
end)

H.test("heightened_focus_is_not_before_level_10", function()
    start({ level = 9 })
    H.rig({ { 15 }, { 5 }, { 15 }, { 5 } })
    t.ok(feature("flurry_of_blows"))
    t.eq(ogre_hp(), 68 - 16)
    t.eq(H.left(), 0)
end)

H.test("open_hand_technique_topple_on_flurry_strikes", function()
    start({ level = 3 })
    -- Strike 1: d20 15 + 5 = 20; d6 4 + 3 = 7; Topple: DEX save 2 - 1 = 1 against DC 11 (8 + WIS 1 + PB 2)
    -- fails, so the Ogre is Prone. Strike 2 has Advantage on the Prone Ogre within 5 ft (15, 3 kept 15).
    H.rig({ { 15 }, { 4 }, { 2 }, { 15, 3 }, { 4 }, { 2 } })
    t.ok(feature("flurry_of_blows", { technique = "topple" }))
    t.eq(ogre_hp(), 68 - 14)
    t.ok(H.view("ogre").conditions.prone ~= nil)
    t.eq(H.left(), 0)
end)

H.test("open_hand_technique_push_moves_the_ogre_15_feet", function()
    start({ level = 3 })
    -- Strike 1 hits (d20 15, d6 4 + 3); Push: STR save 1 + 4 = 5 against DC 11 fails: 15 ft away.
    -- Strike 2 then has the Ogre out of reach, so no roll is made for it.
    H.rig({ { 15 }, { 4 }, { 1 } })
    t.ok(feature("flurry_of_blows", { technique = "push" }))
    t.eq(H.view("ogre").pos.col, 4)
    t.eq(H.left(), 0)
end)

H.test("open_hand_technique_only_on_flurry_strikes", function()
    start({ level = 3 })
    -- An Attack action's Unarmed Strike with the technique set: no Flurry, so no save and no Prone.
    H.rig({ { 15 }, { 4 } })
    t.ok(attack_with("unarmed_strike", { technique = "topple" }))
    t.eq(H.view("ogre").conditions.prone, nil)
    t.eq(H.left(), 0)
end)

H.test("open_hand_technique_addle_stops_opportunity_attacks_until_its_next_turn", function()
    start({ level = 3 })
    -- Both Flurry strikes hit (d20 15 + 5 = 20 against AC 11; d6 4 + 3 = 7 each). Addle has no save: the
    -- Ogre is Addled until the start of its next turn.
    H.rig({ { 15 }, { 4 }, { 15 }, { 4 } })
    t.ok(feature("flurry_of_blows", { technique = "addle" }))
    t.eq(H.left(), 0)
    local addled = H.view("ogre").conditions.addled.instances[1]
    t.eq(addled.ends.at, "turn_start")
    t.eq(addled.ends.of, "ogre")
    -- The Monk steps from beside the Ogre out of its reach: no Opportunity Attack while Addled.
    local away = { col = 0, row = 8 }
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("hero"), away), 0)
    H.drop("ogre", "addled")
    t.eq(#reactions.opportunity_offers(H.ctx(), H.view("hero"), away), 1)
end)

---------------------------------------------------------------- Patient Defense (p. 50)

H.test("patient_defense_disengage_as_a_bonus_action", function()
    start({ level = 2 })
    t.ok(feature("patient_defense", { option = "disengage" }))
    t.ok(H.view("hero").res.turn.disengaged)
    t.eq(H.view("hero").res.bonus_action, 0)
    t.eq(focus_left(), 2)
end)

H.test("patient_defense_dodge_for_a_focus_point", function()
    start({ level = 2 })
    t.ok(feature("patient_defense", { option = "dodge" }))
    t.ok(H.view("hero").conditions.dodging ~= nil)
    t.ok(H.view("hero").res.turn.disengaged)
    t.eq(focus_left(), 1)
end)

H.test("patient_defense_dodge_needs_a_focus_point", function()
    start({ level = 2 })
    set_left("monks_focus", 0)
    local ok, reason = feature("patient_defense", { option = "dodge" })
    t.eq(ok, false)
    t.eq(reason, "no_focus")
end)

H.test("heightened_focus_patient_defense_gives_two_martial_arts_dice_of_temporary_hit_points", function()
    start({ level = 10 })
    -- Level 10 Martial Arts die d8: 3 + 4 = 7 temporary Hit Points.
    H.rig({ { 3, 4 } })
    t.ok(feature("patient_defense", { option = "dodge" }))
    t.eq(H.view("hero").health.temp, 7)
end)

---------------------------------------------------------------- Step of the Wind (p. 50)

H.test("step_of_the_wind_dash_as_a_bonus_action", function()
    start({ level = 2 })
    t.ok(feature("step_of_the_wind", { option = "dash" }))
    -- Speed 30 + 10 (Unarmored Movement) = 40, doubled by one Dash.
    t.eq(movement.remaining(H.view("hero")), 80)
    t.eq(focus_left(), 2)
end)

H.test("step_of_the_wind_disengage_and_dash_for_a_focus_point", function()
    start({ level = 2 })
    t.ok(feature("step_of_the_wind", { option = "dash_disengage" }))
    t.ok(H.view("hero").res.turn.disengaged)
    t.eq(focus_left(), 1)
end)

H.test("step_of_the_wind_needs_the_bonus_action", function()
    start({ level = 2 })
    feature("step_of_the_wind", { option = "dash" })
    local ok, reason = feature("step_of_the_wind", { option = "dash" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

---------------------------------------------------------------- Unarmored Movement (p. 51)

H.test("unarmored_movement_adds_feet_by_level", function()
    start({ level = 6 })
    -- Speed 30 + 15 at level 6.
    t.eq(movement.speed(H.view("hero")), 45)
end)

H.test("unarmored_movement_none_at_level_1", function()
    start({ level = 1 })
    t.eq(movement.speed(H.view("hero")), 30)
end)

---------------------------------------------------------------- Uncanny Metabolism (p. 51)

H.test("uncanny_metabolism_regains_focus_and_heals_at_initiative", function()
    start({ level = 5 })
    H.patch("hero", "health", { hp = 10 })
    set_left("monks_focus", 0)
    -- The Martial Arts die (d8) shows 4: heal the Monk level 5 + 4 = 9.
    H.rig({ { 4 } })
    initiative()
    t.eq(hero_hp(), 19)
    t.eq(focus_left(), 5)
    t.eq(H.view("hero").res.uses.uncanny_metabolism.left, 0)
end)

H.test("uncanny_metabolism_once_until_a_long_rest", function()
    start({ level = 5 })
    H.patch("hero", "health", { hp = 10 })
    set_left("monks_focus", 0)
    H.rig({ { 4 } })
    initiative()
    set_left("monks_focus", 0)
    H.rig({})
    initiative()
    t.eq(focus_left(), 0)
    t.eq(hero_hp(), 19)
end)

---------------------------------------------------------------- Deflect Attacks (p. 51)

local function bludgeon(total, kind)
    return { { type = kind or "bludgeoning", total = total, faces = {}, sides = 0, bonus = 0 } }
end

H.test("deflect_attacks_reduces_by_1d10_dex_and_level", function()
    start({ level = 3, hp = 40 })
    -- The d10 2: reduction 2 + DEX 3 + level 3 = 8 of the Ogre's 10 damage; 2 taken.
    H.rig({ { 2 } })
    damage.apply(H.ctx(), H.view("hero"), bludgeon(10), { source = "ogre", cause = "attack", melee = true })
    t.eq(hero_hp(), 38)
    t.eq(H.view("hero").res.reaction, 0)
end)

H.test("deflect_attacks_redirects_at_0_damage_for_a_focus_point", function()
    start({ level = 3, hp = 40 })
    -- The d10 10: reduction 10 + 3 + 3 = 16, so the damage is 0 and 1 Focus Point redirects it at the
    -- Ogre (in reach). Its DEX save 2 - 1 = 1 fails DC 11 (8 + WIS 1 + PB 2); the two d6 3 + 4 + DEX 3 = 10.
    H.rig({ { 10 }, { 2 }, { 3, 4 } })
    damage.apply(H.ctx(), H.view("hero"), bludgeon(10), { source = "ogre", cause = "attack", melee = true })
    t.eq(hero_hp(), 40)
    t.eq(ogre_hp(), 68 - 10)
    t.eq(focus_left(), 2)
end)

H.test("deflect_attacks_needs_a_reaction", function()
    start({ level = 3, hp = 40 })
    set_res("reaction", 0)
    H.rig({})
    damage.apply(H.ctx(), H.view("hero"), bludgeon(10), { source = "ogre", cause = "attack", melee = true })
    t.eq(hero_hp(), 30)
end)

H.test("deflect_attacks_needs_physical_damage_before_level_13", function()
    start({ level = 3, hp = 40 })
    H.rig({})
    damage.apply(H.ctx(), H.view("hero"), bludgeon(10, "fire"), { source = "ogre", cause = "attack", melee = true })
    t.eq(hero_hp(), 30)
    t.eq(H.view("hero").res.reaction, 1)
end)

H.test("deflect_attacks_redirect_needs_a_focus_point", function()
    start({ level = 3, hp = 40 })
    set_left("monks_focus", 0)
    H.rig({ { 10 } })
    damage.apply(H.ctx(), H.view("hero"), bludgeon(10), { source = "ogre", cause = "attack", melee = true })
    t.eq(hero_hp(), 40)
    t.eq(ogre_hp(), 68)
end)

H.test("deflect_energy_reduces_any_type_at_level_13", function()
    start({ level = 13, hp = 40 })
    -- Fire 20: the d10 2 reduces it by 2 + 3 + 13 = 18, so 2 is taken.
    H.rig({ { 2 } })
    damage.apply(H.ctx(), H.view("hero"), bludgeon(20, "fire"), { source = "ogre", cause = "attack", melee = true })
    t.eq(hero_hp(), 38)
end)

H.test("deflect_energy_is_not_before_level_13", function()
    start({ level = 12, hp = 40 })
    H.rig({})
    damage.apply(H.ctx(), H.view("hero"), bludgeon(20, "fire"), { source = "ogre", cause = "attack", melee = true })
    t.eq(hero_hp(), 20)
    t.eq(H.view("hero").res.reaction, 1)
end)

---------------------------------------------------------------- Slow Fall (p. 51)

H.test("slow_fall_reduces_a_fall_by_five_times_the_level", function()
    start({ level = 4, hp = 40 })
    -- Six d6 of 6 = 36 damage; the reaction takes off 5 x 4 = 20, so 16 is taken.
    H.rig({ { 6, 6, 6, 6, 6, 6 } })
    damage.roll_and_apply(H.ctx(), nil, H.view("hero"), { { dice = { 6, 6 }, bonus = 0, type = "bludgeoning" } },
        { cause = "fall" })
    t.eq(hero_hp(), 24)
    t.eq(H.view("hero").res.reaction, 0)
end)

H.test("slow_fall_needs_the_reaction", function()
    start({ level = 4, hp = 40 })
    set_res("reaction", 0)
    H.rig({ { 6, 6, 6, 6, 6, 6 } })
    damage.roll_and_apply(H.ctx(), nil, H.view("hero"), { { dice = { 6, 6 }, bonus = 0, type = "bludgeoning" } },
        { cause = "fall" })
    t.eq(hero_hp(), 4)
end)

---------------------------------------------------------------- Stunning Strike (p. 51)

H.test("stunning_strike_stuns_on_a_failed_save_for_a_focus_point", function()
    start({ level = 5 })
    -- Hit: d20 15 + 3 + 3 = 21; the Martial Arts d8 5 + 3 = 8; the Ogre's CON save 2 + 3 = 5 fails
    -- DC 12 (8 + WIS 1 + PB 3): Stunned until the start of the Monk's next turn.
    H.rig({ { 15 }, { 5 }, { 2 } })
    t.ok(attack_with("unarmed_strike", { stunning_strike = true }))
    t.eq(ogre_hp(), 60)
    local stunned = H.view("ogre").conditions.stunned
    t.ok(stunned ~= nil)
    t.eq(stunned.instances[1].ends.at, "turn_start")
    t.eq(stunned.instances[1].ends.of, "hero")
    t.eq(focus_left(), 4)
end)

H.test("stunning_strike_once_per_turn", function()
    start({ level = 5 })
    H.rig({ { 15 }, { 5 }, { 2 } })
    attack_with("unarmed_strike", { stunning_strike = true })
    -- The second attack (Extra Attack): the Stunned Ogre has Advantage (15, 3 kept 15); no save or
    -- focus is spent, and the refusal is reported.
    H.rig({ { 15, 3 }, { 5 } })
    local ok, events = attack_with("unarmed_strike", { stunning_strike = true })
    t.ok(ok)
    t.eq(H.named(events, "stunning_strike_refused")[1].reason, "once_per_turn")
    t.eq(focus_left(), 4)
    t.eq(ogre_hp(), 68 - 16)
end)

H.test("stunning_strike_success_halves_speed_and_gives_advantage_until_the_next_turn", function()
    start({ level = 5 })
    -- Hit: d20 15 + 6 = 21; the Martial Arts d8 5 + 3 = 8 (Ogre 60). The Ogre's CON save 15 + 3 = 18 beats
    -- DC 12: no Stunned, but its Speed is halved and the next attack roll against it has Advantage.
    H.rig({ { 15 }, { 5 }, { 15 } })
    t.ok(attack_with("unarmed_strike", { stunning_strike = true }))
    t.eq(ogre_hp(), 60)
    t.eq(H.view("ogre").conditions.stunned, nil)
    t.eq(movement.speed(H.view("ogre")), H.view("ogre").stats.speed // 2)
    local halved = H.view("ogre").conditions.stunning_speed.instances[1]
    t.eq(halved.ends.at, "turn_start")
    t.eq(halved.ends.of, "hero")
    -- The Extra Attack roll has Advantage (15, 3 kept 15) and spends the mark: the shortsword's Martial Arts
    -- d8 5 + 3 = 8 (Ogre 52).
    H.rig({ { 15, 3 }, { 5 } })
    t.ok(attack_with("shortsword"))
    t.eq(ogre_hp(), 52)
    t.eq(H.view("ogre").conditions.stunning_mark, nil)
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- Empowered Strikes (p. 51)

H.test("empowered_strikes_force_damage_for_an_unarmed_strike", function()
    start({ level = 6 })
    -- Level 6 Martial Arts d8: 5 + DEX 3 = 8 Force damage; the Ogre has no Force resistance.
    H.rig({ { 15 }, { 5 } })
    local ok, events = attack_with("unarmed_strike", { strike_type = "force" })
    t.ok(ok)
    t.eq(H.named(events, "damage")[1].parts[1].type, "force")
    t.eq(ogre_hp(), 60)
end)

H.test("empowered_strikes_keep_the_normal_type_by_default", function()
    start({ level = 6 })
    H.rig({ { 15 }, { 5 } })
    local ok, events = attack_with("unarmed_strike")
    t.ok(ok)
    t.eq(H.named(events, "damage")[1].parts[1].type, "bludgeoning")
end)

---------------------------------------------------------------- Extra Attack (fighter.lua, by id)

H.test("extra_attack_two_attacks_at_level_5", function()
    start({ level = 5 })
    -- Shortsword (Monk weapon): d20 15 + 6 = 21; damage the Martial Arts d8 in place of its 1d6, 3 + 3 = 6 each.
    H.rig({ { 15 }, { 3 }, { 15 }, { 3 } })
    t.ok(attack_with("shortsword"))
    t.ok(attack_with("shortsword"))
    local ok, reason = attack_with("shortsword")
    t.eq(ok, false)
    t.eq(reason, "no_action")
    t.eq(ogre_hp(), 68 - 12)
end)

H.test("extra_attack_not_before_level_5", function()
    start({ level = 4 })
    t.eq(H.view("hero").stats.attacks_per_action or 1, 1)
end)

---------------------------------------------------------------- Evasion (rogue.lua, by id)

H.test("evasion_no_damage_on_a_dex_save_and_half_on_a_failure", function()
    start({ level = 7, hp = 40 })
    local view = H.view("hero")
    local success = features.run("save_result", H.ctx(), { saver = view, ability = "dex", half = true, success = true,
        dc = 15, total = 17, reason = "test" }, { view }, { view })
    t.eq(success.damage_multiplier, 0)
    local failure = features.run("save_result", H.ctx(), { saver = view, ability = "dex", half = true, success = false,
        dc = 15, total = 9, reason = "test" }, { view }, { view })
    t.eq(failure.damage_multiplier, 0.5)
end)

H.test("evasion_not_while_incapacitated", function()
    start({ level = 7, hp = 40 })
    H.give("hero", "incapacitated")
    local view = H.view("hero")
    local ctx = features.run("save_result", H.ctx(), { saver = view, ability = "dex", half = true, success = true,
        dc = 15, total = 17, reason = "test" }, { view }, { view })
    t.eq(ctx.damage_multiplier, nil)
end)

---------------------------------------------------------------- Acrobatic Movement (p. 51)

H.test("acrobatic_movement_listed_from_level_9", function()
    t.ok(listed_in_battle(9, "acrobatic_movement"))
end)

H.test("acrobatic_movement_not_before_level_9", function()
    t.eq(listed_in_battle(8, "acrobatic_movement"), false)
end)

---------------------------------------------------------------- Self-Restoration (p. 52)

H.test("self_restoration_ends_charmed_frightened_and_poisoned_at_turn_end", function()
    start({ level = 10 })
    H.give("hero", "poisoned")
    H.give("hero", "frightened")
    H.give("hero", "charmed")
    turn.finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.poisoned, nil)
    t.eq(H.view("hero").conditions.frightened, nil)
    t.eq(H.view("hero").conditions.charmed, nil)
end)

H.test("self_restoration_leaves_other_conditions", function()
    start({ level = 10 })
    H.give("hero", "blinded")
    turn.finish(H.ctx(), "hero")
    t.ok(H.view("hero").conditions.blinded ~= nil)
end)

---------------------------------------------------------------- Disciplined Survivor (p. 52)

H.test("disciplined_survivor_rerolls_a_failed_save_for_a_focus_point", function()
    start({ level = 14 })
    -- Dexterity save: +3 DEX and PB 5 = 8. The first d20 2 gives 10 against DC 15; the reroll 14 gives 22.
    H.rig({ { 2 }, { 14 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.success, true)
    t.eq(focus_left(), 13)
end)

H.test("disciplined_survivor_needs_a_focus_point", function()
    start({ level = 14 })
    set_left("monks_focus", 0)
    H.rig({ { 2 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.success, false)
end)

H.test("disciplined_survivor_not_on_an_automatic_failure", function()
    start({ level = 14 })
    H.give("hero", "paralyzed")
    H.rig({})
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.auto_fail, "paralyzed")
    t.eq(focus_left(), 14)
end)

---------------------------------------------------------------- Perfect Focus (p. 52)

H.test("perfect_focus_raises_three_or_fewer_points_to_four_at_initiative", function()
    start({ level = 15 })
    set_left("uncanny_metabolism", 0)
    set_left("monks_focus", 2)
    H.rig({})
    initiative()
    t.eq(focus_left(), 4)
end)

H.test("perfect_focus_leaves_more_than_three_points", function()
    start({ level = 15 })
    set_left("uncanny_metabolism", 0)
    set_left("monks_focus", 5)
    H.rig({})
    initiative()
    t.eq(focus_left(), 5)
end)

---------------------------------------------------------------- Heightened Focus (p. 51), Self-Restoration above

-- Heightened Focus's three strikes and temporary Hit Points are tested under Flurry of Blows and
-- Patient Defense above; its Step of the Wind move is pending (see below).

---------------------------------------------------------------- Superior Defense (p. 52)

H.test("superior_defense_resists_all_but_force_for_a_minute", function()
    start({ level = 18, hp = 144 })
    -- The start of the Monk's turn spent 3 Focus Points (18 -> 15) for the minute: fire 10 halves to 5,
    -- Force 10 is not resisted.
    t.ok(H.view("hero").conditions.superior_defense ~= nil)
    t.eq(focus_left(), 15)
    local parts = { { type = "fire", total = 10, faces = {}, sides = 0, bonus = 0 },
        { type = "force", total = 10, faces = {}, sides = 0, bonus = 0 } }
    damage.apply(H.ctx(), H.view("hero"), parts, { cause = "test" })
    t.eq(hero_hp(), 144 - 15)
end)

H.test("superior_defense_ends_after_ten_rounds", function()
    start({ level = 18, hp = 144 })
    t.ok(H.view("hero").conditions.superior_defense ~= nil)
    conditions.expire(H.ctx(), "turn_start", "hero", 10)
    t.ok(H.view("hero").conditions.superior_defense ~= nil)
    conditions.expire(H.ctx(), "turn_start", "hero", 11)
    t.eq(H.view("hero").conditions.superior_defense, nil)
end)

H.test("superior_defense_needs_three_points_and_no_incapacitation", function()
    start({ level = 18, hp = 144 })
    H.drop("hero", "superior_defense")
    set_left("monks_focus", 2)
    features.run_turn("turn_start", H.ctx(), H.view("hero"))
    t.eq(H.view("hero").conditions.superior_defense, nil)
    t.eq(focus_left(), 2)
    set_left("monks_focus", 9)
    H.give("hero", "stunned")
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 10, faces = {}, sides = 0, bonus = 0 } },
        { cause = "test" })
    t.eq(hero_hp(), 144 - 10)
end)

---------------------------------------------------------------- Open Hand, Wholeness of Body (p. 52)

H.test("wholeness_of_body_heals_a_martial_arts_die_and_wisdom", function()
    start({ level = 6, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    -- Level 6 Martial Arts d8 shows 4; + WIS 1 = 5 Hit Points.
    H.rig({ { 4 } })
    t.ok(feature("wholeness_of_body"))
    t.eq(hero_hp(), 15)
    t.eq(features.left(H.view("hero"), "wholeness_of_body"), 0)
end)

H.test("wholeness_of_body_uses_follow_wisdom", function()
    start({ level = 6, hp = 40, abilities = { str = 10, dex = 16, con = 14, int = 10, wis = 16, cha = 10 } })
    t.eq(H.view("hero").res.uses.wholeness_of_body.max, 3)
end)

H.test("wholeness_of_body_needs_a_use", function()
    start({ level = 6, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    H.rig({ { 4 } })
    feature("wholeness_of_body")
    set_res("bonus_action", 1)
    local ok, reason = feature("wholeness_of_body")
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

---------------------------------------------------------------- Quivering Palm (p. 52)

H.test("quivering_palm_marks_then_an_action_deals_10d12_force", function()
    start({ level = 17 })
    -- The hit: d20 15 + PB 6 + DEX 3; the d12 1 + DEX 3 = 4 (Ogre 64); 4 Focus Points start the vibrations.
    -- Ending them takes an action: the Ogre's CON save 2 + 3 = 5 fails DC 15 (8 + WIS 1 + PB 6); 10d12 of
    -- six each = 60 Force damage: 64 - 60 = 4.
    H.rig({ { 15 }, { 1 }, { 2 }, { 6, 6, 6, 6, 6, 6, 6, 6, 6, 6 } })
    t.ok(attack_with("unarmed_strike", { quivering_palm = true }))
    t.ok(H.view("ogre").conditions.quivering_palm ~= nil)
    t.eq(focus_left(), 13)
    set_res("action", 1)
    t.ok(feature("quivering_palm"))
    t.eq(ogre_hp(), 4)
    t.eq(H.view("ogre").conditions.quivering_palm, nil)
end)

H.test("quivering_palm_needs_four_focus_points", function()
    start({ level = 17 })
    set_left("monks_focus", 3)
    H.rig({ { 15 }, { 1 } })
    t.ok(attack_with("unarmed_strike", { quivering_palm = true }))
    t.eq(H.view("ogre").conditions.quivering_palm, nil)
    t.eq(focus_left(), 3)
    t.eq(H.left(), 0)
end)

H.test("quivering_palm_harmless_end_needs_no_action_and_deals_no_damage", function()
    start({ level = 17 })
    -- The hit: d20 15 + 9 and the d12 1 + 3 = 4 (Ogre 64); the vibrations are now harmless.
    H.rig({ { 15 }, { 1 } })
    t.ok(attack_with("unarmed_strike", { quivering_palm = true }))
    t.eq(ogre_hp(), 64)
    set_res("action", 0)
    t.ok(feature("quivering_palm", { option = "harmless" }))
    t.eq(H.view("ogre").conditions.quivering_palm, nil)
    t.eq(ogre_hp(), 64)
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- Sheet entries (no battle effect)

H.test("body_and_mind_listed_from_level_20", function()
    t.ok(listed_in_battle(20, "body_and_mind"))
end)

H.test("body_and_mind_not_before_level_20", function()
    t.eq(listed_in_battle(19, "body_and_mind"), false)
end)

---------------------------------------------------------------- Worn armour (p. 50, p. 51)

-- A Monk in worn armour (Stats.armor, set on the hero's stats): no Martial Arts, no Unarmored Movement.
local function start_armored(level)
    start({ level = level })
    H.patch("hero", "stats", { armor = "light" })
end

H.test("armour_stops_martial_arts_die", function()
    start_armored(5)
    -- The to-hit d20 is 15; no Martial Arts die is rolled, so the rigged 6 is left over.
    H.rig({ { 15 }, { 6 } })
    t.ok(attack_with("unarmed_strike"))
    t.eq(H.left(), 1)
end)

H.test("armour_stops_unarmored_movement", function()
    start_armored(6)
    t.eq(movement.speed(H.view("hero")), 30)
end)

H.test("unarmored_monk_keeps_martial_arts_die_for_contrast", function()
    start({ level = 5 })
    H.rig({ { 15 }, { 6 } })
    t.ok(attack_with("unarmed_strike"))
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- Fleet Step (Open Hand p. 52)

H.test("fleet_step_step_of_the_wind_after_a_bonus_action", function()
    start({ level = 11 })
    t.ok(feature("patient_defense", { option = "disengage" }))
    t.eq(H.view("hero").res.bonus_action, 0)
    -- Speed 30 + 20 (Unarmored Movement at 11) = 50, doubled by the Dash.
    t.ok(feature("fleet_step", { option = "dash" }))
    t.eq(movement.remaining(H.view("hero")), 100)
    t.eq(focus_left(), 11)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("fleet_step_disengage_and_dash_costs_a_focus_point", function()
    start({ level = 11 })
    feature("patient_defense", { option = "disengage" })
    t.ok(feature("fleet_step", { option = "dash_disengage" }))
    t.ok(H.view("hero").res.turn.disengaged)
    t.eq(focus_left(), 10)
end)

H.test("fleet_step_needs_a_bonus_action_taken_first", function()
    start({ level = 11 })
    local ok, reason = feature("fleet_step", { option = "dash" })
    t.eq(ok, false)
    t.eq(reason, "no_fleet_step")
end)

H.test("fleet_step_not_after_step_of_the_wind", function()
    start({ level = 11 })
    t.ok(feature("step_of_the_wind", { option = "dash" }))
    local ok, reason = feature("fleet_step", { option = "dash" })
    t.eq(ok, false)
    t.eq(reason, "no_fleet_step")
end)

H.test("fleet_step_once_per_bonus_action", function()
    start({ level = 11 })
    feature("patient_defense", { option = "disengage" })
    t.ok(feature("fleet_step", { option = "dash" }))
    local ok, reason = feature("fleet_step", { option = "dash" })
    t.eq(ok, false)
    t.eq(reason, "no_fleet_step")
end)

H.test("fleet_step_listed_from_level_11", function()
    t.ok(listed_in_battle(11, "fleet_step"))
    t.eq(listed_in_battle(10, "fleet_step"), false)
end)

---------------------------------------------------------------- PENDING: needs core (requests-monk.md)

-- Each PENDING test prints its missing piece and asserts nothing: the core rule is not built yet.
H.test("PENDING R3 Step of the Wind carries a willing creature (Heightened Focus)", function()
    pending(false, "R3: moving a willing creature with the Monk is not in the core (requests-monk.md R3)")
end)
H.test("PENDING R7 Quivering Palm: forgo one attack of the Attack action to end the vibrations", function()
    pending(false, "R7a: the Attack action cannot forgo one of its attacks to end the vibrations (no attack-economy hook) (requests-monk.md R7)")
end)
