-- Feats (SRD 5.2.1 pp. 87-88) with a fight effect: each with its effect in numbers and its limit.
-- The hero is a sheet Fighter (DEX 16, PB from the level); the target is an Ogre (AC 11,
-- 68 HP, Large). Feats whose effect is in the sheet's numbers (Ability Score Improvement, Skilled,
-- Magic Initiate, Defense) have no fight effect to test here.
-- PENDING (no core hook yet; requests in artifacts/tmp/battle-splat/requests-feats.md): Initiative
-- Swap (Alert), Punch and Grab and Fast Wrestler (Grappler), Boon of Fate, Boon of Spell Recall.

local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local damage = require("rules.damage")
local features = require("rules.features")
local initiative = require("rules.initiative")
local sight = require("rules.sight")
local stats = require("rules.stats")

local OGRE = { id = "ogre", kind = "ogre", col = 1, row = 0 }

local function start(opts)
    opts.monsters = opts.monsters or { OGRE }
    K.start(opts)
    H.activate(opts.id or "hero")
end

local function strike(target, weapon)
    return rules.apply("hero", { kind = "attack", attack = weapon or "shortsword", target = target or "ogre" })
end

-- One weapon attack outside the action economy (a second attack in the same turn, or a Light attack).
local function swing(opts, weapon)
    local ctx = H.ctx()
    local view = H.view("hero")
    local result = attack.weapon_attack(ctx, view, H.view("ogre"), stats.attack(view.stats, weapon or "shortsword"),
        opts or { mode = "melee" })
    return result, ctx.events
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end

---------------------------------------------------------------- Alert (Origin, p. 87)

H.test("alert_adds_the_proficiency_bonus_to_initiative", function()
    start({ class = "fighter", level = 5, features = { "alert" } })
    H.rig({ { 12 } })
    local _, by_id = initiative.roll(H.ctx(), { H.view("hero") }, {})
    t.eq(by_id.hero.total, 12 + 3 + 3) -- d20 12, DEX +3, Proficiency Bonus +3 at level 5
end)

H.test("alert_adds_nothing_to_other_checks", function()
    start({ class = "fighter", level = 5, features = { "alert" } })
    local view = H.view("hero")
    local ctx = features.run("check_roll", H.ctx(), { checker = view, ability = "dex", initiative = false,
        reason = "check", proficient = false, advantage = {}, disadvantage = {}, bonus = 0 }, { view }, { view })
    t.eq(ctx.bonus, 0)
end)

---------------------------------------------------------------- Grappler (General, p. 87)

H.test("grappler_gives_advantage_against_the_creature_you_grapple", function()
    start({ class = "fighter", level = 4, features = { "grappler" } })
    H.give("ogre", "grappled", { source = "hero", dc = 10 })
    H.rig({ { 5, 15 }, { 4 } }) -- Advantage keeps the 15: 15 + 5 hits AC 11
    local _, events = strike()
    t.eq(first(events, "attack_roll").roll_mode, "advantage")
    t.eq(first(events, "damage").total, 4 + 3)
    t.eq(hp("ogre"), 68 - 7)
end)

H.test("grappler_no_advantage_against_a_creature_grappled_by_another", function()
    start({ class = "fighter", level = 4, features = { "grappler" } })
    H.give("ogre", "grappled", { source = "someone_else", dc = 10 })
    H.rig({ { 5 } }) -- one d20: 5 + 5 misses AC 11
    local _, events = strike()
    t.eq(first(events, "attack_roll").roll_mode, "normal")
    t.eq(first(events, "attack_roll").hit, false)
    t.eq(hp("ogre"), 68)
end)

---------------------------------------------------------------- Great Weapon Fighting (Fighting Style, p. 88)

-- A Heavy weapon gives Disadvantage to a creature with STR below 13 (rules/attack.lua), so STR 16 here.
local STRONG = { str = 16, dex = 16, con = 14, int = 10, wis = 12, cha = 10 }
local GREATSWORD = { features = { "fighting_style_great_weapon_fighting" },
    attacks = { K.attack("greatsword", "melee", 5, "2d6+3", "slashing", "str") } }

H.test("great_weapon_fighting_treats_a_1_or_2_on_a_damage_die_as_3", function()
    start({ class = "fighter", level = 4, abilities = STRONG, features = GREATSWORD.features, attacks = GREATSWORD.attacks })
    H.rig({ { 15 }, { 1, 2 } }) -- 2d6 shows 1 and 2: both count as 3
    local _, events = strike("ogre", "greatsword")
    t.eq(first(events, "great_weapon_fighting").treated, 2)
    t.eq(first(events, "damage").total, 3 + 3 + 3)
    t.eq(hp("ogre"), 68 - 9)
end)

H.test("great_weapon_fighting_leaves_3_to_6_alone", function()
    start({ class = "fighter", level = 4, abilities = STRONG, features = GREATSWORD.features, attacks = GREATSWORD.attacks })
    H.rig({ { 15 }, { 3, 6 } })
    local _, events = strike("ogre", "greatsword")
    t.eq(first(events, "great_weapon_fighting").treated, 0)
    t.eq(first(events, "damage").total, 3 + 6 + 3)
    t.eq(hp("ogre"), 68 - 12)
end)

H.test("great_weapon_fighting_needs_a_two_handed_or_versatile_melee_weapon", function()
    start({ class = "fighter", level = 4, features = GREATSWORD.features })
    H.rig({ { 15 }, { 1 } }) -- shortsword: one-handed, its 1 stays a 1
    local _, events = strike()
    t.eq(first(events, "great_weapon_fighting"), nil)
    t.eq(first(events, "damage").total, 1 + 3)
end)

---------------------------------------------------------------- Two-Weapon Fighting (Fighting Style, p. 88)

H.test("two_weapon_fighting_adds_the_ability_modifier_to_the_light_attack", function()
    start({ class = "fighter", level = 4, features = { "fighting_style_two_weapon_fighting" } })
    H.rig({ { 15 }, { 4 } }) -- the off-hand shortsword: 1d6 + DEX without the modifier, then added back
    local result, events = swing({ mode = "melee", no_modifier = true })
    t.eq(result.hit, true)
    t.eq(first(events, "two_weapon_fighting").bonus, 3)
    t.eq(first(events, "damage").total, 4 + 3)
    t.eq(hp("ogre"), 68 - 7)
end)

H.test("two_weapon_fighting_needs_a_light_weapon_and_the_light_attack", function()
    start({ class = "fighter", level = 4, abilities = STRONG, features = { "fighting_style_two_weapon_fighting" },
        attacks = { K.attack("greatsword", "melee", 5, "2d6+3", "slashing", "dex") } })
    H.rig({ { 15 }, { 3, 4 } }) -- greatsword: not Light, so the modifier stays off
    local _, events = swing({ mode = "melee", no_modifier = true }, "greatsword")
    t.eq(first(events, "two_weapon_fighting"), nil)
    t.eq(first(events, "damage").total, 3 + 4)
end)

---------------------------------------------------------------- Boon of Combat Prowess (Epic, p. 88)

H.test("boon_of_combat_prowess_turns_a_miss_into_a_hit", function()
    start({ class = "fighter", level = 19, features = { "boon_of_combat_prowess" },
        attacks = { K.attack("shortsword", "melee", 3, "1d6+3", "piercing", "dex") } })
    H.rig({ { 4 }, { 4 } }) -- 4 + 3 misses AC 11; Peerless Aim hits; 1d6 shows 4, + 3
    local result, events = swing()
    t.eq(result.hit, true)
    t.ok(first(events, "peerless_aim"), "Peerless Aim is used")
    t.eq(first(events, "damage").total, 4 + 3)
    t.eq(hp("ogre"), 68 - 7)
end)

H.test("boon_of_combat_prowess_once_until_the_next_turn", function()
    start({ class = "fighter", level = 19, features = { "boon_of_combat_prowess" },
        attacks = { K.attack("shortsword", "melee", 3, "1d6+3", "piercing", "dex") } })
    H.rig({ { 4 }, { 4 }, { 4 } }) -- the first miss is hit; the second (same turn) stays a miss
    swing()
    local result = swing()
    t.eq(result.hit, false)
    t.eq(hp("ogre"), 68 - 7)
end)

---------------------------------------------------------------- Boon of Irresistible Offense (Epic, p. 88)

H.test("boon_of_irresistible_offense_adds_the_ability_score_on_a_natural_20", function()
    start({ class = "fighter", level = 19, features = { "boon_of_irresistible_offense" } })
    H.feature("hero", "boon_of_irresistible_offense", { ability = "dex" })
    H.rig({ { 20 }, { 4, 2 } }) -- a Critical Hit doubles the 1d6 to 2d6 (4 and 2); DEX score 16 is added
    local _, events = strike()
    t.eq(first(events, "overwhelming_strike").damage, 16)
    t.eq(first(events, "damage").total, 4 + 2 + 3 + 16)
    t.eq(hp("ogre"), 68 - 25)
end)

H.test("boon_of_irresistible_offense_needs_a_natural_20", function()
    start({ class = "fighter", level = 19, features = { "boon_of_irresistible_offense" } })
    H.feature("hero", "boon_of_irresistible_offense", { ability = "dex" })
    H.rig({ { 19 }, { 4 } }) -- 19 + 5 hits, but not a natural 20: no extra damage
    local _, events = strike()
    t.eq(first(events, "overwhelming_strike"), nil)
    t.eq(first(events, "damage").total, 4 + 3)
    t.eq(hp("ogre"), 68 - 7)
end)

---------------------------------------------------------------- Boon of the Night Spirit (Epic, p. 88)

H.test("boon_of_the_night_spirit_resists_all_but_psychic_and_radiant_in_dim_light", function()
    start({ class = "fighter", level = 19, hp = 100, lighting = "dim", features = { "boon_of_the_night_spirit" } })
    damage.apply(H.ctx(), H.view("hero"), { { type = "slashing", total = 9, faces = {}, sides = 0, bonus = 0 } },
        { cause = "attack" })
    t.eq(hp("hero"), 100 - 4) -- half of 9, rounded down
end)

H.test("boon_of_the_night_spirit_no_resistance_to_psychic_or_in_bright_light", function()
    start({ class = "fighter", level = 19, hp = 100, lighting = "dim", features = { "boon_of_the_night_spirit" } })
    damage.apply(H.ctx(), H.view("hero"), { { type = "psychic", total = 9, faces = {}, sides = 0, bonus = 0 } },
        { cause = "spell" })
    t.eq(hp("hero"), 100 - 9)
end)

H.test("boon_of_the_night_spirit_inactive_in_bright_light", function()
    start({ class = "fighter", level = 19, hp = 100, lighting = "bright", features = { "boon_of_the_night_spirit" } })
    damage.apply(H.ctx(), H.view("hero"), { { type = "slashing", total = 9, faces = {}, sides = 0, bonus = 0 } },
        { cause = "attack" })
    t.eq(hp("hero"), 100 - 9)
end)

---------------------------------------------------------------- Archery (Fighting Style, p. 87)

H.test("archery_adds_2_to_a_ranged_attack_roll", function()
    start({ class = "fighter", level = 4, features = { "fighting_style_archery" },
        monsters = { { id = "ogre", kind = "ogre", col = 4, row = 0 } } }) -- 20 ft: no Disadvantage from a foe within 5 ft
    H.rig({ { 4 }, { 4 } }) -- shortbow: 4 + DEX 3 + PB 2 + Archery 2 = 11 hits AC 11; 1d6 shows 4, + 3
    local _, events = strike("ogre", "shortbow")
    t.eq(first(events, "attack_roll").notes, { "archery" })
    t.eq(first(events, "attack_roll").hit, true)
    t.eq(first(events, "damage").total, 4 + 3)
    t.eq(hp("ogre"), 68 - 7)
end)

H.test("archery_needs_a_ranged_weapon_attack", function()
    start({ class = "fighter", level = 4, features = { "fighting_style_archery" } }) -- Ogre adjacent: melee
    H.rig({ { 4 } }) -- shortsword: 4 + DEX 3 + PB 2 = 9 misses AC 11; Archery adds nothing to melee
    local _, events = strike()
    t.eq(first(events, "attack_roll").hit, false)
    t.eq(hp("ogre"), 68)
end)

---------------------------------------------------------------- Overcome Defenses (Boon of Irresistible Offense, p. 88)

H.test("boon_of_irresistible_offense_overcomes_resistance_to_physical_damage", function()
    start({ class = "fighter", level = 19, abilities = STRONG, features = { "boon_of_irresistible_offense" },
        attacks = { K.attack("greatsword", "melee", 5, "2d6+3", "slashing", "str") } })
    H.patch("ogre", "stats", { defenses = { resistances = { "slashing" }, vulnerabilities = {}, immunities = {} } })
    H.rig({ { 15 }, { 4, 3 } }) -- 15 + 5 hits; 2d6 shows 4 and 3 = 7, + STR 3 = 10, Resistance ignored
    strike("ogre", "greatsword")
    t.eq(hp("ogre"), 68 - 10)
end)

H.test("boon_of_irresistible_offense_keeps_resistance_to_other_damage", function()
    start({ class = "fighter", level = 19, abilities = STRONG, features = { "boon_of_irresistible_offense" },
        attacks = { K.attack("greatsword", "melee", 5, "2d6+3", "fire", "str") } })
    H.patch("ogre", "stats", { defenses = { resistances = { "fire" }, vulnerabilities = {}, immunities = {} } })
    H.rig({ { 15 }, { 4, 3 } }) -- Fire is not Bludgeoning, Piercing or Slashing: 10 is halved to 5
    strike("ogre", "greatsword")
    t.eq(hp("ogre"), 68 - 5)
end)

---------------------------------------------------------------- Boon of Truesight (Epic, p. 88)

H.test("boon_of_truesight_sees_an_invisible_creature_within_60_feet", function()
    start({ class = "fighter", level = 19, monsters = { { id = "ogre", kind = "ogre", col = 12, row = 0 } } }) -- 60 ft
    H.feature("hero", "boon_of_truesight")
    H.give("ogre", "invisible", { source = "test" })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("ogre")), true)
end)

H.test("boon_of_truesight_ends_at_60_feet", function()
    start({ class = "fighter", level = 19, monsters = { { id = "ogre", kind = "ogre", col = 13, row = 0 } } }) -- 65 ft
    H.feature("hero", "boon_of_truesight")
    H.give("ogre", "invisible", { source = "test" })
    t.eq(sight.can_see(H.ctx(), H.view("hero"), H.view("ogre")), false)
end)

---------------------------------------------------------------- Merge with Shadows (Boon of the Night Spirit, p. 88)

H.test("merge_with_shadows_is_invisible_until_the_creature_acts", function()
    start({ class = "fighter", level = 19, lighting = "dim", features = { "boon_of_the_night_spirit" } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "boon_of_the_night_spirit" }))
    t.ok(H.view("hero").conditions.invisible, "Invisible after the Bonus Action")
    t.eq(H.view("hero").res.bonus_action, 0)
    t.ok(rules.apply("hero", { kind = "dash" })) -- an action ends the condition
    t.eq(H.view("hero").conditions.invisible, nil)
end)

H.test("merge_with_shadows_needs_dim_light_or_darkness", function()
    start({ class = "fighter", level = 19, lighting = "bright", features = { "boon_of_the_night_spirit" } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "boon_of_the_night_spirit" })
    t.eq(ok, false)
    t.eq(reason, "not_in_dim_light_or_darkness")
    t.eq(H.view("hero").conditions.invisible, nil)
    t.eq(H.view("hero").res.bonus_action, 1)
end)

H.test("merge_with_shadows_uses_the_bonus_action", function()
    start({ class = "fighter", level = 19, lighting = "dim", features = { "boon_of_the_night_spirit" } })
    t.ok(rules.apply("hero", { kind = "feature", feature = "boon_of_the_night_spirit" }))
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "boon_of_the_night_spirit" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

---------------------------------------------------------------- Blink Steps (Boon of Dimensional Travel, p. 88)

H.test("blink_steps_teleports_up_to_30_feet_after_the_attack_action", function()
    start({ class = "fighter", level = 19, features = { "boon_of_dimensional_travel" } })
    H.rig({ { 10 }, { 4 } }) -- shortsword: 10 + 9 hits AC 11; 1d6 shows 4, + 3
    strike()
    t.ok(rules.apply("hero", { kind = "feature", feature = "boon_of_dimensional_travel", point = { col = 3, row = 0 } }))
    t.eq(H.view("hero").pos.col, 3)
end)

H.test("blink_steps_needs_the_attack_or_magic_action", function()
    start({ class = "fighter", level = 19, features = { "boon_of_dimensional_travel" } })
    t.ok(rules.apply("hero", { kind = "dash" })) -- Dash is not the Attack or Magic action
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "boon_of_dimensional_travel", point = { col = 3, row = 0 } })
    t.eq(ok, false)
    t.eq(reason, "no_blink_steps")
    t.eq(H.view("hero").pos.col, 0)
end)

H.test("blink_steps_stops_at_30_feet", function()
    start({ class = "fighter", level = 19, features = { "boon_of_dimensional_travel" } })
    H.rig({ { 10 }, { 4 } })
    strike()
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "boon_of_dimensional_travel", point = { col = 7, row = 0 } })
    t.eq(ok, false)
    t.eq(reason, "out_of_range") -- 35 ft
    t.eq(H.view("hero").pos.col, 0)
end)
