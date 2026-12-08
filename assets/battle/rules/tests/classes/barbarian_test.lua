-- Barbarian features (SRD 5.2.1 pp. 28-30) and the Path of the Berserker (p. 30): each with its
-- effect in numbers and its limit. The hero is a sheet Barbarian (STR 16, DEX 16, CON 14) with a
-- Greataxe (1d12+3, PB to hit); the target is an Ogre (AC 11, 68 HP, WIS save -2).
-- PENDING (printed; see artifacts/tmp/battle-splat/requests-barbarian.md): Retaliation (R4), the
-- approach move of Forceful Blow and the Opportunity Attack part of Staggering Blow (R3), and the
-- massive-damage test of Relentless Rage on the damage left after temporary Hit Points (R8).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local features = require("rules.features")
local movement = require("rules.movement")
local saves = require("rules.saves")
local stats = require("rules.stats")
local state = require("rules.state")
local turn = require("rules.turn")
local common = require("data.classes.common")
local barbarian = require("data.classes.barbarian")

local STRONG = { str = 16, dex = 16, con = 14, int = 10, wis = 10, cha = 10 }
local OGRE = { id = "ogre", kind = "ogre", col = 1, row = 0 }

local function start(opts)
    opts.class = "barbarian"
    opts.abilities = opts.abilities or STRONG
    local proficiency = common.proficiency[opts.level]
    opts.attacks = opts.attacks or { K.attack("greataxe", "melee", 3 + proficiency, "1d12+3", "slashing", "str") }
    opts.monsters = opts.monsters or { OGRE }
    K.start(opts)
    H.activate("hero")
end

-- The hero attacks the target through rules.apply; returns ok, events.
local function strike(target, weapon)
    return rules.apply("hero", { kind = "attack", attack = weapon or "greataxe", target = target or "ogre" })
end

-- One weapon attack outside the action economy (a second attack in the same turn).
local function swing(target, weapon)
    local ctx = H.ctx()
    local view = H.view("hero")
    local result = attack.weapon_attack(ctx, view, H.view(target), stats.attack(view.stats, weapon or "greataxe"),
        { mode = "melee" })
    return ctx.events, result
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end
local function rage_uses_left() return features.left(H.view("hero"), "rage") end

-- Set one limited-use record's left count of the hero.
local function set_uses(name, left)
    local view = H.view("hero")
    view.res.uses[name].left = left
    state.put(view, "res")
end

-- The Initiative-style check_roll for the hero (features run as the core runs them).
local function initiative_check()
    local view = H.view("hero")
    return features.run("check_roll", H.ctx(), { checker = view, ability = "dex", initiative = true,
        reason = "initiative", proficient = false, advantage = {}, disadvantage = {}, bonus = 0 }, { view }, { view })
end

---------------------------------------------------------------- Rage (p. 28-29)

H.test("rage_resists_bludgeoning_piercing_and_slashing", function()
    start({ level = 1, hp = 30 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    local event = damage.apply(H.ctx(), H.view("hero"), {
        { type = "slashing", total = 9, faces = {}, sides = 0, bonus = 9 },
        { type = "fire", total = 5, faces = {}, sides = 0, bonus = 5 },
    }, { cause = "test" })
    t.eq(event.total, 4 + 5)
    t.eq(hp("hero"), 30 - 9)
end)

H.test("rage_resistance_needs_the_rage", function()
    start({ level = 1, hp = 30 })
    local event = damage.apply(H.ctx(), H.view("hero"), {
        { type = "slashing", total = 9, faces = {}, sides = 0, bonus = 9 },
    }, { cause = "test" })
    t.eq(event.total, 9)
    t.eq(hp("hero"), 21)
end)

H.test("rage_damage_bonus_on_a_strength_hit_at_level_3", function()
    start({ level = 3, hp = 24 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 15 }, { 7 } }) -- to hit 15 + 5; greataxe 7 + 3, Rage Damage +2
    local _, events = strike()
    t.eq(first(events, "damage").total, 12)
    t.eq(hp("ogre"), 56)
end)

H.test("rage_damage_bonus_follows_the_level", function()
    start({ level = 9, hp = 72 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 15 }, { 7 } }) -- greataxe 7 + 3, Rage Damage +3 at level 9
    strike()
    t.eq(hp("ogre"), 68 - 13)
end)

H.test("rage_damage_only_on_strength_attacks", function()
    start({ level = 3, hp = 24, attacks = { K.attack("shortsword", "melee", 5, "1d6+3", "piercing", "dex") } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 15 }, { 4 } }) -- a DEX attack: 4 + 3, no Rage Damage
    strike("ogre", "shortsword")
    t.eq(hp("ogre"), 61)
end)

H.test("rage_damage_needs_the_rage", function()
    start({ level = 3, hp = 24 })
    H.rig({ { 15 }, { 7 } })
    strike()
    t.eq(hp("ogre"), 68 - 10)
end)

H.test("rage_advantage_on_strength_saves", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 2, 18 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "str", 15, {})
    t.eq(result.mode, "advantage")
    t.eq(result.total, 18 + 3 + 2)
end)

H.test("rage_advantage_on_strength_checks", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    local view = H.view("hero")
    local ctx = features.run("check_roll", H.ctx(), { checker = view, ability = "str", skill = "athletics", dc = 15,
        reason = "check", initiative = false, advantage = {}, disadvantage = {}, bonus = 0 }, { view }, { view })
    t.eq(ctx.advantage[1], "rage")
end)

H.test("rage_no_advantage_on_dexterity_saves", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 2 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.mode, "normal")
end)

H.test("rage_enters_with_a_bonus_action_and_uses", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    t.ok(H.view("hero").conditions.raging ~= nil)
    t.eq(rage_uses_left(), 1)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("rage_uses_follow_the_level", function()
    start({ level = 9 })
    t.eq(H.view("hero").res.uses.rage.max, 4)
    start({ level = 1 })
    t.eq(H.view("hero").res.uses.rage.max, 2)
end)

H.test("rage_needs_a_use_and_a_bonus_action", function()
    start({ level = 1 })
    set_uses("rage", 0)
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "rage" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
    start({ level = 1 })
    local view = H.view("hero")
    view.res.bonus_action = 0
    state.put(view, "res")
    ok, reason = rules.apply("hero", { kind = "feature", feature = "rage" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

H.test("rage_cannot_be_entered_twice", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "rage" })
    t.eq(ok, false)
    t.eq(reason, "already_raging")
end)

H.test("rage_lasts_until_the_end_of_the_next_turn", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    turn.finish(H.ctx(), "hero")
    t.ok(H.view("hero").conditions.raging ~= nil)
    H.activate("hero")
    turn.finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.raging, nil)
end)

H.test("rage_extended_by_a_bonus_action_on_the_next_turn", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    turn.finish(H.ctx(), "hero")
    H.activate("hero")
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage", option = "extend" }))
    turn.finish(H.ctx(), "hero")
    t.ok(H.view("hero").conditions.raging ~= nil)
    H.activate("hero")
    turn.finish(H.ctx(), "hero")
    t.eq(H.view("hero").conditions.raging, nil)
end)

H.test("rage_extension_not_on_the_turn_it_began", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "rage", option = "extend" })
    t.eq(ok, false)
    t.eq(reason, "not_extendable")
end)

H.test("rage_extended_by_an_attack_on_the_next_turn", function()
    start({ level = 3, hp = 24 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    turn.finish(H.ctx(), "hero")
    H.activate("hero")
    H.rig({ { 15 }, { 7 } })
    strike()
    turn.finish(H.ctx(), "hero")
    t.ok(H.view("hero").conditions.raging ~= nil)
end)

H.test("rage_ends_at_a_turn_start_when_incapacitated", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.give("hero", "incapacitated")
    H.activate("hero")
    t.eq(H.view("hero").conditions.raging, nil)
end)

---------------------------------------------------------------- Unarmored Defense, Weapon Mastery (pp. 28-29)

H.test("unarmored_defense_is_the_sheet_armor_class", function()
    start({ level = 1, ac = 15 })
    t.eq(H.view("hero").stats.ac, 15)
end)

H.test("weapon_mastery_count_by_level", function()
    t.eq(barbarian.columns.weapon_mastery[1], 2)
    t.eq(barbarian.columns.weapon_mastery[4], 3)
    t.eq(barbarian.columns.weapon_mastery[10], 4)
end)

---------------------------------------------------------------- Danger Sense (p. 29)

H.test("danger_sense_advantage_on_dexterity_saves", function()
    start({ level = 2 })
    H.rig({ { 2, 18 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.mode, "advantage")
    t.eq(result.total, 18 + 3)
end)

H.test("danger_sense_not_while_incapacitated", function()
    start({ level = 2 })
    H.give("hero", "incapacitated")
    H.rig({ { 2 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.mode, "normal")
end)

H.test("danger_sense_not_at_level_1", function()
    start({ level = 1 })
    H.rig({ { 2 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.mode, "normal")
end)

---------------------------------------------------------------- Reckless Attack (p. 29)

H.test("reckless_attack_advantage_on_strength_attacks", function()
    start({ level = 2 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "reckless_attack" }))
    H.rig({ { 15, 3 }, { 7 } }) -- advantage; greataxe 7 + 3
    local _, events = strike()
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
    t.eq(hp("ogre"), 68 - 10)
end)

H.test("reckless_attack_gives_attacks_against_you_advantage", function()
    start({ level = 2 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "reckless_attack" }))
    H.rig({ { 15, 3 }, { 5, 5 } }) -- advantage; the greatclub hits, 2d8 damage
    local result = attack.weapon_attack(H.ctx(), H.view("ogre"), H.view("hero"),
        stats.attack(H.view("ogre").stats, "greatclub"), { mode = "melee" })
    t.eq(result.roll_mode, "advantage")
end)

H.test("reckless_attack_only_before_the_first_attack_roll", function()
    start({ level = 2 })
    H.rig({ { 2 } })
    strike()
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "reckless_attack" })
    t.eq(ok, false)
    t.eq(reason, "not_first_roll")
end)

H.test("reckless_attack_taken_once", function()
    start({ level = 2 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "reckless_attack" }))
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "reckless_attack" })
    t.eq(ok, false)
    t.eq(reason, "already_reckless")
end)

H.test("reckless_attack_ends_at_the_start_of_the_next_turn", function()
    start({ level = 2 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "reckless_attack" }))
    H.activate("hero")
    t.eq(H.view("hero").conditions.reckless, nil)
end)

---------------------------------------------------------------- Extra Attack (granted by id, fighter.lua)

H.test("extra_attack_from_level_5", function()
    start({ level = 5 })
    t.eq(H.view("hero").stats.attacks_per_action, 2)
    start({ level = 4 })
    t.eq(H.view("hero").stats.attacks_per_action or 1, 1)
end)

---------------------------------------------------------------- Fast Movement (p. 29)

H.test("fast_movement_adds_10_feet", function()
    start({ level = 5 })
    t.eq(movement.speed(H.view("hero")), 40)
end)

H.test("fast_movement_not_at_level_4", function()
    start({ level = 4 })
    t.eq(movement.speed(H.view("hero")), 30)
end)

---------------------------------------------------------------- Feral Instinct (p. 29)

H.test("feral_instinct_advantage_on_initiative", function()
    start({ level = 7 })
    local ctx = initiative_check()
    t.eq(ctx.advantage[1], "feral_instinct")
end)

H.test("feral_instinct_not_at_level_6", function()
    start({ level = 6 })
    local ctx = initiative_check()
    t.eq(#ctx.advantage, 0)
end)

---------------------------------------------------------------- Relentless Rage (p. 30)

H.test("relentless_rage_keeps_up_at_twice_the_level", function()
    start({ level = 11, hp = 88 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.patch("hero", "health", { hp = 10 })
    H.rig({ { 4 } }) -- CON save 4 + 2 + PB 4 = 10 against DC 10
    local event = damage.apply(H.ctx(), H.view("hero"), {
        { type = "fire", total = 20, faces = {}, sides = 0, bonus = 20 },
    }, { cause = "test" })
    t.eq(event.result, "kept_up")
    t.eq(hp("hero"), 2 * 11)
end)

H.test("relentless_rage_dc_rises_by_5_after_the_first_use", function()
    start({ level = 11, hp = 88 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.patch("hero", "health", { hp = 10 })
    H.rig({ { 4 } })
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 20, faces = {}, sides = 0, bonus = 20 } },
        { cause = "test" })
    H.patch("hero", "health", { hp = 10 })
    H.rig({ { 8 } }) -- 8 + 6 = 14 fails DC 15 (the second use)
    local event = damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 20, faces = {}, sides = 0, bonus = 20 } },
        { cause = "test" })
    t.eq(event.result, "unconscious")
    t.eq(H.view("hero").res.relentless_uses, 2)
end)

H.test("relentless_rage_needs_the_rage", function()
    start({ level = 11, hp = 88 })
    H.patch("hero", "health", { hp = 10 })
    local event = damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 20, faces = {}, sides = 0, bonus = 20 } },
        { cause = "test" })
    t.eq(event.result, "unconscious")
    t.eq(hp("hero"), 0)
end)

---------------------------------------------------------------- Persistent Rage (p. 30)

H.test("persistent_rage_regains_the_rages_on_initiative", function()
    start({ level = 15, hp = 120 })
    set_uses("rage", 0)
    initiative_check()
    t.eq(rage_uses_left(), 5)
end)

H.test("persistent_rage_regains_only_once", function()
    start({ level = 15, hp = 120 })
    set_uses("rage", 0)
    initiative_check()
    set_uses("rage", 2)
    initiative_check()
    t.eq(rage_uses_left(), 2)
end)

H.test("persistent_rage_lasts_without_extension", function()
    start({ level = 15, hp = 120 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    turn.finish(H.ctx(), "hero")
    H.activate("hero")
    turn.finish(H.ctx(), "hero")
    t.ok(H.view("hero").conditions.raging ~= nil)
end)

H.test("persistent_rage_ends_when_unconscious", function()
    start({ level = 15, hp = 120 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.give("hero", "unconscious")
    H.activate("hero")
    t.eq(H.view("hero").conditions.raging, nil)
end)

---------------------------------------------------------------- Indomitable Might (p. 30)

H.test("indomitable_might_uses_the_strength_score", function()
    start({ level = 18, hp = 144 })
    H.rig({ { 2 } }) -- STR save 2 + 3 + PB 6 = 11 < DC 15; STR 16 >= 15
    local result = saves.roll(H.ctx(), H.view("hero"), "str", 15, {})
    t.eq(result.success, true)
    t.eq(result.changed_by, "hero")
end)

H.test("indomitable_might_not_above_the_strength_score", function()
    start({ level = 18, hp = 144 })
    H.rig({ { 2 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "str", 18, {})
    t.eq(result.success, false)
end)

H.test("indomitable_might_only_for_strength_saves", function()
    start({ level = 18, hp = 144 })
    H.rig({ { 2, 5 } }) -- DEX save with Danger Sense: 5 + 3 = 8 < 15, and no Strength score to use
    local result = saves.roll(H.ctx(), H.view("hero"), "dex", 15, {})
    t.eq(result.success, false)
    t.eq(result.changed_by, nil)
end)

---------------------------------------------------------------- Primal Champion, Epic Boon (sheet, p. 30)

H.test("epic_boon_from_level_19_and_primal_champion_from_20", function()
    local at19 = K.feature_ids("barbarian", 19, "berserker")
    local at20 = K.feature_ids("barbarian", 20, "berserker")
    t.ok(table.concat(at19, ","):find("epic_boon", 1, true) ~= nil)
    t.ok(table.concat(at19, ","):find("primal_champion", 1, true) == nil)
    t.ok(table.concat(at20, ","):find("primal_champion", 1, true) ~= nil)
end)

---------------------------------------------------------------- Berserker: Frenzy (p. 30)

H.test("frenzy_extra_dice_on_the_first_target_with_reckless_attack", function()
    start({ level = 3, hp = 24 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    t.ok(rules.apply("hero", { kind = "feature", feature = "reckless_attack" }))
    H.rig({ { 15, 3 }, { 7 }, { 3, 5 } }) -- advantage; greataxe 7; Frenzy 2d6 = 8
    strike()
    t.eq(hp("ogre"), 68 - (7 + 3 + 2 + 8))
end)

H.test("frenzy_not_on_a_second_target", function()
    start({ level = 3, hp = 24, monsters = { OGRE, { id = "ogre2", kind = "ogre", col = 0, row = 1 } } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    t.ok(rules.apply("hero", { kind = "feature", feature = "reckless_attack" }))
    H.rig({ { 15, 3 }, { 7 }, { 3, 5 } })
    strike()
    H.rig({ { 15, 3 }, { 7 } })
    swing("ogre2")
    t.eq(hp("ogre2"), 68 - (7 + 3 + 2))
end)

H.test("frenzy_needs_reckless_attack", function()
    start({ level = 3, hp = 24 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 15 }, { 7 } })
    strike()
    t.eq(hp("ogre"), 68 - (7 + 3 + 2))
end)

---------------------------------------------------------------- Berserker: Mindless Rage (p. 30)

H.test("mindless_rage_entering_frees_from_charmed_and_frightened", function()
    start({ level = 6 })
    H.give("hero", "charmed", { source = "ogre" })
    H.give("hero", "frightened", { source = "ogre" })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    t.eq(H.view("hero").conditions.charmed, nil)
    t.eq(H.view("hero").conditions.frightened, nil)
end)

H.test("mindless_rage_not_below_level_6", function()
    start({ level = 5 })
    H.give("hero", "frightened", { source = "ogre" })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    t.ok(H.view("hero").conditions.frightened ~= nil)
end)

---------------------------------------------------------------- Berserker: Intimidating Presence (p. 30)

H.test("intimidating_presence_frightens_a_failed_wisdom_save", function()
    start({ level = 14, hp = 112 })
    H.rig({ { 2 } }) -- the Ogre: 2 - 2 = 0 against DC 8 + 3 + PB 5 = 16
    t.ok(rules.apply("hero", { kind = "feature", feature = "intimidating_presence" }))
    local frightened = H.view("ogre").conditions.frightened
    t.ok(frightened ~= nil)
    t.eq(frightened.instances[1].save.dc, 16)
    t.eq(frightened.instances[1].source, "hero")
end)

H.test("intimidating_presence_once_per_long_rest", function()
    start({ level = 14, hp = 112 })
    H.rig({ { 20 } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "intimidating_presence" }))
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "intimidating_presence" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("intimidating_presence_restored_by_a_rage_use", function()
    start({ level = 14, hp = 112 })
    H.rig({ { 20 } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "intimidating_presence" }))
    t.ok(rules.apply("hero", { kind = "feature", feature = "intimidating_presence", option = "restore" }))
    t.eq(features.left(H.view("hero"), "intimidating_presence"), 1)
    t.eq(rage_uses_left(), 4)
end)

H.test("intimidating_presence_reaches_30_feet_only", function()
    start({ level = 14, hp = 112, monsters = { { id = "ogre", kind = "ogre", col = 7, row = 0 } } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "intimidating_presence" }))
    t.ok(H.view("ogre").conditions.frightened == nil)
end)

H.test("intimidating_presence_not_at_level_13", function()
    start({ level = 13 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "intimidating_presence" })
    t.eq(ok, false)
    t.eq(reason, "unknown_feature")
end)

---------------------------------------------------------------- Heavy armour (p. 28-29)

H.test("rage_cannot_be_entered_in_heavy_armor", function()
    start({ level = 1 })
    H.patch("hero", "stats", { armor = "heavy" })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "rage" })
    t.eq(ok, false)
    t.eq(reason, "heavy_armor")
end)

H.test("rage_ends_at_a_turn_start_in_heavy_armor", function()
    start({ level = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.patch("hero", "stats", { armor = "heavy" })
    H.activate("hero")
    t.eq(H.view("hero").conditions.raging, nil)
end)

H.test("fast_movement_lost_in_heavy_armor", function()
    start({ level = 5 })
    H.patch("hero", "stats", { armor = "heavy" })
    t.eq(movement.speed(H.view("hero")), 30)
end)

---------------------------------------------------------------- Instinctive Pounce (p. 29)

H.test("instinctive_pounce_moves_half_speed_with_the_rage_and_provokes", function()
    start({ level = 7 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    local view = H.view("hero")
    t.eq(movement.speed(view), 40)
    t.eq(movement.remaining(view), 40 + 20)
    t.eq(H.view("hero").res.turn.free_move_provokes, true)
end)

H.test("instinctive_pounce_not_at_level_6", function()
    start({ level = 6 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    t.eq((H.view("hero").res.turn or {}).free_move_ft or 0, 0)
end)

---------------------------------------------------------------- No spellcasting while raging (p. 28)

H.test("rage_refuses_a_cast", function()
    start({ level = 3 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    local view = H.view("hero")
    local ctx = features.run("cast_options", H.ctx(), { caster = view, refuse = nil }, { view }, { view })
    t.eq(ctx.refuse, "raging")
end)

H.test("no_cast_refusal_outside_the_rage", function()
    start({ level = 3 })
    local view = H.view("hero")
    local ctx = features.run("cast_options", H.ctx(), { caster = view, refuse = nil }, { view }, { view })
    t.eq(ctx.refuse, nil)
end)

---------------------------------------------------------------- Primal Knowledge (p. 29)

local WEAK_DEX = { str = 16, dex = 8, con = 14, int = 10, wis = 10, cha = 10 }

H.test("primal_knowledge_uses_strength_for_a_survival_check_while_raging", function()
    start({ level = 3, abilities = WEAK_DEX })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 15, 3 } }) -- Rage's Advantage on the Strength check
    local result = saves.check(H.ctx(), H.view("hero"), "wis", "survival", 10, {})
    t.eq(result.ability, "str")
end)

H.test("primal_knowledge_not_outside_the_rage_or_for_other_skills", function()
    start({ level = 3, abilities = WEAK_DEX })
    H.rig({ { 10 } })
    t.eq(saves.check(H.ctx(), H.view("hero"), "dex", "acrobatics", 10, {}).ability, "dex")
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    H.rig({ { 10 } })
    t.eq(saves.check(H.ctx(), H.view("hero"), "int", "investigation", 10, {}).ability, "int")
end)

---------------------------------------------------------------- Indomitable Might on checks (p. 30)

H.test("indomitable_might_raises_a_strength_check_to_the_score", function()
    start({ level = 18, hp = 144 })
    H.rig({ { 1 } }) -- 1 + STR 3 = 4, under DC 15 and under the score 16
    local result = saves.check(H.ctx(), H.view("hero"), "str", nil, 15, {})
    t.eq(result.total, 16)
    t.eq(result.success, true)
end)

H.test("indomitable_might_not_for_a_dexterity_check", function()
    start({ level = 18, hp = 144 })
    H.rig({ { 1 } })
    local result = saves.check(H.ctx(), H.view("hero"), "dex", nil, 15, {})
    t.eq(result.total, 4)
    t.eq(result.success, false)
end)

---------------------------------------------------------------- Mindless Rage (p. 30)

H.test("mindless_rage_immune_to_charmed_and_frightened_while_raging", function()
    start({ level = 6 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "rage" }))
    t.eq(conditions.add(H.ctx(), H.view("hero"), "frightened", { source = "ogre" }), false)
    t.eq(conditions.add(H.ctx(), H.view("hero"), "charmed", { source = "ogre" }), false)
end)

H.test("mindless_rage_no_immunity_outside_the_rage", function()
    start({ level = 6 })
    t.ok(conditions.add(H.ctx(), H.view("hero"), "frightened", { source = "ogre" }) ~= false)
end)

---------------------------------------------------------------- Brutal Strike (p. 29-30)

-- A Greataxe attack by the Attack action with an optional Brutal Strike choice.
local function brutal(target, effects)
    return rules.apply("hero", { kind = "attack", attack = "greataxe", target = target or "ogre",
        brutal_strike = effects })
end

-- A second Greataxe attack in the turn (outside the action economy) with an optional choice.
local function brutal_swing(target, effects)
    local ctx = H.ctx()
    local view = H.view("hero")
    local result = attack.weapon_attack(ctx, view, H.view(target), stats.attack(view.stats, "greataxe"),
        { mode = "melee", action = { brutal_strike = effects } })
    return ctx.events, result
end

local function reckless()
    t.ok(rules.apply("hero", { kind = "feature", feature = "reckless_attack" }))
end

H.test("brutal_strike_forgoes_advantage_and_adds_1d10_and_an_effect", function()
    start({ level = 9, hp = 72 })
    reckless()
    H.rig({ { 15 }, { 7 }, { 4 } }) -- one d20 (Advantage forgone); greataxe 7 + 3; Brutal Strike 1d10 = 4
    local _, events = brutal("ogre", { "hamstring_blow" })
    t.eq(first(events, "attack_roll").roll_mode, "normal")
    t.eq(hp("ogre"), 68 - (7 + 3 + 4))
    t.ok(H.view("ogre").conditions.hamstrung ~= nil)
end)

H.test("hamstring_blow_cuts_speed_by_15_feet", function()
    start({ level = 9, hp = 72 })
    reckless()
    H.rig({ { 15 }, { 7 }, { 4 } })
    brutal("ogre", { "hamstring_blow" })
    local ogre = H.view("ogre")
    t.eq(movement.speed(ogre), ogre.stats.speed - 15)
end)

H.test("brutal_strike_needs_reckless_attack", function()
    start({ level = 9, hp = 72 })
    H.rig({ { 15 }, { 7 } }) -- no Brutal Strike die
    brutal("ogre", { "hamstring_blow" })
    t.eq(hp("ogre"), 68 - 10)
    t.eq(H.view("ogre").conditions.hamstrung, nil)
end)

H.test("brutal_strike_refused_for_an_effect_not_yet_known", function()
    start({ level = 9, hp = 72 })
    reckless()
    H.rig({ { 15, 3 }, { 7 } }) -- Staggering Blow is level 13: refused, the Advantage stays
    local _, events = brutal("ogre", { "staggering_blow" })
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
    t.eq(hp("ogre"), 68 - 10)
    t.eq(H.view("ogre").conditions.staggered, nil)
end)

H.test("brutal_strike_one_effect_before_level_17", function()
    start({ level = 13, hp = 88 })
    reckless()
    H.rig({ { 15, 3 }, { 7 } }) -- two effects are refused below level 17
    local _, events = brutal("ogre", { "hamstring_blow", "sundering_blow" })
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
    t.eq(hp("ogre"), 68 - 10)
end)

H.test("brutal_strike_not_with_disadvantage", function()
    start({ level = 9, hp = 72 })
    reckless()
    H.give("hero", "poisoned")
    H.rig({ { 15 }, { 7 } }) -- Advantage and Disadvantage cancel; the choice is refused
    brutal("ogre", { "hamstring_blow" })
    t.eq(hp("ogre"), 68 - 10)
end)

H.test("brutal_strike_once_per_turn", function()
    start({ level = 9, hp = 72 })
    reckless()
    H.rig({ { 15 }, { 7 }, { 4 } })
    brutal("ogre", { "hamstring_blow" })
    H.rig({ { 15, 3 }, { 7 } }) -- the second choice is refused: its Advantage stays
    local _, result = brutal_swing("ogre", { "hamstring_blow" })
    t.eq(result.roll_mode, "advantage")
    t.eq(hp("ogre"), 68 - 14 - 10)
end)

H.test("forceful_blow_pushes_the_target_15_feet", function()
    start({ level = 9, hp = 72, monsters = { { id = "ogre", kind = "ogre", col = 3, row = 0 } } })
    reckless()
    H.place("hero", 2, 0)
    H.rig({ { 15 }, { 7 }, { 4 } })
    brutal("ogre", { "forceful_blow" })
    t.eq(H.view("ogre").pos.col, 6)
end)

H.test("staggering_blow_gives_disadvantage_on_the_next_save_only", function()
    start({ level = 13, hp = 88 })
    reckless()
    H.rig({ { 15 }, { 7 }, { 4 } })
    brutal("ogre", { "staggering_blow" })
    H.rig({ { 18, 3 } })
    t.eq(saves.roll(H.ctx(), H.view("ogre"), "wis", 15, {}).mode, "disadvantage")
    H.rig({ { 10 } })
    t.eq(saves.roll(H.ctx(), H.view("ogre"), "wis", 15, {}).mode, "normal")
end)

H.test("sundering_blow_adds_5_to_the_next_attack_on_the_target", function()
    start({ level = 13, hp = 88 })
    reckless()
    H.rig({ { 15 }, { 7 }, { 4 } })
    brutal("ogre", { "sundering_blow" })
    t.ok(H.view("ogre").conditions.sundered ~= nil)
    H.rig({ { 15, 3 }, { 7 } })
    local _, result = brutal_swing("ogre", nil)
    t.eq(result.bonus_features, 5)
    t.eq(H.view("ogre").conditions.sundered, nil)
end)

-- PENDING tests (printed until the core requests in requests-barbarian.md land):
H.test("PENDING_retaliation_needs_core", function()
    print("PENDING Retaliation (R4): a Reaction to damage taken needs a pause on damage")
end)

H.test("PENDING_brutal_strike_approach_and_opportunity_attacks_need_core", function()
    print("PENDING Forceful Blow approach move and Staggering Blow no Opportunity Attacks (R3)")
end)

H.test("PENDING_relentless_rage_remaining_hit_points_need_core", function()
    print("PENDING Relentless Rage massive-damage test on the damage after temporary HP (R8)")
end)
