-- Hero classes, species and builds (SRD 5.2.1).
-- A build is a fixed character sheet per level: the rules derive attack bonuses, save bonuses,
-- spell attack and save DC from these numbers, never from hand-written totals. Every class has one
-- build with the class's SRD subclass at levels 1, 5, 11 and 20; the Fighter, Cleric and Wizard
-- builds also have levels 2 to 4.
--
-- Classes pp. 28-82 (numbers by level: data/classes/); species pp. 84-86; backgrounds p. 83
-- (Acolyte: Magic Initiate (Cleric); Criminal: Alert; Sage: Magic Initiate (Wizard); Soldier:
-- Savage Attacker); feats pp. 87-88; armor p. 92. Hit points use the fixed value per level after
-- the first (Character Creation p. 23), a higher Constitution counting for every level. Ability
-- arrays are the Standard Array (p. 21) plus the background's +2/+1; each feat level takes Ability
-- Score Improvement and level 19 an Epic Boon (+1).
--
-- Build fields, all ids:
--   species, background, subclass; lineage (the Elven or Gnomish Lineage or Fiendish Legacy key)
--   abilities[level], hp[level], ac[level] (armor, shield and Armor Class features included)
--   skills (proficient), weapons { id = count }, ammunition { piece = count }, shield
--   masteries[level] (Weapon Mastery choices)
--   cantrips (known at every level of the build), prepared[level] (spells of level 1+ and the
--     always-prepared subclass cantrips)
--   feats: the origin feats ({ id = true }; Magic Initiate names its spell list) and the Fighter's
--     level-1 Fighting Style
--   choices[level]: feature ids picked by that level (Fighting Style, Eldritch Invocations,
--     Metamagic, Hunter options, Giant Ancestry, general and Epic Boon feats)
--   params { feature id = parameters }: the choices a feature reads (rules/features/<module>.lua)

local classes = require("data.classes")
local common = require("data.classes.common")

local function abilities(str, dex, con, int, wis, cha)
    return { str = str, dex = dex, con = con, int = int, wis = wis, cha = cha }
end

-- A new list: `base` followed by the given ids.
local function plus(base, ...)
    local out = {}
    for _, id in ipairs(base) do out[#out + 1] = id end
    for _, id in ipairs({ ... }) do out[#out + 1] = id end
    return out
end

local M = {}

-- Proficiency Bonus by character level (p. 23).
M.proficiency = common.proficiency

-- traits: species trait ids (rules/features/species.lua) by the character level they start at.
M.species = {
    dragonborn = { page = 84, size = "medium", speed = 30, darkvision = 60, hp_per_level = 0,
                   traits = { draconic_ancestry = 1, breath_weapon = 1, damage_resistance = 1, darkvision = 1,
                              draconic_flight = 5 } },
    dwarf = { page = 84, size = "medium", speed = 30, darkvision = 120, hp_per_level = 1,
              resistances = { "poison" }, save_advantage_against = { "poisoned" },
              traits = { damage_resistance = 1, darkvision = 1, hit_point_bonus = 1, stonecunning = 1 } },
    -- Elven Lineage (p. 84): Drow Darkvision 120 ft, Wood Elf Speed 35 ft.
    elf = { page = 84, size = "medium", speed = 30, darkvision = 60, hp_per_level = 0,
            save_advantage_against = { "charmed" },
            lineages = { drow = { darkvision = 120 }, high = {}, wood = { speed = 35 } },
            traits = { darkvision = 1, fey_ancestry = 1, keen_senses = 1, lineage_cantrips = 1, trance = 1 } },
    gnome = { page = 85, size = "small", speed = 30, darkvision = 60, hp_per_level = 0,
              lineages = { forest = {}, rock = {} },
              traits = { darkvision = 1, gnomish_cunning = 1, lineage_cantrips = 1 } },
    -- Giant Ancestry (p. 85) is a build choice: cloud_jaunt, fire_burn, frost_chill, hill_tumble,
    -- stone_endurance or storm_thunder.
    goliath = { page = 85, size = "medium", speed = 35, hp_per_level = 0,
                traits = { large_form = 5, powerful_build = 1 } },
    halfling = { page = 86, size = "small", speed = 30, hp_per_level = 0, save_advantage_against = { "frightened" },
                 traits = { brave = 1, halfling_nimbleness = 1, luck = 1, naturally_stealthy = 1 } },
    human = { page = 86, size = "medium", speed = 30, hp_per_level = 0,
              traits = { resourceful = 1, skillful = 1, versatile = 1 } },
    orc = { page = 86, size = "medium", speed = 30, darkvision = 120, hp_per_level = 0,
            traits = { adrenaline_rush = 1, darkvision = 1, relentless_endurance = 1 } },
    -- Fiendish Legacy (p. 86): the legacy's Resistance, told apart by the cantrip it grants.
    tiefling = { page = 86, size = "medium", speed = 30, darkvision = 60, hp_per_level = 0,
                 legacies = {
                     abyssal = { cantrip = "poison_spray", resistances = { "poison" } },
                     chthonic = { cantrip = "chill_touch", resistances = { "necrotic" } },
                     infernal = { cantrip = "fire_bolt", resistances = { "fire" } },
                 },
                 traits = { darkvision = 1, damage_resistance = 1, lineage_cantrips = 1, otherworldly_presence = 1 } },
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

-- Sheet features (keys of `class_features`) the core reads from the sheet's own numbers, so they
-- are in play without a feature module: Spellcasting (spell attack, DC, slots, spells), Weapon
-- Mastery (`weapon_masteries`), Favored Enemy (its free Hunter's Mark casts are the sheet's
-- `free_use`) and Divine Order (its armor or cantrip is on the sheet). Other features need a
-- definition in rules/features/.
M.sheet_features_read = { spellcasting = true, favored_enemy = true, weapon_mastery = true, divine_order = true }

-- A class's numbers for rules/stats.lua, from data/classes/<id>.lua: page, Hit Die, saving throw
-- proficiencies, spellcasting ability and spell slots by level, plus `extra`. The Warlock has no
-- `slots`: its Pact Magic slots are the `pact_magic` pool (rules/stats.lua `pact_slots`).
local function class_entry(id, extra)
    local data = classes[id]
    local entry = { page = data.page, hit_die = data.hit_die, saves = data.saves, spellcasting = data.spellcasting }
    if data.columns.slots then entry.slots = data.columns.slots end
    for key, value in pairs(extra or {}) do entry[key] = value end
    return entry
end

local fighter_columns = classes.fighter.columns
M.classes = {
    barbarian = class_entry("barbarian"),
    bard = class_entry("bard"),
    cleric = class_entry("cleric", {
        cantrips = { 3, 3, 3, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5 },
        prepared = { 4, 5, 6, 7, 9, 10, 11, 12, 14, 15, 16, 16, 17, 17, 18, 18, 19, 20, 21, 22 },
        channel_divinity = classes.cleric.columns.channel_divinity, -- p. 37
        life_domain = { level = 3, disciple_of_life = true },       -- p. 40
    }),
    druid = class_entry("druid"),
    fighter = class_entry("fighter", {
        second_wind = fighter_columns.second_wind,               -- uses by level (p. 47)
        weapon_masteries = fighter_columns.weapon_mastery,
        action_surge = fighter_columns.action_surge,             -- uses per Short or Long Rest (p. 48)
        attacks_per_action = fighter_columns.attacks_per_action, -- Extra Attack at 5, 11, 20 (p. 48)
        tactical_shift_level = classes.fighter.features.tactical_shift,
        champion = { level = 3, critical_range = 19, remarkable_athlete = true }, -- p. 49
    }),
    monk = class_entry("monk"),
    paladin = class_entry("paladin", { channel_divinity = classes.paladin.columns.channel_divinity }), -- p. 54
    ranger = class_entry("ranger"),
    rogue = class_entry("rogue"),
    sorcerer = class_entry("sorcerer"),
    warlock = class_entry("warlock"),
    wizard = class_entry("wizard", {
        cantrips = { 3, 3, 3, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5 },
        prepared = { 4, 5, 6, 7, 9, 10, 11, 12, 14, 15, 16, 16, 17, 18, 19, 21, 22, 23, 24, 25 },
    }),
}

-- Spell lists the builds share between levels (every id is in data/spells/).
local CLERIC_HIGH = { "bless", "cure_wounds", "guiding_bolt", "shield_of_faith", "healing_word", "hold_person",
    "aid", "spiritual_weapon", "inflict_wounds", "spirit_guardians", "sanctuary", "command", "bane" }
local WIZARD_HIGH = { "magic_missile", "shield", "burning_hands", "thunderwave", "sleep", "scorching_ray",
    "hold_person", "fireball", "lightning_bolt", "misty_step", "shatter", "fog_cloud" }
local BARD_5 = { "healing_word", "thunderwave", "sleep", "command", "bless", "cure_wounds", "bane", "hold_person",
    "shatter", "aid" }
local BARD_11 = plus(BARD_5, "fireball", "shield", "misty_step", "scorching_ray", "lightning_bolt", "guiding_bolt")
local DRUID_5 = { "cure_wounds", "healing_word", "thunderwave", "fog_cloud", "shield", "animal_friendship",
    "hold_person", "misty_step", "sleep", "shocking_grasp", "lightning_bolt" }
local PALADIN_5 = { "bless", "cure_wounds", "command", "shield_of_faith", "aid" }
local RANGER_5 = { "hunters_mark", "cure_wounds", "fog_cloud", "animal_friendship", "aid" }
local SORCERER_5 = { "magic_missile", "shield", "burning_hands", "thunderwave", "scorching_ray", "misty_step",
    "fireball", "command", "bless" }
local SORCERER_11 = plus(SORCERER_5, "sleep", "fog_cloud", "hold_person", "shatter", "lightning_bolt")
local WARLOCK_5 = { "bane", "hold_person", "misty_step", "burning_hands", "command", "scorching_ray", "bless" }
local WARLOCK_11 = plus(WARLOCK_5, "fireball")
local INVOCATIONS_5 = { "armor_of_shadows", "agonizing_blast", "repelling_blast", "devils_sight", "eldritch_mind" }
local INVOCATIONS_11 = plus(INVOCATIONS_5, "eldritch_spear", "one_with_shadows")

local ASI = "ability_score_improvement"

-- builds[class][build]: see the field list at the top of this file.
M.builds = {
    barbarian = {
        -- Orc Soldier, STR 15 CON 14 DEX 13 WIS 12 CHA 10 INT 8 with Soldier +2 STR +1 CON;
        -- Barbarian equipment A (Greataxe, 4 Handaxes) and Soldier A (Spear, Shortbow, 20 Arrows);
        -- Unarmored Defense (10 + DEX + CON). Primal Champion at 20 (+4 STR and CON).
        berserker = {
            species = "orc", background = "soldier", subclass = "berserker",
            abilities = { [1] = abilities(17, 13, 15, 8, 12, 10), [5] = abilities(18, 13, 16, 8, 12, 10),
                          [11] = abilities(20, 13, 16, 8, 12, 10), [20] = abilities(25, 13, 24, 8, 12, 10) },
            hp = { [1] = 14, [5] = 55, [11] = 115, [20] = 285 },
            ac = { [1] = 13, [5] = 14, [11] = 14, [20] = 18 },
            skills = { "athletics", "intimidation", "perception", "survival" },
            weapons = { greataxe = 1, handaxe = 4, spear = 1, shortbow = 1 },
            ammunition = { arrow = 20 },
            masteries = { [1] = { "greataxe", "handaxe" }, [5] = { "greataxe", "handaxe", "spear" },
                          [11] = { "greataxe", "handaxe", "spear", "shortbow" },
                          [20] = { "greataxe", "handaxe", "spear", "shortbow" } },
            feats = { savage_attacker = true },
            choices = { [1] = {}, [5] = { ASI }, [11] = { ASI }, [20] = { ASI, "boon_of_irresistible_offense" } },
        },
    },
    bard = {
        -- Tiefling (Abyssal) Acolyte, CHA 15 DEX 14 CON 13 WIS 12 INT 10 STR 8 with Acolyte +2 CHA
        -- +1 WIS; Magic Initiate (Cleric): Guidance, Sacred Flame and Bless, cast with Charisma.
        -- Bard equipment A (Leather Armor, 2 Daggers). Magical Discoveries (6) and Magical Secrets
        -- (10) add Cleric, Druid and Wizard spells.
        lore = {
            species = "tiefling", lineage = "abyssal", background = "acolyte", subclass = "lore",
            abilities = { [1] = abilities(8, 14, 13, 10, 13, 17), [5] = abilities(8, 14, 13, 10, 13, 19),
                          [11] = abilities(8, 15, 13, 10, 13, 20), [20] = abilities(8, 16, 16, 10, 13, 21) },
            hp = { [1] = 9, [5] = 33, [11] = 69, [20] = 163 },
            ac = { [1] = 13, [5] = 13, [11] = 13, [20] = 14 }, -- Leather Armor 11 + DEX
            skills = { "deception", "performance", "persuasion", "insight", "religion" },
            weapons = { dagger = 2 },
            cantrips = { "vicious_mockery", "starry_wisp", "poison_spray", "guidance", "sacred_flame" },
            prepared = { [1] = { "healing_word", "thunderwave", "sleep", "command", "bless" }, [5] = BARD_5,
                         [11] = BARD_11,
                         [20] = plus(BARD_11, "spirit_guardians", "magic_missile", "sanctuary", "shield_of_faith") },
            feats = { magic_initiate = "cleric" },
            choices = { [1] = {}, [5] = { ASI }, [11] = { ASI }, [20] = { ASI, "boon_of_spell_recall" } },
        },
    },
    cleric = {
        -- Dwarf Acolyte, Standard Array WIS 15 STR 14 CON 13 CHA 12 INT 10 DEX 8, Acolyte +2 WIS
        -- +1 CHA; Divine Order Protector (Chain Mail and Shield, AC 18; Plate and Shield from 11);
        -- Life Domain at 3; Blessed Strikes: Divine Strike.
        life = {
            species = "dwarf", background = "acolyte", subclass = "life",
            abilities = {
                abilities(14, 8, 13, 10, 17, 13), abilities(14, 8, 13, 10, 17, 13), abilities(14, 8, 13, 10, 17, 13),
                abilities(14, 8, 13, 10, 19, 13), abilities(14, 8, 13, 10, 19, 13),
                [11] = abilities(14, 8, 14, 10, 20, 13), [20] = abilities(14, 8, 17, 10, 21, 14),
            },
            hp = { 10, 17, 24, 31, 38, [11] = 91, [20] = 183 },
            ac = { 18, 18, 18, 18, 18, [11] = 20, [20] = 20 },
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
                [11] = CLERIC_HIGH, [20] = CLERIC_HIGH,
            },
            feats = {},
            choices = { [1] = {}, [2] = {}, [3] = {}, [4] = { ASI }, [5] = { ASI }, [11] = { ASI, "divine_strike" },
                        [20] = { ASI, "divine_strike", "boon_of_spell_recall" } },
        },
    },
    druid = {
        -- Gnome (Forest) Sage, WIS 15 CON 14 DEX 13 INT 12 CHA 10 STR 8 with Sage +2 WIS +1 CON;
        -- Magic Initiate (Wizard): Ray of Frost, Acid Splash and Shield. Primal Order Warden; Druid
        -- equipment A (Leather Armor, Shield, Sickle, Quarterstaff). Circle of the Land (Temperate):
        -- Misty Step, Shocking Grasp and Sleep at 3, Lightning Bolt at 5. Elemental Fury: Primal Strike.
        land = {
            species = "gnome", lineage = "forest", background = "sage", subclass = "land",
            abilities = { [1] = abilities(8, 13, 15, 12, 17, 10), [5] = abilities(8, 13, 15, 12, 19, 10),
                          [11] = abilities(8, 13, 16, 12, 20, 10), [20] = abilities(8, 15, 18, 12, 21, 10) },
            hp = { [1] = 10, [5] = 38, [11] = 91, [20] = 183 },
            ac = { [1] = 14, [5] = 14, [11] = 14, [20] = 15 }, -- Leather Armor 11 + DEX, Shield
            skills = { "nature", "perception", "arcana", "history" },
            weapons = { sickle = 1, quarterstaff = 1 },
            shield = true,
            cantrips = { "produce_flame", "shillelagh", "ray_of_frost", "acid_splash" },
            prepared = { [1] = { "cure_wounds", "healing_word", "thunderwave", "fog_cloud", "shield" },
                         [5] = DRUID_5, [11] = DRUID_5, [20] = DRUID_5 },
            feats = { magic_initiate = "wizard" },
            choices = { [1] = {}, [5] = { ASI }, [11] = { ASI }, [20] = { ASI, "boon_of_fate" } },
            params = {
                primal_order = { order = "warden" },
                circle_of_the_land_spells = { land = "temperate" },
                elemental_fury = { option = "primal_strike", damage_type = "fire" },
            },
        },
    },
    fighter = {
        -- Dwarf Soldier, Standard Array 15,13,14,10,12,8 with Soldier +2 STR +1 CON; Fighting Style
        -- Defense; Fighter starting equipment A (p. 47) and Soldier A (p. 83); Plate Armor from 11.
        -- Champion at 3.
        melee = {
            species = "dwarf", background = "soldier", subclass = "champion",
            abilities = {
                abilities(17, 13, 15, 10, 12, 8), abilities(17, 13, 15, 10, 12, 8), abilities(17, 13, 15, 10, 12, 8),
                abilities(19, 13, 15, 10, 12, 8), abilities(19, 13, 15, 10, 12, 8),
                [11] = abilities(20, 13, 18, 10, 12, 8), [20] = abilities(21, 16, 20, 10, 13, 8),
            },
            hp = { 13, 22, 31, 40, 49, [11] = 125, [20] = 244 },
            ac = { 17, 17, 17, 17, 17, [11] = 19, [20] = 19 }, -- Chain Mail 16 (Plate 18) + Defense 1
            skills = { "athletics", "intimidation", "perception", "survival" },
            weapons = { greatsword = 1, flail = 1, javelin = 8, spear = 1, shortbow = 1 },
            ammunition = { arrow = 20 },
            masteries = { { "greatsword", "flail", "javelin" }, { "greatsword", "flail", "javelin" },
                          { "greatsword", "flail", "javelin" }, { "greatsword", "flail", "javelin", "spear" },
                          { "greatsword", "flail", "javelin", "spear" },
                          [11] = { "greatsword", "flail", "javelin", "spear", "shortbow" },
                          [20] = { "greatsword", "flail", "javelin", "spear", "shortbow", "maul" } },
            feats = { savage_attacker = true, fighting_style = "defense" },
            choices = { [1] = {}, [2] = {}, [3] = {}, [4] = { ASI }, [5] = { ASI }, [11] = { ASI },
                        [20] = { ASI, "boon_of_combat_prowess" } },
        },
        -- Dwarf Soldier, 13,17,15,10,12,8 after Soldier +2 DEX +1 CON; Fighting Style Archery;
        -- Fighter starting equipment B (p. 47): Studded Leather (12 + DEX), Scimitar, Shortsword,
        -- Longbow, 20 Arrows.
        longbow = {
            species = "dwarf", background = "soldier", subclass = "champion",
            abilities = {
                abilities(13, 17, 15, 10, 12, 8), abilities(13, 17, 15, 10, 12, 8), abilities(13, 17, 15, 10, 12, 8),
                abilities(13, 19, 15, 10, 12, 8), abilities(13, 19, 15, 10, 12, 8),
                [11] = abilities(13, 20, 18, 10, 12, 8), [20] = abilities(15, 21, 20, 10, 14, 8),
            },
            hp = { 13, 22, 31, 40, 49, [11] = 125, [20] = 244 },
            ac = { 15, 15, 15, 16, 16, [11] = 17, [20] = 17 },
            skills = { "athletics", "intimidation", "perception", "survival" },
            weapons = { longbow = 1, scimitar = 1, shortsword = 1 },
            ammunition = { arrow = 20 },
            masteries = { { "longbow", "scimitar", "shortsword" }, { "longbow", "scimitar", "shortsword" },
                          { "longbow", "scimitar", "shortsword" }, { "longbow", "scimitar", "shortsword", "javelin" },
                          { "longbow", "scimitar", "shortsword", "javelin" },
                          [11] = { "longbow", "scimitar", "shortsword", "javelin", "light_crossbow" },
                          [20] = { "longbow", "scimitar", "shortsword", "javelin", "light_crossbow", "heavy_crossbow" } },
            feats = { savage_attacker = true, fighting_style = "archery" },
            choices = { [1] = {}, [2] = {}, [3] = {}, [4] = { ASI }, [5] = { ASI }, [11] = { ASI },
                        [20] = { ASI, "boon_of_combat_prowess" } },
        },
    },
    monk = {
        -- Human Criminal, DEX 15 WIS 14 CON 13 STR 12 INT 10 CHA 8 with Criminal +2 DEX +1 CON;
        -- Alert, and Skilled from Versatile. Monk equipment A (Spear, 5 Daggers) and Criminal A
        -- (2 Daggers); Unarmored Defense (10 + DEX + WIS). Body and Mind at 20 (+4 DEX and WIS).
        open_hand = {
            species = "human", background = "criminal", subclass = "open_hand",
            abilities = { [1] = abilities(12, 17, 14, 10, 14, 8), [5] = abilities(12, 18, 14, 10, 15, 8),
                          [11] = abilities(12, 20, 14, 10, 15, 8), [20] = abilities(12, 25, 15, 10, 22, 8) },
            hp = { [1] = 10, [5] = 38, [11] = 80, [20] = 143 },
            ac = { [1] = 15, [5] = 16, [11] = 17, [20] = 23 },
            skills = { "acrobatics", "insight", "sleight_of_hand", "stealth", "perception", "athletics",
                       "investigation", "survival" },
            weapons = { spear = 1, dagger = 7 },
            feats = { alert = true, skilled = true },
            choices = { [1] = {}, [5] = { ASI }, [11] = { ASI }, [20] = { ASI, "boon_of_irresistible_offense" } },
        },
    },
    paladin = {
        -- Goliath (Stone Giant) Soldier, STR 15 CHA 14 CON 13 WIS 12 DEX 10 INT 8 with Soldier +2 STR
        -- +1 CON; Paladin equipment A (Chain Mail, Shield, Longsword, 6 Javelins) and Soldier B (gold);
        -- Plate Armor from 11. Fighting Style Defense at 2.
        devotion = {
            species = "goliath", background = "soldier", subclass = "devotion",
            abilities = { [1] = abilities(17, 10, 14, 8, 12, 14), [5] = abilities(18, 10, 14, 8, 12, 15),
                          [11] = abilities(19, 10, 14, 8, 12, 16), [20] = abilities(20, 10, 14, 8, 12, 20) },
            hp = { [1] = 12, [5] = 44, [11] = 92, [20] = 164 },
            ac = { [1] = 18, [5] = 19, [11] = 21, [20] = 21 },
            skills = { "athletics", "intimidation", "insight", "persuasion" },
            weapons = { longsword = 1, javelin = 6 },
            shield = true,
            masteries = { [1] = { "longsword", "javelin" }, [5] = { "longsword", "javelin" },
                          [11] = { "longsword", "javelin" }, [20] = { "longsword", "javelin" } },
            prepared = { [1] = { "bless", "cure_wounds" }, [5] = PALADIN_5, [11] = PALADIN_5, [20] = PALADIN_5 },
            feats = { savage_attacker = true },
            choices = { [1] = { "stone_endurance" }, [5] = { "stone_endurance", "fighting_style_defense", ASI },
                        [11] = { "stone_endurance", "fighting_style_defense", ASI },
                        [20] = { "stone_endurance", "fighting_style_defense", ASI, "boon_of_fate" } },
        },
    },
    ranger = {
        -- Elf (Wood) Soldier, DEX 15 WIS 14 CON 13 STR 12 INT 10 CHA 8 with Soldier +2 DEX +1 CON;
        -- Ranger equipment A (Studded Leather, Scimitar, Shortsword, Longbow, 20 Arrows) and Soldier
        -- B (gold). Fighting Style Archery at 2; Hunter's Prey: Colossus Slayer; Defensive Tactics:
        -- Multiattack Defense.
        hunter = {
            species = "elf", lineage = "wood", background = "soldier", subclass = "hunter",
            abilities = { [1] = abilities(12, 17, 14, 10, 14, 8), [5] = abilities(12, 18, 14, 10, 15, 8),
                          [11] = abilities(12, 20, 14, 10, 15, 8), [20] = abilities(12, 21, 15, 10, 18, 8) },
            hp = { [1] = 12, [5] = 44, [11] = 92, [20] = 164 },
            ac = { [1] = 15, [5] = 16, [11] = 17, [20] = 17 }, -- Studded Leather 12 + DEX
            skills = { "perception", "stealth", "survival", "athletics", "intimidation", "insight" },
            weapons = { longbow = 1, scimitar = 1, shortsword = 1 },
            ammunition = { arrow = 20 },
            masteries = { [1] = { "longbow", "scimitar" }, [5] = { "longbow", "scimitar" },
                          [11] = { "longbow", "scimitar" }, [20] = { "longbow", "scimitar" } },
            prepared = { [1] = { "hunters_mark", "cure_wounds" }, [5] = RANGER_5, [11] = RANGER_5, [20] = RANGER_5 },
            feats = { savage_attacker = true },
            choices = { [1] = {}, [5] = { "fighting_style_archery", "colossus_slayer", ASI },
                        [11] = { "fighting_style_archery", "colossus_slayer", "multiattack_defense", ASI },
                        [20] = { "fighting_style_archery", "colossus_slayer", "multiattack_defense", ASI,
                                 "boon_of_combat_prowess" } },
        },
    },
    rogue = {
        -- Halfling Criminal, DEX 15 CON 14 WIS 13 INT 12 CHA 10 STR 8 with Criminal +2 DEX +1 CON;
        -- Alert. Rogue equipment A (Leather Armor, 2 Daggers, Shortsword, Shortbow, 20 Arrows) and
        -- Criminal A (2 Daggers). Rogue feat levels 4, 8, 10, 12, 16, 19.
        thief = {
            species = "halfling", background = "criminal", subclass = "thief",
            abilities = { [1] = abilities(8, 17, 15, 12, 13, 10), [5] = abilities(8, 18, 16, 12, 13, 10),
                          [11] = abilities(8, 20, 17, 12, 14, 10), [20] = abilities(8, 21, 18, 13, 16, 10) },
            hp = { [1] = 10, [5] = 43, [11] = 91, [20] = 183 },
            ac = { [1] = 14, [5] = 15, [11] = 16, [20] = 16 }, -- Leather Armor 11 + DEX
            skills = { "acrobatics", "deception", "investigation", "perception", "sleight_of_hand", "stealth" },
            weapons = { dagger = 4, shortsword = 1, shortbow = 1 },
            ammunition = { arrow = 20 },
            masteries = { [1] = { "shortsword", "shortbow" }, [5] = { "shortsword", "shortbow" },
                          [11] = { "shortsword", "shortbow" }, [20] = { "shortsword", "shortbow" } },
            feats = { alert = true },
            choices = { [1] = {}, [5] = { ASI }, [11] = { ASI }, [20] = { ASI, "boon_of_the_night_spirit" } },
        },
    },
    sorcerer = {
        -- Dragonborn (Red) Acolyte, CHA 15 CON 14 DEX 13 WIS 12 INT 10 STR 8 with Acolyte +2 CHA +1
        -- WIS; Magic Initiate (Cleric): Guidance, Resistance and Bless. Sorcerer equipment A (Spear,
        -- 2 Daggers). Draconic Resilience from 3: +1 HP per Sorcerer level, AC 10 + DEX + CHA.
        draconic = {
            species = "dragonborn", background = "acolyte", subclass = "draconic",
            abilities = { [1] = abilities(8, 13, 14, 10, 13, 17), [5] = abilities(8, 13, 14, 10, 13, 19),
                          [11] = abilities(8, 13, 15, 10, 13, 20), [20] = abilities(8, 14, 18, 10, 13, 21) },
            hp = { [1] = 8, [5] = 37, [11] = 79, [20] = 182 },
            ac = { [1] = 11, [5] = 15, [11] = 16, [20] = 17 },
            skills = { "arcana", "intimidation", "insight", "religion" },
            weapons = { spear = 1, dagger = 2 },
            cantrips = { "fire_bolt", "sorcerous_burst", "ray_of_frost", "shocking_grasp", "guidance", "resistance" },
            prepared = { [1] = { "magic_missile", "shield", "bless" }, [5] = SORCERER_5, [11] = SORCERER_11,
                         [20] = SORCERER_11 },
            feats = { magic_initiate = "cleric" },
            choices = { [1] = {}, [5] = { "quickened_spell", "twinned_spell", ASI },
                        [11] = { "quickened_spell", "twinned_spell", "careful_spell", "heightened_spell", ASI },
                        [20] = { "quickened_spell", "twinned_spell", "careful_spell", "heightened_spell",
                                 "empowered_spell", "distant_spell", ASI, "boon_of_spell_recall" } },
            params = { draconic_ancestry = { ancestry = "red" }, elemental_affinity = { type = "fire" } },
        },
    },
    warlock = {
        -- Tiefling (Infernal) Acolyte, CHA 15 CON 14 DEX 13 WIS 12 INT 10 STR 8 with Acolyte +2 CHA
        -- +1 WIS; Magic Initiate (Cleric): Guidance, Resistance and Bless. Warlock equipment A
        -- (Leather Armor, Sickle, 2 Daggers); Armor of Shadows (Mage Armor, 13 + DEX). Fiend Patron.
        fiend = {
            species = "tiefling", lineage = "infernal", background = "acolyte", subclass = "fiend",
            abilities = { [1] = abilities(8, 13, 14, 10, 13, 17), [5] = abilities(8, 13, 14, 10, 13, 19),
                          [11] = abilities(8, 13, 15, 10, 13, 20), [20] = abilities(8, 15, 17, 10, 13, 21) },
            hp = { [1] = 10, [5] = 38, [11] = 80, [20] = 163 },
            ac = { [1] = 14, [5] = 14, [11] = 14, [20] = 15 },
            skills = { "arcana", "deception", "insight", "religion" },
            weapons = { sickle = 1, dagger = 2 },
            cantrips = { "eldritch_blast", "chill_touch", "fire_bolt", "guidance", "resistance" },
            prepared = { [1] = { "bane", "bless" }, [5] = WARLOCK_5, [11] = WARLOCK_11, [20] = WARLOCK_11 },
            feats = { magic_initiate = "cleric" },
            choices = { [1] = { "armor_of_shadows" }, [5] = plus(INVOCATIONS_5, ASI), [11] = plus(INVOCATIONS_11, ASI),
                        [20] = plus(INVOCATIONS_11, "ascendant_step", "gift_of_the_depths", "witch_sight", ASI,
                                    "boon_of_dimensional_travel") },
            params = { fiendish_resilience = { damage_type = "cold" } },
        },
    },
    wizard = {
        -- Human Sage, Standard Array INT 15 DEX 14 CON 13 WIS 12 CHA 10 STR 8, Sage +2 INT +1 CON.
        evoker = {
            species = "human", background = "sage", subclass = "evoker",
            abilities = {
                abilities(8, 14, 14, 17, 12, 10), abilities(8, 14, 14, 17, 12, 10), abilities(8, 14, 14, 17, 12, 10),
                abilities(8, 14, 14, 19, 12, 10), abilities(8, 14, 14, 19, 12, 10),
                [11] = abilities(8, 14, 15, 20, 12, 10), [20] = abilities(8, 16, 16, 21, 13, 10),
            },
            hp = { 8, 14, 20, 26, 32, [11] = 68, [20] = 142 },
            ac = { 12, 12, 12, 12, 12, [11] = 12, [20] = 13 }, -- no armor: 10 + DEX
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
                [11] = WIZARD_HIGH, [20] = WIZARD_HIGH,
            },
            feats = {},
            choices = { [1] = {}, [2] = {}, [3] = {}, [4] = { ASI }, [5] = { ASI }, [11] = { ASI },
                        [20] = { ASI, "boon_of_spell_recall" } },
        },
    },
}

-- The build each class uses when an encounter names none (the Fighter, Cleric and Wizard keep the
-- old Rust hero profiles' names).
M.default_build = {
    barbarian = "berserker", bard = "lore", cleric = "life", druid = "land", fighter = "melee", monk = "open_hand",
    paladin = "devotion", ranger = "hunter", rogue = "thief", sorcerer = "draconic", warlock = "fiend",
    wizard = "evoker",
}

return M
