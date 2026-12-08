-- Species traits with a fight effect (SRD 5.2.1 pp. 84-86; rules/features/species.lua): each with
-- its effect in numbers and its limit. The hero is a sheet Fighter with no class features (the
-- species trait is set with H.feature) and CON 14 (+2); its Shortsword is 1d6+3. The target is an
-- Ogre (AC 11, 68 HP, Large, 40 ft, DEX save -1) at (1, 0).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local attack = require("rules.attack")
local damage = require("rules.damage")
local saves = require("rules.saves")
local stats = require("rules.stats")
local movement = require("rules.movement")
local features = require("rules.features")

local OGRE = { id = "ogre", kind = "ogre", col = 1, row = 0 }

local function start(opts)
    opts.class = opts.class or "fighter"
    opts.features = opts.features or {}
    opts.monsters = opts.monsters or { OGRE }
    K.start(opts)
    H.activate("hero")
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end

-- One weapon attack outside the action economy (a second attack in the same turn).
local function swing(target, weapon, mode)
    local ctx = H.ctx()
    local view = H.view("hero")
    attack.weapon_attack(ctx, view, H.view(target), stats.attack(view.stats, weapon or "shortsword"),
        { mode = mode or "melee" })
    return ctx.events
end

-- A plain damage part of `total` (no dice): an attack's damage dealt to `id` by the ogre.
local function hit(id, total, damage_type)
    return damage.apply(H.ctx(), H.view(id), { { type = damage_type or "bludgeoning", total = total, faces = {},
        sides = 0, bonus = 0 } }, { source = "ogre", cause = "attack" })
end

local function feature_action(id, extra)
    local action = { kind = "feature", feature = id }
    for key, value in pairs(extra or {}) do action[key] = value end
    return rules.apply("hero", action)
end

---------------------------------------------------------------- Dragonborn (p. 84)

H.test("breath_weapon_cone_failed_save_takes_the_dice_in_the_ancestry_type", function()
    start({ level = 1 })
    H.feature("hero", "draconic_ancestry", { ancestry = "red" })
    H.feature("hero", "breath_weapon")
    -- 1d10 fire first, then the Ogre's DEX save: 5 - 1 = 4 against DC 8 + 2 + 2 = 12 (fails).
    H.rig({ { 7 }, { 5 } })
    local ok, events = feature_action("breath_weapon", { option = "cone", toward = { col = 5, row = 0 } })
    t.ok(ok)
    t.eq(hp("ogre"), 68 - 7)
    t.eq(first(events, "breath_weapon").dc, 12)
    t.eq(H.left(), 0)
end)

H.test("breath_weapon_successful_save_takes_half_on_a_line_at_level_5", function()
    start({ level = 5 })
    H.feature("hero", "draconic_ancestry", { ancestry = "brass" })
    H.feature("hero", "breath_weapon")
    -- 2d10 at level 5, halved on the Ogre's save (DC 8 + 2 + 3 = 13; 20 - 1 = 19 succeeds).
    H.rig({ { 6, 6 }, { 20 } })
    local ok = feature_action("breath_weapon", { option = "line", toward = { col = 10, row = 0 } })
    t.ok(ok)
    t.eq(hp("ogre"), 68 - 6)
end)

H.test("breath_weapon_uses_are_proficiency_bonus_per_long_rest", function()
    start({ level = 1 })
    H.feature("hero", "draconic_ancestry", { ancestry = "red" })
    H.feature("hero", "breath_weapon")
    local action = { option = "cone", toward = { col = 5, row = 0 } }
    for _ = 1, 2 do
        H.rig({ { 1 }, { 20 } })
        t.ok(feature_action("breath_weapon", action))
        H.patch("hero", "res", { action = 1 })
    end
    local ok, reason = feature_action("breath_weapon", action)
    t.eq(ok, false)
    t.eq(reason, "no_uses")
    t.eq(H.left(), 0)
end)

H.test("breath_weapon_needs_an_ancestry_the_action_and_a_target", function()
    start({ level = 1 })
    H.feature("hero", "breath_weapon")
    local ok, reason = feature_action("breath_weapon", { option = "cone", toward = { col = 5, row = 0 } })
    t.eq(ok, false)
    t.eq(reason, "no_ancestry")
    H.feature("hero", "draconic_ancestry", { ancestry = "red" })
    H.patch("hero", "res", { action = 0 })
    ok, reason = feature_action("breath_weapon", { option = "cone", toward = { col = 5, row = 0 } })
    t.eq(ok, false)
    t.eq(reason, "no_action")
    H.patch("hero", "res", { action = 1 })
    ok, reason = feature_action("breath_weapon", { option = "sphere", toward = { col = 5, row = 0 } })
    t.eq(ok, false)
    t.eq(reason, "bad_shape")
end)

H.test("damage_resistance_halves_the_ancestry_type_only", function()
    start({ level = 1 })
    H.feature("hero", "draconic_ancestry", { ancestry = "red" })
    H.feature("hero", "damage_resistance")
    local max = H.view("hero").health.max
    hit("hero", 6, "fire")
    t.eq(hp("hero"), max - 3)
    H.patch("hero", "health", { hp = max })
    hit("hero", 6, "cold")
    t.eq(hp("hero"), max - 6)
end)

H.test("draconic_flight_at_level_5_is_one_bonus_action_per_long_rest", function()
    start({ level = 4 })
    H.feature("hero", "draconic_flight")
    local ok, reason = feature_action("draconic_flight")
    t.eq(ok, false)
    t.eq(reason, "level")
    H.patch("hero", "res", { bonus_action = 1 })
    start({ level = 5 })
    H.feature("hero", "draconic_flight")
    ok, reason = feature_action("draconic_flight")
    t.ok(ok, reason)
    H.patch("hero", "res", { bonus_action = 1 })
    ok, reason = feature_action("draconic_flight")
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

---------------------------------------------------------------- Gnome, Elf, Halfling (pp. 84-85)

H.test("gnomish_cunning_gives_advantage_on_int_wis_and_cha_saves", function()
    start({ level = 1 })
    H.feature("hero", "gnomish_cunning")
    H.rig({ { 4, 15 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 10, { reason = "test" })
    t.eq(result.mode, "advantage")
    t.eq(result.kept, 15)
end)

H.test("gnomish_cunning_does_not_apply_to_strength_saves", function()
    start({ level = 1 })
    H.feature("hero", "gnomish_cunning")
    H.rig({ { 4 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "str", 10, { reason = "test" })
    t.eq(result.mode, "normal")
    t.eq(H.left(), 0)
end)

H.test("fey_ancestry_gives_advantage_against_the_charmed_condition", function()
    start({ level = 1 })
    H.feature("hero", "fey_ancestry")
    H.rig({ { 4, 15 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 10, { reason = "test", against = "charmed" })
    t.eq(result.mode, "advantage")
    t.eq(result.kept, 15)
end)

H.test("fey_ancestry_does_not_apply_against_other_conditions", function()
    start({ level = 1 })
    H.feature("hero", "fey_ancestry")
    H.rig({ { 4 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 10, { reason = "test", against = "frightened" })
    t.eq(result.mode, "normal")
end)

H.test("brave_gives_advantage_against_the_frightened_condition", function()
    start({ level = 1 })
    H.feature("hero", "brave")
    H.rig({ { 4, 15 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 10, { reason = "test", against = "frightened" })
    t.eq(result.mode, "advantage")
    t.eq(result.kept, 15)
end)

H.test("brave_does_not_apply_against_charmed", function()
    start({ level = 1 })
    H.feature("hero", "brave")
    H.rig({ { 4 } })
    local result = saves.roll(H.ctx(), H.view("hero"), "wis", 10, { reason = "test", against = "charmed" })
    t.eq(result.mode, "normal")
end)

H.test("luck_rerolls_a_natural_one_on_an_attack_roll", function()
    start({ level = 1 })
    H.feature("hero", "luck")
    -- d20 1 (+5 = 6, a miss), the reroll 15 (+5 - 1 = 19 hits AC 11), then the Shortsword's 1d6 (4) + 3.
    H.rig({ { 1 }, { 15 }, { 4 } })
    local events = swing("ogre")
    t.eq(first(events, "luck").to, 15)
    t.eq(hp("ogre"), 68 - 7)
end)

H.test("luck_does_not_reroll_other_numbers", function()
    start({ level = 1 })
    H.feature("hero", "luck")
    H.rig({ { 2 } })
    local events = swing("ogre")
    t.eq(first(events, "luck"), nil)
    t.eq(hp("ogre"), 68)
    t.eq(H.left(), 0)
end)

---------------------------------------------------------------- Goliath (p. 85)

H.test("fire_burn_adds_1d10_fire_on_a_hit_for_proficiency_bonus_uses", function()
    start({ level = 1 })
    H.feature("hero", "fire_burn")
    -- Hit (15 + 5), Shortsword 4 + 3, Fire's Burn 1d10 = 7: 14 in all.
    H.rig({ { 15 }, { 4 }, { 7 } })
    swing("ogre")
    t.eq(hp("ogre"), 68 - 14)
    H.rig({ { 15 }, { 4 }, { 7 } })
    swing("ogre")
    t.eq(hp("ogre"), 68 - 28)
    -- The third hit (PB 2 uses spent) adds no Fire damage: only the Shortsword's 4 + 3.
    H.rig({ { 15 }, { 4 } })
    swing("ogre")
    t.eq(hp("ogre"), 68 - 35)
    t.eq(features.left(H.view("hero"), "fire_burn"), 0)
end)

H.test("frost_chill_adds_1d6_cold_and_slows_the_target_by_10_feet", function()
    start({ level = 1 })
    H.feature("hero", "frost_chill")
    local before = movement.speed(H.view("ogre"))
    H.rig({ { 15 }, { 4 }, { 3 } })
    swing("ogre")
    t.eq(hp("ogre"), 68 - 10)
    t.ok(H.view("ogre").conditions.chilled ~= nil)
    t.eq(movement.speed(H.view("ogre")), before - 10)
end)

H.test("frost_chill_needs_a_use_left", function()
    start({ level = 1 })
    H.feature("hero", "frost_chill")
    for _ = 1, 2 do
        H.rig({ { 15 }, { 4 }, { 3 } })
        swing("ogre")
    end
    H.drop("ogre", "chilled")
    H.rig({ { 15 }, { 4 } })
    swing("ogre")
    t.eq(H.view("ogre").conditions.chilled, nil)
end)

H.test("hill_tumble_knocks_a_large_creature_prone", function()
    start({ level = 1 })
    H.feature("hero", "hill_tumble")
    H.rig({ { 15 }, { 4 } })
    swing("ogre")
    t.ok(H.view("ogre").conditions.prone ~= nil)
end)

H.test("hill_tumble_does_not_knock_a_huge_creature_prone", function()
    start({ level = 1 })
    H.feature("hero", "hill_tumble")
    H.patch("ogre", "info", { size = "huge" })
    H.rig({ { 15 }, { 4 } })
    swing("ogre")
    t.eq(H.view("ogre").conditions.prone, nil)
    t.eq(features.left(H.view("hero"), "hill_tumble"), 2)
end)

H.test("stone_endurance_reduces_damage_by_1d12_plus_con", function()
    start({ level = 1 })
    H.feature("hero", "stone_endurance")
    local max = H.view("hero").health.max
    -- 1d12 8 + CON 2 = 10, all of the 10 damage.
    H.rig({ { 8 } })
    hit("hero", 10)
    t.eq(hp("hero"), max)
    t.eq(H.view("hero").res.reaction, 0)
end)

H.test("stone_endurance_needs_a_reaction_and_a_use", function()
    start({ level = 1 })
    H.feature("hero", "stone_endurance")
    local max = H.view("hero").health.max
    H.patch("hero", "res", { reaction = 0 })
    hit("hero", 6)
    t.eq(hp("hero"), max - 6)
    t.eq(H.left(), 0)
end)

H.test("storm_thunder_answers_damage_from_60_feet_with_1d8", function()
    start({ level = 1 })
    H.feature("hero", "storm_thunder")
    local max = H.view("hero").health.max
    H.rig({ { 5 } })
    hit("hero", 6)
    t.eq(hp("ogre"), 68 - 5)
    t.eq(hp("hero"), max - 6)
end)

H.test("storm_thunder_is_not_used_beyond_60_feet", function()
    start({ level = 1 })
    H.feature("hero", "storm_thunder")
    H.place("ogre", 14, 0)
    hit("hero", 6)
    t.eq(hp("ogre"), 68)
    t.eq(H.left(), 0)
end)

H.test("cloud_jaunt_teleports_up_to_30_feet_as_a_bonus_action", function()
    start({ level = 1 })
    H.feature("hero", "cloud_jaunt")
    H.place("hero", 0, 0)
    H.place("ogre", 15, 0)
    local ok = feature_action("cloud_jaunt", { bonus_action = true, point = { col = 6, row = 0 } })
    t.ok(ok)
    t.eq(H.view("hero").pos.col, 6)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("cloud_jaunt_is_limited_by_range_and_uses", function()
    start({ level = 1 })
    H.feature("hero", "cloud_jaunt")
    H.place("hero", 0, 0)
    H.place("ogre", 15, 0)
    local ok, reason = feature_action("cloud_jaunt", { bonus_action = true, point = { col = 7, row = 0 } })
    t.eq(ok, false)
    t.eq(reason, "too_far")
    t.eq(features.left(H.view("hero"), "cloud_jaunt"), 2)
end)

---------------------------------------------------------------- Halfling and Human named traits

H.test("named_species_traits_are_defined_with_their_sheet_page", function()
    local named = { "darkvision", "hit_point_bonus", "stonecunning", "keen_senses", "trance", "lineage_cantrips",
        "large_form", "powerful_build", "naturally_stealthy", "halfling_nimbleness", "resourceful", "skillful",
        "versatile", "otherworldly_presence" }
    for _, id in ipairs(named) do
        local def = features.get(id)
        t.ok(def ~= nil, id .. " is defined")
        t.ok(type(def.name) == "string" and def.page ~= nil, id .. " has a name and page")
    end
end)

---------------------------------------------------------------- Orc (p. 86)

H.test("adrenaline_rush_dashes_as_a_bonus_action_and_grants_temp_hp", function()
    start({ level = 1 })
    H.feature("hero", "adrenaline_rush")
    t.eq(movement.remaining(H.view("hero")), 30)
    local ok = feature_action("adrenaline_rush", { bonus_action = true })
    t.ok(ok)
    t.eq(movement.remaining(H.view("hero")), 60)
    t.eq(H.view("hero").health.temp, 2)
    t.eq(H.view("hero").res.bonus_action, 0)
end)

H.test("adrenaline_rush_needs_a_bonus_action_and_uses_proficiency_bonus_per_rest", function()
    start({ level = 1 })
    H.feature("hero", "adrenaline_rush")
    H.patch("hero", "res", { bonus_action = 0 })
    local ok, reason = feature_action("adrenaline_rush", { bonus_action = true })
    t.eq(ok, false)
    t.eq(reason, "no_bonus_action")
    for _ = 1, 2 do
        H.patch("hero", "res", { bonus_action = 1 })
        t.ok(feature_action("adrenaline_rush", { bonus_action = true }))
    end
    H.patch("hero", "res", { bonus_action = 1 })
    ok, reason = feature_action("adrenaline_rush", { bonus_action = true })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
end)

H.test("relentless_endurance_drops_to_1_hp_instead_of_0", function()
    start({ level = 1 })
    H.feature("hero", "relentless_endurance")
    -- 10 damage on 8 HP: 2 past 0, less than the 8 Hit Point maximum, so not killed outright.
    hit("hero", 10)
    t.eq(hp("hero"), 1)
    t.eq(features.left(H.view("hero"), "relentless_endurance"), 0)
end)

H.test("relentless_endurance_does_not_save_from_an_outright_kill_or_a_second_drop", function()
    start({ level = 1 })
    H.feature("hero", "relentless_endurance")
    -- 20 damage: 12 past 0 is more than the 8 Hit Point maximum: killed outright, the use is kept.
    hit("hero", 20)
    t.eq(hp("hero"), 0)
    t.eq(features.left(H.view("hero"), "relentless_endurance"), 1)
    start({ level = 1 })
    H.feature("hero", "relentless_endurance")
    hit("hero", 10)
    H.patch("hero", "health", { hp = 8 })
    hit("hero", 10)
    t.eq(hp("hero"), 0)
end)
