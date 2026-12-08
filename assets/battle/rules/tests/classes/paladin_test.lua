-- Paladin features (SRD 5.2.1 pp. 53-57) and the Oath of Devotion (pp. 56-57): each with its effect
-- in numbers and its limit. The hero is a sheet Paladin (STR 16, WIS 12, CHA 16 unless a test says
-- otherwise); the target is an Ogre (AC 11, 68 HP, WIS save -2 by default).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local conditions = require("rules.conditions")
local features = require("rules.features")
local saves = require("rules.saves")

local OGRE = { id = "ogre", kind = "ogre", col = 1, row = 0 }
local STRONG_CHARMING = { str = 16, dex = 12, con = 14, int = 10, wis = 12, cha = 16 }

local function start(opts)
    opts.class = "paladin"
    opts.abilities = opts.abilities or STRONG_CHARMING
    opts.monsters = opts.monsters or { OGRE }
    opts.spellcasting = opts.spellcasting or { ability = "cha", attack_bonus = 7, save_dc = 15 }
    K.start(opts)
    H.activate("hero")
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end
local function pool() return features.left(H.view("hero"), "lay_on_hands") end
local function uses(name) return features.left(H.view("hero"), name) end
local function refresh_bonus() H.patch("hero", "res", { bonus_action = 1 }) end
local function refresh_action() H.patch("hero", "res", { action = 1 }) end
local function no_channel_divinity()
    H.patch("hero", "res", { uses = { channel_divinity = { left = 0, max = 2, recharge = "short" } } })
end

---------------------------------------------------------------- Lay On Hands (p. 53)

H.test("lay_on_hands_heals_from_the_pool", function()
    start({ level = 5, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    t.eq(pool(), 25)
    t.ok(rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "hero", amount = 7 }))
    t.eq(hp("hero"), 17)
    t.eq(pool(), 18)
end)

H.test("lay_on_hands_cures_poisoned_for_5_from_the_pool", function()
    start({ level = 5, hp = 40 })
    H.give("hero", "poisoned")
    t.ok(rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "hero", cure = { "poisoned" } }))
    t.eq(conditions.has(H.view("hero"), "poisoned"), false)
    t.eq(pool(), 20)
end)

H.test("lay_on_hands_pool_runs_out_at_5_times_the_level", function()
    start({ level = 5, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "hero", amount = 26 })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
    t.eq(hp("hero"), 10)
end)

H.test("lay_on_hands_needs_the_bonus_action", function()
    start({ level = 5, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "hero", amount = 1 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "hero", amount = 1 })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

H.test("lay_on_hands_reaches_5_feet_only", function()
    start({ level = 5, hp = 40, allies = { { id = "ally", class = "fighter", level = 1, col = 0, row = 2 } } })
    H.patch("ally", "health", { hp = 1 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "ally", amount = 3 })
    t.eq(ok, false)
    t.eq(reason, "out_of_reach")
    H.place("ally", 0, 1)
    t.ok(rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "ally", amount = 3 }))
    t.eq(hp("ally"), 4)
end)

H.test("restoring_touch_cures_each_listed_condition_for_5", function()
    start({ level = 14, hp = 60, allies = { { id = "ally", class = "fighter", level = 1, col = 0, row = 1 } } })
    H.give("ally", "frightened")
    H.give("ally", "stunned")
    t.ok(rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "ally",
        cure = { "frightened", "stunned" } }))
    t.eq(conditions.has(H.view("ally"), "frightened"), false)
    t.eq(conditions.has(H.view("ally"), "stunned"), false)
    t.eq(pool(), 70 - 10)
end)

H.test("restoring_touch_not_before_level_14", function()
    start({ level = 13, hp = 60, allies = { { id = "ally", class = "fighter", level = 1, col = 0, row = 1 } } })
    H.give("ally", "frightened")
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "lay_on_hands", target = "ally",
        cure = { "frightened" } })
    t.eq(ok, false)
    t.eq(reason, "not_curable")
    t.eq(conditions.has(H.view("ally"), "frightened"), true)
end)

---------------------------------------------------------------- Divine Sense (p. 54)

H.test("divine_sense_detects_fiends_and_undead_within_60_feet", function()
    start({ level = 3, monsters = { OGRE, { id = "skeleton", kind = "skeleton", col = 12, row = 0 },
        { id = "lemure", kind = "lemure", col = 13, row = 0 } } })
    local ok, events = rules.apply("hero", { kind = "feature", feature = "divine_sense" })
    t.ok(ok)
    local detected = first(events, "divine_sense").detected
    t.eq(#detected, 1)
    t.eq(detected[1].id, "skeleton")
    t.eq(hp("hero"), 24)
end)

H.test("divine_sense_needs_a_bonus_action_and_channel_divinity", function()
    start({ level = 3 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "divine_sense" }))
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "divine_sense" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
    refresh_bonus()
    t.ok(rules.apply("hero", { kind = "feature", feature = "divine_sense" }))
    refresh_bonus()
    local last, why = rules.apply("hero", { kind = "feature", feature = "divine_sense" })
    t.eq(last, false)
    t.eq(why, "no_uses")
end)

---------------------------------------------------------------- Sacred Weapon (Devotion, p. 56)

H.test("sacred_weapon_adds_charisma_to_attacks_with_that_weapon", function()
    start({ level = 3, attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "sacred_weapon", weapon = "longsword" }))
    H.rig({ { 10 }, { 4 } })
    local _, events = rules.apply("hero", { kind = "attack", attack = "longsword", target = "ogre" })
    t.eq(first(events, "attack_roll").total, 10 + 5 + 3)
    t.eq(uses("channel_divinity"), 1)
end)

H.test("sacred_weapon_radiant_option_deals_radiant_damage", function()
    start({ level = 3, attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "sacred_weapon", weapon = "longsword", radiant = true }))
    H.rig({ { 15 }, { 4 } })
    local _, events = rules.apply("hero", { kind = "attack", attack = "longsword", target = "ogre" })
    t.ok(first(events, "sacred_weapon_radiant"))
    t.eq(hp("ogre"), 68 - (4 + 3))
end)

H.test("sacred_weapon_limits_weapon_action_and_uses", function()
    start({ level = 3, attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") } })
    H.patch("hero", "res", { action = 0 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "sacred_weapon", weapon = "longsword" })
    t.eq(ok, false)
    t.eq(reason, "no_action")
    refresh_action()
    ok, reason = rules.apply("hero", { kind = "feature", feature = "sacred_weapon", weapon = "shortbow" })
    t.eq(ok, false)
    t.eq(reason, "not_melee_weapon")
end)

H.test("sacred_weapon_without_channel_divinity_uses", function()
    start({ level = 3, attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") } })
    no_channel_divinity()
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "sacred_weapon", weapon = "longsword" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("sacred_weapon_imbue_is_replaced_not_stacked", function()
    start({ level = 3, attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") } })
    rules.apply("hero", { kind = "feature", feature = "sacred_weapon", weapon = "longsword" })
    refresh_action()
    rules.apply("hero", { kind = "feature", feature = "sacred_weapon", weapon = "longsword", radiant = true })
    t.eq(#H.view("hero").conditions.sacred_weapon.instances, 1)
    t.eq(uses("channel_divinity"), 0)
end)

---------------------------------------------------------------- Radiant Strikes (p. 55)

H.test("radiant_strikes_adds_1d8_radiant_on_a_melee_hit", function()
    start({ level = 11, attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") } })
    H.rig({ { 15 }, { 4 }, { 6 } })
    rules.apply("hero", { kind = "attack", attack = "longsword", target = "ogre" })
    t.eq(hp("ogre"), 68 - (4 + 3 + 6))
end)

H.test("radiant_strikes_not_before_level_11", function()
    start({ level = 10, attacks = { K.attack("longsword", "melee", 5, "1d8+3", "slashing", "str") } })
    H.rig({ { 15 }, { 4 } })
    rules.apply("hero", { kind = "attack", attack = "longsword", target = "ogre" })
    t.eq(hp("ogre"), 68 - (4 + 3))
end)

H.test("radiant_strikes_not_on_a_ranged_attack", function()
    start({ level = 11, monsters = { { id = "ogre", kind = "ogre", col = 4, row = 0 } } })
    H.rig({ { 15 }, { 4 } })
    rules.apply("hero", { kind = "attack", attack = "shortbow", target = "ogre", mode = "ranged" })
    t.eq(hp("ogre"), 68 - (4 + 1))
end)

---------------------------------------------------------------- Aura of Protection (p. 55)

H.test("aura_of_protection_adds_charisma_to_allies_and_self_saves", function()
    start({ level = 6, hp = 40, allies = { { id = "ally", class = "fighter", level = 1, col = 2, row = 1 } } })
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("ally"), "wis", 15, {}).bonus, 1 + 3)
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("hero"), "wis", 15, {}).bonus, 1 + 3 + 3)
end)

H.test("aura_of_protection_minimum_bonus_is_plus_1", function()
    start({ level = 6, abilities = { str = 16, dex = 12, con = 14, int = 10, wis = 12, cha = 8 },
        allies = { { id = "ally", class = "fighter", level = 1, col = 2, row = 1 } } })
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("ally"), "wis", 15, {}).bonus, 1 + 1)
end)

H.test("aura_of_protection_reaches_10_feet_not_15", function()
    start({ level = 6, allies = { { id = "near", class = "fighter", level = 1, col = 2, row = 1 },
        { id = "far", class = "fighter", level = 1, col = 3, row = 0 } } })
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("near"), "wis", 15, {}).bonus, 1 + 3)
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("far"), "wis", 15, {}).bonus, 1)
end)

H.test("aura_of_protection_expands_to_30_feet_at_level_18", function()
    start({ level = 18, allies = { { id = "near", class = "fighter", level = 1, col = 6, row = 0 },
        { id = "far", class = "fighter", level = 1, col = 7, row = 0 } } })
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("near"), "wis", 15, {}).bonus, 1 + 3)
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("far"), "wis", 15, {}).bonus, 1)
end)

H.test("aura_of_protection_is_inactive_while_incapacitated", function()
    start({ level = 6, allies = { { id = "ally", class = "fighter", level = 1, col = 2, row = 1 } } })
    H.give("hero", "incapacitated")
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("ally"), "wis", 15, {}).bonus, 1)
end)

H.test("aura_of_protection_one_aura_per_creature_the_larger_bonus", function()
    start({ level = 6, allies = { { id = "ally", class = "paladin", level = 6, col = 0, row = 1,
        abilities = { str = 16, dex = 12, con = 14, int = 10, wis = 12, cha = 10 } } } })
    H.rig({ { 10 } })
    -- The ally's wis save: +1 (WIS 12) +3 (Proficiency), plus the hero's aura (+3, the larger), not its own (+1).
    t.eq(saves.roll(H.ctx(), H.view("ally"), "wis", 15, {}).bonus, 1 + 3 + 3)
end)

---------------------------------------------------------------- Abjure Foes (p. 55)

H.test("abjure_foes_frightens_a_target_that_fails_its_wisdom_save", function()
    start({ level = 9 })
    H.rig({ { 2 } })
    local ok, events = rules.apply("hero", { kind = "feature", feature = "abjure_foes", targets = { "ogre" } })
    t.ok(ok)
    t.eq(first(events, "abjure_foes").dc, 15)
    t.eq(first(events, "abjure_foes").success, false)
    t.eq(conditions.has(H.view("ogre"), "frightened"), true)
    t.eq(uses("channel_divinity"), 1)
    t.eq(H.view("hero").res.action, 0)
end)

H.test("abjure_foes_a_successful_save_keeps_the_target", function()
    start({ level = 9 })
    H.rig({ { 20 } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "abjure_foes", targets = { "ogre" } }))
    t.eq(conditions.has(H.view("ogre"), "frightened"), false)
end)

H.test("abjure_foes_targets_up_to_charisma_modifier_min_1", function()
    start({ level = 9, abilities = { str = 16, dex = 12, con = 14, int = 10, wis = 12, cha = 10 },
        monsters = { OGRE, { id = "ogre2", kind = "ogre", col = 1, row = 1 } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "abjure_foes", targets = { "ogre", "ogre2" } })
    t.eq(ok, false)
    t.eq(reason, "too_many_targets")
end)

H.test("abjure_foes_reaches_60_feet_only", function()
    start({ level = 9, monsters = { { id = "ogre", kind = "ogre", col = 13, row = 0 } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "abjure_foes", targets = { "ogre" } })
    t.eq(ok, false)
    t.eq(reason, "out_of_range")
end)

H.test("abjure_foes_needs_channel_divinity_and_an_action", function()
    start({ level = 9 })
    no_channel_divinity()
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "abjure_foes", targets = { "ogre" } })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
    start({ level = 9 })
    H.patch("hero", "res", { action = 0 })
    ok, reason = rules.apply("hero", { kind = "feature", feature = "abjure_foes", targets = { "ogre" } })
    t.eq(ok, false)
    t.eq(reason, "no_action")
end)

---------------------------------------------------------------- Holy Nimbus (Devotion, p. 57)

H.test("holy_nimbus_gives_advantage_on_saves_forced_by_fiends", function()
    start({ level = 20, monsters = { OGRE, { id = "lemure", kind = "lemure", col = 5, row = 5 } } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "holy_nimbus" }))
    H.rig({ { 4, 17 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 15, { source = "lemure" })
    t.eq(result.mode, "advantage")
    t.eq(result.kept, 17)
end)

H.test("holy_nimbus_gives_no_advantage_against_a_giant", function()
    start({ level = 20, monsters = { OGRE } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "holy_nimbus" }))
    H.rig({ { 4 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 15, { source = "ogre" })
    t.eq(result.mode, "normal")
end)

H.test("holy_nimbus_once_per_long_rest", function()
    start({ level = 20 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "holy_nimbus" }))
    refresh_bonus()
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "holy_nimbus" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)
