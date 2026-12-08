-- Bard features (SRD 5.2.1 pp. 31-35) and the College of Lore (p. 35): each with its effect in
-- numbers and its limit. The hero is a sheet Bard (CHA 14: two uses of Bardic Inspiration; DEX 16 with
-- a Shortsword); the target is an Ogre (AC 11, 68 HP, Greatclub +6 for 2d8+4). Rolls are rigged in
-- the order the rules make them: the d20 first, then the die a feature adds, then the damage dice.
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local saves = require("rules.saves")
local stats = require("rules.stats")
local features = require("rules.features")
local conditions = require("rules.conditions")

local OGRE = { id = "ogre", kind = "ogre", col = 1, row = 0 }
local CHARISMATIC = { str = 10, dex = 16, con = 14, int = 10, wis = 12, cha = 14 }
local ALLY = { id = "ally", class = "fighter", level = 1, col = 0, row = 1 }

local function start(opts)
    opts.class = "bard"
    opts.abilities = opts.abilities or CHARISMATIC
    opts.monsters = opts.monsters or { OGRE }
    K.start(opts)
    H.activate("hero")
end

-- A weapon attack by `attacker` on `target`; returns the events.
local function swing(attacker, target, weapon, mode)
    local ctx = H.ctx()
    local view = H.view(attacker)
    attack.weapon_attack(ctx, view, H.view(target), stats.attack(view.stats, weapon or "shortsword"),
        { mode = mode or "melee" })
    return ctx.events
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end
local function die_of(id) return conditions.from(H.view(id), "bardic_inspiration", "hero") end
local function inspire(target)
    return rules.apply("hero", { kind = "feature", feature = "bardic_inspiration", target = target })
end
local function refresh_bonus_action() H.patch("hero", "res", { bonus_action = 1 }) end

-- A feature hook run by hand on a context (the core runs these in the same order).
local function run_hook(hook, ctx, owners, subjects)
    return features.run(hook, H.ctx(), ctx, owners, subjects or owners)
end

-- A pending test: the core lacks what it needs (requests-bard.md); it passes until the core has it.
local function pending(what)
    print("PENDING " .. what)
end

---------------------------------------------------------------- Bardic Inspiration (p. 31)

H.test("bardic_inspiration_gives_a_die_for_a_bonus_action", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    t.eq(H.view("hero").res.bonus_action, 0)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 1)
    t.eq(die_of("ally").sides, 8)
end)

H.test("bardic_inspiration_needs_a_bonus_action_and_a_use", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    local ok, reason = inspire("ally")
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
    H.patch("hero", "res", { bonus_action = 1, uses = { bardic_inspiration = { left = 0, max = 2, recharge = "long" } } })
    ok, reason = inspire("ally")
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("bardic_inspiration_reaches_60_feet_and_no_further", function()
    start({ level = 5, allies = { { id = "near", class = "fighter", level = 1, col = 12, row = 0 },
        { id = "far", class = "fighter", level = 1, col = 13, row = 0 } } })
    t.ok(inspire("near"))
    refresh_bonus_action()
    local ok, reason = inspire("far")
    t.eq(ok, false)
    t.eq(reason, "out_of_range")
end)

H.test("bardic_inspiration_is_offered_to_creatures_within_60_feet", function()
    start({ level = 5, allies = { { id = "near", class = "fighter", level = 1, col = 12, row = 0 },
        { id = "far", class = "fighter", level = 1, col = 13, row = 0 } } })
    local offered = {}
    for _, action in ipairs(rules.legal_actions("hero")) do
        if action.feature == "bardic_inspiration" then offered[action.target] = true end
    end
    t.ok(offered.near, "the creature at 60 feet is offered")
    t.ok(offered.ogre, "an enemy within 60 feet is offered too")
    t.ok(not offered.far, "the creature at 65 feet is not")
    t.ok(not offered.hero, "the Bard does not inspire itself")
end)

H.test("bardic_inspiration_die_grows_with_the_bard_level", function()
    start({ level = 10, allies = { ALLY } })
    t.ok(inspire("ally"))
    t.eq(die_of("ally").sides, 10)
end)

H.test("bardic_inspiration_one_die_per_creature", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    refresh_bonus_action()
    t.ok(inspire("ally"))
    t.eq(#H.view("ally").conditions.bardic_inspiration.instances, 1)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 0)
end)

H.test("bardic_inspiration_uses_charisma_and_refills_on_a_short_rest_from_level_5", function()
    start({ level = 5 })
    t.eq(H.view("hero").res.uses.bardic_inspiration.max, 2)
    t.eq(H.view("hero").res.uses.bardic_inspiration.recharge, "short")
end)

H.test("bardic_inspiration_refills_on_a_long_rest_below_level_5", function()
    start({ level = 4 })
    t.eq(H.view("hero").res.uses.bardic_inspiration.recharge, "long")
end)

H.test("bardic_inspiration_adds_to_a_failed_save_and_names_the_bard", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 9 }, { 4 } }) -- 9 + DEX 3 = 12 against DC 15; the d8 adds 4: 16
    local result = saves.roll(H.ctx(), H.view("ally"), "dex", 15, { reason = "test" })
    t.ok(result.success)
    t.eq(result.changed_by, "hero")
    t.eq(die_of("ally"), nil)
end)

H.test("bardic_inspiration_is_not_rolled_on_a_success", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 14 } }) -- 14 + 3 = 17 succeeds: no die is rolled
    local result = saves.roll(H.ctx(), H.view("ally"), "dex", 15, { reason = "test" })
    t.ok(result.success)
    t.ok(die_of("ally") ~= nil, "the die stays with the ally")
    t.eq(H.left(), 0)
end)

H.test("bardic_inspiration_turns_a_missed_attack_into_a_hit", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 4 }, { 3 }, { 4 } }) -- 4 + 5 = 9 misses AC 11; the d8 adds 3: 12 hits; 1d6+3 deals 7
    swing("ally", "ogre")
    t.eq(hp("ogre"), 68 - 7)
    t.eq(die_of("ally"), nil)
end)

H.test("bardic_inspiration_is_spent_when_it_cannot_turn_the_attack", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 4 }, { 1 } }) -- 9 + 1 = 10 still misses: no damage is rolled, the die is spent
    swing("ally", "ogre")
    t.eq(hp("ogre"), 68)
    t.eq(die_of("ally"), nil)
end)

H.test("bardic_inspiration_is_not_rolled_on_a_hit", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 15 }, { 4 } }) -- 15 + 5 = 20 hits; the damage die 4 + 3 = 7
    swing("ally", "ogre")
    t.eq(hp("ogre"), 61)
    t.ok(die_of("ally") ~= nil, "the die stays with the ally")
end)

H.test("bardic_inspiration_adds_to_a_failed_ability_check", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 9 }, { 4 } }) -- 9 + DEX 3 = 12 against DC 15; the d8 adds 4: 16
    local result = saves.check(H.ctx(), H.view("ally"), "dex", nil, 15, { reason = "test" })
    t.eq(result.total, 16)
    t.ok(result.success)
    t.eq(result.changed_by, { "bardic_inspiration" })
    t.eq(die_of("ally"), nil)
end)

H.test("bardic_inspiration_is_not_rolled_on_a_passed_ability_check", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 14 } }) -- 14 + 3 = 17 passes DC 15: no die is rolled
    local result = saves.check(H.ctx(), H.view("ally"), "dex", nil, 15, { reason = "test" })
    t.ok(result.success)
    t.ok(die_of("ally") ~= nil, "the die stays with the ally")
    t.eq(H.left(), 0)
end)

H.test("bardic_inspiration_is_spent_when_it_cannot_pass_a_failed_check", function()
    start({ level = 5, allies = { ALLY } })
    t.ok(inspire("ally"))
    H.rig({ { 2 }, { 1 } }) -- 2 + 3 = 5, + the d8's 1 = 6: still fails DC 15; the die is spent
    local result = saves.check(H.ctx(), H.view("ally"), "dex", nil, 15, { reason = "test" })
    t.eq(result.success, false)
    t.eq(die_of("ally"), nil)
end)

---------------------------------------------------------------- Font of Inspiration (p. 32)

H.test("font_of_inspiration_short_rest_refill_is_level_5", function()
    start({ level = 5 })
    t.eq(H.view("hero").res.uses.bardic_inspiration.recharge, "short")
end)

H.test("font_of_inspiration_spends_a_slot_for_a_use_with_no_action", function()
    start({ level = 5, features = { "font_of_inspiration" } })
    H.patch("hero", "res", { slots = { 4, 3, 3 } })
    local before = H.view("hero").res.slots[1]
    t.eq(select(2, rules.apply("hero", { kind = "feature", feature = "font_of_inspiration", slot = 1 })), "no_expended_use")
    H.patch("hero", "res", { uses = { bardic_inspiration = { left = 0, max = 3, recharge = "short" } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "font_of_inspiration", slot = 1 })
    t.ok(ok, tostring(reason))
    t.eq(H.view("hero").res.uses.bardic_inspiration.left, 1)
    t.eq(H.view("hero").res.slots[1], before - 1)
    t.eq(H.view("hero").res.action, 1, "no action spent")
    t.eq(H.view("hero").res.slot_turn, nil, "not a cast")
end)

---------------------------------------------------------------- Jack of All Trades (p. 32)

H.test("jack_of_all_trades_adds_half_the_proficiency_to_an_unproficient_check", function()
    start({ level = 9 })
    H.rig({ { 10 } }) -- Athletics (+0, not proficient): 10 + half of PB 4 = 12
    local result = saves.check(H.ctx(), H.view("hero"), "str", "athletics", 12, { reason = "test" })
    t.eq(result.total, 12)
    t.ok(result.success)
end)

H.test("jack_of_all_trades_leaves_proficient_checks_and_checks_without_a_skill_alone", function()
    start({ level = 9 })
    H.rig({ { 10 }, { 10 } })
    -- Stealth (proficient): dex 3 + PB 4 = 7, no more: 17
    t.eq(saves.check(H.ctx(), H.view("hero"), "dex", "stealth", 99, { reason = "test" }).total, 17)
    -- A Dexterity check with no skill: 10 + 3, no half Proficiency Bonus
    t.eq(saves.check(H.ctx(), H.view("hero"), "dex", nil, 99, { reason = "test" }).total, 13)
end)

---------------------------------------------------------------- Countercharm (p. 33)

H.test("countercharm_rerolls_a_failed_charm_save_with_advantage", function()
    start({ level = 7, allies = { ALLY } })
    H.place("hero", 0, 0)
    H.place("ally", 6, 0) -- 30 feet: in range
    local bonus = H.view("ally").stats.saves.wis
    H.rig({ { 5 }, { 9, 17 } }) -- 5 + bonus fails DC 12 + bonus; the reroll with Advantage keeps 17
    local result = saves.roll(H.ctx(), H.view("ally"), "wis", 12 + bonus, { reason = "test", against = "charmed" })
    t.ok(result.success)
    t.eq(result.changed_by, "hero")
    t.eq(H.view("hero").res.reaction, 0)
    t.eq(H.left(), 0)
end)

H.test("countercharm_rerolls_the_bards_own_failed_fright_save", function()
    start({ level = 7 })
    local bonus = H.view("hero").stats.saves.wis
    H.rig({ { 5 }, { 9, 17 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 12 + bonus, { reason = "test", against = "frightened" })
    t.ok(result.success)
    t.eq(result.changed_by, "hero")
end)

H.test("countercharm_needs_a_failed_charm_or_fright_save", function()
    start({ level = 7, allies = { ALLY } })
    H.place("hero", 0, 0)
    H.place("ally", 6, 0)
    local bonus = H.view("ally").stats.saves.wis
    H.rig({ { 5 } }) -- a save against another effect: no reroll
    local result = saves.roll(H.ctx(), H.view("ally"), "wis", 12 + bonus, { reason = "test", against = "poisoned" })
    t.eq(result.success, false)
    H.rig({ { 14 } }) -- a passed save against Charmed: no reroll either
    t.ok(saves.roll(H.ctx(), H.view("ally"), "wis", 10 + bonus, { reason = "test", against = "charmed" }).success)
    t.eq(H.view("hero").res.reaction, 1)
    t.eq(H.left(), 0)
end)

H.test("countercharm_is_not_taken_beyond_30_feet", function()
    start({ level = 7, allies = { ALLY } })
    H.place("hero", 0, 0)
    H.place("ally", 7, 0) -- 35 feet
    t.ok(require("rules.grid").distance(H.view("hero"), H.view("ally")) > 30)
    local bonus = H.view("ally").stats.saves.wis
    H.rig({ { 5 } })
    local result = saves.roll(H.ctx(), H.view("ally"), "wis", 12 + bonus, { reason = "test", against = "charmed" })
    t.eq(result.success, false)
    t.eq(H.view("hero").res.reaction, 1)
    t.eq(H.left(), 0)
end)

H.test("countercharm_takes_one_reaction_per_round", function()
    start({ level = 7 })
    local bonus = H.view("hero").stats.saves.wis
    H.rig({ { 5 }, { 9, 17 } })
    t.ok(saves.roll(H.ctx(), H.view("hero"), "wis", 12 + bonus, { reason = "test", against = "charmed" }).success)
    H.rig({ { 5 } }) -- no Reaction left: no reroll
    t.eq(saves.roll(H.ctx(), H.view("hero"), "wis", 12 + bonus, { reason = "test", against = "charmed" }).success, false)
    t.eq(H.left(), 0)
end)

H.test("countercharm_is_not_taken_while_the_bard_is_incapacitated", function()
    start({ level = 7 })
    H.give("hero", "stunned", { source = "ogre" })
    local bonus = H.view("hero").stats.saves.wis
    H.rig({ { 5 } })
    t.eq(saves.roll(H.ctx(), H.view("hero"), "wis", 12 + bonus, { reason = "test", against = "charmed" }).success, false)
    t.eq(H.view("hero").res.reaction, 1)
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- Superior Inspiration (p. 33)

H.test("superior_inspiration_refills_to_two_uses_on_initiative", function()
    start({ level = 18 })
    H.patch("hero", "res", { uses = { bardic_inspiration = { left = 0, max = 2, recharge = "short" } } })
    local view = H.view("hero")
    run_hook("check_roll", { checker = view, ability = "dex", reason = "initiative", initiative = true,
        proficient = false, advantage = {}, disadvantage = {}, bonus = 0 }, { view })
    t.eq(H.view("hero").res.uses.bardic_inspiration.left, 2)
end)

H.test("superior_inspiration_is_not_on_an_ordinary_check_and_caps_at_the_maximum", function()
    start({ level = 18, abilities = { str = 10, dex = 16, con = 14, int = 10, wis = 12, cha = 10 } })
    H.patch("hero", "res", { uses = { bardic_inspiration = { left = 0, max = 1, recharge = "short" } } })
    local view = H.view("hero")
    run_hook("check_roll", { checker = view, ability = "dex", skill = "stealth", proficient = true,
        initiative = false, advantage = {}, disadvantage = {}, bonus = 0 }, { view })
    t.eq(H.view("hero").res.uses.bardic_inspiration.left, 0)
    run_hook("check_roll", { checker = H.view("hero"), ability = "dex", initiative = true, proficient = false,
        advantage = {}, disadvantage = {}, bonus = 0 }, { H.view("hero") })
    t.eq(H.view("hero").res.uses.bardic_inspiration.left, 1)
end)

---------------------------------------------------------------- Words of Creation (p. 33)

H.test("words_of_creation_second_target_is_pending", function()
    pending("Words of Creation: a second target within 10 feet of Power Word Heal or Kill (requests-bard.md)")
end)

---------------------------------------------------------------- Cutting Words (p. 35)

H.test("cutting_words_is_not_held_below_level_3", function()
    start({ level = 2 })
    t.eq(features.has(H.view("hero"), "cutting_words"), nil)
end)

H.test("cutting_words_turns_an_enemy_hit_into_a_miss", function()
    start({ level = 3 })
    t.ok(features.has(H.view("hero"), "cutting_words") ~= nil, "the College of Lore holds it from level 3")
    H.rig({ { 12 }, { 6 } }) -- the Greatclub: 12 + 6 = 18 hits AC 14; the Bard's d6 takes 6: 12 misses
    local events = swing("ogre", "hero", "greatclub")
    t.eq(hp("hero"), H.view("hero").health.max)
    t.eq(first(events, "cutting_words").faces[1], 6)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 1)
    t.eq(H.view("hero").res.reaction, 0)
end)

H.test("cutting_words_takes_the_die_off_an_enemy_damage_roll", function()
    start({ level = 3 })
    local parts = { { type = "bludgeoning", total = 10, faces = { 5, 5 }, sides = 8, bonus = 4 } }
    H.rig({ { 6 } })
    run_hook("damage_taken", { target = H.view("hero"), source = H.view("ogre"), critical = false, melee = true,
        cause = "attack", attack_roll = true, parts = parts, resist = {}, notes = {} },
        { H.view("hero"), H.view("ogre") }, { H.view("hero") })
    t.eq(parts[1].total, 4)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 1)
end)

H.test("cutting_words_uses_the_reaction_once_per_round", function()
    start({ level = 3 })
    H.rig({ { 12 }, { 6 } })
    swing("ogre", "hero", "greatclub") -- the Reaction turns this hit into a miss
    H.rig({ { 12 }, { 5, 5 } }) -- the next hit has no Reaction left: 2d8 + 4 = 14
    local events = swing("ogre", "hero", "greatclub")
    t.eq(#H.named(events, "cutting_words"), 0)
    t.eq(hp("hero"), H.view("hero").health.max - 14)
end)

H.test("cutting_words_reaches_60_feet_only", function()
    start({ level = 3, monsters = { { id = "ogre", kind = "ogre", col = 13, row = 0 } } })
    local rules_ctx = H.ctx()
    local ctx = { attacker = H.view("ogre"), target = H.view("hero"), mode = "melee", total = 18, ac = 14,
        natural = 12, roll_mode = "normal", hit = true, critical = false, advantage = {}, disadvantage = {},
        extra_damage = {}, after_damage = {} }
    features.run("attack_hit", rules_ctx, ctx, { ctx.attacker, ctx.target }, { ctx.attacker, ctx.target })
    t.ok(ctx.hit, "the Ogre at 65 feet is not cut")
    t.eq(#H.named(rules_ctx.events, "cutting_words"), 0)
end)

H.test("cutting_words_never_changes_a_natural_twenty", function()
    start({ level = 3 })
    local rules_ctx = H.ctx()
    local ctx = { attacker = H.view("ogre"), target = H.view("hero"), mode = "melee", total = 26, ac = 25,
        natural = 20, roll_mode = "normal", hit = true, critical = true, advantage = {}, disadvantage = {},
        extra_damage = {}, after_damage = {} }
    features.run("attack_hit", rules_ctx, ctx, { ctx.attacker, ctx.target }, { ctx.attacker, ctx.target })
    t.ok(ctx.hit)
    t.eq(#H.named(rules_ctx.events, "cutting_words"), 0)
end)

H.test("cutting_words_takes_the_die_off_an_enemy_ability_check", function()
    start({ level = 3 })
    local bonus = stats.check_bonus(H.view("ogre").stats, "str", nil)
    H.rig({ { 14 }, { 6 } }) -- 14 + bonus passes DC 13 + bonus; the Bard's d6 takes 6: 8 + bonus fails
    local rules_ctx = H.ctx()
    local result = saves.check(rules_ctx, H.view("ogre"), "str", nil, 13 + bonus, { reason = "test" })
    t.eq(result.success, false)
    t.eq(result.total, 8 + bonus)
    t.eq(H.named(rules_ctx.events, "cutting_words")[1].faces[1], 6)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 1)
    t.eq(H.view("hero").res.reaction, 0)
end)

H.test("cutting_words_does_not_reach_an_ability_check_beyond_60_feet", function()
    start({ level = 3, monsters = { { id = "ogre", kind = "ogre", col = 13, row = 0 } } })
    local bonus = stats.check_bonus(H.view("ogre").stats, "str", nil)
    H.rig({ { 14 } })
    local rules_ctx = H.ctx()
    local result = saves.check(rules_ctx, H.view("ogre"), "str", nil, 13 + bonus, { reason = "test" })
    t.ok(result.success, "the Ogre at 65 feet is not cut")
    t.eq(#H.named(rules_ctx.events, "cutting_words"), 0)
end)

H.test("cutting_words_leaves_an_allys_successful_attack_alone", function()
    start({ level = 3, allies = { ALLY } })
    H.rig({ { 7 }, { 4 } }) -- 7 + 5 = 12 hits AC 11 (the die would have turned it): no Cutting Words; 4 + 3 = 7 dealt
    local events = swing("ally", "ogre")
    t.eq(#H.named(events, "cutting_words"), 0)
    t.eq(hp("ogre"), 61)
    t.eq(H.view("hero").res.reaction, 1)
    t.eq(H.left(), 0)
end)

H.test("cutting_words_leaves_an_allys_damage_roll_alone", function()
    start({ level = 3, allies = { ALLY } })
    local parts = { { type = "piercing", total = 10, faces = { 5, 5 }, sides = 6, bonus = 0 } }
    local rules_ctx = H.ctx()
    features.run("damage_taken", rules_ctx, { target = H.view("hero"), source = H.view("ally"), critical = false,
        melee = true, cause = "attack", attack_roll = true, parts = parts, resist = {}, notes = {} },
        { H.view("hero"), H.view("ally") }, { H.view("hero") })
    t.eq(parts[1].total, 10)
    t.eq(#H.named(rules_ctx.events, "cutting_words"), 0)
    t.eq(H.view("hero").res.reaction, 1)
end)

H.test("cutting_words_leaves_an_allys_passed_ability_check_alone", function()
    start({ level = 3, allies = { ALLY } })
    H.rig({ { 14 } }) -- 14 + 3 = 17 passes DC 15: no die is rolled
    local rules_ctx = H.ctx()
    local result = saves.check(rules_ctx, H.view("ally"), "dex", nil, 15, { reason = "test" })
    t.ok(result.success)
    t.eq(result.total, 17)
    t.eq(#H.named(rules_ctx.events, "cutting_words"), 0)
    t.eq(H.view("hero").res.reaction, 1)
end)

H.test("cutting_words_is_kept_when_the_die_cannot_change_the_outcome", function()
    start({ level = 3, allies = { ALLY } })
    local rules_ctx = H.ctx()
    -- A hit of 20 against AC 11: a d6 cannot make it a miss, so no die is rolled.
    local ctx = { attacker = H.view("ally"), target = H.view("ogre"), mode = "melee", total = 20, ac = 11,
        natural = 15, roll_mode = "normal", hit = true, critical = false, advantage = {}, disadvantage = {},
        extra_damage = {}, after_damage = {}, notes = {} }
    features.run("attack_hit", rules_ctx, ctx, { ctx.attacker, ctx.target }, { ctx.attacker, ctx.target })
    t.ok(ctx.hit)
    t.eq(#H.named(rules_ctx.events, "cutting_words"), 0)
    t.eq(H.view("hero").res.reaction, 1)
end)

H.test("cutting_words_leaves_the_bards_own_successful_attack_alone", function()
    start({ level = 3 })
    H.rig({ { 15 }, { 3 } }) -- 15 + 5 hits AC 11; the d6 deals 3 + 3 = 6
    local events = swing("hero", "ogre")
    t.eq(#H.named(events, "cutting_words"), 0)
    t.eq(hp("ogre"), 62)
    t.eq(H.view("hero").res.reaction, 1)
end)

---------------------------------------------------------------- Peerless Skill (p. 35)

H.test("peerless_skill_turns_a_failed_attack_into_a_hit", function()
    start({ level = 14 })
    H.rig({ { 2 }, { 4 }, { 3 } }) -- 2 + 8 = 10 misses AC 11; the d10 adds 4: 14 hits; 1d6+3 deals 6
    swing("hero", "ogre")
    t.eq(hp("ogre"), 68 - 6)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 1)
end)

H.test("peerless_skill_is_not_spent_when_the_die_does_not_turn_the_roll", function()
    start({ level = 14, attacks = { K.attack("shortsword", "melee", 3, "1d6+3", "piercing", "dex") } })
    H.rig({ { 2 }, { 1 } }) -- 2 + 3 + 1 = 6 still misses AC 11: the use is not expended
    swing("hero", "ogre")
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 2)
    t.eq(hp("ogre"), 68)
end)

H.test("peerless_skill_never_rolls_on_a_natural_one", function()
    start({ level = 14 })
    H.rig({ { 1 } }) -- a natural 1 misses whatever is added: no die is rolled
    local events = swing("hero", "ogre")
    t.eq(#H.named(events, "peerless_skill"), 0)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 2)
end)

H.test("peerless_skill_needs_a_use_of_bardic_inspiration", function()
    start({ level = 14 })
    H.patch("hero", "res", { uses = { bardic_inspiration = { left = 0, max = 2, recharge = "short" } } })
    H.rig({ { 2 } }) -- no use: no die is rolled, the miss stands
    local events = swing("hero", "ogre")
    t.eq(#H.named(events, "peerless_skill"), 0)
    t.eq(hp("ogre"), 68)
end)

H.test("peerless_skill_turns_a_failed_ability_check_into_a_pass", function()
    start({ level = 14 })
    H.rig({ { 2 }, { 7 } }) -- 2 + DEX 3 = 5 fails DC 12; the d10 adds 7: 12 passes
    local result = saves.check(H.ctx(), H.view("hero"), "dex", nil, 12, { reason = "test" })
    t.ok(result.success)
    t.eq(result.total, 12)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 1)
end)

H.test("peerless_skill_is_not_spent_on_a_check_the_die_does_not_turn", function()
    start({ level = 14 })
    H.rig({ { 2 }, { 1 } }) -- 2 + 3 + 1 = 6 still fails DC 12: the use is kept
    t.eq(saves.check(H.ctx(), H.view("hero"), "dex", nil, 12, { reason = "test" }).success, false)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 2)
end)

H.test("peerless_skill_does_not_roll_on_a_passed_check", function()
    start({ level = 14 })
    H.rig({ { 14 } }) -- 14 + 3 = 17 passes: no die is rolled
    t.ok(saves.check(H.ctx(), H.view("hero"), "dex", nil, 12, { reason = "test" }).success)
    t.eq(H.left(), 0)
    t.eq(features.left(H.view("hero"), "bardic_inspiration"), 2)
end)

---------------------------------------------------------------- Sheet features (p. 33, p. 35)

H.test("magical_secrets_discoveries_and_bonus_proficiencies_are_defined", function()
    for _, id in ipairs({ "magical_secrets", "magical_discoveries", "bonus_proficiencies", "font_of_inspiration",
        "words_of_creation" }) do
        t.ok(features.get(id) ~= nil, id .. " is defined")
    end
end)
