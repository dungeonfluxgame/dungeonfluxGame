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

-- A stat block's Spellcasting (SRD 5.2.1 p. 254: at will and X/Day each, no slots) as
-- Stats.spellcasting: { ability, modifier, attack, dc, cantrips, prepared, at_will, by_spell,
-- slots_max = {}, per_day = { [pool] = uses }, missing }. Each spell has a by_spell entry with the block's attack, DC and modifier
-- (the DC and attack are 8 + mod + PB and mod + PB when the block gives none) and `at_will = true`
-- or `free_use = "spell_<id>"` (one X/Day pool per spell, built by M.starting_resources); a spell
-- entry `{ id, level }` is cast at that level (`by_spell[id].level`). Spells with no data are listed
-- in `missing` and not offered.
function M.innate_casting(source, abilities, proficiency)
    local block = source.spellcasting
    if not block then return nil end
    local spell_data = require("data.spells")
    local mod = util.modifier(abilities[block.ability])
    local casting = {
        ability = block.ability, modifier = mod, attack = block.attack or (mod + proficiency),
        dc = block.dc or (8 + mod + proficiency), cantrips = {}, prepared = {}, at_will = {}, by_spell = {},
        slots_max = {}, missing = {}, per_day = {},
    }
    local function add(entry, fields)
        local id = type(entry) == "table" and entry.id or entry
        if not spell_data[id] then
            casting.missing[#casting.missing + 1] = id
            return
        end
        local own = { ability = casting.ability, modifier = mod, attack = casting.attack, dc = casting.dc,
            level = type(entry) == "table" and entry.level or nil }
        for key, value in pairs(fields) do own[key] = value end
        casting.by_spell[id] = own
        local list = spell_data[id].level == 0 and casting.cantrips or casting.prepared
        list[#list + 1] = id
    end
    for _, entry in ipairs(block.at_will or {}) do
        add(entry, { at_will = true })
        casting.at_will[#casting.at_will + 1] = type(entry) == "table" and entry.id or entry
    end
    for _, group in ipairs(block.per_day or {}) do
        for _, entry in ipairs(group.spells) do
            local id = type(entry) == "table" and entry.id or entry
            add(entry, { free_use = "spell_" .. id })
            casting.per_day["spell_" .. id] = group.uses
        end
    end
    return casting
end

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

--- The Stats of the stat block `kind` of data/monsters.lua, or of `source` (a stat block the caller
--- built: a summon at its slot level) recorded under `kind`.
function M.monster(kind, source)
    source = source or monsters[kind]
    assert(source, "unknown monster kind " .. tostring(kind))
    -- A stat-block action with fields the core doesn't run is a data failure, never run silently.
    require("rules.monster_actions").report_unknown(kind, source)
    local proficiency = util.proficiency_for_cr(source.cr)
    -- A stat block lists only the skills the monster is proficient in.
    local listed_skills = {}
    for skill in pairs(source.skills or {}) do listed_skills[#listed_skills + 1] = skill end
    table.sort(listed_skills)
    local stats = {
        source = "monster", ref = kind, name = source.name, page = source.page,
        body = source.body,
        size = source.size, creature_type = source.creature_type, cr = source.cr, xp = source.xp,
        proficiency = proficiency, ac = source.ac, base_ac = source.ac, speed = source.speed, climb = source.climb,
        fly = source.fly, swim = source.swim, burrow = source.burrow, hover = source.hover or nil,
        initiative = source.initiative, abilities = util.copy(source.abilities), saves = util.copy(source.saves),
        skills = util.copy(source.skills or {}), skill_proficiencies = listed_skills,
        senses = util.copy(source.senses or {}),
        defenses = defenses_of(source.defenses), traits = util.copy(source.traits or {}),
        bonus_actions = util.copy(source.bonus_actions or {}), multiattack = util.copy(source.multiattack),
        shield = source.gear and source.gear.shield or false,
        armor = source.gear and source.gear.armor or false,
        -- Stat-block traits and reactions are features too (rules/features/monsters.lua): a trait the
        -- core reads itself (Pack Tactics, Undead Fortitude, ...) has no feature definition, so it
        -- runs once.
        attacks = {}, features = util.copy(source.traits or {}), actions = util.copy(source.actions or {}),
        legendary = util.copy(source.legendary),
    }
    stats.spellcasting = M.innate_casting(source, stats.abilities, proficiency)
    for id, params in pairs(source.reactions or {}) do stats.features[id] = util.copy(params) end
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

-- Stats.features from feature ids (a sheet's class features and species traits, or a build's
-- class and subclass features, species traits, feats and choices): every id a feature module
-- defines (rules/features/) is set to `params[id]`, else true. Returns the ids in the battle
-- (defined, or one the core reads from the stats itself: `read[id]`) and those not, both sorted.
function M.set_features(stats, ids, params, read)
    local features = require("rules.features")
    local sorted, seen = {}, {}
    for _, id in ipairs(ids) do
        if not seen[id] then seen[id] = true; sorted[#sorted + 1] = id end
    end
    table.sort(sorted)
    local in_battle, not_in_battle = {}, {}
    for _, id in ipairs(sorted) do
        local defined = features.get(id) ~= nil
        if defined then
            local value = (params or {})[id]
            if value == nil then value = true end
            stats.features[id] = value
        end
        local list = (defined or (read or {})[id]) and in_battle or not_in_battle
        list[#list + 1] = id
    end
    return in_battle, not_in_battle
end

-- The feature ids of a build at `level`: class features gained by then (data/classes/<class>.lua
-- `features`), the subclass's when the build has the class's subclass, species traits by level,
-- the build's feats (Fighting Style `x` as `fighting_style_x`) and its choices at that level.
local function build_feature_ids(class, build, species, level)
    local ids = {}
    local class_data = require("data.classes")[class]
    local function gained(table_of)
        for id, at in pairs(table_of or {}) do
            if at <= level then ids[#ids + 1] = id end
        end
    end
    gained(class_data.features)
    if class_data.subclass and build.subclass == class_data.subclass.id then gained(class_data.subclass_features) end
    gained(species.traits)
    for feat, value in pairs(build.feats or {}) do
        if feat == "fighting_style" then
            ids[#ids + 1] = "fighting_style_" .. value
        elseif value then
            ids[#ids + 1] = feat
        end
    end
    for _, id in ipairs(build.choices and build.choices[level] or {}) do ids[#ids + 1] = id end
    return ids
end

-- Derive free hands from equipped non-natural weapons and shield state (SRD 5.2.1 pp. 89, 103).
-- Two-handed weapons require both hands only while attacking (p. 91), so without a shield a hero
-- carrying weapons has 1 free hand; with both a weapon and a shield, both hands are occupied (0
-- free hands). Unarmed with a shield has 1 free hand; unarmed without a shield has 2.
function M.derive_free_hands(attacks, shield)
    local has_weapon = false
    for _, entry in ipairs(attacks or {}) do
        if not entry.natural then
            has_weapon = true
            break
        end
    end
    if shield then
        return has_weapon and 0 or 1
    end
    return has_weapon and 1 or 2
end

-- An encounter can issue a different kit to a class build. Work on a
-- private copy before deriving attacks, masteries and starting resources.
local function equipped(build, class, level, kit)
    local out = util.copy(build)
    out.weapons, out.ammunition = {}, {}
    local training_count = #(build.masteries and build.masteries[level] or {})
    local trained = {}
    for _, id in ipairs(kit) do
        local weapon = assert(weapons[id], "unknown weapon " .. id)
        assert(M.weapon_proficient(class, id), class .. " lacks training for " .. id)
        assert(not (build.shield and weapon.properties.two_handed), id .. " requires two hands")
        out.weapons[id] = weapon.properties.thrown and 6 or 1
        if weapon.ammunition then out.ammunition[weapon.ammunition] = 20 end
        if #trained < training_count then trained[#trained + 1] = id end
    end
    if training_count > 0 then out.masteries[level] = trained end
    return out
end

function M.hero(class, build_id, level, kit)
    local class_data = assert(heroes.classes[class], "unknown class " .. tostring(class))
    build_id = build_id or heroes.default_build[class]
    local build = assert(heroes.builds[class] and heroes.builds[class][build_id],
        "unknown build " .. tostring(class) .. "/" .. tostring(build_id))
    assert(math.type(level) == "integer" and level >= 1 and level <= 20, "hero level must be 1 to 20")
    if not build.abilities[level] then
        error("no " .. class .. "/" .. build_id .. " sheet at level " .. level, 2)
    end
    if kit then build = equipped(build, class, level, kit) end
    local species = assert(heroes.species[build.species], "unknown species " .. tostring(build.species))
    -- Elven or Gnomish Lineage (speed, darkvision) or Fiendish Legacy (resistances), p. 84-86.
    local lineage = build.lineage
        and ((species.lineages or {})[build.lineage] or (species.legacies or {})[build.lineage])
    assert(build.lineage == nil or lineage, "unknown lineage " .. tostring(build.lineage))
    lineage = lineage or {}
    local resistances = util.copy(species.resistances or {})
    for _, damage_type in ipairs(lineage.resistances or {}) do resistances[#resistances + 1] = damage_type end
    local abilities = util.copy(build.abilities[level])
    local proficiency = heroes.proficiency[level]
    local saves, skills = {}, {}
    for _, ability in ipairs(util.ABILITIES) do
        saves[ability] = util.modifier(abilities[ability]) + (util.contains(class_data.saves, ability) and proficiency or 0)
    end
    for _, skill in ipairs(build.skills or {}) do
        skills[skill] = util.modifier(abilities[M.SKILL_ABILITY[skill]]) + proficiency
    end
    local masteries = build.masteries and build.masteries[level] or {}
    local stats = {
        source = "hero", class = class, build = build_id, level = level, subclass = build.subclass,
        species = build.species, size = species.size, creature_type = "humanoid",
        proficiency = proficiency, ac = build.ac[level], base_ac = build.ac[level],
        speed = lineage.speed or species.speed,
        initiative = util.modifier(abilities.dex), abilities = abilities, saves = saves, skills = skills,
        skill_proficiencies = util.copy(build.skills or {}), bonus_actions = {},
        senses = { darkvision = lineage.darkvision or species.darkvision }, shield = build.shield or false,
        armor = build.armor or false,
        defenses = defenses_of({ resistances = resistances }),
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
    stats.free_hands = M.derive_free_hands(stats.attacks, stats.shield)
    stats.material_components = {}

    if class_data.spellcasting then
        local ability = class_data.spellcasting
        local mod = util.modifier(abilities[ability])
        stats.focus = true
        stats.spellcasting = {
            ability = ability, modifier = mod, attack = mod + proficiency, dc = 8 + mod + proficiency,
            cantrips = util.copy(build.cantrips or {}),
            prepared = util.copy(build.prepared and build.prepared[level] or {}),
            slots_max = util.copy(class_data.slots and class_data.slots[level] or {}),
            pact = M.pact_slots(class, level),
            enforce_materials = true,
        }
        -- Pact Magic slots are the `pact_magic` pool, not ordinary spell slots (p. 71).
        if stats.spellcasting.pact then stats.spellcasting.slots_max = {} end
    end
    -- Stats.features: feature id = true or the build's parameters for it (rules/features/init.lua).
    M.set_features(stats, build_feature_ids(class, build, species, level), build.params)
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
        -- Recharge and X/Day actions (rules/monster_actions.lua); Legendary Action uses, more in
        -- its lair (rules/legendary.lua).
        for _, entry in ipairs(stats.actions or {}) do
            out.uses[entry.id] = out.uses[entry.id] or require("rules.monster_actions").use_record(entry)
        end
        -- One pool per X/Day spell (Spellcasting, p. 254), regained on a Long Rest.
        for pool, uses in pairs(stats.spellcasting and stats.spellcasting.per_day or {}) do
            out.uses[pool] = features.use_record(uses, "long")
        end
        local legendary = stats.legendary
        if legendary then
            local count = stats.in_lair and legendary.uses_in_lair or legendary.uses
            out.uses.legendary_actions = features.use_record(count, "turn")
        end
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
