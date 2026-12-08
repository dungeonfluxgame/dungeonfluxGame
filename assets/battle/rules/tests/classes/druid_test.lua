-- Druid features (SRD 5.2.1 pp. 41-46) and the Circle of the Land (p. 46): each with its effect in
-- numbers and its limit. The hero is a sheet Druid (WIS 16, DEX 16, CON 14, spell save DC 13); the
-- target is an Ogre (AC 11, CON save +3) and its neighbours where a test needs them.
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local features = require("rules.features")
local stats = require("rules.stats")
local monsters = require("data.monsters")
local druid = require("data.classes.druid")

local CASTING = { ability = "wis", attack_bonus = 5, save_dc = 13,
    slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 }, { level = 4, count = 1 } } }

local function start(opts)
    opts.class = "druid"
    opts.spellcasting = opts.spellcasting or CASTING
    opts.abilities = opts.abilities or { str = 10, dex = 16, con = 14, int = 10, wis = 16, cha = 12 }
    opts.monsters = opts.monsters or { { id = "ogre", kind = "ogre", col = 6, row = 0 } }
    K.start(opts)
    H.activate("hero")
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end

---------------------------------------------------------------- Primal Order (p. 41)

H.test("primal_order_magician_adds_wisdom_to_arcana_checks", function()
    start({ level = 3 })
    H.feature("hero", "primal_order", { order = "magician" })
    H.rig({ { 10 } })
    local result = require("rules.saves").check(H.ctx(), H.view("hero"), "int", "arcana", 10, {})
    t.eq(result.total, 10 + 3)                              -- d20 10, WIS +3 (above the +1 minimum)
end)

H.test("primal_order_gives_nothing_outside_arcana_and_nature", function()
    start({ level = 3 })
    H.feature("hero", "primal_order", { order = "magician" })
    H.rig({ { 10 } })
    local result = require("rules.saves").check(H.ctx(), H.view("hero"), "int", "history", 10, {})
    t.eq(result.total, 10)
end)

---------------------------------------------------------------- Wild Shape (p. 42)

H.test("wild_shape_bonus_action_form_and_temp_hp_equal_druid_level", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    H.patch("hero", "health", { hp = 12 })
    local list = {}
    features.offers(H.ctx(), H.view("hero"), list)
    t.ok(H.find(list, { option = "wolf", bonus_action = true }), "the wolf is offered")
    local ok, events = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    t.ok(ok)
    local view = H.view("hero")
    t.eq(view.res.bonus_action, 0)
    t.eq(features.left(view, "wild_shape"), 1)
    t.eq(view.health.temp, 2)                                -- Temporary Hit Points = Druid level 2
    t.eq(view.health.hp, 12)                                 -- keeps its own Hit Points
    t.ok(conditions.has(view, "wild_shaped"))
    local shape = first(events, "wild_shape")
    t.eq(shape.form, "wolf")
    t.eq(shape.cr, "1/4")
    t.eq(shape.ac, 12)
    t.eq(shape.speed, 40)
end)

H.test("wild_shape_needs_the_bonus_action", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
end)

H.test("wild_shape_needs_a_use_left", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    H.patch("hero", "res", { uses = { wild_shape = { left = 0, max = 2, recharge = "long" } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("wild_shape_refuses_a_form_not_in_the_known_forms", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "giant_rat" })
    t.eq(ok, false)
    t.eq(reason, "unknown_form")
end)

H.test("wild_shape_refuses_a_creature_that_is_not_a_beast", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "goblin", "wolf" } })   -- the Goblin is a fey
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "goblin" })
    t.eq(ok, false)
    t.eq(reason, "not_a_beast")
end)

H.test("wild_shape_refuses_beasts_above_the_challenge_rating_limit", function()
    -- Level 2 allows Challenge Rating 1/4 (p. 42). Every beast in the data above that limit is refused,
    -- each tried as the Druid's one known form (a level 2 Druid knows 4 forms).
    start({ level = 2 })
    local too_strong = {}
    for id, monster in pairs(monsters) do
        local cr = monster.cr == "1/2" and 0.5 or (monster.cr == "1/4" and 0.25 or tonumber(monster.cr))
        if monster.creature_type == "beast" and cr and cr > 0.25 then
            too_strong[#too_strong + 1] = id
        end
    end
    table.sort(too_strong)
    t.ok(#too_strong > 0, "the data has beasts above Challenge Rating 1/4")
    for _, id in ipairs(too_strong) do
        H.feature("hero", "wild_shape", { forms = { id } })
        local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = id })
        t.eq(ok, false, id)
        t.eq(reason, "form_too_strong", id)
    end
end)

H.test("wild_shape_again_replaces_the_form_and_costs_a_use", function()
    start({ level = 4 })
    H.feature("hero", "wild_shape", { forms = { "wolf", "giant_rat" } })
    rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    H.patch("hero", "res", { bonus_action = 1 })
    local ok = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "giant_rat" })
    t.ok(ok)
    local view = H.view("hero")
    t.eq(#view.conditions.wild_shaped.instances, 1)
    t.eq(view.conditions.wild_shaped.instances[1].form, "giant_rat")
    t.eq(features.left(view, "wild_shape"), 0)               -- level 4 has two uses, both spent
end)

H.test("wild_shape_leaves_early_as_a_bonus_action", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    H.patch("hero", "res", { bonus_action = 1 })
    local ok = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "end" })
    t.ok(ok)
    t.eq(conditions.has(H.view("hero"), "wild_shaped"), false)
end)

H.test("wild_shape_end_needs_a_form_to_leave", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    H.patch("hero", "res", { bonus_action = 0 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "end" })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
    H.patch("hero", "res", { bonus_action = 1 })
    ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "end" })
    t.eq(ok, false)
    t.eq(reason, "not_in_wild_shape")
end)

H.test("wild_shape_ends_when_knocked_to_zero_hit_points", function()
    start({ level = 2, hp = 20 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    H.patch("hero", "health", { hp = 5 })
    local part = { type = "bludgeoning", sides = 0, faces = {}, bonus = 0, total = 7 }
    damage.apply(H.ctx(), H.view("hero"), { part }, {})      -- 2 temporary Hit Points, then 5 to 0
    t.eq(hp("hero"), 0)
    t.eq(conditions.has(H.view("hero"), "wild_shaped"), false)
end)

H.test("wild_shape_stays_while_the_damage_leaves_the_druid_standing", function()
    start({ level = 2, hp = 20 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    H.patch("hero", "health", { hp = 12 })
    local part = { type = "bludgeoning", sides = 0, faces = {}, bonus = 0, total = 5 }
    damage.apply(H.ctx(), H.view("hero"), { part }, {})      -- 2 absorbed, 3 taken: 9 left
    t.eq(hp("hero"), 9)
    t.ok(conditions.has(H.view("hero"), "wild_shaped"))
end)

H.test("wild_shape_ends_at_the_start_of_a_round_while_incapacitated", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    H.give("hero", "stunned")
    features.run_turn("round_start", H.ctx(), H.view("hero"))
    t.eq(conditions.has(H.view("hero"), "wild_shaped"), false)
end)

H.test("wild_shape_is_kept_while_not_incapacitated", function()
    start({ level = 2 })
    H.feature("hero", "wild_shape", { forms = { "wolf" } })
    rules.apply("hero", { kind = "feature", feature = "wild_shape", option = "wolf" })
    features.run_turn("round_start", H.ctx(), H.view("hero"))
    t.ok(conditions.has(H.view("hero"), "wild_shaped"))
end)

---------------------------------------------------------------- Wild Resurgence (p. 43)

H.test("wild_resurgence_turns_a_slot_into_a_wild_shape_use", function()
    start({ level = 5 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 0, max = 2, recharge = "long" },
        wild_resurgence = { left = 1, max = 1, recharge = "long" } } })
    local ok, events = rules.apply("hero", { kind = "feature", feature = "wild_resurgence", option = "regain_use",
        slot = 1 })
    t.ok(ok)
    local view = H.view("hero")
    t.eq(features.left(view, "wild_shape"), 1)
    t.eq(view.res.slots[1], 3)                               -- 4 level 1 slots, one spent
    t.eq(first(events, "wild_resurgence").slot, 1)
end)

H.test("wild_resurgence_once_per_turn_and_only_with_no_uses_left", function()
    start({ level = 5 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 0, max = 2, recharge = "long" },
        wild_resurgence = { left = 1, max = 1, recharge = "long" } } })
    rules.apply("hero", { kind = "feature", feature = "wild_resurgence", option = "regain_use", slot = 1 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 0, max = 2, recharge = "long" } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_resurgence", option = "regain_use",
        slot = 1 })
    t.eq(ok, false)
    t.eq(reason, "once_per_turn")
    H.activate("hero")                                       -- a new turn
    H.patch("hero", "res", { uses = { wild_shape = { left = 1, max = 2, recharge = "long" } } })
    ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_resurgence", option = "regain_use", slot = 1 })
    t.eq(ok, false)
    t.eq(reason, "wild_shape_uses_left")
end)

H.test("wild_resurgence_trades_a_wild_shape_use_for_a_level_1_slot_once_per_long_rest", function()
    start({ level = 5 })
    local ok = rules.apply("hero", { kind = "feature", feature = "wild_resurgence", option = "make_slot" })
    t.ok(ok)
    local view = H.view("hero")
    t.eq(view.res.slots[1], 5)
    t.eq(features.left(view, "wild_shape"), 1)              -- level 5 starts with two uses
    t.eq(features.left(view, "wild_resurgence"), 0)
    H.patch("hero", "res", { uses = { wild_shape = { left = 2, max = 2, recharge = "long" },
        wild_resurgence = { left = 0, max = 1, recharge = "long" } } })
    local refused, reason = rules.apply("hero", { kind = "feature", feature = "wild_resurgence", option = "make_slot" })
    t.eq(refused, false)
    t.eq(reason, "once_per_long_rest")
end)

H.test("wild_resurgence_make_slot_needs_a_wild_shape_use", function()
    start({ level = 5 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 0, max = 2, recharge = "long" },
        wild_resurgence = { left = 1, max = 1, recharge = "long" } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "wild_resurgence", option = "make_slot" })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

---------------------------------------------------------------- Elemental Fury: Primal Strike (p. 43)

-- A sheet Druid's shortsword (1d6+3, +5 to hit) swings at the Ogre (AC 11).
local ADJACENT = { { id = "ogre", kind = "ogre", col = 1, row = 0 } }

local function swing()
    local ctx = H.ctx()
    attack.weapon_attack(ctx, H.view("hero"), H.view("ogre"), stats.attack(H.view("hero").stats, "shortsword"),
        { mode = "melee" })
    return ctx.events
end

H.test("primal_strike_adds_1d8_of_the_chosen_type_on_a_hit", function()
    start({ level = 7, monsters = ADJACENT })
    H.feature("hero", "elemental_fury", { option = "primal_strike", damage_type = "fire" })
    local before = hp("ogre")
    H.rig({ { 15 }, { 4 }, { 6 } })                          -- hit (15+5), 1d6 = 4 + 3, 1d8 = 6
    local events = swing()
    t.eq(before - hp("ogre"), 4 + 3 + 6)
    t.eq(first(events, "primal_strike").dice, 1)
    t.eq(first(events, "primal_strike").type, "fire")
end)

H.test("primal_strike_once_per_turn_and_only_on_a_hit", function()
    start({ level = 7, monsters = ADJACENT })
    H.feature("hero", "elemental_fury", { option = "primal_strike", damage_type = "fire" })
    H.rig({ { 2 } })                                         -- a miss (2+5 < 11): no extra damage
    local before = hp("ogre")
    swing()
    t.eq(before - hp("ogre"), 0)
    H.rig({ { 15 }, { 4 }, { 6 } })                          -- the first hit this turn: 1d8 = 6
    swing()
    t.eq(before - hp("ogre"), 4 + 3 + 6)
    H.rig({ { 15 }, { 4 } })                                 -- a second hit this turn: no second 1d8
    local after_first = hp("ogre")
    swing()
    t.eq(after_first - hp("ogre"), 4 + 3)
end)

H.test("primal_strike_needs_the_primal_strike_option", function()
    start({ level = 7, monsters = ADJACENT })
    H.feature("hero", "elemental_fury", { option = "potent_spellcasting" })
    H.rig({ { 15 }, { 4 } })                                 -- the Cleric's option: no extra die
    local before = hp("ogre")
    swing()
    t.eq(before - hp("ogre"), 4 + 3)
end)

H.test("improved_elemental_fury_makes_primal_strike_2d8", function()
    start({ level = 15, monsters = ADJACENT })
    H.feature("hero", "elemental_fury", { option = "primal_strike", damage_type = "cold" })
    H.rig({ { 15 }, { 4 }, { 6, 2 } })
    local before = hp("ogre")
    local events = swing()
    t.eq(before - hp("ogre"), 4 + 3 + 6 + 2)
    t.eq(first(events, "primal_strike").dice, 2)
end)

---------------------------------------------------------------- Land's Aid (Circle of the Land, p. 45)

-- Level 3 Druid: 2d6 necrotic and 2d6 healing within 10 feet of a point 60 feet away. The hero at
-- (0,0), the Ogre at (6,0) (the point), a second Ogre at (10,0), 20 feet from the point.
local function lands_aid_start(level)
    start({ level = level or 3, monsters = { { id = "ogre", kind = "ogre", col = 6, row = 0 },
        { id = "ogre2", kind = "ogre", col = 10, row = 0 } } })
    H.patch("ogre", "health", { hp = 30 })
end

H.test("lands_aid_halves_the_necrotic_damage_on_a_save_and_heals_one_creature", function()
    lands_aid_start()
    -- Damage dice 4 and 5, the Ogre's CON save 10+3 = 13 (success, half: 9 -> 4), then the healing 3 and 3.
    H.rig({ { 4, 5 }, { 10 }, { 3, 3 } })
    local ok, events = rules.apply("hero", { kind = "feature", feature = "lands_aid", point = { col = 6, row = 0 },
        targets = { "ogre" }, heal = "ogre" })
    t.ok(ok)
    t.eq(hp("ogre"), 30 - 4 + 6)
    t.eq(hp("ogre2"), H.view("ogre2").health.max)            -- outside the sphere: untouched
    t.eq(H.view("hero").res.action, 0)
    t.eq(features.left(H.view("hero"), "wild_shape"), 1)
    t.eq(first(events, "lands_aid").dc, 13)
end)

H.test("lands_aid_full_damage_on_a_failed_save", function()
    lands_aid_start()
    H.rig({ { 4, 5 }, { 2 } })                               -- 2+3 = 5: fails, the full 9
    local ok = rules.apply("hero", { kind = "feature", feature = "lands_aid", point = { col = 6, row = 0 },
        targets = { "ogre" } })
    t.ok(ok)
    t.eq(hp("ogre"), 30 - 9)
end)

H.test("lands_aid_needs_an_action_a_use_and_the_range_and_area", function()
    lands_aid_start()
    H.patch("hero", "res", { action = 0 })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "lands_aid", point = { col = 6, row = 0 },
        targets = { "ogre" } })
    t.eq(reason, "no_action")
    H.patch("hero", "res", { action = 1, uses = { wild_shape = { left = 0, max = 2, recharge = "long" } } })
    ok, reason = rules.apply("hero", { kind = "feature", feature = "lands_aid", point = { col = 6, row = 0 },
        targets = { "ogre" } })
    t.eq(reason, "no_uses")
    H.patch("hero", "res", { uses = { wild_shape = { left = 2, max = 2, recharge = "long" } } })
    ok, reason = rules.apply("hero", { kind = "feature", feature = "lands_aid", point = { col = 13, row = 0 },
        targets = { "ogre" } })
    t.eq(reason, "out_of_range")                             -- 65 feet from the Druid
    ok, reason = rules.apply("hero", { kind = "feature", feature = "lands_aid", point = { col = 6, row = 0 },
        targets = { "ogre2" } })
    t.eq(reason, "outside_area")
    ok, reason = rules.apply("hero", { kind = "feature", feature = "lands_aid", point = { col = 6, row = 0 },
        targets = { "ogre" }, heal = "ogre2" })
    t.eq(reason, "heal_outside_area")
end)

---------------------------------------------------------------- Natural Recovery, Circle Spells, Beast Spells

H.test("circle_spells_are_granted_on_the_sheet_with_a_land", function()
    start({ level = 3 })
    H.feature("hero", "circle_of_the_land_spells", { land = "arid" })
    t.eq(features.has(H.view("hero"), "circle_of_the_land_spells").land, "arid")
    t.eq(features.get("circle_of_the_land_spells").page, 46)
end)

---------------------------------------------------------------- Nature's Ward (p. 45)

H.test("natures_ward_resists_the_land_type_and_is_immune_to_poison", function()
    start({ level = 10, hp = 40 })
    H.feature("hero", "circle_of_the_land_spells", { land = "arid" })
    H.patch("hero", "health", { hp = 30 })
    t.ok(conditions.immune(H.view("hero"), "poisoned"))
    damage.apply(H.ctx(), H.view("hero"), { { type = "fire", sides = 0, faces = {}, bonus = 0, total = 8 } }, {})
    t.eq(hp("hero"), 30 - 4)                                 -- Resistance to fire: half of 8
end)

H.test("natures_ward_resists_only_the_land_type", function()
    start({ level = 10, hp = 40 })
    H.feature("hero", "circle_of_the_land_spells", { land = "arid" })
    H.patch("hero", "health", { hp = 30 })
    damage.apply(H.ctx(), H.view("hero"), { { type = "cold", sides = 0, faces = {}, bonus = 0, total = 8 } }, {})
    t.eq(hp("hero"), 30 - 8)                                 -- arid is fire: cold is not resisted
end)

---------------------------------------------------------------- Archdruid (p. 43)

H.test("evergreen_wild_shape_restores_a_use_on_initiative", function()
    start({ level = 20 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 0, max = 4, recharge = "long" },
        archdruid = { left = 1, max = 1, recharge = "long" } } })
    features.run("check_roll", H.ctx(), { checker = H.view("hero"), ability = "dex", initiative = true,
        advantage = {}, disadvantage = {}, bonus = 0 }, { H.view("hero") }, { H.view("hero") })
    t.eq(features.left(H.view("hero"), "wild_shape"), 1)
end)

H.test("evergreen_wild_shape_only_on_initiative_and_with_no_uses", function()
    start({ level = 20 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 0, max = 4, recharge = "long" },
        archdruid = { left = 1, max = 1, recharge = "long" } } })
    features.run("check_roll", H.ctx(), { checker = H.view("hero"), ability = "str", initiative = false,
        advantage = {}, disadvantage = {}, bonus = 0 }, { H.view("hero") }, { H.view("hero") })
    t.eq(features.left(H.view("hero"), "wild_shape"), 0)
    H.patch("hero", "res", { uses = { wild_shape = { left = 2, max = 4, recharge = "long" },
        archdruid = { left = 1, max = 1, recharge = "long" } } })
    features.run("check_roll", H.ctx(), { checker = H.view("hero"), ability = "dex", initiative = true,
        advantage = {}, disadvantage = {}, bonus = 0 }, { H.view("hero") }, { H.view("hero") })
    t.eq(features.left(H.view("hero"), "wild_shape"), 2)
end)

H.test("nature_magician_turns_two_wild_shape_uses_into_a_level_4_slot", function()
    start({ level = 20 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 4, max = 4, recharge = "long" },
        archdruid = { left = 1, max = 1, recharge = "long" } } })
    local before = H.view("hero").res.slots[4] or 0
    local ok = rules.apply("hero", { kind = "feature", feature = "archdruid", option = "nature_magician", uses = 2 })
    t.ok(ok)
    local view = H.view("hero")
    t.eq(features.left(view, "wild_shape"), 2)
    t.eq(view.res.slots[4], before + 1)
end)

H.test("nature_magician_once_per_long_rest_and_at_most_four_uses", function()
    start({ level = 20 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 4, max = 4, recharge = "long" },
        archdruid = { left = 1, max = 1, recharge = "long" } } })
    local ok, reason = rules.apply("hero", { kind = "feature", feature = "archdruid", option = "nature_magician",
        uses = 5 })
    t.eq(reason, "uses_out_of_range")
    rules.apply("hero", { kind = "feature", feature = "archdruid", option = "nature_magician", uses = 1 })
    H.patch("hero", "res", { uses = { wild_shape = { left = 4, max = 4, recharge = "long" } } })
    ok, reason = rules.apply("hero", { kind = "feature", feature = "archdruid", option = "nature_magician", uses = 1 })
    t.eq(ok, false)
    t.eq(reason, "once_per_long_rest")
end)

---------------------------------------------------------------- Every feature is defined with its page

H.test("every_druid_feature_id_is_defined_with_its_page", function()
    local ids = {}
    for id in pairs(druid.features) do ids[#ids + 1] = id end
    for id in pairs(druid.subclass_features) do ids[#ids + 1] = id end
    for _, id in ipairs(ids) do
        if id ~= "spellcasting" then
            local def = features.get(id)
            t.ok(def ~= nil, id .. " is defined")
            t.ok(def and def.page ~= nil, id .. " has a page")
        end
    end
end)
