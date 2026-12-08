-- Stat blocks in use (the Stats component): built from data/monsters.lua and data/heroes.lua,
-- plus the numbers derived from them (save and check bonuses, attack entries).

local util = require("rules.util")
local weapons = require("data.weapons")
local training = require("data.training")
local monsters = require("data.monsters")
local heroes = require("data.heroes")

local M = {}

M.SKILL_ABILITY = {
    athletics = "str", acrobatics = "dex", sleight_of_hand = "dex", stealth = "dex",
    arcana = "int", history = "int", investigation = "int", nature = "int", religion = "int",
    animal_handling = "wis", insight = "wis", medicine = "wis", perception = "wis", survival = "wis",
    deception = "cha", intimidation = "cha", performance = "cha", persuasion = "cha",
}

local function defenses_of(source)
    local d = source or {}
    return {
        resistances = util.copy(d.resistances or {}),
        immunities = util.copy(d.immunities or {}),
        vulnerabilities = util.copy(d.vulnerabilities or {}),
        condition_immunities = util.copy(d.condition_immunities or {}),
    }
end

-- Display fields every attack entry carries for the page and the tactics (planning/battle-lua.md).
local function describe(entry)
    local first = entry.damage[1]
    if first then
        entry.damage_type = first.type
        local count = first.dice and first.dice[1] or 0
        local sides = first.dice and first.dice[2] or 0
        entry.damage_text = util.dice_text(count, sides, first.bonus)
        local average = 0
        for _, part in ipairs(entry.damage) do
            if not part.requires then
                average = average + util.average(part.dice and part.dice[1] or 0, part.dice and part.dice[2] or 0, part.bonus)
            end
        end
        entry.damage_avg = average
    end
    return entry
end
M.describe = describe

local function monster_attack(source, multiattack)
    local entry = util.copy(source)
    local weapon = entry.weapon and weapons[entry.weapon]
    entry.melee = entry.melee or false
    entry.ranged = entry.ranged or false
    entry.reach = entry.reach or (entry.melee and 5 or nil)
    entry.natural = weapon == nil
    if weapon then
        entry.light = weapon.properties.light or false
        entry.heavy = weapon.properties.heavy or false
        entry.thrown = weapon.properties.thrown or false
        entry.two_handed = weapon.properties.two_handed or false
    end
    entry.in_multiattack = multiattack ~= nil and util.contains(multiattack.attacks, entry.id)
    entry.replaces_one = multiattack ~= nil and util.contains(multiattack.replace_one, entry.id)
    return describe(entry)
end

function M.unarmed_strike(abilities, proficiency)
    local str = util.modifier(abilities.str)
    -- Unarmed Strike (SRD p. 190): STR + PB to hit, 1 + STR Bludgeoning damage.
    return describe({
        id = "unarmed_strike", name = "Unarmed Strike", melee = true, ranged = false, reach = 5,
        to_hit = str + proficiency, ability = "str", natural = true,
        damage = { { dice = { 0, 0 }, bonus = math.max(0, 1 + str), type = "bludgeoning" } },
    })
end

function M.monster(kind)
    local source = monsters[kind]
    assert(source, "unknown monster kind " .. tostring(kind))
    local proficiency = util.proficiency_for_cr(source.cr)
    -- A stat block lists only the skills the monster is proficient in.
    local listed_skills = {}
    for skill in pairs(source.skills or {}) do listed_skills[#listed_skills + 1] = skill end
    table.sort(listed_skills)
    local stats = {
        source = "monster", ref = kind, name = source.name, page = source.page,
        size = source.size, creature_type = source.creature_type, cr = source.cr, xp = source.xp,
        proficiency = proficiency, ac = source.ac, base_ac = source.ac, speed = source.speed, climb = source.climb,
        initiative = source.initiative, abilities = util.copy(source.abilities), saves = util.copy(source.saves),
        skills = util.copy(source.skills or {}), skill_proficiencies = listed_skills,
        senses = util.copy(source.senses or {}),
        defenses = defenses_of(source.defenses), traits = util.copy(source.traits or {}),
        bonus_actions = util.copy(source.bonus_actions or {}), multiattack = util.copy(source.multiattack),
        shield = source.gear and source.gear.shield or false,
        -- Stat-block traits are features too (rules/features/monsters.lua): a trait the core reads
        -- itself (Pack Tactics, Undead Fortitude, ...) has no feature definition, so it runs once.
        attacks = {}, features = util.copy(source.traits or {}),
    }
    for _, attack in ipairs(source.attacks) do
        stats.attacks[#stats.attacks + 1] = monster_attack(attack, source.multiattack)
    end
    stats.attacks[#stats.attacks + 1] = M.unarmed_strike(stats.abilities, proficiency)
    require("rules.features").build(stats)
    return stats
end

-- Whether a hero of `class` is proficient with weapon `id` (data/training.lua): its category, or
-- its category with one of the listed properties.
function M.weapon_proficient(class, id)
    local weapon = weapons[id]
    for _, entry in ipairs(training[class] or {}) do
        if entry == weapon.category then return true end
        if type(entry) == "table" and entry.category == weapon.category then
            for _, property in ipairs(entry.properties) do
                if weapon.properties[property] then return true end
            end
        end
    end
    return false
end

-- The attack entry for a hero's weapon (Attack action, SRD pp. 89-91, 177). The Proficiency Bonus
-- is added only for a weapon the class is proficient with (Weapon Proficiency, p. 89).
local function hero_weapon_attack(id, abilities, proficiency, masteries, shield, class)
    local weapon = assert(weapons[id], "unknown weapon " .. tostring(id))
    local props = weapon.properties
    local str, dex = util.modifier(abilities.str), util.modifier(abilities.dex)
    local ability = "str"
    if weapon.kind == "ranged" then ability = "dex" end
    if props.finesse and dex > str then ability = "dex" end
    local mod = ability == "dex" and dex or str
    local dice = weapon.dice
    local two_hands = false
    -- A Versatile weapon held in two hands deals its larger die in melee (p. 89); a hero without
    -- a shield wields it two-handed.
    if props.versatile and not shield then dice = weapon.versatile; two_hands = true end
    local entry = {
        id = id, name = id, weapon = id, ability = ability,
        melee = weapon.kind == "melee", ranged = weapon.kind == "ranged" or props.thrown or false,
        reach = weapon.kind == "melee" and (props.reach and 10 or 5) or nil,
        range = util.copy(weapon.range),
        to_hit = mod + (M.weapon_proficient(class, id) and proficiency or 0),
        damage = { { dice = { dice[1], dice[2] }, bonus = mod + (weapon.flat_damage or 0), type = weapon.damage_type } },
        thrown = props.thrown or false, light = props.light or false, heavy = props.heavy or false,
        finesse = props.finesse or false, two_handed = props.two_handed or false, two_hands = two_hands,
        loading = props.loading or false,
        ammunition = weapon.ammunition, natural = false,
        mastery = util.contains(masteries, id) and weapon.mastery or nil,
    }
    if weapon.kind == "melee" and props.thrown then
        entry.thrown_damage = { { dice = { weapon.dice[1], weapon.dice[2] }, bonus = mod, type = weapon.damage_type } }
    end
    return describe(entry)
end

function M.hero(class, build_id, level)
    local class_data = assert(heroes.classes[class], "unknown class " .. tostring(class))
    build_id = build_id or heroes.default_build[class]
    local build = assert(heroes.builds[class] and heroes.builds[class][build_id],
        "unknown build " .. tostring(class) .. "/" .. tostring(build_id))
    assert(math.type(level) == "integer" and level >= 1 and level <= 5, "hero level must be 1 to 5")
    local species = assert(heroes.species[build.species], "unknown species " .. tostring(build.species))
    local abilities = util.copy(build.abilities[level])
    local proficiency = heroes.proficiency[level]
    local saves, skills = {}, {}
    for _, ability in ipairs(util.ABILITIES) do
        saves[ability] = util.modifier(abilities[ability]) + (util.contains(class_data.saves, ability) and proficiency or 0)
    end
    for _, skill in ipairs(build.skills or {}) do
        skills[skill] = util.modifier(abilities[M.SKILL_ABILITY[skill]]) + proficiency
    end
    local feats = build.feats or {}
    local masteries = build.masteries and build.masteries[level] or {}
    local stats = {
        source = "hero", class = class, build = build_id, level = level, subclass = build.subclass,
        species = build.species, size = species.size, creature_type = "humanoid",
        proficiency = proficiency, ac = build.ac[level], base_ac = build.ac[level], speed = species.speed,
        initiative = util.modifier(abilities.dex), abilities = abilities, saves = saves, skills = skills,
        skill_proficiencies = util.copy(build.skills or {}), bonus_actions = {},
        senses = { darkvision = species.darkvision }, shield = build.shield or false,
        defenses = defenses_of({ resistances = species.resistances }),
        save_advantage_against = util.copy(species.save_advantage_against or {}),
        traits = {}, attacks = {}, masteries = util.copy(masteries), features = {},
    }
    local weapon_ids = {}
    for id in pairs(build.weapons or {}) do weapon_ids[#weapon_ids + 1] = id end
    table.sort(weapon_ids)
    for _, id in ipairs(weapon_ids) do
        stats.attacks[#stats.attacks + 1] = hero_weapon_attack(id, abilities, proficiency, masteries, stats.shield, class)
    end
    stats.attacks[#stats.attacks + 1] = M.unarmed_strike(abilities, proficiency)

    -- Stats.features: feature id = true or its parameters (rules/features/init.lua).
    local f = stats.features
    if feats.savage_attacker then f.savage_attacker = true end
    if feats.fighting_style then f["fighting_style_" .. feats.fighting_style] = true end
    if class == "fighter" then
        f.second_wind = { uses = class_data.second_wind[level] }
        if class_data.attacks_per_action[level] > 1 then
            f.extra_attack = { attacks = class_data.attacks_per_action[level] }
        end
        if class_data.action_surge[level] > 0 then f.action_surge = { uses = class_data.action_surge[level] } end
        if level >= class_data.tactical_shift_level then f.tactical_shift = true end
        if build.subclass == "champion" and level >= class_data.champion.level then
            f.improved_critical = { range = class_data.champion.critical_range }
            f.remarkable_athlete = true
        end
    end
    if class_data.spellcasting then
        local ability = class_data.spellcasting
        local mod = util.modifier(abilities[ability])
        stats.spellcasting = {
            ability = ability, modifier = mod, attack = mod + proficiency, dc = 8 + mod + proficiency,
            cantrips = util.copy(build.cantrips or {}), prepared = util.copy(build.prepared[level] or {}),
            slots_max = util.copy(class_data.slots and class_data.slots[level] or {}),
            pact = M.pact_slots(class, level),
        }
        -- Pact Magic slots are the `pact_magic` pool, not ordinary spell slots (p. 71).
        if stats.spellcasting.pact then stats.spellcasting.slots_max = {} end
    end
    if class == "cleric" then
        f.channel_divinity = class_data.channel_divinity[level] > 0
        f.disciple_of_life = build.subclass == "life" and level >= class_data.life_domain.level
    end
    if class == "wizard" then
        f.potent_cantrip = build.subclass == "evoker" and level >= 3
    end
    require("rules.features").build(stats)
    return stats, build, class_data
end

-- What a combatant starts a fight with (all rested): Resources.uses (feature uses, as
-- { left, max, recharge }), spell slots, ammunition pieces and thrown weapons carried.
function M.starting_resources(stats, build, class_data, source)
    local features = require("rules.features")
    local out = { uses = features.starting_uses(stats, {}), slots = {}, ammunition = {}, thrown = {} }
    local pact = stats.spellcasting and stats.spellcasting.pact
    if pact then out.uses.pact_magic = features.use_record(pact.count, "short") end
    if stats.source == "monster" then
        for piece, count in pairs(source.ammunition or {}) do out.ammunition[piece] = count end
        for _, attack in ipairs(stats.attacks) do
            if attack.count then out.thrown[attack.id] = attack.count end
        end
        return out
    end
    for piece, count in pairs(build.ammunition or {}) do out.ammunition[piece] = count end
    for id, count in pairs(build.weapons or {}) do
        if weapons[id].properties.thrown then out.thrown[id] = count end
    end
    local level = stats.level
    if class_data.channel_divinity and class_data.channel_divinity[level] > 0 then
        out.uses.channel_divinity = features.use_record(class_data.channel_divinity[level], "short")
    end
    if stats.spellcasting then
        for index, count in ipairs(stats.spellcasting.slots_max) do out.slots[index] = count end
    end
    return out
end

-- Pact Magic (Warlock, p. 71): { count, level } of a class's pact slots at `level`, or nil for a
-- class without them (data/classes/<class>.lua `columns.pact_slots`, entries { count, level }).
function M.pact_slots(class, level)
    local ok, class_data = pcall(require, "data.classes." .. class)
    local column = ok and type(class_data) == "table" and class_data.columns and class_data.columns.pact_slots
    local entry = column and column[level]
    if not entry then return nil end
    return { count = entry[1], level = entry[2] }
end

function M.attack(stats, id)
    for _, attack in ipairs(stats.attacks) do
        if attack.id == id then return attack end
    end
    return nil
end

function M.ability_modifier(stats, ability)
    return util.modifier(stats.abilities[ability])
end

-- Check bonus for a skill (or a plain ability when `skill` is nil).
function M.check_bonus(stats, ability, skill)
    if skill and stats.skills[skill] then return stats.skills[skill] end
    return util.modifier(stats.abilities[ability])
end

return M
