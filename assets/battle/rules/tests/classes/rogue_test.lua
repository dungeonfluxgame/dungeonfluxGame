-- Rogue features (SRD 5.2.1 pp. 61-64) and the Thief (p. 64): each with its effect in numbers and
-- its limit. The hero is a sheet Rogue (DEX 16) with a Shortsword (Finesse, +PB+3, 1d6+3) and a
-- Shortbow; the target is an Ogre (AC 11, 68 HP, Large, DEX save -1, CON save +3).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local saves = require("rules.saves")
local stats = require("rules.stats")
local features = require("rules.features")
local movement = require("rules.movement")

local OGRE = { id = "ogre", kind = "ogre", col = 1, row = 0 }

local function start(opts)
    opts.monsters = opts.monsters or { OGRE }
    K.start(opts)
    H.activate(opts.id or "hero")
end

-- The hero attacks through rules.apply; `extra` adds action fields. Returns ok, events.
local function strike(target, weapon, extra)
    local action = { kind = "attack", attack = weapon or "shortsword", target = target or "ogre" }
    for key, value in pairs(extra or {}) do action[key] = value end
    return rules.apply("hero", action)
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

---------------------------------------------------------------- Sneak Attack (p. 62)

H.test("sneak_attack_with_advantage_adds_its_dice", function()
    start({ level = 5 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 3 }, { 4 }, { 6, 5, 4 } }) -- advantage d20s, 1d6 shortsword, 3d6 Sneak Attack
    local _, events = strike()
    t.eq(first(events, "sneak_attack").dice, 3)
    t.eq(first(events, "damage").total, 4 + 3 + 15)
    t.eq(hp("ogre"), 68 - 22)
end)

H.test("sneak_attack_with_an_ally_beside_the_target", function()
    start({ level = 1, allies = { { id = "ally", class = "fighter", level = 1, col = 3, row = 0 } } })
    H.rig({ { 12 }, { 2 }, { 6 } })
    local _, events = strike()
    t.eq(first(events, "sneak_attack").dice, 1)
    t.eq(hp("ogre"), 68 - (2 + 3 + 6))
end)

H.test("sneak_attack_needs_advantage_or_an_ally", function()
    start({ level = 5 })
    H.rig({ { 12 }, { 2 } })
    local _, events = strike()
    t.eq(#H.named(events, "sneak_attack"), 0)
    t.eq(hp("ogre"), 68 - 5)
end)

H.test("sneak_attack_once_per_turn", function()
    start({ level = 3 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 1 }, { 1, 1 }, { 15, 15 }, { 1 } })
    t.eq(#H.named(swing("ogre"), "sneak_attack"), 1)
    t.eq(#H.named(swing("ogre"), "sneak_attack"), 0)
    t.eq(hp("ogre"), 68 - (4 + 2) - 4)
end)

H.test("sneak_attack_again_on_the_next_turn", function()
    start({ level = 1 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 1 }, { 1 } })
    swing("ogre")
    H.activate("hero")
    H.rig({ { 15, 15 }, { 1 }, { 1 } })
    t.eq(#H.named(swing("ogre"), "sneak_attack"), 1)
end)

H.test("sneak_attack_needs_a_finesse_or_ranged_weapon", function()
    start({ level = 5, attacks = { K.attack("club", "melee", 2, "1d4", "bludgeoning", "str") } })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 3 } })
    local events = swing("ogre", "club")
    t.eq(#H.named(events, "sneak_attack"), 0)
    t.eq(hp("ogre"), 65)
end)

H.test("sneak_attack_with_a_ranged_weapon", function()
    start({ level = 1, monsters = { { id = "ogre", kind = "ogre", col = 6, row = 0 } } })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 3 }, { 5 } })
    local events = swing("ogre", "shortbow", "ranged")
    t.eq(first(events, "sneak_attack").dice, 1)
    t.eq(hp("ogre"), 68 - (3 + 3 + 5))
end)

H.test("sneak_attack_ally_route_fails_with_disadvantage", function()
    start({ level = 1, allies = { { id = "ally", class = "fighter", level = 1, col = 3, row = 0 } } })
    H.give("hero", "poisoned")
    H.rig({ { 15, 15 }, { 2 } })
    local events = swing("ogre")
    t.eq(#H.named(events, "sneak_attack"), 0)
end)

H.test("sneak_attack_ally_must_not_be_incapacitated", function()
    start({ level = 1, allies = { { id = "ally", class = "fighter", level = 1, col = 3, row = 0 } } })
    H.give("ally", "incapacitated")
    H.rig({ { 15 }, { 2 } })
    t.eq(#H.named(swing("ogre"), "sneak_attack"), 0)
end)

H.test("sneak_attack_dice_follow_the_rogue_level", function()
    start({ level = 20 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 1 }, { 1, 1, 1, 1, 1, 1, 1, 1, 1, 1 } })
    t.eq(first(swing("ogre"), "sneak_attack").dice, 10)
end)

H.test("sneak_attack_dice_double_on_a_critical_hit", function()
    start({ level = 1 })
    H.give("ogre", "restrained")
    H.rig({ { 20, 2 }, { 1, 1 }, { 6, 6 } })
    local events = swing("ogre")
    t.eq(first(events, "damage").total, 2 + 3 + 12)
end)

---------------------------------------------------------------- Cunning Strike (p. 63)

H.test("cunning_strike_trip_spends_a_die_and_knocks_prone", function()
    start({ level = 5 })
    H.give("ogre", "blinded") -- Advantage without touching its DEX saves
    H.rig({ { 15, 15 }, { 4 }, { 6, 6 }, { 3 } }) -- 3d6 less 1d6; the Ogre's DEX save 3-1 vs DC 14
    local _, events = strike(nil, nil, { cunning_strike = { "trip" } })
    t.eq(first(events, "sneak_attack").dice, 2)
    t.eq(first(events, "saving_throw").dc, 8 + 3 + 3)
    t.ok(H.view("ogre").conditions.prone, "the Ogre is Prone")
    t.eq(hp("ogre"), 68 - (4 + 3 + 12))
end)

H.test("cunning_strike_trip_needs_large_or_smaller", function()
    start({ level = 5, monsters = { { id = "giant", kind = "hill_giant", col = 1, row = 0 } } })
    H.give("giant", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 6, 6 } })
    local _, events = strike("giant", nil, { cunning_strike = "trip" })
    t.eq(#H.named(events, "saving_throw"), 0)
    t.ok(not H.view("giant").conditions.prone)
end)

H.test("cunning_strike_trip_saved", function()
    start({ level = 5 })
    H.give("ogre", "blinded") -- Advantage without touching its DEX saves
    H.rig({ { 15, 15 }, { 4 }, { 6, 6 }, { 18 } })
    strike(nil, nil, { cunning_strike = "trip" })
    t.ok(not H.view("ogre").conditions.prone)
end)

H.test("cunning_strike_withdraw_moves_half_speed_free", function()
    start({ level = 5 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 6, 6 } })
    local _, events = strike(nil, nil, { cunning_strike = "withdraw" })
    t.eq(first(events, "free_move").feet, 15)
    t.eq(first(events, "free_move").source, "cunning_strike_withdraw")
end)

H.test("cunning_strike_poison_until_saved", function()
    start({ level = 5 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 6, 6 }, { 2 } })
    strike(nil, nil, { cunning_strike = "poison" })
    local poisoned = H.view("ogre").conditions.poisoned
    t.ok(poisoned, "Poisoned")
    t.eq(poisoned.instances[1].save, { ability = "con", dc = 14, at = "turn_end" })
end)

H.test("cunning_strike_not_before_level_5", function()
    start({ level = 4 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 6, 6 } })
    local _, events = strike(nil, nil, { cunning_strike = "trip" })
    t.eq(first(events, "sneak_attack").dice, 2)
    t.eq(first(events, "cunning_strike_refused").reason, "cunning_strike_trip")
    t.ok(not H.view("ogre").conditions.prone)
end)

H.test("cunning_strike_one_effect_until_level_11", function()
    start({ level = 10 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 1, 1, 1, 1, 1 } })
    local _, events = strike(nil, nil, { cunning_strike = { "trip", "withdraw" } })
    t.eq(first(events, "cunning_strike_refused").reason, "too_many_cunning_strikes")
    t.eq(first(events, "sneak_attack").dice, 5)
end)

H.test("improved_cunning_strike_two_effects", function()
    start({ level = 11 })
    H.give("ogre", "blinded") -- Advantage without touching its DEX saves
    H.rig({ { 15, 15 }, { 4 }, { 1, 1, 1, 1 }, { 2 } })
    local _, events = strike(nil, nil, { cunning_strike = { "trip", "withdraw" } })
    t.eq(first(events, "sneak_attack").dice, 4)
    t.ok(H.view("ogre").conditions.prone)
    t.eq(first(events, "free_move").feet, 15)
end)

H.test("devious_strikes_open_at_level_14", function()
    start({ level = 13 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 1, 1, 1, 1, 1, 1, 1 } })
    local _, events = strike(nil, nil, { cunning_strike = "obscure" })
    t.eq(first(events, "cunning_strike_refused").reason, "cunning_strike_obscure")
end)

H.test("devious_strike_knock_out_after_the_damage", function()
    start({ level = 14 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 5 }, { 1 } }) -- 7d6 less 6d6; CON save 1+3 vs DC 8+3+5
    local _, events = strike(nil, nil, { cunning_strike = "knock_out" })
    t.eq(first(events, "sneak_attack").dice, 1)
    t.eq(first(events, "saving_throw").dc, 16)
    local unconscious = H.view("ogre").conditions.unconscious
    t.ok(unconscious, "the hit's own damage doesn't wake it")
    t.eq(unconscious.instances[1].ends_on_damage, true)
end)

H.test("devious_strike_daze_and_obscure", function()
    start({ level = 14 })
    H.give("ogre", "blinded") -- Advantage without touching its DEX saves
    H.rig({ { 15, 15 }, { 4 }, { 1, 1 }, { 1 }, { 1 } }) -- 7d6 less 2d6 (Daze) less 3d6 (Obscure); CON, DEX saves
    local _, events = strike(nil, nil, { cunning_strike = { "daze", "obscure" } })
    t.eq(first(events, "sneak_attack").dice, 7 - 5)
    t.ok(H.view("ogre").conditions.dazed, "Dazed")
    t.eq(#H.view("ogre").conditions.blinded.instances, 2, "Obscure adds its own Blinded")
end)

H.test("daze_lets_its_next_turn_move_or_act_but_not_both", function()
    local state = require("rules.state")
    start({ level = 14 })
    H.give("ogre", "blinded") -- Advantage without touching its DEX saves
    H.rig({ { 15, 15 }, { 4 }, { 1, 1, 1, 1, 1 }, { 1 } }) -- 7d6 less 2d6 (Daze) = 5d6; CON save fails
    strike(nil, nil, { cunning_strike = "daze" })
    t.eq(H.view("ogre").conditions.dazed.instances[1].one_thing, true)
    t.ok(rules.end_turn("hero"))
    t.eq(state.turn().active, "ogre")
    -- Down to (1, 1): still beside the hero, so no Opportunity Attack interrupts the move.
    local ok, events = rules.apply("ogre", { kind = "move", path = { { col = 1, row = 1 } } })
    t.ok(ok, tostring(events))
    t.eq(first(events, "one_thing_used").used, "movement_ft")
    t.eq(first(events, "one_thing_used").lost, { "action", "bonus_action" })
    t.eq(select(2, rules.apply("ogre", { kind = "dodge" })), "no_action")
    t.ok(H.view("ogre").conditions.dazed, "Daze lasts through its turn")
    t.ok(rules.end_turn("ogre"))
    t.eq(H.view("ogre").conditions.dazed, nil, "and ends at its end")
end)

H.test("cunning_strike_cost_cannot_exceed_the_dice", function()
    start({ level = 14, features = { "sneak_attack", "cunning_strike", "devious_strikes" } })
    H.patch("hero", "stats", { features = { sneak_attack = { dice = 5 }, cunning_strike = true, devious_strikes = true } })
    H.give("ogre", "restrained")
    H.rig({ { 15, 15 }, { 4 }, { 1, 1, 1, 1, 1 } })
    local _, events = strike(nil, nil, { cunning_strike = "knock_out" })
    t.eq(first(events, "cunning_strike_refused").reason, "cunning_strike_cost")
    t.eq(first(events, "sneak_attack").dice, 5)
end)

---------------------------------------------------------------- Cunning Action (p. 62)

H.test("cunning_action_offers_bonus_dash_disengage_hide", function()
    start({ level = 2 })
    local list = rules.legal_actions("hero")
    t.ok(H.find(list, { kind = "disengage", bonus_action = true }), "bonus Disengage")
    t.ok(H.find(list, { kind = "dash", bonus_action = true }), "bonus Dash")
    local ok = rules.apply("hero", { kind = "dash", bonus_action = true })
    t.ok(ok)
    t.eq(H.view("hero").res.bonus_action, 0)
    t.eq(H.view("hero").res.action, 1)
    t.eq(movement.remaining(H.view("hero")), 60)
end)

H.test("cunning_action_not_at_level_1", function()
    start({ level = 1 })
    t.eq(H.find(rules.legal_actions("hero"), { kind = "disengage", bonus_action = true }), nil)
    local ok, reason = rules.apply("hero", { kind = "disengage", bonus_action = true })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_disengage")
end)

---------------------------------------------------------------- Steady Aim (p. 62)

H.test("steady_aim_gives_advantage_and_speed_0", function()
    start({ level = 3, monsters = { { id = "ogre", kind = "ogre", col = 8, row = 0 } } })
    t.ok(H.find(rules.legal_actions("hero"), { kind = "feature", feature = "steady_aim" }))
    t.ok(rules.apply("hero", { kind = "feature", feature = "steady_aim" }))
    t.eq(movement.remaining(H.view("hero")), 0)
    H.rig({ { 4, 17 }, { 3 }, { 2, 2 } })
    local events = swing("ogre", "shortbow", "ranged")
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
    t.eq(first(events, "attack_roll").kept, 17)
end)

H.test("steady_aim_only_the_next_attack_roll", function()
    start({ level = 3, monsters = { { id = "ogre", kind = "ogre", col = 8, row = 0 } } })
    rules.apply("hero", { kind = "feature", feature = "steady_aim" })
    H.rig({ { 4, 17 }, { 3 }, { 2, 2 }, { 9 }, { 3 } })
    swing("ogre", "shortbow", "ranged")
    t.eq(first(swing("ogre", "shortbow", "ranged"), "attack_roll").roll_mode, "normal")
end)

H.test("steady_aim_not_after_moving", function()
    start({ level = 3, monsters = { { id = "ogre", kind = "ogre", col = 8, row = 0 } } })
    t.ok(rules.apply("hero", { kind = "move", path = { { col = 0, row = 1 } } }))
    t.eq(H.find(rules.legal_actions("hero"), { kind = "feature", feature = "steady_aim" }), nil)
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "steady_aim" })
    t.eq(ok, false)
    t.eq(reason, "already_moved")
end)

H.test("steady_aim_not_before_level_3", function()
    start({ level = 2 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "steady_aim" })
    t.eq(ok, false)
    t.eq(reason, "unknown_feature")
end)

---------------------------------------------------------------- Uncanny Dodge (p. 63)

local function ogre_hits(faces)
    H.activate("ogre")
    H.rig({ { 18 }, faces })
    local _, events = rules.apply("ogre", { kind = "attack", attack = "greatclub", target = "hero" })
    return events
end

H.test("uncanny_dodge_halves_an_attack", function()
    start({ level = 5, hp = 60 })
    local events = ogre_hits({ 8, 7 }) -- 2d8+4 = 19, halved to 9
    t.eq(first(events, "uncanny_dodge").after, 9)
    t.eq(hp("hero"), 51)
    t.eq(H.view("hero").res.reaction, 0)
end)

H.test("uncanny_dodge_needs_the_reaction", function()
    start({ level = 5, hp = 60 })
    ogre_hits({ 8, 7 })
    H.rig({ { 18 }, { 8, 7 } })
    local ctx = H.ctx()
    local ogre = H.view("ogre")
    attack.weapon_attack(ctx, ogre, H.view("hero"), stats.attack(ogre.stats, "greatclub"), { mode = "melee" })
    t.eq(#H.named(ctx.events, "uncanny_dodge"), 0)
    t.eq(hp("hero"), 60 - 9 - 19)
end)

H.test("uncanny_dodge_needs_to_see_the_attacker", function()
    start({ level = 5, hp = 60 })
    H.give("hero", "blinded")
    H.activate("ogre")
    H.rig({ { 18, 18 }, { 8, 7 } }) -- Advantage against a Blinded target
    local _, events = rules.apply("ogre", { kind = "attack", attack = "greatclub", target = "hero" })
    t.eq(#H.named(events, "uncanny_dodge"), 0)
    t.eq(hp("hero"), 41)
end)

H.test("uncanny_dodge_not_before_level_5", function()
    start({ level = 4, hp = 60 })
    ogre_hits({ 8, 7 })
    t.eq(hp("hero"), 41)
end)

---------------------------------------------------------------- Evasion (p. 63)

-- An 8d6 DEX-save area (Fireball, 28 damage on these dice): the share the hero takes.
local function fireball(save_face)
    local ctx = H.ctx()
    H.rig({ { save_face } })
    local result = saves.roll(ctx, H.view("hero"), "dex", 15, { reason = "fireball", source = "ogre", half = true })
    return math.floor(28 * result.damage_multiplier), result
end

H.test("evasion_success_takes_no_damage", function()
    start({ level = 7 })
    t.eq(fireball(14), 0) -- 14 + 5 vs DC 15
end)

H.test("evasion_failure_takes_half", function()
    start({ level = 7 })
    t.eq(fireball(2), 14)
end)

H.test("evasion_not_while_incapacitated", function()
    start({ level = 7 })
    H.give("hero", "incapacitated")
    t.eq(fireball(14), 14)
    t.eq(fireball(2), 28)
end)

H.test("evasion_only_dex_saves_for_half", function()
    start({ level = 7 })
    local ctx = H.ctx()
    H.rig({ { 2 }, { 2 } })
    t.eq(saves.roll(ctx, H.view("hero"), "con", 15, { half = true }).damage_multiplier, 1)
    t.eq(saves.roll(ctx, H.view("hero"), "dex", 15, {}).damage_multiplier, 1)
end)

H.test("evasion_not_before_level_7", function()
    start({ level = 6 })
    t.eq(fireball(14), 14)
end)

---------------------------------------------------------------- Reliable Talent (p. 63)

H.test("reliable_talent_counts_a_low_d20_as_10", function()
    start({ level = 7 })
    H.rig({ { 3 } })
    local result = saves.check(H.ctx(), H.view("hero"), "dex", "stealth", 15, {})
    t.eq(result.total, 10 + 3 + 3)
    t.eq(result.success, true)
end)

H.test("reliable_talent_only_with_a_proficient_skill", function()
    start({ level = 7 })
    H.rig({ { 3 } })
    t.eq(saves.check(H.ctx(), H.view("hero"), "dex", "acrobatics", 15, {}).total, 3 + 3)
end)

H.test("reliable_talent_not_before_level_7", function()
    start({ level = 6 })
    H.rig({ { 3 } })
    t.eq(saves.check(H.ctx(), H.view("hero"), "dex", "stealth", 15, {}).total, 3 + 3 + 3)
end)

---------------------------------------------------------------- Elusive (p. 63)

H.test("elusive_removes_advantage_against_the_rogue", function()
    start({ level = 18, hp = 100 })
    H.give("hero", "restrained")
    local events = ogre_hits({ 1, 1 })
    t.eq(first(events, "attack_roll").roll_mode, "normal")
end)

H.test("elusive_not_while_incapacitated", function()
    start({ level = 18, hp = 100 })
    H.give("hero", "stunned")
    H.activate("ogre")
    H.rig({ { 18, 3 }, { 1, 1 } })
    local _, events = rules.apply("ogre", { kind = "attack", attack = "greatclub", target = "hero" })
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
end)

H.test("elusive_not_before_level_18", function()
    start({ level = 17, hp = 100 })
    H.give("hero", "restrained")
    H.activate("ogre")
    H.rig({ { 18, 3 }, { 1, 1 } })
    local _, events = rules.apply("ogre", { kind = "attack", attack = "greatclub", target = "hero" })
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
end)

---------------------------------------------------------------- Stroke of Luck (p. 63)

H.test("stroke_of_luck_turns_a_miss_into_a_20", function()
    start({ level = 20 })
    H.rig({ { 1 }, { 1, 1 } })
    local events = swing("ogre") -- a 1 misses; no Sneak Attack: no Advantage, no ally
    t.eq(first(events, "stroke_of_luck").test, "attack")
    t.eq(first(events, "attack_roll").critical, true)
    t.eq(features.left(H.view("hero"), "stroke_of_luck"), 0)
end)

H.test("stroke_of_luck_turns_a_failed_save", function()
    start({ level = 20 })
    H.rig({ { 2 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 25, {})
    t.eq(result.success, true)
end)

H.test("stroke_of_luck_once_per_rest", function()
    start({ level = 20 })
    H.rig({ { 1 }, { 1, 1 }, { 2 } })
    swing("ogre")
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 25, {})
    t.eq(result.success, false)
end)

---------------------------------------------------------------- Thief (p. 64)

H.test("second_story_work_gives_a_climb_speed", function()
    start({ level = 3, speed = 30 })
    t.eq(H.view("hero").stats.climb, 30)
end)

H.test("second_story_work_needs_the_thief", function()
    start({ level = 3, subclass = "assassin", features = K.feature_ids("rogue", 3) })
    t.eq(H.view("hero").stats.climb, nil)
end)

H.test("sneak_attack_follows_the_attack_roll_that_hit_in_the_feed", function()
    start({ level = 5 })
    H.give("ogre", "restrained")
    H.rig({ { 15, 3 }, { 4 }, { 6, 5, 4 } })
    local _, events = strike()
    local order = {}
    for index, event in ipairs(events) do order[event.name] = order[event.name] or index end
    t.ok(order.attack_roll and order.sneak_attack and order.damage, "an attack roll, Sneak Attack and damage")
    t.ok(order.attack_roll < order.sneak_attack, "Sneak Attack acts on the hit, so it follows the roll")
    t.ok(order.sneak_attack < order.damage, "and comes before the damage it adds to")
end)
