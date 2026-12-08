-- Wizard features (SRD 5.2.1 pp. 77-79) and the Evoker (p. 82): each with its effect in numbers and
-- its limit. The hero is a sheet Wizard (INT 10, DEX 16) with the spell casting numbers of a level 5
-- Evoker (spell attack +2, save DC 10, slots 4/3/2); the target is an Ogre (AC 11, 68 HP, DEX save -1).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local features = require("rules.features")
local state = require("rules.state")

local OGRE = { id = "ogre", kind = "ogre", col = 6, row = 0 }

local CASTING = {
    ability = "int", attack_bonus = 2, save_dc = 10,
    slots = { { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 } },
    spells = { { id = "fire-bolt" }, { id = "acid-splash" }, { id = "guiding-bolt" } },
}

local function start(opts)
    opts.class = "wizard"
    opts.monsters = opts.monsters or { OGRE }
    opts.spellcasting = opts.spellcasting or CASTING
    K.start(opts)
    H.activate("hero")
end

local function hp(id) return H.view(id).health.hp end
local function first(events, name) return H.named(events, name)[1] end

---------------------------------------------------------------- Arcane Recovery (p. 78)

-- Out of the fight; the test calls the feature action during the hero's turn.
local function recover(slots)
    return rules.apply("hero", { kind = "feature", feature = "arcane_recovery", slots = slots })
end

H.test("arcane_recovery_regains_three_first_level_slots_at_level_5", function()
    start({ level = 5 })
    H.patch("hero", "res", { slots = { 1, 3, 2 } })
    local ok, events = recover({ 1, 1, 1 })
    t.eq(ok, true)
    t.eq(H.view("hero").res.slots[1], 4)
    t.eq(first(events, "arcane_recovery").total, 3)
    t.eq(first(events, "arcane_recovery").budget, 3)
end)

H.test("arcane_recovery_total_is_at_most_half_the_level_rounded_up", function()
    start({ level = 5 })
    H.patch("hero", "res", { slots = { 0, 3, 2 } })
    local ok, reason = recover({ 1, 1, 1, 1 })
    t.eq(ok, false)
    t.eq(reason, "over_budget")
    t.eq(H.view("hero").res.slots[1], 0)
end)

H.test("arcane_recovery_once_per_long_rest", function()
    start({ level = 5 })
    H.patch("hero", "res", { slots = { 1, 3, 2 } })
    t.eq(recover({ 1, 1, 1 }), true)
    H.patch("hero", "res", { slots = { 0, 3, 2 } })
    local ok, reason = recover({ 1 })
    t.eq(ok, false)
    t.eq(reason, "no_uses")
    t.eq(H.view("hero").res.slots[1], 0)
end)

H.test("arcane_recovery_no_slot_above_fifth_level", function()
    start({ level = 5 })
    H.patch("hero", "res", { slots = { 4, 3, 1 } })
    local ok, reason = recover({ 6 })
    t.eq(ok, false)
    t.eq(reason, "slot_level")
end)

H.test("arcane_recovery_only_expended_slots", function()
    start({ level = 5 })
    local ok, reason = recover({ 1 })
    t.eq(ok, false)
    t.eq(reason, "slot_not_expended")
end)

---------------------------------------------------------------- Potent Cantrip (Evoker p. 82, in rules/spells.lua)

H.test("potent_cantrip_missed_fire_bolt_deals_half_damage", function()
    start({ class = "wizard", subclass = "evoker", level = 3 })
    H.rig({ { 2 }, { 9 } }) -- spell attack 2 + 2 misses AC 11; 1d10 = 9 halved (round down) to 4
    local _, events = rules.apply("hero", { kind = "cast", spell = "fire_bolt", target = "ogre" })
    t.ok(first(events, "potent_cantrip"), "the Potent Cantrip event")
    t.eq(hp("ogre"), 68 - 4)
end)

H.test("potent_cantrip_successful_save_takes_half_of_the_cantrip", function()
    start({ class = "wizard", subclass = "evoker", level = 3 })
    H.rig({ { 6 }, { 20 } }) -- 1d6 = 6 Acid Splash; the Ogre's DEX save 20 - 1 succeeds
    local _, events = rules.apply("hero", { kind = "cast", spell = "acid_splash", point = { col = 6, row = 0 } })
    t.ok(first(events, "potent_cantrip"), "the Potent Cantrip event")
    t.eq(hp("ogre"), 68 - 3)
end)

H.test("potent_cantrip_needs_level_3_evoker", function()
    start({ class = "wizard", subclass = "evoker", level = 2 })
    H.rig({ { 2 } })
    local _, events = rules.apply("hero", { kind = "cast", spell = "fire_bolt", target = "ogre" })
    t.eq(#H.named(events, "potent_cantrip"), 0)
    t.eq(hp("ogre"), 68)
end)

H.test("potent_cantrip_is_for_cantrips_only", function()
    start({ class = "wizard", subclass = "evoker", level = 3 })
    H.rig({ { 2 } }) -- Guiding Bolt (level 1) misses: no damage, no Potent Cantrip
    local _, events = rules.apply("hero", { kind = "cast", spell = "guiding_bolt", target = "ogre" })
    t.eq(#H.named(events, "potent_cantrip"), 0)
    t.eq(hp("ogre"), 68)
end)

---------------------------------------------------------------- Casting options and free casts

-- The spells the Evoker and the feature tests cast, with slots for levels 1-5.
local SPELLS = {
    { id = "fire-bolt" }, { id = "guiding-bolt" }, { id = "magic-missile" }, { id = "web" }, { id = "fireball" },
    { id = "lightning-bolt" },
}
local SLOTS = {
    { level = 1, count = 4 }, { level = 2, count = 3 }, { level = 3, count = 2 }, { level = 4, count = 1 },
    { level = 5, count = 1 },
}
local FULL = { ability = "int", attack_bonus = 2, save_dc = 10, slots = SLOTS, spells = SPELLS }
local OGRE2 = { id = "ogre2", kind = "ogre", col = 7, row = 0 }
local INT18 = { str = 10, dex = 16, con = 14, int = 18, wis = 12, cha = 10 }
local DICE8 = { 1, 1, 1, 1, 1, 1, 1, 1 }

-- A second action in the same turn: the action is refreshed and the one-slot-per-turn stamp cleared.
local function next_action()
    H.activate("hero")
    H.patch("hero", "res", { slot_turn = false })
end

-- The feature's chosen spells, with its one-use pools made as a sheet makes them at the start.
local function signature(spells)
    H.feature("hero", "signature_spells", { spells = spells })
    local view = H.view("hero")
    features.starting_uses(view.stats, view.res.uses)
    state.put(view, "res")
end

---------------------------------------------------------------- Sculpt Spells (Evoker p. 82)

-- The Fireball at the point between two Ogres (the second is at 1 square east of the first).
local function sculpt_cast(fields)
    local action = { kind = "cast", spell = "fireball", level = 3, point = { col = 6, row = 0 } }
    for key, value in pairs(fields) do action[key] = value end
    return rules.apply("hero", action)
end

H.test("sculpt_spells_chosen_creature_succeeds_and_takes_no_damage", function()
    start({ class = "wizard", subclass = "evoker", level = 6, spellcasting = FULL, monsters = { OGRE, OGRE2 } })
    -- 8d6 = 8. The chosen Ogre makes no save; the other's DEX save of 2 (-1) fails and takes all 8.
    H.rig({ DICE8, { 2 } })
    local ok, events = sculpt_cast({ sculpt = { "ogre" } })
    t.eq(ok, true)
    t.ok(first(events, "spell_cast"), "the cast")
    t.eq(H.left(), 0)
    t.eq(hp("ogre"), 68)
    t.eq(hp("ogre2"), 68 - 8)
end)

H.test("sculpt_spells_takes_at_most_one_plus_the_spell_level", function()
    start({ class = "wizard", subclass = "evoker", level = 6, spellcasting = FULL, monsters = { OGRE, OGRE2 } })
    local slots = H.view("hero").res.slots[3]
    -- Fireball is level 3: at most 4 creatures; 5 are refused, and nothing is spent.
    local ok, reason = sculpt_cast({ sculpt = { "ogre", "ogre2", "a", "b", "c" } })
    t.eq(ok, false)
    t.eq(reason, "too_many_sculpted")
    t.eq(H.view("hero").res.slots[3], slots)
    t.eq(hp("ogre2"), 68)
end)

H.test("sculpt_spells_needs_an_evocation_spell", function()
    start({ class = "wizard", subclass = "evoker", level = 6, spellcasting = FULL, monsters = { OGRE, OGRE2 } })
    local ok, reason = rules.apply("hero", { kind = "cast", spell = "web", level = 2, point = { col = 6, row = 0 },
        sculpt = { "ogre" } })
    t.eq(ok, false)
    t.eq(reason, "sculpt_not_evocation")
end)

H.test("sculpt_spells_needs_level_6", function()
    start({ class = "wizard", subclass = "evoker", level = 5, spellcasting = FULL, monsters = { OGRE, OGRE2 } })
    -- No Sculpt Spells: the Ogre rolls its save like the other and fails (2 - 1).
    H.rig({ DICE8, { 2 }, { 2 } })
    local ok = sculpt_cast({ sculpt = { "ogre" } })
    t.eq(ok, true)
    t.eq(H.left(), 0)
    t.eq(hp("ogre"), 68 - 8)
    t.eq(hp("ogre2"), 68 - 8)
end)

---------------------------------------------------------------- Empowered Evocation (Evoker p. 82, level 10)

H.test("empowered_evocation_adds_intelligence_to_one_roll", function()
    start({ class = "wizard", subclass = "evoker", level = 10, spellcasting = FULL, abilities = INT18,
        monsters = { OGRE } })
    -- Attack 9 + 2 hits AC 11; 4d6 = 4, plus Intelligence +4.
    H.rig({ { 9 }, { 1, 1, 1, 1 } })
    local ok, events = rules.apply("hero", { kind = "cast", spell = "guiding_bolt", level = 1, target = "ogre",
        empowered = true })
    t.eq(ok, true)
    t.eq(first(events, "empowered_evocation").bonus, 4)
    t.eq(hp("ogre"), 68 - 8)
end)

H.test("empowered_evocation_takes_its_bonus_once_per_cast", function()
    start({ class = "wizard", subclass = "evoker", level = 10, spellcasting = FULL, abilities = INT18,
        monsters = { OGRE } })
    local ok, events = rules.apply("hero", { kind = "cast", spell = "magic_missile", level = 1, target = "ogre",
        empowered = true })
    t.eq(ok, true)
    t.eq(#H.named(events, "empowered_evocation"), 1)
end)

H.test("empowered_evocation_needs_level_10_and_an_evocation_spell", function()
    start({ class = "wizard", subclass = "evoker", level = 9, spellcasting = FULL, abilities = INT18,
        monsters = { OGRE } })
    H.rig({ { 9 }, { 1, 1, 1, 1 } })
    local _, events = rules.apply("hero", { kind = "cast", spell = "guiding_bolt", level = 1, target = "ogre",
        empowered = true })
    t.eq(#H.named(events, "empowered_evocation"), 0)
    t.eq(hp("ogre"), 68 - 4)
    start({ class = "wizard", subclass = "evoker", level = 10, spellcasting = FULL, abilities = INT18,
        monsters = { OGRE } })
    local ok, reason = rules.apply("hero", { kind = "cast", spell = "web", level = 2, point = { col = 6, row = 0 },
        empowered = true })
    t.eq(ok, false)
    t.eq(reason, "empowered_not_evocation")
end)

---------------------------------------------------------------- Overchannel (Evoker p. 82, level 14)

local function overchannel_cast(level)
    return rules.apply("hero", { kind = "cast", spell = "guiding_bolt", level = level or 1, target = "ogre",
        max_damage = true })
end

H.test("overchannel_first_use_deals_maximum_damage_at_no_cost", function()
    start({ class = "wizard", subclass = "evoker", level = 14, spellcasting = FULL, monsters = { OGRE } })
    -- Attack 9 + 2 hits AC 11; the 4d6 is maximum (24), not rolled.
    H.rig({ { 9 } })
    local ok = overchannel_cast()
    t.eq(ok, true)
    t.eq(hp("ogre"), 68 - 24)
    t.eq(H.view("hero").health.hp, H.view("hero").health.max)
    t.eq(features.left(H.view("hero"), "overchannel"), 98)
end)

H.test("overchannel_repeat_use_costs_necrotic_damage_that_ignores_resistance", function()
    start({ class = "wizard", subclass = "evoker", level = 14, spellcasting = FULL, monsters = { OGRE } })
    local view = H.view("hero")
    view.stats.defenses.resistances = { "necrotic" }
    state.put(view, "stats")
    H.rig({ { 9 } })
    t.eq(overchannel_cast(), true)
    next_action()
    -- The first hit marked the Ogre (Guiding Bolt): the attack has Advantage, so two d20s, and the
    -- kept 9 hits. Second use: 2d12 necrotic per slot level (1): 24 on the caster, Resistance ignored.
    H.rig({ { 9, 2 }, { 12, 12 } })
    local ok, events = overchannel_cast()
    t.eq(ok, true)
    t.ok(first(events, "overchannel"), "the Overchannel event")
    t.eq(H.view("hero").health.hp, H.view("hero").health.max - 24)
    t.eq(hp("ogre"), 68 - 48)
end)

H.test("overchannel_needs_a_slot_spell_that_deals_damage", function()
    start({ class = "wizard", subclass = "evoker", level = 14, spellcasting = FULL, monsters = { OGRE } })
    local ok, reason = rules.apply("hero", { kind = "cast", spell = "fire_bolt", target = "ogre", max_damage = true })
    t.eq(ok, false)
    t.eq(reason, "overchannel_spell")
    t.eq(features.left(H.view("hero"), "overchannel"), 99)
    t.eq(hp("ogre"), 68)
end)

H.test("overchannel_needs_level_14", function()
    start({ class = "wizard", subclass = "evoker", level = 13, spellcasting = FULL, monsters = { OGRE } })
    H.rig({ { 9 }, { 1, 1, 1, 1 } })
    local ok = overchannel_cast()
    t.eq(ok, true)
    t.eq(H.left(), 0)
    t.eq(hp("ogre"), 68 - 4)
end)

---------------------------------------------------------------- Spell Mastery (p. 79, level 18)

H.test("spell_mastery_casts_the_chosen_spell_at_its_level_with_no_slot_or_limit", function()
    start({ class = "wizard", subclass = "evoker", level = 18, spellcasting = FULL, monsters = { OGRE } })
    H.feature("hero", "spell_mastery", { spells = { "magic_missile", "web" } })
    local slots = H.view("hero").res.slots[1]
    local ok, events = rules.apply("hero", { kind = "cast", spell = "magic_missile", free = true, target = "ogre" })
    t.eq(ok, true)
    t.eq(first(events, "spell_cast").level, 1)
    t.eq(first(events, "spell_cast").free_use, "at_will")
    t.eq(H.view("hero").res.slots[1], slots)
    next_action()
    t.eq(rules.apply("hero", { kind = "cast", spell = "magic_missile", free = true, target = "ogre" }), true)
end)

H.test("spell_mastery_refuses_an_unchosen_spell_as_a_free_cast", function()
    start({ class = "wizard", subclass = "evoker", level = 18, spellcasting = FULL, monsters = { OGRE } })
    H.feature("hero", "spell_mastery", { spells = { "magic_missile", "web" } })
    local ok, reason = rules.apply("hero", { kind = "cast", spell = "guiding_bolt", free = true, target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "no_free_use")
end)

H.test("spell_mastery_higher_level_needs_a_slot", function()
    start({ class = "wizard", subclass = "evoker", level = 18, spellcasting = FULL, monsters = { OGRE } })
    H.feature("hero", "spell_mastery", { spells = { "magic_missile", "web" } })
    local slots = H.view("hero").res.slots[2]
    local ok, events = rules.apply("hero", { kind = "cast", spell = "magic_missile", level = 2, target = "ogre" })
    t.eq(ok, true)
    t.eq(first(events, "spell_cast").level, 2)
    t.eq(H.view("hero").res.slots[2], slots - 1)
end)

H.test("spell_mastery_needs_level_18", function()
    start({ class = "wizard", subclass = "evoker", level = 17, spellcasting = FULL, monsters = { OGRE } })
    local ok, reason = rules.apply("hero", { kind = "cast", spell = "magic_missile", free = true, target = "ogre" })
    t.eq(ok, false)
    t.eq(reason, "no_free_use")
end)

---------------------------------------------------------------- Signature Spells (p. 79, level 20)

H.test("signature_spells_each_once_per_short_rest_at_level_3_with_no_slot", function()
    start({ class = "wizard", subclass = "evoker", level = 20, spellcasting = FULL, monsters = { OGRE, OGRE2 } })
    signature({ "fireball", "lightning_bolt" })
    local view = H.view("hero")
    t.eq(view.res.uses.signature_spells_fireball.recharge, "short")
    local slots = view.res.slots[3]
    -- Fireball: 8d6 = 8, then both Ogres' DEX saves of 20 succeed (half: 4 each).
    H.rig({ DICE8, { 20 }, { 20 } })
    local ok = rules.apply("hero", { kind = "cast", spell = "fireball", free = true, point = { col = 6, row = 0 } })
    t.eq(ok, true)
    t.eq(H.view("hero").res.slots[3], slots)
    t.eq(features.left(H.view("hero"), "signature_spells_fireball"), 0)
    t.eq(features.left(H.view("hero"), "signature_spells_lightning_bolt"), 1)
    next_action()
    local again, reason = rules.apply("hero", { kind = "cast", spell = "fireball", free = true,
        point = { col = 6, row = 0 } })
    t.eq(again, false)
    t.eq(reason, "no_free_use")
end)

H.test("signature_spells_needs_level_20", function()
    start({ class = "wizard", subclass = "evoker", level = 19, spellcasting = FULL, monsters = { OGRE } })
    local ok, reason = rules.apply("hero", { kind = "cast", spell = "fireball", free = true,
        point = { col = 6, row = 0 } })
    t.eq(ok, false)
    t.eq(reason, "no_free_use")
end)

---------------------------------------------------------------- Sheet-only entries

H.test("sheet_only_entries_are_named_with_their_page", function()
    local named = {
        { "ritual_adept", 78 }, { "scholar", 78 }, { "memorize_spell", 79 }, { "evocation_savant", 82 },
    }
    for _, entry in ipairs(named) do
        local def = features.get(entry[1])
        t.ok(def, entry[1] .. " is defined")
        t.eq(def.page, entry[2], entry[1] .. " page")
    end
end)
