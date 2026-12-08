-- Ranger features (SRD 5.2.1 pp. 57-59) and the Hunter (p. 61): each with its effect in numbers and
-- its limit. The hero is a sheet Ranger with Dexterity 16 (+3) and Wisdom 14 (+2) unless a test says
-- otherwise; the target is an Ogre (AC 11, 68 HP).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local damage = require("rules.damage")
local stats = require("rules.stats")
local features = require("rules.features")
local util = require("rules.util")

local WIS14 = { str = 12, dex = 16, con = 14, int = 10, wis = 14, cha = 10 }
local WIS8 = { str = 12, dex = 16, con = 14, int = 10, wis = 8, cha = 10 }

local function start(opts)
    opts.class = "ranger"
    opts.abilities = opts.abilities or WIS14
    opts.monsters = opts.monsters or { { id = "ogre", kind = "ogre", col = 1, row = 0 } }
    K.start(opts)
    H.activate("hero")
end

-- The hero's features up to `level` plus the given option ids (a sheet lists its choices).
local function with(level, extra)
    local list = K.feature_ids("ranger", level, "hunter")
    for _, id in ipairs(extra) do list[#list + 1] = id end
    return list
end

-- One Shortsword attack by the hero on `target`; returns the attack's events.
local function swing(target)
    local ctx = H.ctx()
    local view = H.view("hero")
    attack.weapon_attack(ctx, view, H.view(target or "ogre"), stats.attack(view.stats, "shortsword"), { mode = "melee" })
    return ctx.events
end

local function first(events, name) return H.named(events, name)[1] end

-- The Hunter's Mark condition the Ranger put on `target` (the core's spell result, by hand).
local function mark(target, dice)
    H.give(target, "hunters_mark", { source = "hero", concentration = "hero",
        damage = { dice = dice or { 1, 6 }, type = "force" } })
end

---------------------------------------------------------------- Favored Enemy (p. 58)

H.test("favored_enemy_free_casts_by_level", function()
    start({ level = 5 })
    local view = H.view("hero")
    t.eq(features.left(view, "favored_enemy"), 3)
    t.eq(features.spend(view, "favored_enemy"), true)
    t.eq(features.left(H.view("hero"), "favored_enemy"), 2)
end)

H.test("favored_enemy_free_casts_run_out", function()
    start({ level = 1 })
    local view = H.view("hero")
    t.eq(features.left(view, "favored_enemy"), 2)
    features.spend(view, "favored_enemy")
    features.spend(view, "favored_enemy")
    t.eq(features.spend(view, "favored_enemy"), false)
    t.eq(features.left(H.view("hero"), "favored_enemy"), 0)
end)

---------------------------------------------------------------- Deft Explorer, Hunter's Lore, Hunter's Prey, Defensive Tactics (sheet)

H.test("deft_explorer_is_in_battle_from_level_2", function()
    start({ level = 2 })
    t.ok(util.contains(H.view("hero").stats.sheet_features.in_battle, "deft_explorer"))
end)

H.test("deft_explorer_not_before_level_2", function()
    start({ level = 1 })
    t.ok(not util.contains(H.view("hero").stats.sheet_features.in_battle, "deft_explorer"))
end)

H.test("hunters_lore_and_prey_are_in_battle_from_level_3", function()
    start({ level = 3 })
    local list = H.view("hero").stats.sheet_features.in_battle
    t.ok(util.contains(list, "hunters_lore"))
    t.ok(util.contains(list, "hunters_prey"))
end)

H.test("defensive_tactics_is_in_battle_from_level_7", function()
    start({ level = 7 })
    t.ok(util.contains(H.view("hero").stats.sheet_features.in_battle, "defensive_tactics"))
    start({ level = 6 })
    t.ok(not util.contains(H.view("hero").stats.sheet_features.in_battle, "defensive_tactics"))
end)

---------------------------------------------------------------- Extra Attack (fighter.lua's, granted)

H.test("extra_attack_gives_two_attacks_from_level_5", function()
    start({ level = 5 })
    t.eq(H.view("hero").stats.attacks_per_action, 2)
end)

H.test("extra_attack_not_before_level_5", function()
    start({ level = 4 })
    t.eq(H.view("hero").stats.attacks_per_action or 1, 1)
end)

---------------------------------------------------------------- Roving (p. 59)

H.test("roving_climb_speed_equals_speed_from_level_6", function()
    start({ level = 6, speed = 40 })
    t.eq(H.view("hero").stats.climb, 40)
end)

H.test("roving_not_before_level_6", function()
    start({ level = 5, speed = 40 })
    t.eq(H.view("hero").stats.climb or 0, 0)
end)

H.test("roving_swim_speed_equals_speed", function()
    start({ level = 6, speed = 40 })
    t.eq(H.view("hero").stats.swim, 40)
end)

H.test("roving_no_swim_speed_before_level_6", function()
    start({ level = 5, speed = 40 })
    t.eq(H.view("hero").stats.swim or 0, 0)
end)

---------------------------------------------------------------- Tireless (p. 59)

H.test("tireless_temporary_hit_points_are_d8_plus_wisdom", function()
    start({ level = 10 })
    H.rig({ { 5 } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "tireless" }))
    t.eq(H.view("hero").health.temp, 7)
    t.eq(features.left(H.view("hero"), "tireless"), 1)
end)

H.test("tireless_uses_by_wisdom_then_run_out", function()
    start({ level = 10 })
    H.rig({ { 5 }, { 1 } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "tireless" }))
    H.patch("hero", "res", { action = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "tireless" }))
    H.patch("hero", "res", { action = 1 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "tireless" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("tireless_at_least_one_use_and_one_point", function()
    start({ level = 10, abilities = WIS8 })
    t.eq(H.view("hero").res.uses.tireless.max, 1)
    H.rig({ { 1 } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "tireless" }))
    t.eq(H.view("hero").health.temp, 1)
end)

H.test("tireless_needs_the_action", function()
    start({ level = 10 })
    H.patch("hero", "res", { action = 0 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "tireless" })
    t.eq(ok, false)
    t.eq(reason, "no_action")
end)

---------------------------------------------------------------- Relentless Hunter (p. 59)

H.test("relentless_hunter_damage_keeps_concentration_on_hunters_mark", function()
    start({ level = 13 })
    mark("ogre")
    H.give("hero", "concentrating", { source = "hero", spell = "hunters_mark", concentration = "hero" })
    local ctx = H.ctx()
    damage.apply(ctx, H.view("hero"), { { type = "bludgeoning", total = 30, faces = {} } }, { source = "ogre", cause = "attack" })
    t.ok(H.view("hero").conditions.concentrating ~= nil)
    t.ok(H.named(ctx.events, "concentration_kept")[1] ~= nil, "no save: the hook keeps it")
end)

---------------------------------------------------------------- Nature's Veil (p. 59)

H.test("natures_veil_invisible_until_the_end_of_the_next_turn", function()
    start({ level = 14 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "natures_veil" }))
    local instance = H.view("hero").conditions.invisible.instances[1]
    t.eq(instance.ends.at, "turn_end")
    t.eq(instance.ends.turn, H.view("hero").res.turn_count + 1)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("natures_veil_uses_by_wisdom_then_run_out", function()
    start({ level = 14 })
    t.eq(H.view("hero").res.uses.natures_veil.max, 2)
    t.ok(rules.apply("hero", { kind = "feature", feature = "natures_veil" }))
    H.patch("hero", "res", { bonus_action = 1 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "natures_veil" }))
    H.patch("hero", "res", { bonus_action = 1 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "natures_veil" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("natures_veil_needs_the_bonus_action", function()
    start({ level = 14 })
    H.patch("hero", "res", { bonus_action = 0 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "natures_veil" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

---------------------------------------------------------------- Precise Hunter (p. 59)

H.test("precise_hunter_advantage_on_the_marked_target", function()
    start({ level = 17 })
    mark("ogre")
    H.rig({ { 2, 15 }, { 4 }, { 3 } })
    local roll = first(swing(), "attack_roll")
    t.eq(roll.roll_mode, "advantage")
    t.eq(roll.kept, 15)
    t.eq(H.view("ogre").health.hp, H.view("ogre").health.max - 7 - 3)
end)

H.test("precise_hunter_needs_the_mark", function()
    start({ level = 17 })
    H.rig({ { 15 }, { 4 } })
    t.eq(first(swing(), "attack_roll").roll_mode, "normal")
end)

---------------------------------------------------------------- Feral Senses (p. 59), Foe Slayer (p. 59)

H.test("feral_senses_blindsight_30_feet", function()
    start({ level = 18 })
    t.eq(H.view("hero").stats.senses.blindsight, 30)
end)

H.test("feral_senses_not_before_level_18", function()
    start({ level = 17 })
    t.eq((H.view("hero").stats.senses or {}).blindsight, nil)
end)

-- Precise Hunter (17) gives Advantage on the mark's target: two d20s, 15 kept. The mark rolls its d6
-- (the rig's 6); Foe Slayer rolls that one die again as a d10 (the rig's 7).
H.test("foe_slayer_hunters_mark_die_is_a_d10", function()
    start({ level = 20 })
    mark("ogre")
    H.rig({ { 2, 15 }, { 4 }, { 6 }, { 7 } })
    swing()
    t.eq(H.view("ogre").health.hp, H.view("ogre").health.max - 7 - 7)
end)

H.test("foe_slayer_not_before_level_20_the_mark_stays_a_d6", function()
    start({ level = 19 })
    mark("ogre")
    H.rig({ { 2, 15 }, { 4 }, { 6 } })
    swing()
    t.eq(H.view("ogre").health.hp, H.view("ogre").health.max - 7 - 6)
end)

---------------------------------------------------------------- Colossus Slayer (Hunter's Prey, p. 61)

H.test("colossus_slayer_adds_1d8_to_a_wounded_target", function()
    start({ level = 3, features = with(3, { "colossus_slayer" }) })
    H.patch("ogre", "health", { hp = 40 })
    H.rig({ { 15 }, { 4 }, { 6 } })
    swing()
    t.eq(H.view("ogre").health.hp, 40 - 7 - 6)
end)

H.test("colossus_slayer_not_against_an_unhurt_target", function()
    start({ level = 3, features = with(3, { "colossus_slayer" }) })
    H.rig({ { 15 }, { 4 } })
    swing()
    t.eq(H.view("ogre").health.hp, H.view("ogre").health.max - 7)
end)

H.test("colossus_slayer_once_per_turn", function()
    start({ level = 5, features = with(5, { "colossus_slayer" }) })
    H.patch("ogre", "health", { hp = 40 })
    H.rig({ { 15 }, { 4 }, { 6 }, { 15 }, { 4 } })
    t.ok(rules.apply("hero", { kind = "attack", attack = "shortsword", target = "ogre" }))
    t.ok(rules.apply("hero", { kind = "attack", attack = "shortsword", target = "ogre" }))
    t.eq(H.view("ogre").health.hp, 40 - 13 - 7)
end)

---------------------------------------------------------------- Horde Breaker (Hunter's Prey, p. 61)

-- A hero at (0, 0) with an Ogre at (1, 0) and a Goblin at (1, 1): both within reach of the hero and
-- within 5 feet of each other.
local function horde_start(level)
    start({ level = level, features = with(level, { "horde_breaker" }),
        monsters = { { id = "ogre", kind = "ogre", col = 1, row = 0 }, { id = "gob", kind = "goblin", col = 1, row = 1 } } })
end

H.test("horde_breaker_second_attack_on_a_creature_beside_the_target", function()
    horde_start(3)
    H.rig({ { 15 }, { 4 }, { 15 }, { 5 } })
    swing("ogre")
    t.ok(H.find(rules.legal_actions("hero"), { feature = "horde_breaker", target = "gob" }) ~= nil)
    t.ok(rules.apply("hero", { kind = "feature", feature = "horde_breaker", target = "gob" }))
    t.eq(H.view("gob").health.hp, H.view("gob").health.max - 8)
end)

H.test("horde_breaker_once_per_turn", function()
    horde_start(3)
    H.rig({ { 15 }, { 4 }, { 15 }, { 5 } })
    swing("ogre")
    t.ok(rules.apply("hero", { kind = "feature", feature = "horde_breaker", target = "gob" }))
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "horde_breaker", target = "gob" })
    t.eq(ok, false)
    t.eq(reason, "once_per_turn")
end)

H.test("horde_breaker_target_must_be_within_5_feet_of_the_first", function()
    horde_start(3)
    H.place("gob", 4, 4)
    H.rig({ { 15 }, { 4 } })
    swing("ogre")
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "horde_breaker", target = "gob" })
    t.eq(ok, false)
    t.eq(reason, "not_beside_target")
end)

---------------------------------------------------------------- Multiattack Defense (Defensive Tactics, p. 61)

H.test("multiattack_defense_disadvantage_after_a_hit_this_turn", function()
    start({ level = 7, features = with(7, { "multiattack_defense" }),
        monsters = { { id = "ogre", kind = "ogre", col = 1, row = 0 } } })
    H.activate("ogre")
    H.rig({ { 15 }, { 4, 4 } })
    t.ok(rules.apply("ogre", { kind = "attack", attack = "greatclub", target = "hero" }))
    H.patch("ogre", "res", { action = 1 })
    H.rig({ { 18, 3 } })
    local ok, events = rules.apply("ogre", { kind = "attack", attack = "greatclub", target = "hero" })
    t.ok(ok)
    t.eq(first(events, "attack_roll").roll_mode, "disadvantage")
end)

H.test("multiattack_defense_only_for_the_creature_that_hit", function()
    start({ level = 7, features = with(7, { "multiattack_defense" }),
        monsters = { { id = "ogre", kind = "ogre", col = 1, row = 0 }, { id = "ogre2", kind = "ogre", col = 1, row = 1 } } })
    H.activate("ogre")
    H.rig({ { 15 }, { 4, 4 } })
    rules.apply("ogre", { kind = "attack", attack = "greatclub", target = "hero" })
    H.activate("ogre2")
    H.rig({ { 15 }, { 4, 4 } })
    local ok, events = rules.apply("ogre2", { kind = "attack", attack = "greatclub", target = "hero" })
    t.ok(ok)
    t.eq(first(events, "attack_roll").roll_mode, "normal")
end)

---------------------------------------------------------------- Escape the Horde (Defensive Tactics, p. 61)

H.test("escape_the_horde_opportunity_attacks_have_disadvantage", function()
    -- The Ranger (2, 0) steps away from the Ogre (3, 0): the Ogre's Opportunity Attack comes through
    -- the reaction path, which marks it `opportunity`, so it has Disadvantage.
    start({ level = 7, col = 2, row = 0, features = with(7, { "escape_the_horde" }),
        monsters = { { id = "ogre", kind = "ogre", col = 3, row = 0 } } })
    rules.apply("hero", { kind = "move", path = { { col = 1, row = 0 } } })
    H.rig({ { 15, 4 }, { 4 } })
    local ok, events = rules.apply("ogre", { kind = "opportunity", attack = "greatclub" })
    t.ok(ok, tostring(events))
    t.eq(first(events, "attack_roll").roll_mode, "disadvantage")
end)

H.test("escape_the_horde_other_attacks_are_not_opportunity_attacks", function()
    start({ level = 7, features = with(7, { "escape_the_horde" }) })
    H.activate("ogre")
    local ctx = H.ctx()
    local ogre = H.view("ogre")
    attack.weapon_attack(ctx, ogre, H.view("hero"), stats.attack(ogre.stats, "greatclub"), { mode = "melee" })
    t.eq(first(ctx.events, "attack_roll").roll_mode, "normal")
end)

---------------------------------------------------------------- Superior Hunter's Prey (Hunter p. 61)

-- The Ogre marked by the Ranger (1, 0) and a Goblin 10 feet beyond it at (3, 0).
local function prey_start(level)
    start({ level = level, monsters = { { id = "ogre", kind = "ogre", col = 1, row = 0 },
        { id = "gob", kind = "goblin", col = 3, row = 0 } } })
    mark("ogre")
end

H.test("superior_hunters_prey_deals_the_mark_to_a_second_creature", function()
    prey_start(11)
    local before = H.view("gob").health.hp
    H.rig({ { 15 }, { 4 }, { 3 }, { 5 } })
    swing()
    t.eq(H.view("gob").health.hp, before - 5)
    t.eq(H.view("ogre").health.hp, H.view("ogre").health.max - 7 - 3)
end)

H.test("superior_hunters_prey_once_per_turn", function()
    prey_start(11)
    local before = H.view("gob").health.hp
    H.rig({ { 15 }, { 4 }, { 3 }, { 5 }, { 15 }, { 4 }, { 3 } })
    swing()
    swing()
    t.eq(H.view("gob").health.hp, before - 5)
end)

H.test("superior_hunters_prey_not_before_level_11", function()
    prey_start(10)
    local before = H.view("gob").health.hp
    H.rig({ { 15 }, { 4 }, { 3 } })
    swing()
    t.eq(H.view("gob").health.hp, before)
end)

---------------------------------------------------------------- Superior Hunter's Defense (Hunter p. 61)

H.test("superior_hunters_defense_halves_a_type_once_per_reaction", function()
    start({ level = 15 })
    local before = H.view("hero").health.hp
    damage.apply(H.ctx(), H.view("hero"), { { type = "bludgeoning", total = 10, faces = {} } }, { source = "ogre", cause = "attack" })
    t.eq(H.view("hero").health.hp, before - 5)
    damage.apply(H.ctx(), H.view("hero"), { { type = "bludgeoning", total = 10, faces = {} } }, { source = "ogre", cause = "attack" })
    t.eq(H.view("hero").health.hp, before - 10)
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", total = 10, faces = {} } }, { source = "ogre", cause = "attack" })
    t.eq(H.view("hero").health.hp, before - 20)
end)

H.test("superior_hunters_defense_needs_the_reaction", function()
    start({ level = 15 })
    H.patch("hero", "res", { reaction = 0 })
    local before = H.view("hero").health.hp
    damage.apply(H.ctx(), H.view("hero"), { { type = "bludgeoning", total = 10, faces = {} } }, { source = "ogre", cause = "attack" })
    t.eq(H.view("hero").health.hp, before - 10)
end)

H.test("superior_hunters_defense_not_before_level_15", function()
    start({ level = 14 })
    local before = H.view("hero").health.hp
    damage.apply(H.ctx(), H.view("hero"), { { type = "bludgeoning", total = 10, faces = {} } }, { source = "ogre", cause = "attack" })
    t.eq(H.view("hero").health.hp, before - 10)
end)
