-- Fighter features (SRD 5.2.1 pp. 47-49) and the Champion (p. 49): each with its effect in numbers
-- and its limit. The hero is a sheet Fighter (STR 16 with a Longsword +PB+3, 1d8+3; CON 14); the
-- target is an Ogre (AC 11, 68 HP, CON save +3).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local saves = require("rules.saves")
local stats = require("rules.stats")
local features = require("rules.features")

local STRONG = { str = 16, dex = 12, con = 14, int = 10, wis = 10, cha = 10 }

local function start(opts)
    opts.class = "fighter"
    opts.abilities = opts.abilities or STRONG
    local proficiency = require("data.classes.common").proficiency[opts.level]
    opts.attacks = opts.attacks or { K.attack("longsword", "melee", 3 + proficiency, "1d8+3", "slashing", "str") }
    opts.monsters = opts.monsters or { { id = "ogre", kind = "ogre", col = 1, row = 0 } }
    K.start(opts)
    H.activate("hero")
end

local function swing()
    local ctx = H.ctx()
    local view = H.view("hero")
    attack.weapon_attack(ctx, view, H.view("ogre"), stats.attack(view.stats, "longsword"), { mode = "melee" })
    return ctx.events
end

local function first(events, name) return H.named(events, name)[1] end

---------------------------------------------------------------- Second Wind (p. 47)

H.test("second_wind_heals_1d10_plus_level", function()
    start({ level = 4, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    H.rig({ { 7 } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "second_wind" }))
    t.eq(H.view("hero").health.hp, 10 + 7 + 4)
    t.eq(features.left(H.view("hero"), "second_wind"), 2)
end)

H.test("second_wind_uses_run_out", function()
    start({ level = 1, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    H.patch("hero", "res", { uses = { second_wind = { left = 0, max = 2, recharge = "long" } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "second_wind" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("second_wind_needs_the_bonus_action", function()
    start({ level = 1, hp = 40 })
    H.patch("hero", "health", { hp = 10 })
    H.rig({ { 1 } })
    rules.apply("hero", { kind = "feature", feature = "second_wind" })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "second_wind" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

H.test("second_wind_uses_follow_the_level", function()
    start({ level = 10 })
    t.eq(H.view("hero").res.uses.second_wind.max, 4)
end)

---------------------------------------------------------------- Action Surge (p. 48)

H.test("action_surge_adds_an_action", function()
    start({ level = 2 })
    t.ok(rules.apply("hero", { kind = "feature", feature = "action_surge" }))
    t.eq(H.view("hero").res.action, 2)
end)

H.test("action_surge_once_per_turn_and_uses", function()
    start({ level = 17 })
    t.eq(H.view("hero").res.uses.action_surge.max, 2)
    rules.apply("hero", { kind = "feature", feature = "action_surge" })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "action_surge" })
    t.eq(ok, false)
    t.eq(reason, "once_per_turn")
end)

H.test("action_surge_not_at_level_1", function()
    start({ level = 1 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "action_surge" })
    t.eq(ok, false)
    t.eq(reason, "unknown_feature")
end)

---------------------------------------------------------------- Extra Attack (pp. 48-49)

H.test("extra_attack_counts_by_level", function()
    start({ level = 5 })
    t.eq(H.view("hero").stats.attacks_per_action, 2)
    start({ level = 11 })
    t.eq(H.view("hero").stats.attacks_per_action, 3)
    start({ level = 20 })
    t.eq(H.view("hero").stats.attacks_per_action, 4)
end)

H.test("extra_attack_two_attacks_then_none", function()
    start({ level = 5 })
    H.rig({ { 2 }, { 2 } })
    t.ok(rules.apply("hero", { kind = "attack", attack = "longsword", target = "ogre" }))
    t.ok(rules.apply("hero", { kind = "attack", attack = "longsword", target = "ogre" }))
    local ok, reason = rules.apply("hero", { kind = "attack", attack = "longsword", target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "no_action")
end)

H.test("extra_attack_not_before_level_5", function()
    start({ level = 4 })
    t.eq(H.view("hero").stats.attacks_per_action or 1, 1)
end)

---------------------------------------------------------------- Indomitable (p. 48)

H.test("indomitable_rerolls_a_failed_save_with_the_level", function()
    start({ level = 9 })
    H.rig({ { 2 }, { 8 } }) -- WIS save +0: 2 fails DC 15; the reroll 8 + 0 + 9 = 17
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 15, {})
    t.eq(result.success, true)
    t.eq(features.left(H.view("hero"), "indomitable"), 0)
end)

H.test("indomitable_new_roll_stands_and_uses_run_out", function()
    start({ level = 9 })
    H.rig({ { 2 }, { 1 }, { 2 } })
    t.eq(saves.roll(H.ctx(), H.view("hero"), "wis", 15, {}).success, false)
    t.eq(saves.roll(H.ctx(), H.view("hero"), "wis", 15, {}).success, false)
end)

H.test("indomitable_uses_by_level", function()
    start({ level = 13 })
    t.eq(H.view("hero").res.uses.indomitable.max, 2)
    start({ level = 8 })
    t.eq(H.view("hero").res.uses.indomitable, nil)
end)

---------------------------------------------------------------- Studied Attacks (p. 48)

H.test("studied_attacks_advantage_after_a_miss", function()
    start({ level = 13 })
    H.rig({ { 1 }, { 3, 15 }, { 4 } })
    swing()
    local events = swing()
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
end)

H.test("studied_attacks_only_the_next_roll", function()
    start({ level = 13 })
    H.rig({ { 1 }, { 3, 15 }, { 4 }, { 15 }, { 4 } })
    swing()
    swing()
    t.eq(first(swing(), "attack_roll").roll_mode, "normal")
end)

---------------------------------------------------------------- Champion (p. 49)

H.test("improved_critical_on_19", function()
    start({ level = 3 })
    H.rig({ { 19 }, { 5, 5 } })
    t.eq(first(swing(), "attack_roll").critical, true)
end)

H.test("improved_critical_not_on_18", function()
    start({ level = 3 })
    H.rig({ { 18 }, { 5 } })
    t.eq(first(swing(), "attack_roll").critical, false)
end)

H.test("superior_critical_on_18", function()
    start({ level = 15 })
    H.rig({ { 18 }, { 5, 5 } })
    t.eq(first(swing(), "attack_roll").critical, true)
end)

H.test("remarkable_athlete_moves_after_a_critical", function()
    start({ level = 3 })
    H.rig({ { 20 }, { 5, 5 } })
    t.eq(first(swing(), "free_move").feet, 15)
end)

H.test("remarkable_athlete_not_after_a_normal_hit", function()
    start({ level = 3 })
    H.rig({ { 15 }, { 5 } })
    t.eq(first(swing(), "free_move"), nil)
end)

H.test("survivor_heroic_rally_when_bloodied", function()
    start({ level = 18, hp = 100 })
    H.patch("hero", "health", { hp = 40 })
    H.activate("hero")
    t.eq(H.view("hero").health.hp, 40 + 5 + 2)
end)

H.test("survivor_not_above_half", function()
    start({ level = 18, hp = 100 })
    H.patch("hero", "health", { hp = 51 })
    H.activate("hero")
    t.eq(H.view("hero").health.hp, 51)
end)
