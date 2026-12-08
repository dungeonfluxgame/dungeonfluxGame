-- Stat data: weapons, the 18 monster stat blocks, hero builds (SRD 5.2.1 pp. 91, 255-364, 46-80).
local H = require("rules.tests.helper")
local util = require("rules.util")
local stats = require("rules.stats")
local weapons = require("data.weapons")
local monsters = require("data.monsters")

local KINDS = { "bandit", "cultist", "guard", "goblin", "kobold", "skeleton", "zombie", "wolf", "giant_rat",
    "giant_weasel", "mastiff", "scout", "commoner", "ogre", "owlbear", "wight", "hill_giant", "troll" }

H.test("a club is 1d4 bludgeoning, Light, with the Slow mastery (p. 91)", function()
    local club = weapons.club
    t.eq(club.dice, { 1, 4 })
    t.eq(club.damage_type, "bludgeoning")
    t.ok(club.properties.light, "club is Light")
    t.eq(club.mastery, "slow")
end)

H.test("all 18 monster stat blocks load from data", function()
    local count = 0
    for _ in pairs(monsters) do count = count + 1 end
    t.eq(count, 18)
    for _, kind in ipairs(KINDS) do
        local block = stats.monster(kind)
        t.eq(block.ref, kind)
        t.ok(block.ac > 0 and #block.attacks >= 2, kind .. " has an AC and attacks")
    end
end)

H.test("monster proficiency follows Challenge Rating (Troll and Hill Giant +3)", function()
    t.eq(stats.monster("troll").proficiency, 3)
    t.eq(stats.monster("hill_giant").proficiency, 3)
    t.eq(stats.monster("owlbear").proficiency, 2)
    t.eq(stats.monster("commoner").proficiency, 2)
    t.eq(util.proficiency_for_cr("1/8"), 2)
    t.eq(util.proficiency_for_cr("9"), 4)
end)

H.test("every attack bonus is an ability modifier plus the CR's proficiency bonus", function()
    for _, kind in ipairs(KINDS) do
        local block = stats.monster(kind)
        for _, entry in ipairs(block.attacks) do
            if entry.to_hit then
                local str = util.modifier(block.abilities.str) + block.proficiency
                local dex = util.modifier(block.abilities.dex) + block.proficiency
                t.ok(entry.to_hit == str or entry.to_hit == dex, kind .. " " .. entry.id .. " to hit " .. entry.to_hit)
            end
        end
    end
end)

H.test("a Commoner's club attacks at +2 and deals 1d4 + 0", function()
    local club = stats.attack(stats.monster("commoner"), "club")
    t.eq(club.to_hit, 2)
    t.eq(club.damage[1].dice, { 1, 4 })
    t.eq(club.damage[1].bonus, 0)
    t.eq(club.damage_text, "1d4")
end)

H.test("the Troll's Rend and the Hill Giant's Tree Club reach 10 feet", function()
    t.eq(stats.attack(stats.monster("troll"), "rend").reach, 10)
    t.eq(stats.attack(stats.monster("hill_giant"), "tree_club").reach, 10)
    t.eq(stats.attack(stats.monster("ogre"), "greatclub").reach, 5)
end)

H.test("every monster has an Unarmed Strike (p. 190)", function()
    local strike = stats.attack(stats.monster("ogre"), "unarmed_strike")
    t.eq(strike.to_hit, 4 + 2)
    t.eq(strike.damage[1].bonus, 1 + 4)
end)

H.test("the melee fighter's numbers by level", function()
    local hp, hits, crits = {}, {}, {}
    for level = 1, 5 do
        local hero = stats.hero("fighter", "melee", level)
        hp[level] = require("data.heroes").builds.fighter.melee.hp[level]
        hits[level] = stats.attack(hero, "greatsword").to_hit
        crits[level] = hero.features.critical_range or 20
        t.eq(hero.ac, 17)
    end
    t.eq(hp, { 13, 22, 31, 40, 49 })
    t.eq(hits, { 5, 5, 5, 6, 7 })
    t.eq(crits, { 20, 20, 19, 19, 19 })
    t.eq(stats.hero("fighter", "melee", 4).features.attacks_per_action, 1)
    t.eq(stats.hero("fighter", "melee", 5).features.attacks_per_action, 2)
    t.eq(stats.hero("fighter", "melee", 1).features.action_surge, false)
    t.eq(stats.hero("fighter", "melee", 2).features.action_surge, true)
    t.eq(stats.hero("fighter", "melee", 5).features.tactical_shift, true)
end)

H.test("weapon masteries unlock by level (3 at 1, 4 at 4)", function()
    local l1 = stats.hero("fighter", "melee", 1)
    local l4 = stats.hero("fighter", "melee", 4)
    t.eq(stats.attack(l1, "spear").mastery, nil)
    t.eq(stats.attack(l4, "spear").mastery, "sap")
    t.eq(stats.attack(l1, "greatsword").mastery, "graze")
end)

H.test("Archery adds +2 to ranged weapon attacks only", function()
    local archer = stats.hero("fighter", "longbow", 3)
    t.eq(stats.attack(archer, "longbow").to_hit, 3 + 2 + 2)
    t.eq(stats.attack(archer, "scimitar").to_hit, 3 + 2)
end)

H.test("a thrown melee weapon keeps its count; arrows come from the build", function()
    local hero, build, class_data = stats.hero("fighter", "melee", 3)
    local uses = stats.starting_uses(hero, build, class_data)
    t.eq(uses.thrown.javelin, 8)
    t.eq(uses.ammunition.arrow, 20)
    t.eq(uses.second_wind, 2)
    t.eq(uses.action_surge, 1)
end)

H.test("spellcasting numbers: attack and save DC from the ability and PB (p. 104)", function()
    local cleric = stats.hero("cleric", "life", 1)
    t.eq(cleric.spellcasting.attack, 3 + 2)
    t.eq(cleric.spellcasting.dc, 8 + 3 + 2)
    local wizard = stats.hero("wizard", "evoker", 5)
    t.eq(wizard.spellcasting.dc, 8 + 4 + 3)
    t.eq(wizard.spellcasting.slots_max, { 4, 3, 2 })
    t.eq(stats.hero("cleric", "life", 3).features.disciple_of_life, true)
end)
