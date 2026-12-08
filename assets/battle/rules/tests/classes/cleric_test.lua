-- Cleric features (SRD 5.2.1 pp. 36-40) and the Life Domain (p. 40): each with its effect in numbers
-- and its limit. The hero is a sheet Cleric (WIS 16, +3; Divine Spark DC 8 + 3 + PB); the target is
-- an Ogre (AC 11, 68 HP, CON save +3, DEX save -1) unless a test says otherwise.
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local stats = require("rules.stats")
local features = require("rules.features")
local damage = require("rules.damage")

local OGRE = { id = "ogre", kind = "ogre", col = 1, row = 0 }
local WIS = { str = 10, dex = 14, con = 14, int = 10, wis = 16, cha = 10 }

-- Proficiency Bonus by Cleric level (p. 36): +2 to level 4, +3 to 8, +4 to 12, +5 to 16, +6.
local function proficiency(level)
    if level <= 4 then return 2 elseif level <= 8 then return 3 elseif level <= 12 then return 4
    elseif level <= 16 then return 5 end
    return 6
end

-- The sheet's spellcasting block: Wisdom 16, the spell save DC 8 + 3 + PB and the given spells.
local function casting(level, spells, slots)
    return { ability = "wis", attack_bonus = 3 + proficiency(level), save_dc = 8 + 3 + proficiency(level),
        slots = slots or { { level = 1, count = 4 }, { level = 2, count = 3 } }, spells = spells or {} }
end

local function start(opts)
    opts.class = "cleric"
    opts.abilities = opts.abilities or WIS
    opts.spellcasting = opts.spellcasting or casting(opts.level or 1)
    opts.monsters = opts.monsters or { OGRE }
    K.start(opts)
    H.activate(opts.id or "hero")
end

-- One weapon attack outside the action economy (a second attack in the same turn).
local function swing(target, weapon, mode)
    local ctx = H.ctx()
    local view = H.view("hero")
    attack.weapon_attack(ctx, view, H.view(target), stats.attack(view.stats, weapon or "shortsword"),
        { mode = mode or "melee" })
    return ctx.events
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end
local function feature(id, extra)
    local action = { kind = "feature", feature = id }
    for key, value in pairs(extra or {}) do action[key] = value end
    return rules.apply("hero", action)
end

---------------------------------------------------------------- Channel Divinity (p. 37)

H.test("channel_divinity_two_uses_at_level_2_three_at_6_four_at_18", function()
    start({ level = 2 })
    t.eq(features.left(H.view("hero"), "channel_divinity"), 2)
    start({ level = 6, id = "six" })
    t.eq(features.left(H.view("six"), "channel_divinity"), 3)
    start({ level = 18, id = "eighteen" })
    t.eq(features.left(H.view("eighteen"), "channel_divinity"), 4)
end)

H.test("channel_divinity_no_uses_before_level_2", function()
    start({ level = 1 })
    t.eq(features.left(H.view("hero"), "channel_divinity"), 0)
    local ok, reason = feature("divine_spark", { option = "heal", target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "unknown_feature")
end)

---------------------------------------------------------------- Divine Spark (p. 37)

H.test("divine_spark_necrotic_failed_save_takes_the_whole_total", function()
    start({ level = 2 })
    H.rig({ { 6 }, { 2 } })                              -- 1d8 = 6, +3 = 9; the Ogre's CON save 2 + 3 = 5 < 13
    local ok, events = feature("divine_spark", { option = "necrotic", target = "ogre" })
    t.eq(ok, true)
    t.eq(first(events, "divine_spark").total, 9)
    t.eq(hp("ogre"), 68 - 9)
end)

H.test("divine_spark_saved_takes_half_rounded_down", function()
    start({ level = 2 })
    H.rig({ { 6 }, { 10 } })                             -- 9 total; the save 10 + 3 = 13 succeeds
    feature("divine_spark", { option = "radiant", target = "ogre" })
    t.eq(hp("ogre"), 68 - 4)
end)

H.test("divine_spark_heal_restores_the_total_up_to_the_maximum", function()
    start({ level = 2, allies = { { id = "ally", class = "fighter", level = 1, hp = 30, col = 2, row = 0 } } })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 4 } })                                     -- 4 + 3 = 7 restored
    local ok = feature("divine_spark", { option = "heal", target = "ally" })
    t.eq(ok, true)
    t.eq(hp("ally"), 12)
end)

H.test("divine_spark_dice_follow_the_level_2d8_at_7", function()
    start({ level = 7 })
    H.rig({ { 3, 5 } })                                  -- 2d8 = 8, +3 = 11 restored
    local ok, events = feature("divine_spark", { option = "heal", target = "ogre" })
    t.eq(ok, true)
    t.eq(first(events, "divine_spark").total, 11)
end)

H.test("divine_spark_supreme_healing_takes_the_top_face_of_each_die", function()
    start({ level = 17, allies = { { id = "ally", class = "fighter", level = 1, hp = 60, col = 2, row = 0 } } })
    H.patch("ally", "health", { hp = 5 })                 -- no dice rolled: 3d8 at their maximum = 24, +3 = 27
    feature("divine_spark", { option = "heal", target = "ally" })
    t.eq(hp("ally"), 32)
end)

H.test("divine_spark_needs_an_action_and_30_feet", function()
    start({ level = 2, monsters = { { id = "ogre", kind = "ogre", col = 7, row = 0 } } })
    local ok, reason = feature("divine_spark", { option = "radiant", target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "out_of_range")
    H.patch("hero", "res", { action = 0 })
    ok, reason = feature("divine_spark", { option = "radiant", target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "no_action")
end)

H.test("divine_spark_two_uses_then_none", function()
    start({ level = 2 })
    H.rig({ { 1 }, { 20 }, { 1 }, { 20 } })
    t.eq(feature("divine_spark", { option = "radiant", target = "ogre" }), true)
    H.activate("hero")
    t.eq(feature("divine_spark", { option = "radiant", target = "ogre" }), true)
    H.activate("hero")
    local ok, reason = feature("divine_spark", { option = "radiant", target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

---------------------------------------------------------------- Turn Undead and Sear Undead (pp. 37-38)

H.test("turn_undead_failed_save_is_frightened_and_incapacitated", function()
    start({ level = 2, monsters = { { id = "skel", kind = "skeleton", col = 1, row = 0 } } })
    H.rig({ { 10 } })                                    -- skeleton WIS save 10 - 1 = 9 < DC 13
    local ok = feature("turn_undead", { target = "skel" })
    t.eq(ok, true)
    t.eq(H.view("skel").conditions.frightened ~= nil, true)
    t.eq(H.view("skel").conditions.incapacitated ~= nil, true)
end)

H.test("turn_undead_saved_creature_is_not_affected", function()
    start({ level = 2, monsters = { { id = "skel", kind = "skeleton", col = 1, row = 0 } } })
    H.rig({ { 15 } })                                    -- 15 - 1 = 14 >= 13
    feature("turn_undead", { target = "skel" })
    t.eq(H.view("skel").conditions.frightened, nil)
end)

H.test("turn_undead_ends_when_the_undead_takes_damage", function()
    start({ level = 2, monsters = { { id = "skel", kind = "skeleton", col = 1, row = 0 } } })
    H.rig({ { 10 } })
    feature("turn_undead", { target = "skel" })
    damage.apply(H.ctx(), H.view("skel"), { { type = "bludgeoning", total = 1, faces = {}, sides = 0, bonus = 1 } },
        { cause = "attack" })
    t.eq(H.view("skel").conditions.frightened, nil)
    t.eq(H.view("skel").conditions.incapacitated, nil)
end)

H.test("turn_undead_skips_the_living_and_the_far", function()
    start({ level = 2, monsters = { { id = "ogre", kind = "ogre", col = 1, row = 0 } } })
    local ok, reason = feature("turn_undead", { target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "not_undead")
    start({ level = 2, monsters = { { id = "skel", kind = "skeleton", col = 7, row = 0 } } })
    ok, reason = feature("turn_undead", { target = "skel" })
    t.eq(ok, false)
    t.eq(reason, "out_of_range")
end)

H.test("sear_undead_radiant_damage_before_the_conditions", function()
    start({ level = 5, monsters = { { id = "skel", kind = "skeleton", col = 1, row = 0 } } })
    H.rig({ { 4, 4, 4 }, { 5 } })                        -- sear 3d8 = 12 (WIS 16, +3); save 5 - 1 = 4 < DC 14
    local ok, events = feature("turn_undead", { target = "skel", sear = true })
    t.eq(ok, true)
    t.eq(first(events, "turn_undead").sear, 12)
    t.eq(hp("skel"), 13 - 12)
    t.eq(H.view("skel").conditions.frightened ~= nil, true)   -- the damage did not end the effect
end)

H.test("sear_undead_needs_the_option_and_a_failed_save", function()
    start({ level = 5, monsters = { { id = "skel", kind = "skeleton", col = 1, row = 0 } } })
    H.rig({ { 15 } })                                    -- no sear dice rolled: the save is the only roll
    feature("turn_undead", { target = "skel" })
    t.eq(hp("skel"), 13)
end)

---------------------------------------------------------------- Divine Strike (p. 37)

H.test("divine_strike_adds_1d8_radiant_on_a_hit_at_level_7", function()
    start({ level = 7, features = { "divine_strike" } })
    H.rig({ { 15 }, { 4 }, { 6 } })                      -- hit; shortsword 4 + 2; Divine Strike 6
    local _, events = rules.apply("hero", { kind = "attack", attack = "shortsword", target = "ogre" })
    t.eq(first(events, "divine_strike").type, "radiant")
    t.eq(first(events, "divine_strike").dice, 1)
    t.eq(hp("ogre"), 68 - (4 + 2 + 6))
end)

H.test("divine_strike_once_per_turn_and_not_on_a_miss", function()
    start({ level = 7, features = { "divine_strike" } })
    H.rig({ { 2 } })                                     -- a miss: nothing added
    t.eq(#H.named(select(2, rules.apply("hero", { kind = "attack", attack = "shortsword", target = "ogre" })),
        "divine_strike"), 0)
    H.activate("hero")
    H.rig({ { 15 }, { 4 }, { 6 }, { 15 }, { 4 } })       -- hit (Divine Strike), then a second hit: none
    rules.apply("hero", { kind = "attack", attack = "shortsword", target = "ogre" })
    t.eq(#H.named(swing("ogre"), "divine_strike"), 0)
end)

---------------------------------------------------------------- Potent Spellcasting (p. 37)

H.test("potent_spellcasting_adds_wisdom_to_cantrip_damage", function()
    start({ level = 7, features = { "potent_spellcasting" },
        spellcasting = casting(7, { { id = "sacred-flame", prepared = true } }) })
    H.rig({ { 4, 4 }, { 3 } })                           -- Sacred Flame 2d8 = 8, +3 Wisdom; the Ogre's DEX save 3 - 1 fails
    rules.apply("hero", { kind = "cast", spell = "sacred_flame", target = "ogre" })
    t.eq(hp("ogre"), 68 - 11)
end)

H.test("potent_spellcasting_needs_the_feature", function()
    start({ level = 7, features = {},
        spellcasting = casting(7, { { id = "sacred-flame", prepared = true } }) })
    H.rig({ { 4, 4 }, { 3 } })
    rules.apply("hero", { kind = "cast", spell = "sacred_flame", target = "ogre" })
    t.eq(hp("ogre"), 68 - 8)
end)

---------------------------------------------------------------- Preserve Life (p. 40)

H.test("preserve_life_divides_5_per_level_among_bloodied_allies", function()
    start({ level = 3, allies = {
        { id = "a", class = "fighter", level = 1, hp = 20, col = 4, row = 0 },
        { id = "b", class = "fighter", level = 1, hp = 10, col = 5, row = 0 } } })
    H.patch("a", "health", { hp = 4 })                   -- cap 10 - 4 = 6
    H.patch("b", "health", { hp = 2 })                   -- cap 5 - 2 = 3
    local ok = feature("preserve_life", { targets = { "a", "b" } })
    t.eq(ok, true)
    t.eq(hp("a"), 4 + 6)                                  -- pool 15: a gets its cap 6 (7 offered)
    t.eq(hp("b"), 2 + 3)                                  -- then b its cap 3 of the 9 left
    t.eq(features.left(H.view("hero"), "channel_divinity"), 1)
end)

H.test("preserve_life_needs_a_bloodied_creature", function()
    start({ level = 3, allies = { { id = "a", class = "fighter", level = 1, hp = 20, col = 4, row = 0 } } })
    H.patch("a", "health", { hp = 20 })
    local ok, reason = feature("preserve_life", { targets = { "a" } })
    t.eq(ok, false)
    t.eq(reason, "not_bloodied")
end)

---------------------------------------------------------------- Life Domain (p. 40), spells and sheet

H.test("disciple_of_life_adds_2_plus_slot_level_to_a_slotted_heal", function()
    start({ level = 3, features = { "disciple_of_life" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } },
        spellcasting = casting(3, { { id = "cure-wounds", prepared = true } }) })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 3, 4 } })                                  -- 2d8 = 7, +3 Wisdom, +2 + slot 1 = 3: 13
    rules.apply("hero", { kind = "cast", spell = "cure_wounds", target = "ally" })
    t.eq(hp("ally"), 18)
end)

H.test("disciple_of_life_needs_the_feature", function()
    start({ level = 3, features = {}, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } },
        spellcasting = casting(3, { { id = "cure-wounds", prepared = true } }) })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 3, 4 } })
    rules.apply("hero", { kind = "cast", spell = "cure_wounds", target = "ally" })
    t.eq(hp("ally"), 15)
end)

H.test("life_domain_spells_are_sheet_numbers_defined_on_page_40", function()
    start({ level = 3 })
    t.eq(features.get("life_domain_spells").page, 40)
end)

---------------------------------------------------------------- Divine Intervention (p. 38)

H.test("divine_intervention_one_use_per_long_rest", function()
    start({ level = 10, features = { "divine_intervention" } })
    t.eq(features.left(H.view("hero"), "divine_intervention"), 1)
    features.spend(H.view("hero"), "divine_intervention")
    t.eq(features.left(H.view("hero"), "divine_intervention"), 0)
end)

H.test("divine_intervention_not_before_level_10", function()
    start({ level = 9, features = {} })
    t.eq(features.left(H.view("hero"), "divine_intervention"), 0)
end)

H.test("divine_intervention_casts_a_cleric_spell_without_a_slot", function()
    start({ level = 10, features = { "divine_intervention" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } } })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 4, 4 } })                                  -- cure wounds 2d8 = 8, +3 Wisdom: 11
    local slots = H.view("hero").res.slots[1]
    local ok, events = feature("divine_intervention", { spell = "cure_wounds", target = "ally" })
    t.eq(ok, true)
    t.eq(hp("ally"), 16)
    t.eq(H.view("hero").res.slots[1], slots)             -- no slot spent
    t.eq(H.view("hero").res.action, 0)                   -- the Magic action
    t.eq(features.left(H.view("hero"), "divine_intervention"), 0)
    t.ok(first(events, "spell_cast") ~= nil)
end)

H.test("divine_intervention_refuses_a_spell_above_level_5_and_a_reaction", function()
    start({ level = 10, features = { "divine_intervention" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } } })
    local ok, reason = feature("divine_intervention", { spell = "heal", target = "ally" })
    t.eq(ok, false)
    t.eq(reason, "spell_level")
    ok, reason = feature("divine_intervention", { spell = "shield", target = "hero" })
    t.eq(ok, false)
    t.eq(reason, "reaction_spell")
    t.eq(features.left(H.view("hero"), "divine_intervention"), 1)   -- nothing spent
    t.eq(H.view("hero").res.action, 1)
end)

H.test("divine_intervention_once_until_a_long_rest_and_needs_the_action", function()
    start({ level = 10, features = { "divine_intervention" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } } })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 4, 4 } })
    t.eq(feature("divine_intervention", { spell = "cure_wounds", target = "ally" }), true)
    H.activate("hero")
    local ok, reason = feature("divine_intervention", { spell = "cure_wounds", target = "ally" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
    H.patch("hero", "res", { action = 0 })
    ok, reason = feature("divine_intervention", { spell = "cure_wounds", target = "ally" })
    t.eq(ok, false)
    t.eq(reason, "no_action")
end)

-- Greater Divine Intervention (level 20): Wish, here duplicating a level 1 spell with no slot.
H.test("greater_divine_intervention_wish_duplicates_a_spell_for_the_use", function()
    start({ level = 20, features = { "divine_intervention", "greater_divine_intervention" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } } })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 4, 4 } })
    local ok = feature("divine_intervention", { spell = "wish", duplicate = { spell = "cure_wounds", target = "ally" } })
    t.eq(ok, true)
    t.eq(hp("ally"), 16)
    t.eq(features.left(H.view("hero"), "divine_intervention"), 0)
end)

H.test("wish_needs_greater_divine_intervention", function()
    start({ level = 10, features = { "divine_intervention" } })
    local ok, reason = feature("divine_intervention", { spell = "wish", duplicate = { spell = "cure_wounds", target = "hero" } })
    t.eq(ok, false)
    t.eq(reason, "spell_level")
end)

-- PENDING (needs core): Greater Divine Intervention's 2d4 Long Rests wait. The use refills at the
-- next Long Rest until a rest counter exists. requests-cleric.md.
H.test("PENDING_greater_divine_intervention_2d4_long_rests_need_core", function()
    t.ok(features.get("greater_divine_intervention") ~= nil)
end)

H.test("blessed_healer_regains_2_plus_slot_after_a_slotted_heal_on_another", function()
    start({ level = 6, features = { "blessed_healer" }, allies = { { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } },
        spellcasting = casting(6, { { id = "cure-wounds", prepared = true } }) })
    H.patch("hero", "health", { hp = 10 })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 4, 4 } })                                  -- cure wounds 8 + 3 = 11 to the ally; slot 1: +3 to the caster
    rules.apply("hero", { kind = "cast", spell = "cure_wounds", target = "ally" })
    t.eq(hp("ally"), 16)
    t.eq(hp("hero"), 13)
end)

H.test("blessed_healer_not_for_a_heal_on_self_a_free_cast_or_without_the_feature", function()
    local spellcasting = casting(6, { { id = "cure-wounds", prepared = true } })
    start({ level = 6, features = { "blessed_healer" }, spellcasting = spellcasting })
    H.patch("hero", "health", { hp = 10 })
    H.rig({ { 4, 4 } })
    rules.apply("hero", { kind = "cast", spell = "cure_wounds", target = "hero" })
    t.eq(hp("hero"), 21)                                 -- 11 healed, no Blessed Healer on oneself
    start({ level = 10, features = { "divine_intervention", "blessed_healer" },
        allies = { { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } } })
    H.patch("hero", "health", { hp = 10 })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 4, 4 } })
    feature("divine_intervention", { spell = "cure_wounds", target = "ally" })
    t.eq(hp("hero"), 10)                                 -- a free cast has no slot
    start({ level = 6, features = {}, allies = { { id = "ally", class = "fighter", level = 1, hp = 30, col = 0, row = 1 } },
        spellcasting = spellcasting })
    H.patch("hero", "health", { hp = 10 })
    H.patch("ally", "health", { hp = 5 })
    H.rig({ { 4, 4 } })
    rules.apply("hero", { kind = "cast", spell = "cure_wounds", target = "ally" })
    t.eq(hp("hero"), 10)
end)

-- PENDING (needs core): Supreme Healing on spell healing dice (rules/spells.lua heal_amount: spell
-- heals are not a dice hook yet). requests-cleric.md.
H.test("PENDING_supreme_healing_spells_need_core", function()
    t.ok(features.get("supreme_healing") ~= nil)
end)

H.test("improved_blessed_strikes_potent_temp_hp_to_a_chosen_creature", function()
    start({ level = 7, features = { "potent_spellcasting", "improved_blessed_strikes" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 20, col = 4, row = 0 } },
        spellcasting = casting(7, { { id = "sacred-flame", prepared = true } }) })
    H.rig({ { 4, 4 }, { 3 } })                           -- Sacred Flame 2d8 = 8, +3 Wisdom; the Ogre's DEX save fails
    rules.apply("hero", { kind = "cast", spell = "sacred_flame", target = "ogre", temp_hp_to = "ally" })
    t.eq(hp("ogre"), 68 - 11)
    t.eq(H.view("ally").health.temp, 6)                  -- 2 x Wisdom modifier
end)

H.test("improved_blessed_strikes_needs_damage_and_the_option", function()
    start({ level = 7, features = { "potent_spellcasting", "improved_blessed_strikes" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 20, col = 4, row = 0 } },
        spellcasting = casting(7, { { id = "sacred-flame", prepared = true } }) })
    H.rig({ { 4, 4 }, { 20 } })                          -- the Ogre's DEX save succeeds: no damage, no Temporary Hit Points
    rules.apply("hero", { kind = "cast", spell = "sacred_flame", target = "ogre", temp_hp_to = "ally" })
    t.eq(hp("ogre"), 68)
    t.eq(H.view("ally").health.temp or 0, 0)
    start({ level = 7, features = { "potent_spellcasting" }, allies = {
        { id = "ally", class = "fighter", level = 1, hp = 20, col = 4, row = 0 } },
        spellcasting = casting(7, { { id = "sacred-flame", prepared = true } }) })
    H.rig({ { 4, 4 }, { 3 } })                           -- no Improved Blessed Strikes: no Temporary Hit Points
    rules.apply("hero", { kind = "cast", spell = "sacred_flame", target = "ogre", temp_hp_to = "ally" })
    t.eq(H.view("ally").health.temp or 0, 0)
end)

-- PENDING (needs core): Channel Divinity regains one use on a Short Rest (the core recharge refills all).
H.test("PENDING_channel_divinity_short_rest_one_use_needs_core", function()
    t.ok(features.get("channel_divinity") ~= nil)
end)

-- PENDING (needs core): Turn Undead ends early when the Cleric is Incapacitated or dies.
H.test("PENDING_turn_undead_ends_when_the_cleric_is_incapacitated_needs_core", function()
    t.ok(features.get("turn_undead") ~= nil)
end)

-- Named sheet entries: Blessed Strikes (its options are the Divine Strike and Potent Spellcasting ids,
-- tested above), Protector and Thaumaturge are the core's (not defined here).
H.test("blessed_strikes_is_defined_on_page_37", function()
    t.eq(features.get("blessed_strikes").page, 37)
end)
