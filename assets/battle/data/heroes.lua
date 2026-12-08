-- Hero classes, species and builds, levels 1 to 5 (SRD 5.2.1).
-- A build is a fixed character sheet per level: the rules derive attack bonuses, save bonuses,
-- spell attack and save DC from these numbers, never from hand-written totals.
--
-- Fighter pp. 46-49 (Champion p. 49), Cleric pp. 36-40 (Life Domain), Wizard pp. 77-80;
-- Dwarf p. 84, Human p. 86; Soldier p. 83, Acolyte p. 83, Sage p. 83; Savage Attacker,
-- Archery, Defense p. 87; armor p. 92. Hit points use the fixed value per level after the
-- first (Character Creation p. 23). Ability arrays are the Standard Array (p. 21) plus the
-- background's increases; level 4 takes the Ability Score Improvement (+2 to one score).

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

local M = {}

-- Proficiency Bonus by character level (p. 23).
M.proficiency = { 2, 2, 2, 2, 3 }

M.species = {
    dwarf = { page = 84, size = "medium", speed = 30, darkvision = 120, hp_per_level = 1,
              resistances = { "poison" }, save_advantage_against = { "poisoned" } },
    human = { page = 86, size = "medium", speed = 30, hp_per_level = 0 },
    -- Fiendish Legacy (p. 86): the legacy's Resistance, told apart by the cantrip it grants.
    tiefling = { page = 86, size = "medium", speed = 30, darkvision = 60, hp_per_level = 0,
                 legacies = {
                     abyssal = { cantrip = "poison_spray", resistances = { "poison" } },
                     chthonic = { cantrip = "chill_touch", resistances = { "necrotic" } },
                     infernal = { cantrip = "fire_bolt", resistances = { "fire" } },
                 } },
}

-- The class and species names a character sheet uses (SRD 5.2.1 "Classes" pp. 28-82, "Character
-- Origins" pp. 83-86), mapped to the ids the rules use.
M.class_ids = {
    Barbarian = "barbarian", Bard = "bard", Cleric = "cleric", Druid = "druid", Fighter = "fighter",
    Monk = "monk", Paladin = "paladin", Ranger = "ranger", Rogue = "rogue", Sorcerer = "sorcerer",
    Warlock = "warlock", Wizard = "wizard",
}
M.species_ids = {
    Dragonborn = "dragonborn", Dwarf = "dwarf", Elf = "elf", Gnome = "gnome", Goliath = "goliath",
    Halfling = "halfling", Human = "human", Orc = "orc", Tiefling = "tiefling",
}

-- Class features a sheet names (keys of `class_features`) that change a fight, and the Stats
-- feature each sets. Features not listed here change nothing the battle rules model (Divine
-- Order and Spellcasting are read from the sheet's own numbers; Favored Enemy is the sheet's
-- free Hunter's Mark casts).
M.sheet_features = {
    action_surge = { action_surge = true },        -- Fighter p. 48
    extra_attack = { attacks_per_action = 2 },     -- Fighter p. 48 and others
    second_wind = { second_wind = true },          -- Fighter p. 47
    tactical_shift = { tactical_shift = true },    -- Fighter p. 48
    remarkable_athlete = { remarkable_athlete = true }, -- Champion p. 49
    disciple_of_life = { disciple_of_life = true }, -- Life Domain p. 40
    potent_cantrip = { potent_cantrip = true },    -- Evoker p. 80
}

-- Sheet features the rules read elsewhere, so they are in play without a Stats flag.
M.sheet_features_read = { spellcasting = true, favored_enemy = true, weapon_mastery = true, divine_order = true }

M.classes = {
    fighter = {
        page = 46, hit_die = 10, saves = { "str", "con" },
        second_wind = { 2, 2, 2, 3, 3 },        -- uses by level (p. 47)
        weapon_masteries = { 3, 3, 3, 4, 4 },
        action_surge = { 0, 1, 1, 1, 1 },       -- uses per Short or Long Rest (p. 48)
        attacks_per_action = { 1, 1, 1, 1, 2 }, -- Extra Attack at 5 (p. 48)
        tactical_shift_level = 5,
        champion = { level = 3, critical_range = 19, remarkable_athlete = true }, -- p. 49
    },
    cleric = {
        page = 36, hit_die = 8, saves = { "wis", "cha" }, spellcasting = "wis",
        cantrips = { 3, 3, 3, 4, 4 },
        prepared = { 4, 5, 6, 7, 9 },
        slots = { { 2 }, { 3 }, { 4, 2 }, { 4, 3 }, { 4, 3, 2 } }, -- p. 36
        channel_divinity = { 0, 2, 2, 2, 2 },   -- p. 37
        life_domain = { level = 3, disciple_of_life = true }, -- p. 40
    },
    wizard = {
        page = 77, hit_die = 6, saves = { "int", "wis" }, spellcasting = "int",
        cantrips = { 3, 3, 3, 4, 4 },
        prepared = { 4, 5, 6, 7, 9 },
        slots = { { 2 }, { 3 }, { 4, 2 }, { 4, 3 }, { 4, 3, 2 } }, -- p. 77
    },
}

-- builds[class][build]: species, sheet per level (1..5), weapons carried (with counts for thrown
-- pieces), ammunition, masteries per level, feats, armor class per level.
M.builds = {
    fighter = {
        -- Dwarf Soldier, Standard Array 15,13,14,10,12,8 with Soldier +2 STR +1 CON; Fighting Style
        -- Defense; Fighter starting equipment A (p. 47) and Soldier A (p. 83). Champion at 3.
        melee = {
            species = "dwarf", background = "soldier", subclass = "champion",
            abilities = {
                abilities(17, 13, 15, 10, 12, 8), abilities(17, 13, 15, 10, 12, 8), abilities(17, 13, 15, 10, 12, 8),
                abilities(19, 13, 15, 10, 12, 8), abilities(19, 13, 15, 10, 12, 8),
            },
            hp = { 13, 22, 31, 40, 49 },
            ac = { 17, 17, 17, 17, 17 }, -- Chain Mail 16 + Defense 1
            skills = { "athletics", "intimidation", "perception", "survival" },
            weapons = { greatsword = 1, flail = 1, javelin = 8, spear = 1, shortbow = 1 },
            ammunition = { arrow = 20 },
            masteries = { { "greatsword", "flail", "javelin" }, { "greatsword", "flail", "javelin" },
                          { "greatsword", "flail", "javelin" }, { "greatsword", "flail", "javelin", "spear" },
                          { "greatsword", "flail", "javelin", "spear" } },
            feats = { savage_attacker = true, fighting_style = "defense" },
        },
        -- Dwarf Soldier, 13,17,15,10,12,8 after Soldier +2 DEX +1 CON; Fighting Style Archery;
        -- Fighter starting equipment B (p. 47): Studded Leather (12 + DEX), Scimitar, Shortsword,
        -- Longbow, 20 Arrows.
        longbow = {
            species = "dwarf", background = "soldier", subclass = "champion",
            abilities = {
                abilities(13, 17, 15, 10, 12, 8), abilities(13, 17, 15, 10, 12, 8), abilities(13, 17, 15, 10, 12, 8),
                abilities(13, 19, 15, 10, 12, 8), abilities(13, 19, 15, 10, 12, 8),
            },
            hp = { 13, 22, 31, 40, 49 },
            ac = { 15, 15, 15, 16, 16 },
            skills = { "athletics", "intimidation", "perception", "survival" },
            weapons = { longbow = 1, scimitar = 1, shortsword = 1 },
            ammunition = { arrow = 20 },
            masteries = { { "longbow", "scimitar", "shortsword" }, { "longbow", "scimitar", "shortsword" },
                          { "longbow", "scimitar", "shortsword" }, { "longbow", "scimitar", "shortsword", "javelin" },
                          { "longbow", "scimitar", "shortsword", "javelin" } },
            feats = { savage_attacker = true, fighting_style = "archery" },
        },
    },
    cleric = {
        -- Dwarf Acolyte, Standard Array WIS 15 STR 14 CON 13 CHA 12 INT 10 DEX 8, Acolyte +2 WIS
        -- +1 CHA; Divine Order Protector (Chain Mail and Shield, AC 18); Life Domain at 3.
        life = {
            species = "dwarf", background = "acolyte", subclass = "life",
            abilities = {
                abilities(14, 8, 13, 10, 17, 13), abilities(14, 8, 13, 10, 17, 13), abilities(14, 8, 13, 10, 17, 13),
                abilities(14, 8, 13, 10, 19, 13), abilities(14, 8, 13, 10, 19, 13),
            },
            hp = { 10, 17, 24, 31, 38 },
            ac = { 18, 18, 18, 18, 18 },
            skills = { "insight", "religion", "medicine", "persuasion" },
            weapons = { mace = 1 },
            shield = true,
            cantrips = { "sacred_flame" },
            prepared = {
                { "bless", "cure_wounds", "guiding_bolt", "shield_of_faith" },
                { "bless", "cure_wounds", "guiding_bolt", "shield_of_faith", "healing_word" },
                { "bless", "cure_wounds", "guiding_bolt", "shield_of_faith", "healing_word", "hold_person",
                  "aid" },
                { "bless", "cure_wounds", "guiding_bolt", "shield_of_faith", "healing_word", "hold_person",
                  "aid", "spiritual_weapon" },
                { "bless", "cure_wounds", "guiding_bolt", "shield_of_faith", "healing_word", "hold_person",
                  "aid", "spiritual_weapon", "inflict_wounds", "spirit_guardians" },
            },
            feats = {},
        },
    },
    wizard = {
        -- Human Sage, Standard Array INT 15 DEX 14 CON 13 WIS 12 CHA 10 STR 8, Sage +2 INT +1 CON.
        evoker = {
            species = "human", background = "sage", subclass = "evoker",
            abilities = {
                abilities(8, 14, 14, 17, 12, 10), abilities(8, 14, 14, 17, 12, 10), abilities(8, 14, 14, 17, 12, 10),
                abilities(8, 14, 14, 19, 12, 10), abilities(8, 14, 14, 19, 12, 10),
            },
            hp = { 8, 14, 20, 26, 32 },
            ac = { 12, 12, 12, 12, 12 }, -- no armor: 10 + DEX
            skills = { "arcana", "history", "investigation", "insight" },
            weapons = { quarterstaff = 1, dagger = 1 },
            cantrips = { "fire_bolt", "ray_of_frost" },
            prepared = {
                { "magic_missile", "shield", "burning_hands", "thunderwave" },
                { "magic_missile", "shield", "burning_hands", "thunderwave", "sleep" },
                { "magic_missile", "shield", "burning_hands", "thunderwave", "sleep", "scorching_ray" },
                { "magic_missile", "shield", "burning_hands", "thunderwave", "sleep", "scorching_ray",
                  "hold_person" },
                { "magic_missile", "shield", "burning_hands", "thunderwave", "sleep", "scorching_ray",
                  "hold_person", "fireball", "lightning_bolt" },
            },
            feats = {},
        },
    },
}

-- The build names the old Rust hero profiles used; `default` is the first build of a class.
M.default_build = { fighter = "melee", cleric = "life", wizard = "evoker" }

return M
