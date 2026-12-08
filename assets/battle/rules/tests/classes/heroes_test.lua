-- The hero builds of data/heroes.lua: every class has its SRD subclass build at levels 1, 5, 11 and
-- 20, built from ids the data defines, with Hit Points and spells that follow the class tables.
local H = require("rules.tests.helper")
local heroes = require("data.heroes")
local classes = require("data.classes")
local spells = require("data.spells")
local weapons = require("data.weapons")
local features = require("rules.features")
local stats = require("rules.stats")
local util = require("rules.util")

local LEVELS = { 1, 5, 11, 20 }
local CLASSES = { "barbarian", "bard", "cleric", "druid", "fighter", "monk", "paladin", "ranger", "rogue",
    "sorcerer", "warlock", "wizard" }

local function each_build(fn)
    for _, class in ipairs(CLASSES) do
        for build_id, build in pairs(heroes.builds[class]) do fn(class, build_id, build) end
    end
end

-- The highest spell slot level the class has at `level` (0 without Spellcasting); the Warlock's
-- Pact Magic slots are all of the pact's level.
local function top_slot(class, level)
    local pact = stats.pact_slots(class, level)
    if pact then return pact.level end
    local slots = heroes.classes[class].slots
    return slots and #slots[level] or 0
end

H.test("every class has its default build with the SRD subclass at levels 1, 5, 11 and 20", function()
    for _, class in ipairs(CLASSES) do
        local build = heroes.builds[class][heroes.default_build[class]]
        t.ok(build ~= nil, class .. " default build")
        t.eq(build.subclass, classes[class].subclass.id, class .. " subclass")
        for _, level in ipairs(LEVELS) do
            for _, field in ipairs({ "abilities", "hp", "ac", "choices" }) do
                t.ok(build[field][level] ~= nil, class .. " " .. field .. " at level " .. level)
            end
        end
    end
end)

H.test("Hit Points: Hit Die + CON at 1, the fixed value + CON per later level, species and subclass bonuses", function()
    each_build(function(class, build_id, build)
        local die = classes[class].hit_die
        local species = heroes.species[build.species]
        for level, hp in pairs(build.hp) do
            local con = util.modifier(build.abilities[level].con)
            local want = die + con + (level - 1) * (die // 2 + 1 + con) + species.hp_per_level * level
            -- Draconic Resilience (p. 69): 3 HP at level 3 and 1 more per Sorcerer level after.
            if build.subclass == "draconic" and level >= 3 then want = want + level end
            t.eq(hp, want, class .. "/" .. build_id .. " HP at level " .. level)
        end
    end)
end)

H.test("ability scores stay within their caps: 20, or 30 with an Epic Boon, 25 with a capstone", function()
    each_build(function(class, build_id, build)
        for level, scores in pairs(build.abilities) do
            for _, ability in ipairs(util.ABILITIES) do
                local cap = level >= 20 and 25 or level >= 19 and 21 or 20
                t.ok(scores[ability] >= 3 and scores[ability] <= cap,
                    class .. "/" .. build_id .. " " .. ability .. " at level " .. level)
            end
        end
    end)
end)

H.test("spells are SRD ids in data/spells, cantrips are level 0, others fit the class's slots", function()
    each_build(function(class, build_id, build)
        for _, id in ipairs(build.cantrips or {}) do
            t.ok(spells[id] and spells[id].level == 0, class .. "/" .. build_id .. " cantrip " .. id)
        end
        for level, list in pairs(build.prepared or {}) do
            for _, id in ipairs(list) do
                local spell = spells[id]
                t.ok(spell ~= nil, class .. "/" .. build_id .. " spell " .. id)
                t.ok(spell.level <= top_slot(class, level), class .. "/" .. build_id .. " " .. id .. " at level " .. level)
            end
        end
        if heroes.classes[class].spellcasting then
            for _, level in ipairs(LEVELS) do t.ok(build.prepared[level] ~= nil, class .. " prepared at " .. level) end
        end
    end)
end)

H.test("weapons and masteries are weapon ids; masteries fit the class's Weapon Mastery count", function()
    each_build(function(class, build_id, build)
        for id in pairs(build.weapons) do t.ok(weapons[id] ~= nil, class .. "/" .. build_id .. " weapon " .. id) end
        local column = classes[class].columns.weapon_mastery
        for level, list in pairs(build.masteries or {}) do
            local most = column and column[level] or 2 -- Paladin, Ranger and Rogue master two weapons
            t.ok(#list <= most, class .. "/" .. build_id .. " masteries at level " .. level)
            for _, id in ipairs(list) do t.ok(weapons[id] ~= nil, class .. "/" .. build_id .. " mastery " .. id) end
        end
    end)
end)

H.test("feats, choices, parameters and species traits name defined features", function()
    each_build(function(class, build_id, build)
        local where = class .. "/" .. build_id .. " "
        for id, value in pairs(build.feats) do
            local feature = id == "fighting_style" and "fighting_style_" .. value or id
            t.ok(features.get(feature) ~= nil, where .. "feat " .. feature)
        end
        for _, list in pairs(build.choices) do
            for _, id in ipairs(list) do t.ok(features.get(id) ~= nil, where .. "choice " .. id) end
        end
        for id in pairs(build.params or {}) do t.ok(features.get(id) ~= nil, where .. "params " .. id) end
        local species = heroes.species[build.species]
        for id in pairs(species.traits) do t.ok(features.get(id) ~= nil, build.species .. " trait " .. id) end
        if build.lineage then
            t.ok((species.lineages or species.legacies)[build.lineage] ~= nil, where .. "lineage " .. build.lineage)
        end
    end)
end)

H.test("the builds' levels 1 and 5 load as Stats, with the class's saves and spell numbers", function()
    each_build(function(class, build_id, build)
        for _, level in ipairs({ 1, 5 }) do
            local hero = stats.hero(class, build_id, level)
            t.eq(hero.ac, build.ac[level], class .. "/" .. build_id .. " AC")
            local save = classes[class].saves[1]
            t.eq(hero.saves[save], util.modifier(build.abilities[level][save]) + heroes.proficiency[level])
            if hero.spellcasting and not hero.spellcasting.pact then
                t.eq(hero.spellcasting.slots_max, heroes.classes[class].slots[level])
            end
        end
    end)
end)

H.test("the Warlock build casts from Pact Magic: one level 1 slot at 1, two level 3 slots at 5", function()
    t.eq(stats.hero("warlock", "fiend", 1).spellcasting.pact, { count = 1, level = 1 })
    t.eq(stats.hero("warlock", "fiend", 5).spellcasting.pact, { count = 2, level = 3 })
    t.eq(heroes.classes.warlock.slots, nil)
end)

H.test("a level 5 Warlock build casts a level 2 spell with a Pact Magic slot of level 3", function()
    H.start({ heroes = { { id = "lock", class = "warlock", build = "fiend", level = 5, col = 1, row = 1 } },
        monsters = { { id = "foe", kind = "bandit", col = 4, row = 1 } } })
    H.activate("lock")
    t.eq(H.view("lock").res.uses.pact_magic, { left = 2, max = 2, recharge = "short" })
    H.rig({ { 20 } })
    local ok, events = require("rules").apply("lock", { kind = "cast", spell = "hold_person", target = "foe" })
    t.ok(ok, tostring(events))
    t.eq(H.named(events, "spell_cast")[1].level, 3)
    t.eq(H.view("lock").res.uses.pact_magic.left, 1)
    t.eq(H.left(), 0)
end)
