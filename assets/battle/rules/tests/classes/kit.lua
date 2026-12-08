-- Shared setup for the class tests (rules/tests/classes/*_test.lua): a character sheet of any SRD
-- class and level in the schema the table host writes (rules/sheet.lua reads it), and a battle
-- with that hero. The runner runs only *_test.lua files; this file is required by them.
--
--   local K = require("rules.tests.classes.kit")
--   K.start{ class = "rogue", level = 5, features = { "sneak_attack" }, monsters = { { id = "orc", kind = "goblin", col = 1, row = 0 } } }
--
-- Hero options: class (id), level, subclass (id; default the class's SRD subclass from level 3),
-- features (list of sheet feature ids; default every class and subclass feature up to the level),
-- abilities, ac, hp, speed, attacks (sheet attacks; default a shortsword and a shortbow),
-- skills / skill_proficiencies / expertise (sheet fields), saving_throws, id ("hero"), col, row.
-- Every die shows 10 at the start (initiative follows the bonuses and the input order).

local H = require("rules.tests.helper")
local classes = require("data.classes")
local common = require("data.classes.common")
local util = require("rules.util")

local K = {}

local NAMES = {
    barbarian = "Barbarian", bard = "Bard", cleric = "Cleric", druid = "Druid", fighter = "Fighter", monk = "Monk",
    paladin = "Paladin", ranger = "Ranger", rogue = "Rogue", sorcerer = "Sorcerer", warlock = "Warlock",
    wizard = "Wizard",
}

local DEFAULT_ABILITIES = { str = 10, dex = 16, con = 14, int = 10, wis = 12, cha = 10 }

-- Every class and subclass feature id of `class` up to `level`, sorted.
function K.feature_ids(class, level, subclass)
    local data = assert(classes[class], "unknown class " .. tostring(class))
    local ids = {}
    for id, gained in pairs(data.features) do
        if gained <= level then ids[#ids + 1] = id end
    end
    if subclass then
        for id, gained in pairs(data.subclass_features or {}) do
            if gained <= level then ids[#ids + 1] = id end
        end
    end
    table.sort(ids)
    return ids
end

local function weapon_attack(id, name, kind, bonus, damage, damage_type, ability)
    return { id = id, name = name, kind = kind, attack_bonus = bonus, damage = damage, damage_type = damage_type,
        ability = ability }
end

-- A sheet attack: K.attack("rapier", "melee", 5, "1d8+3", "piercing").
function K.attack(id, kind, bonus, damage, damage_type, ability)
    return weapon_attack(id, id, kind, bonus, damage, damage_type, ability or "dex")
end

--- A character sheet for `opts` (see the header).
function K.sheet(opts)
    local class = opts.class or "rogue"
    local level = opts.level or 1
    local data = assert(classes[class], "unknown class " .. tostring(class))
    local subclass = opts.subclass
    if subclass == nil and level >= 3 then subclass = data.subclass.id end
    local proficiency = common.proficiency[level]
    local abilities = util.copy(opts.abilities or DEFAULT_ABILITIES)
    local modifiers, saves = {}, {}
    for _, ability in ipairs(util.ABILITIES) do
        modifiers[ability] = util.modifier(abilities[ability])
        saves[ability] = modifiers[ability] + (util.contains(data.saves, ability) and proficiency or 0)
    end
    for ability, value in pairs(opts.saving_throws or {}) do saves[ability] = value end
    local dex = modifiers.dex
    local features = {}
    for _, id in ipairs(opts.features or K.feature_ids(class, level, subclass)) do
        features[id] = "test"
    end
    return {
        id = opts.id or "hero", name = opts.name or opts.id or "Hero", class = NAMES[class], subclass = subclass,
        level = level, size = opts.size or "medium", species = opts.species,
        armor_class = { value = opts.ac or 14 }, hit_points = { maximum = opts.hp or 8 * level },
        speed_feet = opts.speed or 30, proficiency_bonus = proficiency,
        ability_scores = abilities, ability_modifiers = modifiers, saving_throws = saves,
        initiative_modifier = { value = opts.initiative or dex },
        skills = opts.skills or { stealth = dex + proficiency, acrobatics = dex, athletics = modifiers.str },
        skill_proficiencies = opts.skill_proficiencies or { stealth = "class" },
        expertise = opts.expertise or {},
        attacks = opts.attacks or {
            K.attack("shortsword", "melee", dex + proficiency, "1d6+" .. dex, "piercing"),
            K.attack("shortbow", "ranged", dex + proficiency, "1d6+" .. dex, "piercing"),
        },
        class_features = features,
        species_traits = opts.species_traits or {},
        limited_uses = opts.limited_uses or {},
        weapon_masteries = opts.weapon_masteries or {},
        critical_range = opts.critical_range or { 20 },
        spellcasting = opts.spellcasting,
    }
end

--- Start a battle: the hero from `opts` (see K.sheet) at opts.col/opts.row (default 0, 0), plus
--- opts.allies (more sheets: { sheet options..., col, row }) and opts.monsters ({ id, kind, col, row }).
function K.start(opts)
    local heroes = { { sheet = K.sheet(opts), id = opts.id or "hero", col = opts.col or 0, row = opts.row or 0 } }
    for _, ally in ipairs(opts.allies or {}) do
        heroes[#heroes + 1] = { sheet = K.sheet(ally), id = ally.id, col = ally.col, row = ally.row }
    end
    H.start({ heroes = heroes, monsters = opts.monsters or {}, lighting = opts.lighting })
end

return K
