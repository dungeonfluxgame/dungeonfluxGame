-- Sorcerer features (SRD 5.2.1 pp. 64-70): each feature with its effect in numbers and its limit.
-- The hero is a sheet Sorcerer (CHA 18, +4; spell attack +7, save DC 15) who knows Fire Bolt, Burning
-- Hands, Magic Missile and Bless; the target is an Ogre (AC 11, 68 HP, Large).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local state = require("rules.state")
local damage = require("rules.damage")
local features = require("rules.features")
local sorcerer = require("rules.features.sorcerer")
local spells = require("rules.spells")

-- The Ogre 20 ft away (a ranged spell next to a hostile creature has Disadvantage).
local OGRE = { id = "ogre", kind = "ogre", col = 4, row = 0 }
local OGRE_BESIDE = { id = "ogre", kind = "ogre", col = 1, row = 0 }
-- The Ogre next to the Sorcerer, in the Burning Hands cone aimed east (the Ogre is Large: 2 by 2).
local OGRE_IN_CONE = { id = "ogre", kind = "ogre", col = 2, row = 1 }
local CONE = { toward = { col = 5, row = 1 } }
local ABILITIES = { str = 8, dex = 14, con = 14, int = 10, wis = 10, cha = 18 }
local CASTING = { ability = "cha", attack_bonus = 7, save_dc = 15,
    slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 3 } },
    spells = { { id = "fire_bolt" }, { id = "burning_hands" }, { id = "magic_missile" }, { id = "bless" } } }

local function start(opts)
    opts.class = "sorcerer"
    opts.abilities = ABILITIES
    opts.spellcasting = CASTING
    opts.monsters = opts.monsters or { OGRE }
    K.start(opts)
    H.activate("hero")
end

local function feature(id, fields)
    local action = { kind = "feature", feature = id }
    for key, value in pairs(fields or {}) do action[key] = value end
    return rules.apply("hero", action)
end

local function bonus_action(id)
    return feature(id, { bonus_action = true })
end

-- A cast of `spell` at the Ogre; `fields` add to the action (Metamagic choices and their targets).
local function cast(spell, fields)
    local action = { kind = "cast", spell = spell, target = "ogre" }
    for key, value in pairs(fields or {}) do action[key] = value end
    return rules.apply("hero", action)
end

local function hp(id) return H.view(id).health.hp end
local function uses(id) return H.view("hero").res.uses[id] end
local function set_use(id, left)
    local res = H.view("hero").res
    res.uses[id].left = left
    H.patch("hero", "res", { uses = res.uses })
end
local function set_bonus(count) H.patch("hero", "res", { bonus_action = count }) end
local function set_slot(level, count)
    local res = H.view("hero").res
    res.slots[level] = count
    H.patch("hero", "res", { slots = res.slots })
end
local function first(events, name) return H.named(events, name)[1] end

---------------------------------------------------------------- Innate Sorcery (p. 65)

H.test("innate_sorcery_gives_advantage_on_a_sorcerer_spell_attack", function()
    start({ level = 1 })
    t.eq(select(1, bonus_action("innate_sorcery")), true)
    H.rig({ { 15, 3 }, { 6 } }) -- Advantage d20s (kept 15), Fire Bolt 1d10
    local _, events = cast("fire_bolt")
    local roll = first(events, "attack_roll")
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.advantage[1], "innate_sorcery")
    t.eq(hp("ogre"), 68 - 6)
end)

H.test("innate_sorcery_gives_no_advantage_on_a_weapon_attack", function()
    start({ level = 1, monsters = { OGRE_BESIDE } })
    bonus_action("innate_sorcery")
    H.rig({ { 15 }, { 4 } })
    local _, events = rules.apply("hero", { kind = "attack", attack = "shortsword", target = "ogre" })
    t.eq(first(events, "attack_roll").roll_mode, "normal")
    t.eq(H.left(), 0)
end)

H.test("innate_sorcery_lasts_one_minute_and_two_uses_per_long_rest", function()
    start({ level = 1 })
    t.eq(bonus_action("innate_sorcery"), true)
    local instance = H.view("hero").conditions.innate_sorcery.instances[1]
    t.eq(instance.ends.turn, (H.view("hero").res.turn_count or 0) + 10)
    H.drop("hero", "innate_sorcery")
    H.activate("hero")
    t.eq(bonus_action("innate_sorcery"), true)
    H.drop("hero", "innate_sorcery")
    H.activate("hero")
    local ok, reason = bonus_action("innate_sorcery")
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("innate_sorcery_needs_a_bonus_action", function()
    start({ level = 1 })
    set_bonus(0)
    local ok, reason = bonus_action("innate_sorcery")
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

H.test("sorcery_incarnate_spends_2_points_when_no_use_is_left", function()
    start({ level = 7 })
    set_use("innate_sorcery", 0)
    t.eq(bonus_action("innate_sorcery"), true)
    t.eq(uses("font_of_magic").left, 5)
    H.drop("hero", "innate_sorcery")
    H.activate("hero")
    set_use("innate_sorcery", 0)
    set_use("font_of_magic", 1)
    local ok, reason = bonus_action("innate_sorcery")
    t.eq(ok, false)
    t.eq(reason, "not_enough_points")
end)

H.test("innate_sorcery_adds_1_to_the_spell_save_dc", function()
    start({ level = 1, monsters = { OGRE_IN_CONE } })
    local base = spells.dc_of(nil, H.view("hero"), "burning_hands")
    bonus_action("innate_sorcery")
    local _, events = cast("burning_hands", CONE)
    t.eq(first(events, "saving_throw").dc, base + 1)
end)

---------------------------------------------------------------- Font of Magic (p. 66)

H.test("font_of_magic_points_equal_the_sorcerer_level", function()
    start({ level = 5 })
    t.eq(uses("font_of_magic").max, 5)
    t.eq(uses("font_of_magic").left, 5)
end)

H.test("font_of_magic_is_not_there_before_level_2", function()
    start({ level = 1 })
    t.eq(H.view("hero").res.uses.font_of_magic, nil)
end)

H.test("create_spell_slot_costs_2_points_and_a_bonus_action", function()
    start({ level = 2 })
    set_use("font_of_magic", 2)
    local slots_before = H.view("hero").res.slots[1]
    local ok = feature("font_of_magic", { option = "create_slot", level = 1, bonus_action = true })
    t.eq(ok, true)
    t.eq(uses("font_of_magic").left, 0)
    t.eq(H.view("hero").res.slots[1], slots_before + 1)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("create_spell_slot_needs_a_bonus_action", function()
    start({ level = 2 })
    set_bonus(0)
    local ok, reason = feature("font_of_magic", { option = "create_slot", level = 1 })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

H.test("create_spell_slot_is_gated_by_sorcerer_level", function()
    start({ level = 4 })
    local ok, reason = feature("font_of_magic", { option = "create_slot", level = 3 })
    t.eq(ok, false)
    t.eq(reason, "sorcerer_level")
end)

H.test("create_spell_slot_of_level_3_costs_5_points", function()
    start({ level = 5 })
    t.eq(feature("font_of_magic", { option = "create_slot", level = 3 }), true)
    t.eq(uses("font_of_magic").left, 0)
    t.eq(H.view("hero").res.slots[3], 4)
    set_bonus(1)
    local ok, reason = feature("font_of_magic", { option = "create_slot", level = 1 })
    t.eq(ok, false)
    t.eq(reason, "not_enough_points")
end)

H.test("convert_slot_gains_points_equal_to_its_level", function()
    start({ level = 5 })
    set_use("font_of_magic", 1)
    t.eq(feature("font_of_magic", { option = "convert_slot", level = 2 }), true)
    t.eq(uses("font_of_magic").left, 3)
    t.eq(H.view("hero").res.slots[2], 2)
end)

H.test("convert_slot_points_stop_at_the_table_maximum", function()
    start({ level = 5 })
    set_use("font_of_magic", 4)
    t.eq(feature("font_of_magic", { option = "convert_slot", level = 3 }), true)
    t.eq(uses("font_of_magic").left, 5)
    t.eq(H.view("hero").res.slots[3], 2)
    local ok, reason = feature("font_of_magic", { option = "convert_slot", level = 1 })
    t.eq(ok, false)
    t.eq(reason, "points_full")
end)

H.test("convert_slot_needs_an_unexpended_slot_of_that_level", function()
    start({ level = 5 })
    set_use("font_of_magic", 0)
    local ok, reason = feature("font_of_magic", { option = "convert_slot", level = 4 })
    t.eq(ok, false)
    t.eq(reason, "no_slot")
    t.eq(uses("font_of_magic").left, 0)
end)

---------------------------------------------------------------- Metamagic (pp. 66-67)

H.test("metamagic_options_cost_their_sorcery_points", function()
    start({ level = 5 })
    H.feature("hero", "quickened_spell")
    H.feature("hero", "empowered_spell")
    H.feature("hero", "seeking_spell")
    local view = H.view("hero")
    t.eq(sorcerer.metamagic_cost(view, { "quickened_spell" }), 2)
    t.eq(sorcerer.metamagic_cost(view, { "empowered_spell", "seeking_spell" }), 2)
end)

H.test("metamagic_allows_one_counted_option_per_spell", function()
    start({ level = 5 })
    H.feature("hero", "careful_spell")
    H.feature("hero", "subtle_spell")
    local cost, reason = sorcerer.metamagic_cost(H.view("hero"), { "careful_spell", "subtle_spell" })
    t.eq(cost, nil)
    t.eq(reason, "too_many_metamagic")
end)

H.test("metamagic_needs_known_options_and_enough_points", function()
    start({ level = 5 })
    H.feature("hero", "quickened_spell")
    set_use("font_of_magic", 1)
    local cost, reason = sorcerer.metamagic_cost(H.view("hero"), { "quickened_spell" })
    t.eq(cost, nil)
    t.eq(reason, "not_enough_points")
    cost, reason = sorcerer.metamagic_cost(H.view("hero"), { "distant_spell" })
    t.eq(cost, nil)
    t.eq(reason, "unknown_metamagic")
end)

H.test("sorcery_incarnate_with_innate_sorcery_allows_two_options_per_spell", function()
    start({ level = 7 })
    H.feature("hero", "careful_spell")
    H.feature("hero", "subtle_spell")
    t.eq(sorcerer.metamagic_cost(H.view("hero"), { "careful_spell", "subtle_spell" }), nil)
    t.eq(bonus_action("innate_sorcery"), true)
    t.eq(sorcerer.metamagic_cost(H.view("hero"), { "careful_spell", "subtle_spell" }), 2)
end)

H.test("quickened_spell_casts_fire_bolt_as_a_bonus_action_for_2_points", function()
    start({ level = 5 })
    H.feature("hero", "quickened_spell")
    local action_before = H.view("hero").res.action
    H.rig({ { 15 }, { 4, 4 } })
    local ok, events = cast("fire_bolt", { metamagic = { "quickened_spell" } })
    t.eq(ok, true)
    t.eq(first(events, "spell_cast").cast, "bonus_action")
    t.eq(H.view("hero").res.bonus_action, 0)
    t.eq(H.view("hero").res.action, action_before)
    t.eq(uses("font_of_magic").left, 3)
    t.eq(hp("ogre"), 68 - 8)
end)

H.test("quickened_spell_needs_a_bonus_action", function()
    start({ level = 5 })
    H.feature("hero", "quickened_spell")
    set_bonus(0)
    local ok, reason = cast("fire_bolt", { metamagic = { "quickened_spell" } })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
    t.eq(uses("font_of_magic").left, 5)
end)

H.test("quickened_spell_is_refused_after_a_level_1_spell_this_turn", function()
    start({ level = 5 })
    H.feature("hero", "quickened_spell")
    t.eq(cast("magic_missile"), true)
    local ok, reason = cast("fire_bolt", { metamagic = { "quickened_spell" } })
    t.eq(ok, false)
    t.eq(reason, "quickened_after_leveled")
end)

H.test("a_level_1_spell_is_refused_after_a_quickened_spell_this_turn", function()
    start({ level = 5 })
    H.feature("hero", "quickened_spell")
    t.eq(cast("fire_bolt", { metamagic = { "quickened_spell" } }), true)
    local ok, reason = cast("magic_missile")
    t.eq(ok, false)
    t.eq(reason, "quickened_this_turn")
end)

H.test("subtle_spell_casts_without_components_for_1_point", function()
    start({ level = 5 })
    H.feature("hero", "subtle_spell")
    local _, events = cast("fire_bolt", { metamagic = { "subtle_spell" } })
    t.eq(first(events, "spell_cast").subtle, true)
    t.eq(uses("font_of_magic").left, 4)
end)

H.test("careful_spell_lets_a_chosen_creature_succeed_and_take_no_damage", function()
    start({ level = 5, monsters = { OGRE_IN_CONE } })
    H.feature("hero", "careful_spell")
    H.rig({ { 3, 3, 3 } }) -- Burning Hands' 3d6 is rolled once; the Ogre's save is not rolled
    local ok, events = cast("burning_hands", { toward = CONE.toward, metamagic = { "careful_spell" },
        careful_targets = { "ogre" } })
    t.eq(ok, true)
    t.eq(H.find(H.named(events, "saving_throw"), { auto_success = "careful_spell" }).success, true)
    t.eq(hp("ogre"), 68)
    t.eq(uses("font_of_magic").left, 4)
end)

H.test("careful_spell_chooses_at_most_the_charisma_modifier", function()
    start({ level = 5, monsters = { OGRE_IN_CONE } })
    H.feature("hero", "careful_spell")
    local ok, reason = cast("burning_hands", { toward = CONE.toward, metamagic = { "careful_spell" },
        careful_targets = { "a", "b", "c", "d", "e" } })
    t.eq(ok, false)
    t.eq(reason, "too_many_careful")
end)

H.test("heightened_spell_gives_one_target_disadvantage_on_its_save_for_2_points", function()
    start({ level = 5, monsters = { OGRE_IN_CONE } })
    H.feature("hero", "heightened_spell")
    H.rig({ { 3, 3, 3 }, { 18, 4 } }) -- 3d6 = 9; the Ogre rolls two d20 at Disadvantage and keeps 4
    local _, events = cast("burning_hands", { toward = CONE.toward, metamagic = { "heightened_spell" },
        heightened_target = "ogre" })
    local save = first(events, "saving_throw")
    t.eq(#save.faces, 2)
    t.eq(save.success, false)
    t.eq(hp("ogre"), 68 - 9)
    t.eq(uses("font_of_magic").left, 3)
end)

H.test("extended_spell_doubles_a_concentration_duration", function()
    start({ level = 5 })
    H.feature("hero", "extended_spell")
    local turn = H.view("hero").res.turn_count or 0
    t.eq(cast("bless", { target = "hero", metamagic = { "extended_spell" } }), true)
    t.eq(H.view("hero").conditions.concentrating.instances[1].ends.turn, turn + 20)
    t.eq(uses("font_of_magic").left, 4)
end)

H.test("extended_spell_needs_a_duration_of_1_minute_or_longer", function()
    start({ level = 5 })
    H.feature("hero", "extended_spell")
    local ok, reason = cast("fire_bolt", { metamagic = { "extended_spell" } })
    t.eq(ok, false)
    t.eq(reason, "no_long_duration")
end)

H.test("twinned_spell_needs_a_spell_with_an_upcast_target", function()
    start({ level = 5 })
    H.feature("hero", "twinned_spell")
    local ok, reason = cast("fire_bolt", { metamagic = { "twinned_spell" } })
    t.eq(ok, false)
    t.eq(reason, "not_twinnable")
end)

H.test("twinned_spell_lets_bless_target_one_more_creature", function()
    local allies = { { id = "ally1", col = 2, row = 0, class = "fighter", level = 5 },
        { id = "ally2", col = 3, row = 0, class = "fighter", level = 5 },
        { id = "ally3", col = 1, row = 2, class = "fighter", level = 5 } }
    start({ level = 5, allies = allies })
    H.feature("hero", "twinned_spell")
    local targets = { "hero", "ally1", "ally2", "ally3" }
    local ok, events = cast("bless", { target = "hero", targets = targets, metamagic = { "twinned_spell" } })
    t.eq(ok, true)
    t.eq(#first(events, "spell_cast").targets, 4)
    t.eq(uses("font_of_magic").left, 4)
end)

H.test("bless_takes_no_more_targets_without_twinned_spell", function()
    local allies = { { id = "ally1", col = 2, row = 0, class = "fighter", level = 5 },
        { id = "ally2", col = 3, row = 0, class = "fighter", level = 5 },
        { id = "ally3", col = 1, row = 2, class = "fighter", level = 5 } }
    start({ level = 5, allies = allies })
    local ok = cast("bless", { target = "hero", targets = { "hero", "ally1", "ally2", "ally3" } })
    t.eq(ok, false)
end)

H.test("transmuted_spell_changes_the_damage_type_for_1_point", function()
    start({ level = 5 })
    H.feature("hero", "transmuted_spell")
    H.rig({ { 15 }, { 4, 4 } })
    local _, events = cast("fire_bolt", { metamagic = { "transmuted_spell" }, transmute_to = "cold" })
    t.eq(H.find(H.named(events, "damage"), { target = "ogre" }).parts[1].type, "cold")
    t.eq(uses("font_of_magic").left, 4)
end)

H.test("transmuted_spell_refuses_a_type_outside_the_list", function()
    start({ level = 5 })
    H.feature("hero", "transmuted_spell")
    local ok, reason = cast("fire_bolt", { metamagic = { "transmuted_spell" }, transmute_to = "force" })
    t.eq(ok, false)
    t.eq(reason, "bad_transmute")
end)

H.test("empowered_spell_rerolls_the_lowest_damage_dice_for_1_point", function()
    start({ level = 5 })
    H.feature("hero", "empowered_spell")
    H.rig({ { 15 }, { 1, 2 }, { 7 }, { 8 } }) -- 2d10 = 1 + 2; both lowest dice rerolled, 7 + 8 stand
    local _, events = cast("fire_bolt", { metamagic = { "empowered_spell" } })
    t.eq(first(events, "empowered_spell").rerolled, 2)
    t.eq(hp("ogre"), 68 - 15)
    t.eq(uses("font_of_magic").left, 4)
    t.eq(H.left(), 0)
end)

H.test("arcane_apotheosis_makes_one_option_free_each_turn_while_innate_sorcery_is_active", function()
    start({ level = 20 })
    H.feature("hero", "subtle_spell")
    bonus_action("innate_sorcery")
    t.eq(cast("fire_bolt", { metamagic = { "subtle_spell" } }), true)
    t.eq(uses("font_of_magic").left, 20)
    H.activate("hero")
    t.eq(cast("fire_bolt", { metamagic = { "subtle_spell" } }), true)
    t.eq(uses("font_of_magic").left, 20)
end)

H.test("arcane_apotheosis_is_not_free_without_innate_sorcery", function()
    start({ level = 20 })
    H.feature("hero", "subtle_spell")
    t.eq(cast("fire_bolt", { metamagic = { "subtle_spell" } }), true)
    t.eq(uses("font_of_magic").left, 19)
end)

---------------------------------------------------------------- Seeking Spell (p. 67)

H.test("seeking_spell_rerolls_a_missed_spell_attack_for_a_point", function()
    start({ level = 2 })
    H.feature("hero", "seeking_spell")
    H.rig({ { 3 }, { 15 }, { 6 } }) -- 3 + 7 misses AC 11; the reroll 15 hits; Fire Bolt 1d10
    local _, events = cast("fire_bolt", { metamagic = { "seeking_spell" } })
    local seek = first(events, "seeking_spell")
    t.eq(seek.hit, true)
    t.eq(seek.total, 22)
    t.eq(uses("font_of_magic").left, 1)
    t.eq(hp("ogre"), 68 - 6)
end)

H.test("seeking_spell_needs_a_sorcery_point", function()
    start({ level = 2 })
    H.feature("hero", "seeking_spell")
    set_use("font_of_magic", 0)
    H.rig({ { 3 } })
    local _, events = cast("fire_bolt", { metamagic = { "seeking_spell" } })
    t.eq(#H.named(events, "seeking_spell"), 0)
    t.eq(H.left(), 0)
    t.eq(hp("ogre"), 68)
end)

H.test("seeking_spell_is_only_used_when_chosen", function()
    start({ level = 2 })
    H.feature("hero", "seeking_spell")
    H.rig({ { 3 } }) -- a miss, and no reroll is chosen
    local _, events = cast("fire_bolt")
    t.eq(#H.named(events, "seeking_spell"), 0)
    t.eq(uses("font_of_magic").left, 2)
end)

H.test("seeking_spell_does_not_reroll_a_weapon_attack", function()
    start({ level = 2, monsters = { OGRE_BESIDE } })
    H.feature("hero", "seeking_spell")
    H.rig({ { 3 } })
    rules.apply("hero", { kind = "attack", attack = "shortsword", target = "ogre" })
    t.eq(H.left(), 0)
    t.eq(uses("font_of_magic").left, 2)
end)

---------------------------------------------------------------- Elemental Affinity (p. 70)

H.test("elemental_affinity_resists_the_chosen_type_by_half", function()
    start({ level = 6 })
    H.feature("hero", "elemental_affinity", { type = "fire" })
    local before = hp("hero")
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 10, faces = { 5, 5 }, sides = 6, bonus = 0 } },
        { cause = "spell" })
    t.eq(hp("hero"), before - 5)
end)

H.test("elemental_affinity_does_not_resist_another_type_or_an_unset_one", function()
    start({ level = 6 })
    H.feature("hero", "elemental_affinity", { type = "fire" })
    local before = hp("hero")
    damage.apply(H.ctx(), H.view("hero"), { { type = "cold", total = 10, faces = { 5, 5 }, sides = 6, bonus = 0 } },
        { cause = "spell" })
    t.eq(hp("hero"), before - 10)
    H.feature("hero", "elemental_affinity", true)
    before = hp("hero")
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 10, faces = { 5, 5 }, sides = 6, bonus = 0 } },
        { cause = "spell" })
    t.eq(hp("hero"), before - 10)
end)

H.test("elemental_affinity_is_gated_at_level_6", function()
    start({ level = 5 })
    t.eq(features.has(H.view("hero"), "elemental_affinity"), nil)
end)

H.test("elemental_affinity_adds_charisma_to_one_spell_damage_roll_of_its_type", function()
    start({ level = 6 })
    H.feature("hero", "elemental_affinity", { type = "fire" })
    H.rig({ { 15 }, { 3, 3 } })                          -- Fire Bolt hits AC 11 (15 + 7); 2d10 = 6 at level 6
    cast("fire_bolt")
    t.eq(hp("ogre"), 68 - (6 + 4))                       -- the dice plus Charisma +4, once
end)

H.test("elemental_affinity_charisma_does_not_apply_to_another_type", function()
    start({ level = 6 })
    H.feature("hero", "elemental_affinity", { type = "cold" })
    H.rig({ { 15 }, { 3, 3 } })
    cast("fire_bolt")
    t.eq(hp("ogre"), 68 - 6)
end)

---------------------------------------------------------------- Dragon Wings (p. 70)

H.test("dragon_wings_gives_a_60_foot_fly_speed_for_one_use", function()
    start({ level = 14 })
    t.eq(bonus_action("dragon_wings"), true)
    t.eq(H.view("hero").stats.fly, 60)
    t.eq(uses("dragon_wings").left, 0)
end)

H.test("dragon_wings_restores_its_use_for_3_points", function()
    start({ level = 14 })
    bonus_action("dragon_wings")
    H.drop("hero", "dragon_wings")
    H.activate("hero")
    t.eq(H.view("hero").stats.fly, nil)
    t.eq(bonus_action("dragon_wings"), true)
    t.eq(uses("font_of_magic").left, 11)
    t.eq(H.view("hero").stats.fly, 60)
end)

H.test("dragon_wings_needs_3_points_to_restore_and_a_bonus_action", function()
    start({ level = 14 })
    bonus_action("dragon_wings")
    H.drop("hero", "dragon_wings")
    H.activate("hero")
    set_use("font_of_magic", 2)
    local ok, reason = bonus_action("dragon_wings")
    t.eq(ok, false)
    t.eq(reason, "not_enough_points")
    set_use("font_of_magic", 14)
    set_bonus(0)
    ok, reason = bonus_action("dragon_wings")
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

H.test("dragon_wings_is_gated_at_level_14", function()
    start({ level = 13 })
    local ok, reason = bonus_action("dragon_wings")
    t.eq(ok, false)
    t.eq(reason, "unknown_feature")
end)

H.test("dragon_wings_flight_is_used_by_movement", function()
    start({ level = 14 })
    local movement = require("rules.movement")
    t.eq(movement.flying(H.view("hero")), false)
    t.eq(movement.speed(H.view("hero")), 30)
    bonus_action("dragon_wings")
    t.eq(movement.flying(H.view("hero")), true)
    t.eq(movement.speed(H.view("hero")), 60)
end)

return {}
