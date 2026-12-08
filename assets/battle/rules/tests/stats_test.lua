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

H.test("the first 18 monster stat blocks, and every other one in data, load", function()
    for _, kind in ipairs(KINDS) do t.ok(monsters[kind] ~= nil, kind) end
    for kind in pairs(monsters) do
        local block = stats.monster(kind)
        t.eq(block.ref, kind)
        t.ok(block.ac > 0 and #block.attacks >= 1, kind .. " has an AC and attacks")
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
    local hp, hits, champion = {}, {}, {}
    for level = 1, 5 do
        local hero = stats.hero("fighter", "melee", level)
        hp[level] = require("data.heroes").builds.fighter.melee.hp[level]
        hits[level] = stats.attack(hero, "greatsword").to_hit
        champion[level] = hero.features.improved_critical == true
        t.eq(hero.ac, 17)
    end
    t.eq(hp, { 13, 22, 31, 40, 49 })
    t.eq(hits, { 5, 5, 5, 6, 7 })
    t.eq(champion, { false, false, true, true, true }, "Improved Critical from the Champion subclass at 3")
    t.eq(stats.hero("fighter", "melee", 4).attacks_per_action, nil)
    t.eq(stats.hero("fighter", "melee", 5).attacks_per_action, 2, "Extra Attack's build hook")
    t.eq(stats.hero("fighter", "melee", 11).attacks_per_action, 3, "Two Extra Attacks at 11")
    t.eq(stats.hero("fighter", "melee", 1).features.action_surge, nil)
    t.eq(stats.hero("fighter", "melee", 2).features.action_surge, true)
    t.eq(stats.hero("fighter", "melee", 5).features.tactical_shift, true)
    local uses = stats.starting_resources(stats.hero("fighter", "melee", 2)).uses
    t.eq({ uses.second_wind.max, uses.action_surge.max }, { 2, 1 }, "uses from data/classes/fighter.lua")
end)

-- One signature feature (or more) per class, from its class data by level (requests-E.md 9-10).
local SIGNATURE = {
    barbarian = { [1] = { "rage", "unarmored_defense" }, [5] = { "extra_attack" }, [11] = { "relentless_rage" },
        [20] = { "primal_champion" } },
    bard = { [1] = { "bardic_inspiration" }, [5] = { "font_of_inspiration" }, [11] = { "magical_secrets" },
        [20] = { "words_of_creation" } },
    cleric = { [5] = { "channel_divinity", "disciple_of_life" }, [11] = { "divine_intervention" },
        [20] = { "greater_divine_intervention" } },
    druid = { [1] = { "primal_order" }, [5] = { "wild_shape" }, [11] = { "natures_ward" }, [20] = { "archdruid" } },
    fighter = { [1] = { "second_wind", "fighting_style_defense", "savage_attacker" },
        [5] = { "action_surge", "extra_attack" }, [11] = { "two_extra_attacks" }, [20] = { "three_extra_attacks" } },
    monk = { [1] = { "martial_arts" }, [5] = { "stunning_strike" }, [11] = { "self_restoration" },
        [20] = { "body_and_mind" } },
    paladin = { [1] = { "lay_on_hands", "stone_endurance" }, [5] = { "paladins_smite" },
        [11] = { "aura_of_devotion", "radiant_strikes" }, [20] = { "holy_nimbus" } },
    ranger = { [1] = { "favored_enemy" }, [5] = { "colossus_slayer", "fighting_style_archery" },
        [11] = { "multiattack_defense" }, [20] = { "foe_slayer" } },
    rogue = { [1] = { "sneak_attack" }, [5] = { "uncanny_dodge", "cunning_action" }, [11] = { "reliable_talent" },
        [20] = { "stroke_of_luck" } },
    sorcerer = { [1] = { "innate_sorcery", "draconic_ancestry" }, [5] = { "font_of_magic", "quickened_spell" },
        [11] = { "careful_spell" }, [20] = { "arcane_apotheosis" } },
    warlock = { [1] = { "pact_magic", "armor_of_shadows" }, [5] = { "agonizing_blast" },
        [11] = { "mystic_arcanum" }, [20] = { "eldritch_master" } },
    wizard = { [1] = { "arcane_recovery" }, [5] = { "potent_cantrip" }, [11] = { "sculpt_spells" },
        [20] = { "signature_spells" } },
}

H.test("every class build loads at levels 1, 5, 11 and 20 with its signature features", function()
    local heroes = require("data.heroes")
    for class, by_level in pairs(SIGNATURE) do
        for _, level in ipairs({ 1, 5, 11, 20 }) do
            local hero = stats.hero(class, heroes.default_build[class], level)
            t.eq(hero.level, level)
            t.eq(hero.proficiency, heroes.proficiency[level])
            for _, id in ipairs(by_level[level] or {}) do
                t.ok(hero.features[id] ~= nil, class .. " " .. level .. " has " .. id)
            end
        end
    end
    t.eq(stats.hero("barbarian", "berserker", 20).features.boon_of_irresistible_offense, true, "Epic Boon choice")
    t.eq(stats.hero("sorcerer", "draconic", 1).features.draconic_ancestry, { ancestry = "red" }, "build params")
    t.eq(stats.hero("bard", "lore", 1).features.rage, nil, "no other class's features")
end)

H.test("a level the build has no sheet for fails with its name; lineage overrides apply", function()
    local ok, err = pcall(stats.hero, "barbarian", "berserker", 2)
    t.eq(ok, false)
    t.ok(tostring(err):find("no barbarian/berserker sheet at level 2", 1, true) ~= nil, tostring(err))
    t.eq(stats.hero("ranger", "hunter", 1).speed, 35, "Wood Elf Speed 35 ft")
    t.eq(stats.hero("bard", "lore", 1).defenses.resistances, { "poison" }, "Abyssal legacy: Poison Resistance")
end)

H.test("weapon masteries unlock by level (3 at 1, 4 at 4)", function()
    local l1 = stats.hero("fighter", "melee", 1)
    local l4 = stats.hero("fighter", "melee", 4)
    t.eq(stats.attack(l1, "spear").mastery, nil)
    t.eq(stats.attack(l4, "spear").mastery, "sap")
    t.eq(stats.attack(l1, "greatsword").mastery, "graze")
end)

H.test("Archery adds +2 to ranged weapon attack rolls only (its attack_roll hook)", function()
    local archer = stats.hero("fighter", "longbow", 3)
    t.eq(archer.features.fighting_style_archery, true)
    t.eq(stats.attack(archer, "longbow").to_hit, 3 + 2)
    H.start({ heroes = { { id = "archer", build = "longbow", col = 5, row = 5 } },
        monsters = { { id = "foe", kind = "ogre", col = 6, row = 5 }, { id = "far", kind = "ogre", col = 12, row = 5 } } })
    H.activate("archer")
    H.rig({ { 2 } })
    local _, events = require("rules").apply("archer", { kind = "attack", weapon = "scimitar", target = "foe" })
    t.eq(H.named(events, "attack_roll")[1].bonus_features, 0)
    H.give("foe", "dead")
    H.activate("archer")
    H.rig({ { 2 } })
    _, events = require("rules").apply("archer", { kind = "attack", weapon = "longbow", target = "far" })
    local roll = H.named(events, "attack_roll")[1]
    t.eq({ roll.bonus_features, roll.total }, { 2, 2 + 5 + 2 })
end)

H.test("a thrown melee weapon keeps its count; arrows come from the build", function()
    local hero, build, class_data = stats.hero("fighter", "melee", 3)
    local start = stats.starting_resources(hero, build, class_data)
    t.eq(start.thrown.javelin, 8)
    t.eq(start.ammunition.arrow, 20)
    t.eq(start.uses.second_wind, { left = 2, max = 2, recharge = "long" })
    t.eq(start.uses.action_surge, { left = 1, max = 1, recharge = "short" })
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

H.test("a stat block's Spellcasting: at will and X/Day each, one pool per spell (p. 254)", function()
    local fanatic = stats.monster("cultist_fanatic")
    local casting = fanatic.spellcasting
    t.eq({ casting.ability, casting.dc, casting.attack, casting.modifier }, { "wis", 12, 4, util.modifier(fanatic.abilities.wis) })
    -- Light and Thaumaturgy have no spell data (out of battle): listed as missing, not offered.
    t.eq(casting.cantrips, {})
    t.eq(casting.missing, { "light", "thaumaturgy" })
    t.eq(casting.at_will, { "light", "thaumaturgy" })
    t.eq(casting.prepared, { "command", "hold_person" })
    t.eq(casting.slots_max, {})
    t.eq(casting.by_spell.command, { ability = "wis", modifier = casting.modifier, attack = 4, dc = 12,
        free_use = "spell_command" })
    local uses = stats.starting_resources(fanatic, nil, nil, monsters.cultist_fanatic).uses
    t.eq(uses.spell_command, { left = 2, max = 2, recharge = "long" })
    t.eq(uses.spell_hold_person, { left = 1, max = 1, recharge = "long" })
    t.eq(stats.monster("ogre").spellcasting, nil)
end)

H.test("an at-will monster spell is cast for free and never runs out; an X/Day spell spends its pool", function()
    H.start({ heroes = { { id = "hero", col = 1, row = 1 } }, monsters = { { id = "fanatic", kind = "cultist_fanatic", col = 4, row = 1 } } })
    H.activate("fanatic")
    local rules = require("rules")
    local casts = {}
    for _, option in ipairs(rules.legal_actions("fanatic")) do
        if option.kind == "cast" then casts[#casts + 1] = option.spell .. (option.free and ":free" or "") end
    end
    t.ok(util.contains(casts, "command:free"), table.concat(casts, ","))
    t.ok(not util.contains(casts, "command"), "no slots")
    H.rig({ { 1 } })
    t.ok(rules.apply("fanatic", { kind = "cast", spell = "command", free = true, target = "hero", command = "grovel" }))
    t.eq(require("rules.features").left(H.view("fanatic"), "spell_command"), 1)
end)
