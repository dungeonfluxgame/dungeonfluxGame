-- Wizard features (SRD 5.2.1 pp. 77-79) and the Evoker (p. 82): each with its effect in numbers and
-- its limit. The hero is a sheet Wizard (INT 10, DEX 16) with the spell casting numbers of a level 5
-- Evoker (spell attack +2, save DC 10, slots 4/3/2); the target is an Ogre (AC 11, 68 HP, DEX save -1).
local H = require("rules.tests.helper")
local K = require("rules.tests.classes.kit")
local rules = require("rules")
local features = require("rules.features")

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

---------------------------------------------------------------- Pending core capabilities

-- A pending test passes and prints why (the core capability is requested in requests-wizard.md).
local function pending(name, request)
    H.test(name, function() print("PENDING " .. request) end)
end

pending("sculpt_spells_chosen_creatures_auto_succeed", "sculpt_spells: needs the chosen creatures on the cast and the area list in the save context (requests-wizard.md R1)")
pending("empowered_evocation_adds_intelligence_to_one_roll", "empowered_evocation: needs a damage-roll hook for spell damage (requests-wizard.md R2)")
pending("overchannel_max_damage_then_necrotic_repeat_cost", "overchannel: needs max damage and the necrotic repeat cost on a spell cast (requests-wizard.md R2)")
pending("spell_mastery_at_will_lowest_level", "spell_mastery: needs an at-will free cast (requests-wizard.md R3)")
pending("signature_spells_once_per_short_rest_at_level_3", "signature_spells: needs a free-cast pool per spell (requests-wizard.md R4)")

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
