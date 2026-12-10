-- A hero built from the game's character sheet (B's `battle.party` resource holds the sheets).
-- The sheet's own numbers are used as they are: Armor Class, Hit Point maximum, Speed, size,
-- ability scores, Proficiency Bonus, save and skill bonuses, initiative, attack bonus and damage of
-- each attack, darkvision, limited uses, spell attack and save DC, slots and prepared spells. The
-- rules add only what the sheet names by id: weapon properties from data/weapons.lua, class
-- features defined in rules/features/, species defenses from heroes.species, and the battle
-- version of each prepared spell from data/spells.lua.
--
-- Disclosed: a sheet lists ammunition and thrown pieces only as equipment text, so a sheet hero's
-- ammunition and thrown weapons are not counted. Origin feats are text too, so none of them is
-- applied beyond the numbers the sheet already shows (Alert's initiative is in the sheet's
-- initiative). Spells the battle rules don't model (Light, Mending, Thaumaturgy and other
-- utility spells) are listed in `spellcasting.not_in_battle`.

local util = require("rules.util")
local stats_mod = require("rules.stats")
local weapons = require("data.weapons")
local heroes = require("data.heroes")
local spell_data = require("data.spells")
local features = require("rules.features")
local armor = require("data.armor")

local M = {}

local SIZES = { tiny = true, small = true, medium = true, large = true, huge = true, gargantuan = true }
local ATTACK_KINDS = { melee = true, ranged = true, melee_or_thrown = true }
local DAMAGE_TYPES = {
    acid = true,
    bludgeoning = true,
    cold = true,
    fire = true,
    force = true,
    lightning = true,
    necrotic = true,
    piercing = true,
    poison = true,
    psychic = true,
    radiant = true,
    slashing = true,
    thunder = true,
}

-- A sheet id ("guiding-bolt", "light-crossbow") as a rules id ("guiding_bolt").
local function rules_id(id)
    return (id:gsub("-", "_"))
end

-- Damage notation of a sheet ("1d6+3", "1d4-1", "2d6", "1"): count, sides, bonus.
local function parse_damage(text)
    if type(text) ~= "string" then return nil end
    local count, sides, rest = text:match("^(%d+)d(%d+)(.*)$")
    if not count then
        local flat = text:match("^(%d+)$")
        if flat then return 0, 0, tonumber(flat) end
        return nil
    end
    local bonus = 0
    if rest ~= "" then
        local sign, number = rest:match("^([%+%-])(%d+)$")
        if not sign then return nil end
        bonus = tonumber(number) * (sign == "-" and -1 or 1)
    end
    return tonumber(count), tonumber(sides), bonus
end

local function integer(value) return math.type(value) == "integer" end

local function attack_entry(sheet_attack, masteries)
    if type(sheet_attack.id) ~= "string" or not ATTACK_KINDS[sheet_attack.kind] then return nil, "sheet_attack" end
    if not integer(sheet_attack.attack_bonus) or type(sheet_attack.damage_type) ~= "string" then
        return nil, "sheet_attack_" .. sheet_attack.id
    end
    local damage_type = sheet_attack.damage_type:lower()
    if not DAMAGE_TYPES[damage_type] then
        return nil, "sheet_attack_damage_type_" .. sheet_attack.id
    end
    local count, sides, bonus = parse_damage(sheet_attack.damage)
    if not count then return nil, "sheet_attack_damage_" .. sheet_attack.id end
    local id = rules_id(sheet_attack.id)
    local weapon = weapons[id]
    local kind = sheet_attack.kind
    local props = weapon and weapon.properties or {}
    local melee, ranged = kind ~= "ranged", kind ~= "melee"
    local range = weapon and util.copy(weapon.range) or nil
    if ranged and not range then return nil, "sheet_attack_range_" .. sheet_attack.id end
    local parts = { { dice = { count, sides }, bonus = bonus, type = damage_type } }
    local entry = {
        id = id, name = sheet_attack.name or id, weapon = weapon and id or nil, ability = sheet_attack.ability,
        melee = melee, ranged = ranged, reach = melee and (props.reach and 10 or 5) or nil, range = range,
        to_hit = sheet_attack.attack_bonus, damage = parts,
        thrown = kind == "melee_or_thrown", light = props.light or false, heavy = props.heavy or false,
        finesse = props.finesse or false, two_handed = props.two_handed or false, loading = props.loading or false,
        ammunition = weapon and weapon.ammunition or nil,
        natural = weapon == nil,
        mastery = (weapon and masteries[id]) and weapon.mastery or nil,
    }
    if kind == "melee_or_thrown" then entry.thrown_damage = util.copy(parts) end
    return stats_mod.describe(entry)
end

-- The spell attack and save DC of one prepared spell: the sheet's own numbers for its main
-- spellcasting ability; 8 + modifier + PB for a spell cast with another ability (Magic Initiate).
local function casting_numbers(sheet, ability)
    local casting = sheet.spellcasting
    local modifier = sheet.ability_modifiers[ability]
    if ability == casting.ability then
        return { ability = ability, modifier = modifier, attack = casting.attack_bonus, dc = casting.save_dc }
    end
    local proficiency = sheet.proficiency_bonus
    return { ability = ability, modifier = modifier, attack = modifier + proficiency, dc = 8 + modifier + proficiency }
end

local function spellcasting_of(sheet, class_id)
    local casting = sheet.spellcasting
    if type(casting) ~= "table" then return nil end
    if not integer(sheet.ability_modifiers[casting.ability]) or not integer(casting.attack_bonus)
        or not integer(casting.save_dc) then
        return nil, "sheet_spellcasting"
    end
    local out = casting_numbers(sheet, casting.ability)
    out.cantrips, out.prepared, out.slots_max, out.by_spell, out.not_in_battle = {}, {}, {}, {}, {}
    out.enforce_materials = true
    local top = 0
    for _, slot in ipairs(casting.slots or {}) do
        if not integer(slot.level) or not integer(slot.count) or slot.level < 1 then return nil, "sheet_slots" end
        out.slots_max[slot.level] = slot.count
        top = math.max(top, slot.level)
    end
    for level = 1, top do out.slots_max[level] = out.slots_max[level] or 0 end
    -- Pact Magic (p. 71): the sheet's slots are the pact slots, spent from the `pact_magic` pool.
    if stats_mod.pact_slots(class_id, sheet.level) and top > 0 then
        out.pact = { count = out.slots_max[top], level = top }
        out.slots_max = {}
    end
    for _, entry in ipairs(casting.spells or {}) do
        if type(entry.id) ~= "string" then return nil, "sheet_spell" end
        local id = rules_id(entry.id)
        local spell = spell_data[id]
        if entry.prepared == false then
            -- Not prepared today: not castable.
        elseif not spell then
            if not util.contains(out.not_in_battle, id) then out.not_in_battle[#out.not_in_battle + 1] = id end
        else
            local ability = entry.ability or casting.ability
            if not integer(sheet.ability_modifiers[ability]) then return nil, "sheet_spell_ability_" .. id end
            local numbers = casting_numbers(sheet, ability)
            local known = out.by_spell[id]
            -- The same spell from two sources: cast it with the better ability; a free cast of either
            -- source stays available.
            if known and known.attack >= numbers.attack then numbers = known end
            numbers.free_use = entry.free_use or (known and known.free_use) or nil
            out.by_spell[id] = numbers
            local list = spell.level == 0 and out.cantrips or out.prepared
            if not util.contains(list, id) then list[#list + 1] = id end
        end
    end
    table.sort(out.not_in_battle)
    return out
end

-- Species defenses: Dwarven Resilience (p. 84); a Tiefling's Fiendish Legacy (p. 86), told apart by
-- the legacy cantrip the sheet's species spells name.
local function species_defenses(sheet, species_id)
    local species = heroes.species[species_id]
    local resistances, advantage = {}, {}
    if not species then return resistances, advantage end
    local traits = sheet.species_traits or {}
    if traits.damage_resistance ~= nil then
        for _, damage_type in ipairs(species.resistances or {}) do resistances[#resistances + 1] = damage_type end
        for _, legacy in pairs(species.legacies or {}) do
            for _, entry in ipairs(sheet.spellcasting and sheet.spellcasting.spells or {}) do
                if entry.source == "species" and type(entry.id) == "string" and rules_id(entry.id) == legacy.cantrip then
                    for _, damage_type in ipairs(legacy.resistances) do resistances[#resistances + 1] = damage_type end
                end
            end
        end
    end
    for _, condition in ipairs(species.save_advantage_against or {}) do advantage[#advantage + 1] = condition end
    table.sort(resistances)
    return resistances, advantage
end

local AMMO_EQUIPMENT_KINDS = {
    arrow = "arrow", arrows = "arrow",
    bolt = "bolt", bolts = "bolt",
    ["crossbow bolt"] = "bolt", ["crossbow bolts"] = "bolt",
    bullet = "bullet", bullets = "bullet",
    ["sling bullet"] = "bullet", ["sling bullets"] = "bullet",
    ["firearm bullet"] = "bullet", ["firearm bullets"] = "bullet",
    needle = "needle", needles = "needle",
    ["blowgun needle"] = "needle", ["blowgun needles"] = "needle",
}

local FOCUS_EQUIPMENT_PREFIXES = {
    "holy symbol", "arcane focus", "druidic focus", "component pouch", "musical instrument",
}

local function sheet_has_focus(sheet)
    for _, line in ipairs(sheet.equipment or {}) do
        if type(line) == "string" then
            local lower = line:lower()
            for _, prefix in ipairs(FOCUS_EQUIPMENT_PREFIXES) do
                if lower:sub(1, #prefix) == prefix then return true end
            end
        end
    end
    return false
end

local function trim_ascii(text)
    local first = 1
    local last = #text
    while first <= last and text:byte(first) <= 32 do first = first + 1 end
    while last >= first and text:byte(last) <= 32 do last = last - 1 end
    return text:sub(first, last)
end

-- Parses an equipment line like "Arrows (20)" into (lowercased name, integer count) without
-- multi-quantifier Lua patterns (the battle VM caps pattern quantifiers).
local function parse_equipment_line(line)
    local trimmed = trim_ascii(line)
    local count = 1
    local name = trimmed
    if trimmed:sub(-1) == ")" then
        local open = nil
        local pos = 1
        while true do
            local found = trimmed:find("(", pos, true)
            if not found then break end
            open = found
            pos = found + 1
        end
        if open then
            local inside = trim_ascii(trimmed:sub(open + 1, -2))
            local parsed = tonumber(inside)
            if parsed and math.type(parsed) == "integer" and parsed >= 0 then
                count = parsed
                name = trim_ascii(trimmed:sub(1, open - 1))
            end
        end
    end
    return name:lower(), count
end

-- Parses SRD equipment lines such as "Arrows (20)" or "Crossbow Bolts (20)" into ammunition
-- counts keyed by weapon.ammunition kind. When a test sheet omits both `ammunition` and
-- `equipment`, seeds a standard 20-piece quiver for each ammunition kind used by its attacks.
local function sheet_ammunition(sheet, attacks)
    local ammo = {}
    if type(sheet.ammunition) == "table" then
        for kind, count in pairs(sheet.ammunition) do
            if integer(count) and count >= 0 then ammo[kind] = count end
        end
        return ammo
    end
    if type(sheet.equipment) == "table" then
        for _, line in ipairs(sheet.equipment) do
            if type(line) == "string" then
                local name, count = parse_equipment_line(line)
                local kind = AMMO_EQUIPMENT_KINDS[name]
                if kind and count >= 0 then
                    ammo[kind] = (ammo[kind] or 0) + count
                end
            end
        end
        return ammo
    end
    for _, entry in ipairs(attacks or {}) do
        if entry.ammunition and ammo[entry.ammunition] == nil then
            ammo[entry.ammunition] = 20
        end
    end
    return ammo
end

--- A combatant from a character sheet: { stats, hp, resources = { uses, slots, ammunition, thrown } },
--- or nil and a reason naming the sheet field that is missing or malformed.
function M.combatant(sheet)
    if type(sheet) ~= "table" then return nil, "sheet_missing" end
    local class_id = heroes.class_ids[sheet.class]
    if not class_id then return nil, "sheet_class" end
    if not integer(sheet.level) or sheet.level < 1 or sheet.level > 20 then return nil, "sheet_level" end
    if not SIZES[sheet.size] then return nil, "sheet_size" end
    if type(sheet.armor_class) ~= "table" or not integer(sheet.armor_class.value) then return nil, "sheet_armor_class" end
    if type(sheet.hit_points) ~= "table" or not integer(sheet.hit_points.maximum) or sheet.hit_points.maximum < 1 then
        return nil, "sheet_hit_points"
    end
    if not integer(sheet.speed_feet) or not integer(sheet.proficiency_bonus) then return nil, "sheet_speed" end
    for _, field in ipairs({ "ability_scores", "ability_modifiers", "saving_throws" }) do
        if type(sheet[field]) ~= "table" then return nil, "sheet_" .. field end
        for _, ability in ipairs(util.ABILITIES) do
            if not integer(sheet[field][ability]) then return nil, "sheet_" .. field end
        end
    end
    local species_id = heroes.species_ids[sheet.species]
    local initiative = sheet.initiative_modifier and sheet.initiative_modifier.value
    if not integer(initiative) then return nil, "sheet_initiative" end
    local skills = {}
    for skill, bonus in pairs(sheet.skills or {}) do
        if stats_mod.SKILL_ABILITY[skill] and integer(bonus) then skills[skill] = bonus end
    end
    -- The skills the sheet is proficient in (each key of skill_proficiencies names one skill).
    local skill_proficiencies = {}
    for skill in pairs(sheet.skill_proficiencies or {}) do
        local id = rules_id(skill)
        if stats_mod.SKILL_ABILITY[id] then skill_proficiencies[#skill_proficiencies + 1] = id end
    end
    table.sort(skill_proficiencies)
    local masteries, mastery_list = {}, {}
    for _, entry in ipairs(sheet.weapon_masteries or {}) do
        if type(entry.id) == "string" then
            masteries[rules_id(entry.id)] = true
            mastery_list[#mastery_list + 1] = rules_id(entry.id)
        end
    end
    local resistances, save_advantage = species_defenses(sheet, species_id)
    local stats = {
        source = "hero", sheet = sheet.id, class = class_id, level = sheet.level, subclass = sheet.subclass,
        species = species_id, name = sheet.name, size = sheet.size, creature_type = "humanoid",
        proficiency = sheet.proficiency_bonus, ac = sheet.armor_class.value, base_ac = sheet.armor_class.value,
        speed = sheet.speed_feet, initiative = initiative, abilities = util.copy(sheet.ability_scores),
        saves = util.copy(sheet.saving_throws), skills = skills, skill_proficiencies = skill_proficiencies,
        bonus_actions = {},
        senses = { darkvision = integer(sheet.darkvision_feet) and sheet.darkvision_feet or nil },
        defenses = { resistances = resistances, immunities = {}, vulnerabilities = {}, condition_immunities = {} },
        save_advantage_against = save_advantage, traits = {}, attacks = {}, masteries = mastery_list,
        features = {}, sheet_features = { in_battle = {}, not_in_battle = {} },
    }
    for _, sheet_attack in ipairs(sheet.attacks or {}) do
        local entry, reason = attack_entry(sheet_attack, masteries)
        if not entry then return nil, reason end
        stats.attacks[#stats.attacks + 1] = entry
    end
    stats.attacks[#stats.attacks + 1] = stats_mod.unarmed_strike(stats.abilities, stats.proficiency)
    -- Worn armor and a Shield from the equipment lines (data/armor.lua, by exact name).
    stats.armor, stats.shield = false, false
    for _, line in ipairs(sheet.equipment or {}) do
        local worn = armor.by_name[line]
        if worn then stats.armor = worn.category end
        if line == armor.SHIELD then stats.shield = true end
    end
    stats.free_hands = stats_mod.derive_free_hands(stats.attacks, stats.shield)
    stats.focus = sheet_has_focus(sheet)
    stats.material_components = {}

    -- A sheet's class feature or species trait is in the battle when a feature module defines its
    -- id, or the core reads it from the sheet's own numbers (heroes.sheet_features_read). Its
    -- parameters are the sheet's choice for it, `feature_choices[id]` (Wild Shape forms, a Primal
    -- Order, a Draconic Ancestry, invocations: any value, given to the feature as `params`), else true.
    local feature_ids = {}
    for _, field in ipairs({ "class_features", "species_traits" }) do
        for id in pairs(sheet[field] or {}) do feature_ids[#feature_ids + 1] = id end
    end
    local choices = type(sheet.feature_choices) == "table" and sheet.feature_choices or {}
    stats.sheet_features.in_battle, stats.sheet_features.not_in_battle =
        stats_mod.set_features(stats, feature_ids, choices, heroes.sheet_features_read)
    local lowest = 20
    for _, face in ipairs(sheet.critical_range or {}) do
        if integer(face) then lowest = math.min(lowest, face) end
    end
    if lowest < 20 then stats.features.critical_range = lowest end

    local casting, reason = spellcasting_of(sheet, class_id)
    if reason then return nil, reason end
    stats.spellcasting = casting

    features.build(stats)
    local uses = features.starting_uses(stats, {})
    for _, entry in ipairs(sheet.limited_uses or {}) do
        if type(entry.feature) == "string" and integer(entry.maximum) then
            local recharge = features.RECHARGES[entry.recharge] and entry.recharge or "long"
            uses[entry.feature] = features.use_record(entry.maximum, recharge)
            if integer(entry.current) then uses[entry.feature].left = entry.current end
        end
    end
    if casting and casting.pact then uses.pact_magic = features.use_record(casting.pact.count, "short") end
    local slots = {}
    for level, count in ipairs(casting and casting.slots_max or {}) do slots[level] = count end
    local ammunition = sheet_ammunition(sheet, stats.attacks)
    return { stats = stats, hp = sheet.hit_points.maximum,
        resources = { uses = uses, slots = slots, ammunition = ammunition, thrown = {} } }
end

return M
