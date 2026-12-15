-- Spellcasting in a fight (SRD 5.2.1 "Spells" pp. 102-106; spell descriptions pp. 107-169).
-- Spell attack = ability modifier + Proficiency Bonus; save DC = 8 + ability modifier + PB
-- (p. 104). On a turn a caster can expend only one spell slot (p. 105). Damage that hits several
-- targets at once is rolled once for all of them (p. 16). Cantrips gain a die at character
-- levels 5, 11 and 17.
--
-- Areas of effect come from rules/area.lua (its header has the geometry). A spell's `area` is
-- { shape, size, origin = "self" | "point", height (Cylinder), width (Line), include_caster }:
-- an area at a point takes `point` = a square within range the caster sees; a Cone, Cube or Line
-- from the caster takes `toward`; a Sphere, Cylinder or Emanation on the caster needs no aim.

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local area = require("rules.area")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local concentration = require("rules.concentration")
local death = require("rules.death")
local features = require("rules.features")
local data = require("data.spells")

local M = {}

M.DATA = data
for id, spell in pairs(data) do spell.id = id end

local function hostile(a, b) return a.info.side ~= b.info.side end

-- The effect code of `spell` (rules/spells/all.lua: { target, count, plan, resolve, options,
-- area, reaction_offers }), or nil.
local function def_of(spell)
    return require("rules.spells.all")[spell.id]
end
M.def_of = def_of

-- The current turn's stamp, for "once per turn" rules.
local function stamp()
    local turn = state.turn()
    if not turn then return "setup" end
    return turn.round .. ":" .. turn.index
end
M.stamp = stamp

-- The spell attack bonus, save DC and modifier `caster` casts `spell_id` with: a sheet hero may
-- know a spell through a feat with another ability (Magic Initiate, p. 87); else its class's.
local function casting_of(caster, spell_id)
    local casting = caster.stats.spellcasting
    return (casting.by_spell and casting.by_spell[spell_id]) or casting
end
M.casting_of = casting_of

-- The save DC `caster` sets with `spell_id` in the cast under way: its own plus a cast option's
-- bonus (Innate Sorcery's +1; `ctx.cast_mods`, see M.cast).
local function dc_of(ctx, caster, spell_id)
    local mods = ctx and ctx.cast_mods
    return casting_of(caster, spell_id).dc + (mods and mods.dc_bonus or 0)
end
M.dc_of = dc_of

-- The duration in rounds of the cast under way (a cast option may change it: Extended Spell).
local function rounds_of(ctx, spell)
    local mods = ctx and ctx.cast_mods
    return (mods and mods.duration_rounds) or spell.duration_rounds
end

-- The end of a spell's duration that needs no Concentration: the start of the caster's turn
-- `rounds` turns from now.
local function duration_ends(caster, rounds)
    return { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + rounds }
end
M.duration_ends = duration_ends
M.rounds_of = rounds_of

-- Whether `view` can cast `id` (a cantrip it knows or a prepared spell).
function M.known(view, id)
    local casting = view.stats.spellcasting
    if not casting then return false end
    return util.contains(casting.cantrips, id) or util.contains(casting.prepared, id)
end

-- The lowest slot level at or above `min_level` with a slot left, or nil. Pact Magic (Warlock,
-- p. 71): its slots are the `pact_magic` use pool, all of the pact's slot level.
function M.lowest_slot(view, min_level)
    local pact = view.stats.spellcasting and view.stats.spellcasting.pact
    if pact and min_level <= pact.level and require("rules.features").left(view, "pact_magic") > 0 then
        return pact.level
    end
    local slots = view.res.slots or {}
    for level = math.max(1, min_level), #slots do
        if (slots[level] or 0) > 0 then return level end
    end
    return nil
end

local function slot_spent_this_turn(view)
    return view.res.slot_turn == stamp()
end

-- Spend a slot of `level`. A cast marks the turn (one slot per turn, Quickened Spell); a feature that
-- only expends a slot (Font of Inspiration) passes `not_a_cast`.
local function spend_slot(view, level, not_a_cast)
    view.res.slots[level] = view.res.slots[level] - 1
    if not not_a_cast then view.res.slot_turn = stamp() end
    state.put(view, "res")
end
M.spend_slot = spend_slot

-- Spend the slot of a cast, unless a feature makes it free (`slot_spend` hook; Boon of Spell Recall):
-- ctx = { caster, spell, level, free (may change) }.
local function spend_cast_slot(ctx, caster, spell_id, level)
    local hooked = { caster = caster, spell = spell_id, level = level, free = false }
    features.run("slot_spend", ctx, hooked, { caster })
    if hooked.free then
        state.emit(ctx, "slot_kept", { who = caster.id, spell = spell_id, level = level })
        caster.res.slot_turn = stamp()
        state.put(caster, "res")
    else
        spend_slot(caster, level)
    end
end

local function upcast(spell, field, slot)
    if not spell.upcast or not spell.upcast[field] or slot <= spell.level then return 0 end
    return spell.upcast[field] * (slot - spell.level)
end
M.upcast = upcast

local function cantrip_dice(caster)
    local level = caster.stats.level or 1
    return (level >= 5 and 1 or 0) + (level >= 11 and 1 or 0) + (level >= 17 and 1 or 0)
end

-- Damage parts of a spell cast with `slot` (0 for a cantrip).
function M.damage_parts(caster, spell, slot)
    local extra = upcast(spell, "dice", slot)
    if spell.cantrip_dice then extra = extra + cantrip_dice(caster) end
    local scales = {}
    for _, index in ipairs(spell.upcast and spell.upcast.parts or { 1 }) do scales[index] = true end
    local parts = {}
    for index, part in ipairs(spell.damage or {}) do
        local copy = { dice = { part.dice[1] + (scales[index] and extra or 0), part.dice[2] }, bonus = part.bonus or 0,
            type = part.type }
        if part.add_modifier then copy.bonus = copy.bonus + casting_of(caster, spell.id).modifier end
        parts[#parts + 1] = copy
    end
    return parts
end

local function average_of(parts)
    local total = 0
    for _, part in ipairs(parts) do total = total + util.average(part.dice[1], part.dice[2], part.bonus) end
    return total
end

-- Half of rolled parts (a successful save against a "half" spell, Potent Cantrip).
local function halved(rolled)
    local out = {}
    for _, part in ipairs(rolled) do
        out[#out + 1] = { type = part.type, sides = part.sides, faces = part.faces, bonus = part.bonus,
            total = part.total // 2, halved = true }
    end
    return out
end

-- Roll one spell damage roll (`parts` as M.damage_parts gives them; `multiplier` 2 doubles the dice
-- of a Critical Hit). A cast option may ask for maximum dice (`mods.max_damage`: Overchannel). Then
-- the `spell_damage` hook runs for the caster's features, once per roll (rules/features/HOOKS.md,
-- "Spell engines (G)"): it may replace entries of `rolled` (Empowered Spell rerolls dice, Agonizing
-- Blast and Elemental Affinity add a bonus) or change their type.
local function roll_damage(ctx, caster, spell_id, spell, slot, parts, multiplier)
    multiplier = multiplier or 1
    local mods = ctx.cast_mods
    local rolled
    if mods and mods.max_damage then
        rolled = {}
        for _, part in ipairs(parts) do
            local count = (part.dice and part.dice[1] or 0) * multiplier
            local sides = part.dice and part.dice[2] or 0
            local faces, total = {}, part.bonus or 0
            for index = 1, count do
                faces[index] = sides
                total = total + sides
            end
            rolled[#rolled + 1] = { type = part.type, sides = sides, faces = faces, bonus = part.bonus or 0,
                total = math.max(0, total) }
        end
    else
        rolled = dice.parts(caster, "damage", parts, multiplier)
    end
    local hooked = features.run("spell_damage", ctx, { caster = caster, spell = spell_id, spell_data = spell,
        slot = slot, parts = parts, rolled = rolled, critical = multiplier > 1, mods = mods or {} }, { caster })
    return hooked.rolled
end
M.roll_damage = roll_damage

local function ends_of(spec, caster, target)
    if spec == "end_of_target_next_turn" then return conditions.next_turn(target, "turn_end") end
    if spec == "start_of_caster_next_turn" then return conditions.next_turn(caster, "turn_start") end
    if spec == "end_of_caster_next_turn" then return conditions.next_turn(caster, "turn_end") end
    return nil
end

local function apply_effects(ctx, caster, target, spell_id, spell, effects, plan)
    local dc = dc_of(ctx, caster, spell_id)
    for _, effect in ipairs(effects or {}) do
        if target.conditions.dead then return end
        if effect.kind == "condition" then
            local opts = { source = caster.id, spell = spell_id, ends = ends_of(effect.ends, caster, target),
                concentration = spell.concentration and caster.id or nil, ends_on_damage = effect.ends_on_damage,
                penalty = spell.penalty }
            if effect.duration then opts.ends = duration_ends(caster, rounds_of(ctx, spell)) end
            if effect.ends_on_damage_by == "caster_side" then opts.ends_on_damage_by_side = caster.info.side end
            if effect.repeat_save == "end_of_turn" then
                opts.save = { ability = spell.save.ability, dc = dc, at = "turn_end" }
            end
            if effect.then_save then
                opts.then_save = { condition = effect.then_save.condition, ability = spell.save.ability, dc = dc }
            end
            conditions.add(ctx, target, effect.condition, opts)
        elseif effect.kind == "command" then
            -- Command (p. 116): the target follows the word on its next turn (rules/turn.lua).
            conditions.add(ctx, target, "commanded", { source = caster.id, spell = spell_id, word = plan.command,
                ends = ends_of(effect.ends, caster, target) })
        elseif effect.kind == "mark" then
            conditions.add(ctx, target, effect.mark, { source = caster.id, spell = spell_id,
                ends = ends_of(effect.ends, caster, target) })
        elseif effect.kind == "speed_penalty" then
            conditions.add(ctx, target, "chilled", { source = caster.id, spell = spell_id, feet = effect.ft,
                ends = ends_of(effect.ends, caster, target) })
        elseif effect.kind == "push" then
            require("rules.attack").push(ctx, caster, target, effect.ft)
        end
    end
end

---------------------------------------------------------------- spellcasting eligibility (SRD 5.2.1 pp. 92, 103)

-- SRD 5.2.1 spells with costly Material (M) components (gp cost and whether the cast consumes them).
local COSTLY_MATERIALS = {
    arcane_lock = { id = "gold_dust", gp = 25, consumed = true },
    astral_projection = { id = "jacinth", gp = 1000, consumed = true },
    awaken = { id = "agate", gp = 1000, consumed = true },
    chromatic_orb = { id = "diamond", gp = 50, consumed = false },
    circle_of_death = { id = "black_pearl", gp = 500, consumed = false },
    clairvoyance = { id = "focus", gp = 100, consumed = false },
    clone = { id = "diamond", gp = 1000, consumed = true },
    contingency = { id = "ivory_statuette", gp = 1500, consumed = false },
    continual_flame = { id = "ruby_dust", gp = 50, consumed = true },
    create_undead = { id = "black_onyx", gp = 150, consumed = false },
    divination = { id = "incense", gp = 25, consumed = true },
    find_familiar = { id = "incense_and_herbs", gp = 10, consumed = true },
    forbiddance = { id = "ruby_dust", gp = 1000, consumed = false },
    forcecage = { id = "ruby_dust", gp = 1500, consumed = true },
    gate = { id = "diamond", gp = 5000, consumed = false },
    glyph_of_warding = { id = "diamond_dust", gp = 200, consumed = true },
    greater_restoration = { id = "diamond_dust", gp = 100, consumed = true },
    heroes_feast = { id = "gem_encrusted_bowl", gp = 1000, consumed = true },
    holy_aura = { id = "reliquary", gp = 1000, consumed = false },
    identify = { id = "pearl", gp = 100, consumed = false },
    imprisonment = { id = "vellum_depiction", gp = 500, consumed = false },
    instant_summons = { id = "sapphire", gp = 1000, consumed = false },
    legend_lore = { id = "incense_and_ivory", gp = 250, consumed = true },
    magic_circle = { id = "holy_water_or_silver", gp = 100, consumed = true },
    magic_jar = { id = "container", gp = 500, consumed = false },
    magic_mouth = { id = "jade_dust", gp = 10, consumed = true },
    nondetection = { id = "diamond_dust", gp = 25, consumed = true },
    planar_binding = { id = "jewel", gp = 1000, consumed = true },
    plane_shift = { id = "tuning_fork", gp = 250, consumed = false },
    raise_dead = { id = "diamond", gp = 500, consumed = true },
    reincarnate = { id = "rare_oils", gp = 1000, consumed = true },
    resurrection = { id = "diamond", gp = 1000, consumed = true },
    revivify = { id = "diamonds", gp = 300, consumed = true },
    scrying = { id = "focus", gp = 1000, consumed = false },
    sequester = { id = "gem_dust", gp = 5000, consumed = true },
    shapechange = { id = "jade_circlet", gp = 1500, consumed = false },
    simulacrum = { id = "powdered_ruby", gp = 1500, consumed = true },
    stoneskin = { id = "diamond_dust", gp = 100, consumed = true },
    summon_dragon = { id = "gilded_object", gp = 500, consumed = false },
    symbol = { id = "diamond_and_opal_dust", gp = 1000, consumed = true },
    teleportation_circle = { id = "rare_chalks", gp = 50, consumed = true },
    true_resurrection = { id = "diamonds", gp = 25000, consumed = true },
    true_seeing = { id = "ointment", gp = 25, consumed = true },
    warding_bond = { id = "platinum_rings", gp = 50, consumed = false },
}

-- SRD 5.2.1 Core Traits armor training per class (p. 35-84).
local CLASS_ARMOR_TRAINING = {
    barbarian = { light = true, medium = true, shield = true },
    bard = { light = true },
    cleric = { light = true, medium = true, shield = true },
    druid = { light = true, shield = true },
    fighter = { light = true, medium = true, heavy = true, shield = true },
    monk = {},
    paladin = { light = true, medium = true, heavy = true, shield = true },
    ranger = { light = true, medium = true, shield = true },
    rogue = { light = true },
    sorcerer = {},
    warlock = { light = true },
    wizard = {},
}

local ARMOR_TRAINING_TOKEN = {
    light = "light",
    ["light armor"] = "light",
    medium = "medium",
    ["medium armor"] = "medium",
    heavy = "heavy",
    ["heavy armor"] = "heavy",
    shield = "shield",
    shields = "shield",
}

local function has_component(spell, code)
    if not spell or not spell.components then return false end
    for _, comp in ipairs(spell.components) do
        if comp == code then return true end
    end
    return false
end

local function has_focus(caster)
    if caster.res.focus ~= nil then return caster.res.focus == true end
    if caster.stats.focus ~= nil then return caster.stats.focus == true end
    local casting = caster.stats.spellcasting
    if casting and casting.focus ~= nil then return casting.focus == true end
    for _, hands in ipairs({ caster.res.hands, caster.stats.hands }) do
        if type(hands) == "table" then
            if hands.focus == true or hands.main == "focus" or hands.off == "focus" then return true end
        end
    end
    return false
end

-- Returns the caster's free-hand count when tracked, or nil when unspecified (legacy fixtures).
local function free_hands_of(caster)
    if caster.res.free_hands ~= nil then return caster.res.free_hands end
    if caster.stats.free_hands ~= nil then return caster.stats.free_hands end
    if caster.res.hands_full == true or caster.stats.hands_full == true then return 0 end
    local hands = caster.res.hands or caster.stats.hands
    if type(hands) == "table" then
        if hands.free ~= nil then return hands.free end
        if hands.main ~= nil or hands.off ~= nil then
            local free = 0
            if not hands.main or hands.main == "free" or hands.main == "empty" then free = free + 1 end
            if not hands.off or hands.off == "free" or hands.off == "empty" then free = free + 1 end
            return free
        end
    end
    return nil
end

local function has_stowable_one_handed_weapon(caster)
    for _, entry in ipairs(caster.stats.attacks or {}) do
        if not entry.natural and not entry.two_handed then return true end
    end
    return false
end

-- SRD 5.2.1 p. 177 free unequip: on the caster's own turn, before making any weapon attack, a hero
-- holding a single stowable one-handed weapon alongside a Shield may stow it for free to free one
-- hand for Somatic components. Never applies to Reactions (Shield, Counterspell), after a weapon
-- attack on that turn, or when hands were explicitly locked (`res.free_hands`, `hands_full`, `hands`).
local function can_free_stow_for_somatic(caster, spell, how)
    if spell.cast == "reaction" or (how and how.reaction) then return false end
    if caster.res.free_hands ~= nil or caster.res.hands_full == true or caster.stats.hands_full == true then
        return false
    end
    if caster.res.hands ~= nil or caster.stats.hands ~= nil then return false end
    local current = state.turn()
    if not current or current.active ~= caster.id then return false end
    if caster.stats.shield ~= true or not has_stowable_one_handed_weapon(caster) then return false end
    local turn = caster.res.turn or {}
    if turn.attack_group ~= nil or turn.light_weapon ~= nil or turn.light_used == true or turn.cleave_used == true then
        return false
    end
    return true
end

-- Somatic (S) free-hand check (SRD 5.2.1 p. 103): a Somatic component needs at least one free hand
-- unless Subtle Spell removes it, the caster has War Caster, the spell also has a Material (M)
-- component and the caster holds a Spellcasting Focus, or the caster uses the SRD p. 177 free stow
-- on its own turn before attacking. Returns (blocked, used_free_stow).
local function somatic_blocked(caster, spell, mods, how)
    if not has_component(spell, "s") then return false, false end
    if mods and mods.subtle then return false, false end
    if features.has(caster, "war_caster") then return false, false end
    local free = free_hands_of(caster)
    if free == nil or free >= 1 then return false, false end
    if has_component(spell, "m") and has_focus(caster) then return false, false end
    if can_free_stow_for_somatic(caster, spell, how) then return false, true end
    return true, false
end

local function material_requirement(spell_id, spell)
    if not has_component(spell, "m") then return nil end
    if type(spell.material_cost) == "table" then return spell.material_cost end
    if type(spell.material_cost) == "number" then
        return { id = spell_id, gp = spell.material_cost, consumed = spell.material_consumed == true }
    end
    return COSTLY_MATERIALS[spell_id]
end

local function material_store(caster)
    if caster.res.material_components ~= nil then return caster.res.material_components, true end
    if caster.stats.material_components ~= nil then return caster.stats.material_components, false end
    return nil, false
end

local function material_keys_for(spell_id, req)
    local keys = { spell_id }
    if req.id and req.id ~= spell_id then keys[#keys + 1] = req.id end
    if req.id == "diamonds" then keys[#keys + 1] = "diamond"
    elseif req.id == "diamond" then keys[#keys + 1] = "diamonds" end
    return keys
end

local function entry_satisfies_material(entry, req)
    if entry == nil or entry == false then return false end
    if entry == true then return true end
    local need_gp = req.gp or 0
    if type(entry) == "number" then
        if need_gp > 0 then return entry >= need_gp end
        return entry >= 1
    end
    if type(entry) == "table" then
        local count = entry.count
        if count == nil then count = 1 end
        if count < 1 then return false end
        if need_gp > 0 and entry.gp ~= nil then return entry.gp >= need_gp end
        return true
    end
    return false
end

local function find_material_entry(bag, spell_id, req)
    for _, key in ipairs(material_keys_for(spell_id, req)) do
        local entry = bag[key]
        if entry_satisfies_material(entry, req) then return key, entry end
    end
    return nil, nil
end

-- Costly Material (M) component ownership check (SRD 5.2.1 p. 103): a focus cannot substitute for a
-- component that states a cost or is consumed. Fails closed for player heroes (`source == "hero"`)
-- whenever a spell is in `COSTLY_MATERIALS` (or defines `material_cost`), while preserving legacy
-- synthetic unit-test fixtures that omit `source == "hero"` or replace `stats.spellcasting` without
-- `enforce_materials` and without a synced `res.material_components`.
local function material_blocked(caster, spell_id, spell)
    local req = material_requirement(spell_id, spell)
    if not req then return false end
    local bag = material_store(caster)
    local synthetic_fixture = caster.stats.source == "hero"
        and caster.stats.sheet == nil
        and caster.res.material_components == nil
        and caster.stats.enforce_material_components ~= true
        and not (caster.stats.spellcasting and caster.stats.spellcasting.enforce_materials)
    if synthetic_fixture and spell.material_cost == nil then return false end
    local enforce = caster.stats.source == "hero"
        or bag ~= nil
        or spell.material_cost ~= nil
        or caster.stats.enforce_material_components == true
    if not enforce then return false end
    if type(bag) ~= "table" then return true end
    local key = find_material_entry(bag, spell_id, req)
    return key == nil
end

local function consume_material_component(caster, spell_id, spell)
    local req = material_requirement(spell_id, spell)
    if not req or not req.consumed then return end
    local bag, in_res = material_store(caster)
    if type(bag) ~= "table" then return end
    local key, entry = find_material_entry(bag, spell_id, req)
    if not key then return end
    if entry == true then
        bag[key] = nil
    elseif type(entry) == "number" then
        local cost = (req.gp and req.gp > 0) and req.gp or 1
        local left = entry - cost
        bag[key] = left > 0 and left or nil
    elseif type(entry) == "table" then
        local count = (entry.count or 1) - 1
        if count <= 0 then
            bag[key] = nil
        else
            entry.count = count
        end
    end
    if in_res then state.put(caster, "res") end
end

local function parse_armor_training(list)
    local out = {}
    if type(list) ~= "table" then return out end
    for _, kind in ipairs({ "light", "medium", "heavy", "shield" }) do
        if list[kind] == true then out[kind] = true end
    end
    for _, raw in ipairs(list) do
        if type(raw) == "string" then
            local norm = ARMOR_TRAINING_TOKEN[string.lower(raw)]
            if norm then out[norm] = true end
        end
    end
    return out
end

local function armor_training_of(caster)
    if caster.stats.armor_training ~= nil then
        return parse_armor_training(caster.stats.armor_training)
    end
    local sources = ecs and ecs.get_resource and ecs.get_resource("battle.stat_sources")
    local source = sources and sources[caster.id]
    local sheet = source and source.entry and source.entry.sheet
    if sheet and sheet.armor_training ~= nil then
        return parse_armor_training(sheet.armor_training)
    end
    if type(caster.stats.class) == "string" then
        local base = CLASS_ARMOR_TRAINING[string.lower(caster.stats.class)]
        if base then
            local out = {}
            for k, v in pairs(base) do out[k] = v end
            local feats = caster.stats.features or {}
            if features.has(caster, "divine_order_protector") or feats.divine_order == "protector" then
                out.heavy = true
            end
            if features.has(caster, "primal_order_warden") or feats.primal_order == "warden" then
                out.medium = true
            end
            if features.has(caster, "lightly_armored") then out.light = true; out.shield = true end
            if features.has(caster, "moderately_armored") then out.medium = true end
            if features.has(caster, "heavily_armored") then out.heavy = true end
            return out
        end
    end
    return nil
end

-- Non-proficient armor lockout (SRD 5.2.1 p. 92): wearing armor or using a Shield without training
-- prevents casting spells. Monsters are proficient with their stat-block armor unless overridden.
local function armor_cast_blocked(caster)
    if caster.stats.source == "monster" and caster.stats.armor_training == nil then return false end
    local armor = caster.stats.armor
    local has_armor = type(armor) == "string" and armor ~= "" and armor ~= "none"
    local has_shield = caster.stats.shield == true
    if not has_armor and not has_shield then return false end
    local training = armor_training_of(caster)
    if not training then return false end
    if has_armor and not training[armor] then return true end
    if has_shield and not training.shield then return true end
    return false
end

--- Returns the first casting-requirement refusal reason (`"non_proficient_armor"`, `"no_free_hand"`,
--- or `"missing_material_component"`), or nil when `caster` satisfies all requirements for `spell_id`.
function M.cast_requirement_error(caster, spell_id, mods, how)
    local spell = data[spell_id]
    if not spell then return "unknown_spell" end
    if armor_cast_blocked(caster) then return "non_proficient_armor" end
    if somatic_blocked(caster, spell, mods, how) then return "no_free_hand" end
    if material_blocked(caster, spell_id, spell) then return "missing_material_component" end
    return nil
end

---------------------------------------------------------------- reactions and lasting spells

-- Shield (p. 161): +5 AC until the start of the caster's next turn, cast as a Reaction when hit by
-- an attack roll or targeted by Magic Missile. Returns whether it was cast.
function M.react_shield(ctx, view)
    if not M.known(view, "shield") or (view.res.reaction or 0) <= 0 or conditions.incapacitated(view) then
        return false
    end
    if armor_cast_blocked(view) or somatic_blocked(view, data.shield, nil, { reaction = true }) then return false end
    if view.conditions.shielded or slot_spent_this_turn(view) then return false end
    local slot = M.lowest_slot(view, data.shield.level)
    if not slot then return false end
    view.res.reaction = 0
    spend_cast_slot(ctx, view, "shield", slot)
    state.emit(ctx, "spell_cast", { caster = view.id, spell = "shield", name = data.shield.name, level = slot,
        cast = "reaction", slots_left = view.res.slots[slot] })
    conditions.add(ctx, view, "shielded", { source = view.id, spell = "shield", ac_bonus = data.shield.ac_bonus,
        ends = conditions.next_turn(view, "turn_start") })
    return true
end

-- Spirit Guardians (p. 164): casters whose emanation is up.
local function guardians(ctx)
    local out = {}
    for _, view in ipairs(state.all(ctx)) do
        local entry = view.conditions.spirit_guardians
        if entry and not view.conditions.dead then out[#out + 1] = { caster = view, instance = entry.instances[1] } end
    end
    return out
end

-- Extra feet a step into (col, row) costs `mover`: its Speed is halved in a hostile emanation,
-- modelled as every step there costing 5 more feet (disclosed).
function M.guardian_cost(ctx, mover, col, row)
    local zone_cost = require("rules.zones").step_cost(ctx, mover, col, row)
    if zone_cost > 0 then return zone_cost end
    for _, g in ipairs(guardians(ctx)) do
        if hostile(g.caster, mover) and grid.distance_from(mover, col, row, g.caster) <= g.instance.size then
            return 5
        end
    end
    return 0
end

local function guardian_save(ctx, g, target, why)
    if target.conditions.dead or not hostile(g.caster, target) then return end
    local instance = g.instance
    instance.saved = instance.saved or {}
    local now = stamp()
    if instance.saved[target.id] == now then return end -- once per turn
    instance.saved[target.id] = now
    state.put(g.caster, "conditions")
    local result = saves.roll(ctx, target, "wis", instance.dc, { reason = "spirit_guardians", source = g.caster.id,
        spell = "spirit_guardians", half = true })
    local rolled = dice.parts(g.caster, "damage", instance.parts, 1)
    if result.damage_multiplier == 0 then rolled = {} elseif result.damage_multiplier < 1 then rolled = halved(rolled) end
    state.emit(ctx, "spell_effect", { caster = g.caster.id, spell = "spirit_guardians", target = target.id, why = why,
        saved = result.success })
    damage.apply(ctx, target, rolled, { source = g.caster.id, cause = "spell", spell = "spirit_guardians" })
end

-- After `mover` stepped from `before`: it entered an emanation, or its own emanation reached others.
local TIME_STOP_RANGE_FT = 1000 -- Time Stop (p. 169): ends past 1,000 feet from where it was cast

function M.guardian_entered(ctx, mover, before)
    require("rules.zones").entered(ctx, mover, before)
    local stopped = mover.conditions.time_stop
    if stopped then
        local from = stopped.instances[1].origin
        if grid.distance_between(from.col, from.row, 1, mover.pos.col, mover.pos.row, 1) > TIME_STOP_RANGE_FT then
            M.break_time_stop(ctx, mover.id, "moved_away")
        end
    end
    for _, g in ipairs(guardians(ctx)) do
        local size = g.instance.size
        if g.caster.id == mover.id then
            for _, other in ipairs(state.all(ctx)) do
                if other.id ~= mover.id and hostile(mover, other) then
                    local was = grid.distance_between(before.col, before.row, grid.width(mover.info.size),
                        other.pos.col, other.pos.row, grid.width(other.info.size))
                    if was > size and grid.distance(mover, other) <= size then guardian_save(ctx, g, other, "reached") end
                end
            end
        elseif hostile(g.caster, mover) then
            local was = grid.distance_from(mover, before.col, before.row, g.caster)
            if was > size and grid.distance(mover, g.caster) <= size then guardian_save(ctx, g, mover, "entered") end
        end
    end
end

-- A creature ending its turn in a hostile emanation saves.
function M.guardian_turn_end(ctx, view)
    M.sweep(ctx)
    require("rules.zones").turn_end(ctx, view)
    for _, g in ipairs(guardians(ctx)) do
        if g.caster.id ~= view.id and hostile(g.caster, view) and grid.distance(view, g.caster) <= g.instance.size then
            guardian_save(ctx, g, view, "turn_end")
        end
    end
end

---------------------------------------------------------------- areas

-- How a spell's area is aimed: "point" (an origin square within range), "toward" (a Cone, Cube
-- or Line from the caster) or "self" (a Sphere, Cylinder or Emanation on the caster).
function M.area_aim(spell)
    local shape = spell.area.shape
    local from_self = spell.area.origin == "self" or (spell.area.origin == nil and type(spell.range) ~= "number")
    if not from_self then return "point" end
    if shape == "cone" or shape == "cube" or shape == "line" then return "toward" end
    return "self"
end

-- The area spec (rules/area.lua) of `spell` aimed by `action` ({ point } or { toward }).
local function area_spec(spell, caster, action)
    local spec = { shape = spell.area.shape, size = spell.area.size, height = spell.area.height,
        width = spell.area.width, include_origin = spell.area.include_origin or (spell.persist and spell.persist.include_origin) }
    local aim = M.area_aim(spell)
    if aim == "point" then spec.origin = action.point else spec.source = caster end
    if aim == "toward" then
        spec.toward = action.toward
    elseif aim == "point" and (spell.area.shape == "line" or spell.area.shape == "cone") then
        spec.toward = action.toward -- a wall or cone placed at a point also needs its direction
    end
    return spec
end

-- The squares of `spell`'s area cast by `caster` with `action` (a { col, row } list), and the area.
function M.area(caster, spell, action, ctx)
    local template = area.template(ctx or state.new_ctx(), area_spec(spell, caster, action))
    if not template then return nil end
    return template.squares, template
end

---------------------------------------------------------------- targeting

local function base_reach(spell, caster)
    if spell.range == "touch" then return 5 end
    if spell.range == "self" then return 0 end
    if spell.range_doubles and caster then
        -- Spare the Dying (p. 163): the range doubles at levels 5, 11 and 17.
        local level = caster.stats.level or 1
        return spell.range * (1 << ((level >= 5 and 1 or 0) + (level >= 11 and 1 or 0) + (level >= 17 and 1 or 0)))
    end
    return spell.range
end

-- The reach of `spell` for `caster`; while a cast is under way a cast option may have changed it
-- (`ctx.cast_mods.reach`: Distant Spell).
local function reach_of(spell, caster, ctx)
    local mods = ctx and ctx.cast_mods
    if mods and mods.reach then return mods.reach end
    return base_reach(spell, caster)
end
M.reach_of = reach_of

-- Whether `target` is a valid single target of `spell` for `caster` now.
local function valid_target(ctx, caster, spell, target)
    if not target then return false, "unknown_target" end
    if target.info.token and not target.info.targetable then return false, "not_targetable" end
    if target.conditions.dead and not spell.revive then return false, "target_dead" end
    if spell.revive and not target.conditions.dead then return false, "not_dead" end
    if spell.revive then
        -- Revivify (p. 159): dead for no more than `revive` rounds (a minute is 10), when the death was
        -- recorded (`conditions.dead.died_round`; requests-G.md).
        local died = target.conditions.dead.instances[1].died_round
        local turn = state.turn()
        if died and turn and turn.round - died > spell.revive then return false, "too_long_dead" end
    end
    if target.id == caster.id and (spell.range == "self" or spell.target == "caster") then
        -- A spell with range Self (or `target = "caster"`) is cast on the caster: no `allies` flag needed.
    elseif spell.any_creature then
        -- any creature
    elseif spell.allies then
        if hostile(caster, target) then return false, "not_an_ally" end
    elseif not hostile(caster, target) then
        return false, "invalid_target"
    end
    if spell.stabilize and not death.dying(target) then return false, "not_dying" end
    if target.id ~= caster.id then
        if grid.distance(caster, target) > reach_of(spell, caster, ctx) then return false, "out_of_range" end
        if grid.cover(ctx, caster, target, state.all(ctx)) == "total" then return false, "total_cover" end
        if require("rules.zones").blocks_line(ctx, caster.pos.col, caster.pos.row, target.pos.col, target.pos.row,
            "blocks_effects") then
            return false, "blocked_by_wall"
        end
        if not spell.attack and not sight.can_see(ctx, caster, target) then return false, "unseen_target" end
    end
    if spell.creature_types and not util.contains(spell.creature_types, target.stats.creature_type) then
        return false, "wrong_creature_type"
    end
    return true
end

local function target_list(ctx, caster, spell, action, count)
    local ids = action.targets or (action.target and { action.target }) or {}
    if #ids == 0 then return nil, "no_target" end
    if #ids > count then return nil, "too_many_targets" end
    local views = {}
    for _, id in ipairs(ids) do
        local view = state.get(ctx, id)
        local ok, reason = valid_target(ctx, caster, spell, view)
        if not ok then return nil, reason end
        views[#views + 1] = view
    end
    return views
end

M.target_list = target_list

local function distinct(views)
    local seen = {}
    for _, view in ipairs(views) do
        if seen[view.id] then return false end
        seen[view.id] = true
    end
    return true
end

---------------------------------------------------------------- resolution

-- The attack roll of a spell attack, nothing else (no damage). Returns the attack result and the
-- hook context (`attack.after_damage(hooked)` runs the hits' after-damage functions), or nil when
-- Total Cover refuses it. `from` is a { col, row } the attack comes from instead of the caster.
local function roll_spell_attack(ctx, caster, target, spell_id, spell, from)
    local attack = require("rules.attack")
    local col, row = caster.pos.col, caster.pos.row
    local distance = grid.distance(caster, target)
    if from then
        col, row = from.col, from.row
        distance = grid.distance_between(col, row, 1, target.pos.col, target.pos.row, grid.width(target.info.size))
    end
    local info = { distance = distance, cover = grid.cover(ctx, caster, target, state.all(ctx), col, row) }
    if info.cover == "total" then return nil end
    local spec = { to_hit = casting_of(caster, spell_id).attack, mode = spell.attack, name = spell.name,
        attack = spell_id, spell = spell_id, distance = from and distance or nil }
    if spell.attack == "ranged" then spec.range = { reach_of(spell, nil, ctx), reach_of(spell, nil, ctx) } end
    return attack.roll(ctx, caster, target, spec, info)
end

-- A spell attack with its damage and on-hit effects. Returns the attack result, or nil when Total
-- Cover refuses it.
local function spell_attack(ctx, caster, target, spell_id, spell, slot, from, beam)
    local attack = require("rules.attack")
    local result, hooked = roll_spell_attack(ctx, caster, target, spell_id, spell, from)
    if not result then return nil end
    local parts = M.damage_parts(caster, spell, slot)
    if result.hit then
        local mark = M.mark_damage(caster, target)
        local all = util.copy(parts)
        if mark then all[#all + 1] = mark end
        for _, extra in ipairs(result.extra_damage or {}) do all[#all + 1] = extra end
        local rolled = roll_damage(ctx, caster, spell_id, spell, slot, all, result.critical and 2 or 1)
        result.damage = damage.apply(ctx, target, rolled, { source = caster.id, critical = result.critical,
            cause = "spell", spell = spell_id, attack_roll = true })
        attack.after_damage(hooked)
        apply_effects(ctx, caster, target, spell_id, spell, spell.on_hit)
        -- Each beam that hits (Repelling Blast pushes per hit).
        features.run("spell_hit", ctx, { caster = caster, target = target, spell = spell_id, spell_data = spell,
            slot = slot, beam = beam or 1, critical = result.critical }, { caster })
    elseif spell.level == 0 and caster.stats.features.potent_cantrip and #parts > 0 then
        -- Potent Cantrip (Evoker, p. 80): half damage on a miss, no other effect.
        local rolled = halved(roll_damage(ctx, caster, spell_id, spell, slot, parts, 1))
        state.emit(ctx, "potent_cantrip", { caster = caster.id, target = target.id, spell = spell_id })
        result.damage = damage.apply(ctx, target, rolled, { source = caster.id, cause = "spell", spell = spell_id })
    end
    return result
end

-- One target's save against a spell, with damage rolled once by the caller (`rolled`). A cast
-- option may let a target succeed without rolling (`mods.careful`: Careful Spell, no damage even
-- when a success would halve it) or give it Disadvantage (`mods.disadvantage`: Heightened Spell).
local function save_against(ctx, caster, target, spell_id, spell, rolled, cover, plan)
    local dc = dc_of(ctx, caster, spell_id)
    local mods = ctx.cast_mods
    if mods and mods.careful and mods.careful[target.id] then
        local result = { who = target.id, ability = spell.save.ability, dc = dc, reason = spell_id, success = true,
            auto_success = "careful_spell", damage_multiplier = 0 }
        state.emit(ctx, "saving_throw", result)
        return result
    end
    local opts = { reason = spell_id, source = caster.id, spell = spell_id,
        half = (spell.save.half and rolled ~= nil and #rolled > 0) or false,
        disadvantage = (mods and mods.disadvantage and mods.disadvantage[target.id])
            or (spell.save.disadvantage_types and util.contains(spell.save.disadvantage_types,
                target.stats.creature_type)) or nil }
    if spell.save.ability == "dex" and not spell.save.ignore_cover then opts.cover = cover end
    if spell.immune_condition and conditions.immune(target, spell.immune_condition) then
        local result = { who = target.id, ability = spell.save.ability, dc = dc, reason = spell_id, success = true,
            auto_success = "immune_" .. spell.immune_condition }
        state.emit(ctx, "saving_throw", result)
        return result
    end
    local result = saves.roll(ctx, target, spell.save.ability, dc, opts)
    if rolled and #rolled > 0 then
        local taken = nil
        if result.damage_multiplier == 1 then
            taken = rolled
        elseif result.damage_multiplier == 0.5 then
            taken = halved(rolled)
        elseif spell.level == 0 and caster.stats.features.potent_cantrip then
            state.emit(ctx, "potent_cantrip", { caster = caster.id, target = target.id, spell = spell_id })
            taken = halved(rolled)
        end
        if taken then
            result.damage = damage.apply(ctx, target, taken, { source = caster.id, cause = "spell", spell = spell_id })
        end
    end
    if not result.success then apply_effects(ctx, caster, target, spell_id, spell, spell.on_fail, plan) end
    return result
end

local function heal_amount(ctx, caster, spell, slot)
    local count = spell.heal.dice[1] + upcast(spell, "dice", slot)
    local faces = dice.faces(caster, "heal", count, spell.heal.dice[2])
    -- `heal_roll` hook (Supreme Healing): ctx = { caster, spell, slot, sides, maximize (may change) }.
    local hooked = { caster = caster, spell = spell.id, slot = slot, sides = spell.heal.dice[2], maximize = false }
    features.run("heal_roll", ctx, hooked, { caster })
    if hooked.maximize then
        for index = 1, #faces do faces[index] = hooked.sides end
    end
    local amount = util.sum(faces)
    local detail = { spell = spell.name, faces = faces, modifier = 0, disciple_of_life = 0 }
    if spell.heal.add_modifier then
        detail.modifier = casting_of(caster, spell.id).modifier
        amount = amount + detail.modifier
    end
    -- Disciple of Life (Life Domain, p. 40): +2 + the slot's level.
    if slot > 0 and caster.stats.features.disciple_of_life then
        detail.disciple_of_life = 2 + slot
        amount = amount + detail.disciple_of_life
    end
    return math.max(0, amount), detail
end

local RESOLVE = {}

function RESOLVE.heal(ctx, caster, _, spell, slot, targets)
    for _, target in ipairs(targets) do
        local amount, detail = heal_amount(ctx, caster, spell, slot)
        damage.heal(ctx, target, amount, caster.id, detail)
    end
end

-- Fields of a data buff the status instance carries for the rules that read it (stats, damage, conditions).
local BUFF_FIELDS = { "condition_immunity", "resistance", "ac_floor", "base_ac" }

function RESOLVE.buff(ctx, caster, spell_id, spell, _, targets, plan)
    local ends = nil
    if not spell.concentration and spell.duration_rounds then ends = duration_ends(caster, rounds_of(ctx, spell)) end
    for _, target in ipairs(targets) do
        local instance = { source = caster.id, spell = spell_id, ac_bonus = spell.ac_bonus,
            concentration = spell.concentration and caster.id or nil, ends = ends, damage_type = plan.damage_type,
            skill = plan.skill, reduce = spell.reduce, check_bonus = spell.check_bonus,
            dc = spell.ward_save and dc_of(ctx, caster, spell_id) or nil, ward_save = spell.ward_save }
        for _, field in ipairs(BUFF_FIELDS) do instance[field] = util.copy(spell[field]) end
        conditions.add(ctx, target, spell.effect, instance)
    end
end

-- Spare the Dying (p. 163): the creature becomes Stable.
function RESOLVE.stabilize(ctx, caster, spell_id, _, _, targets)
    for _, target in ipairs(targets) do
        death.make_stable(ctx, target, caster.id)
        state.emit(ctx, "stabilize", { helper = caster.id, target = target.id, spell = spell_id, result = "stable" })
    end
end

-- Hunter's Mark (p. 141): the caster's attack-roll hits on the marked creature deal extra damage.
function RESOLVE.mark(ctx, caster, spell_id, spell, _, targets)
    for _, target in ipairs(targets) do
        conditions.add(ctx, target, spell.mark, { source = caster.id, spell = spell_id, concentration = caster.id,
            damage = util.copy(spell.mark_damage) })
    end
end

-- Fog Cloud (p. 133): a Sphere of Heavily Obscured fog, kept on the caster (rules/sight.lua).
function RESOLVE.zone(ctx, caster, spell_id, spell, _, _, plan)
    conditions.add(ctx, caster, spell.effect, { source = caster.id, spell = spell_id, col = plan.point.col,
        row = plan.point.row, radius = plan.radius, heavily_obscured = spell.zone.heavily_obscured,
        concentration = spell.concentration and caster.id or nil })
end

-- Shillelagh (p. 162): the caster's Club or Quarterstaff for the duration (M.empowered).
function RESOLVE.self(ctx, caster, spell_id, spell)
    conditions.add(ctx, caster, spell.effect, { source = caster.id, spell = spell_id,
        ends = duration_ends(caster, rounds_of(ctx, spell)) })
end

-- Aid (p. 107): Hit Point maximum and current Hit Points rise by 5 (more with a higher slot).
function RESOLVE.aid(ctx, caster, spell_id, spell, slot, targets)
    local amount = spell.hp_bonus + upcast(spell, "hp", slot)
    for _, target in ipairs(targets) do
        local before = target.health.hp
        target.health.max = target.health.max + amount
        target.health.hp = target.health.hp + amount
        state.put(target, "health")
        conditions.add(ctx, target, "aided", { source = caster.id, spell = spell_id, amount = amount })
        state.emit(ctx, "healed", { who = target.id, source = caster.id, amount = amount, spell = spell.name,
            hp_before = before, hp_after = target.health.hp, max_after = target.health.max })
        if before == 0 then
            target.death = { successes = 0, failures = 0, stable = false }
            state.put(target, "death")
            conditions.remove(ctx, target, "unconscious", "healed")
            conditions.remove(ctx, target, "stable", "healed")
            conditions.remove(ctx, target, "knocked_out", "healed")
        end
    end
end

function RESOLVE.attack(ctx, caster, spell_id, spell, slot, targets)
    for beam, target in ipairs(targets) do
        if not target.conditions.dead then spell_attack(ctx, caster, target, spell_id, spell, slot, nil, beam) end
    end
end

function RESOLVE.save(ctx, caster, spell_id, spell, slot, targets, plan)
    local rolled = nil
    if spell.damage then rolled = roll_damage(ctx, caster, spell_id, spell, slot, M.damage_parts(caster, spell, slot), 1) end
    for _, target in ipairs(targets) do
        save_against(ctx, caster, target, spell_id, spell, rolled, nil, plan)
    end
end

-- Magic Missile (p. 146): every dart hits; a target that casts Shield takes none.
function RESOLVE.darts(ctx, caster, spell_id, spell, slot, targets)
    local shielded = {}
    for _, target in ipairs(targets) do
        if shielded[target.id] == nil then
            shielded[target.id] = target.conditions.shielded ~= nil
                or (target.stats.spellcasting ~= nil and M.react_shield(ctx, target))
        end
    end
    local parts = M.damage_parts(caster, spell, slot)
    for _, target in ipairs(targets) do
        if shielded[target.id] then
            state.emit(ctx, "spell_effect", { caster = caster.id, spell = spell_id, target = target.id,
                blocked_by = "shield" })
        else
            damage.apply(ctx, target, roll_damage(ctx, caster, spell_id, spell, slot, parts, 1),
                { source = caster.id, cause = "spell", spell = spell_id })
        end
    end
end

-- The feed and the resolver must agree on who is inside a blast.
local function area_target(caster, spell, target)
    return not target.conditions.dead
        and (not spell.choose_hostile or hostile(caster, target))
        and (not spell.creature_types or util.contains(spell.creature_types, target.stats.creature_type))
end

function RESOLVE.area(ctx, caster, spell_id, spell, slot, _, plan)
    local rolled = nil
    if spell.damage then rolled = roll_damage(ctx, caster, spell_id, spell, slot, M.damage_parts(caster, spell, slot), 1) end
    for _, entry in ipairs(plan.inside) do
        local target = entry.view
        if area_target(caster, spell, target) then
            if spell.save then
                save_against(ctx, caster, target, spell_id, spell, rolled, entry.cover, plan)
            else
                -- An area with no saving throw (Plant Growth, a buff Emanation): the damage, the
                -- effects and the status land on each creature the spell is meant for.
                if rolled and #rolled > 0 then
                    damage.apply(ctx, target, rolled, { source = caster.id, cause = "spell", spell = spell_id })
                end
                apply_effects(ctx, caster, target, spell_id, spell, spell.on_fail, plan)
                if spell.effect and (not spell.allies or not hostile(caster, target)) then
                    conditions.add(ctx, target, spell.effect, { source = caster.id, spell = spell_id,
                        concentration = spell.concentration and caster.id or nil,
                        ends = (not spell.concentration and spell.duration_rounds)
                            and duration_ends(caster, rounds_of(ctx, spell)) or nil })
                end
            end
        end
    end
end

-- Misty Step (p. 150): teleport up to 30 feet to an unoccupied space you can see.
function RESOLVE.teleport(ctx, caster, spell_id, _, _, _, plan)
    require("rules.movement").teleport(ctx, caster, plan.point.col, plan.point.row, spell_id)
end

-- A spell with effect code: the code does everything after the cast is paid for.
function RESOLVE.custom(ctx, caster, _, spell, slot, _, plan)
    def_of(spell).resolve(ctx, caster, spell, slot, plan)
end

-- A spell that leaves a zone (rules/zones.lua; the data's `persist`): the zone is made, and with
-- `persist.on_cast` the creatures inside are affected at once.
function RESOLVE.persist(ctx, caster, spell_id, spell, slot, _, plan)
    local zones = require("rules.zones")
    local persist = util.copy(spell.persist)
    if persist.parts == nil and spell.damage then persist.parts = M.damage_parts(caster, spell, slot) end
    persist.save = persist.save or spell.save
    persist.effects = persist.effects or spell.on_fail
    persist.dc = persist.dc or dc_of(ctx, caster, spell_id)
    local rec = zones.create(ctx, caster, spell, slot, plan, persist)
    if persist.on_cast then
        for _, entry in ipairs(plan.inside) do zones.trigger(ctx, rec, entry.view, "cast") end
    end
end

function RESOLVE.emanation(ctx, caster, spell_id, spell, slot)
    conditions.add(ctx, caster, spell.effect, { source = caster.id, spell = spell_id, size = spell.area.size,
        dc = dc_of(ctx, caster, spell_id), parts = M.damage_parts(caster, spell, slot), concentration = caster.id })
end

-- How the engine resolves `spell`. A spell with effect code always goes through it ("custom"); a
-- spell its data flags `custom = true` and that has no code yet resolves as nothing (nil: the cast
-- is refused as unsupported_spell), never from the partial data it carries.
local function kind_of(spell)
    if def_of(spell) then return "custom" end
    if spell.custom then return nil end
    if spell.persist then return "persist" end
    if spell.stabilize then return "stabilize" end
    if spell.mark then return "mark" end
    if spell.zone then return "zone" end
    if spell.self_effect then return "self" end
    if spell.heal then return "heal" end
    if spell.hp_bonus then return "aid" end
    if spell.teleport then return "teleport" end
    if spell.area and spell.area.shape == "emanation" then return "emanation" end
    if spell.area then return "area" end
    if spell.darts then return "darts" end
    if spell.attack then return "attack" end
    if spell.save then return "save" end
    if spell.effect then return "buff" end
    return nil
end
M.kind_of = kind_of

local function point_of(action, field)
    local p = action[field]
    if type(p) ~= "table" then return nil end
    local col, row = p.col or p[1], p.row or p[2]
    if math.type(col) ~= "integer" or math.type(row) ~= "integer" then return nil end
    return { col = col, row = row }
end

local function point_in_range(ctx, caster, point, feet)
    return area.point_in_range(ctx, caster, point, feet)
end

-- The number of target picks of a cast (a cast option may add some: Twinned Spell).
function M.target_count(ctx, spell, slot)
    local mods = ctx.cast_mods
    return (spell.targets or 1) + upcast(spell, "targets", slot) + (mods and mods.extra_targets or 0)
end

-- The creatures a cast names: `count` picks (repeats allowed when `repeats`: Eldritch Blast's
-- beams), the chosen command word, damage type and skill. Fills plan.targets.
local function creature_plan(ctx, caster, spell, slot, action, plan, count, repeats)
    local targets, reason = target_list(ctx, caster, spell, action, count)
    if not targets then return nil, reason end
    if not repeats and not distinct(targets) then return nil, "repeated_target" end
    plan.targets = targets
    if spell.command_words then
        if not util.contains(spell.command_words, action.command) then return nil, "no_command" end
        plan.command = action.command
    end
    if spell.damage_types then
        if not util.contains(spell.damage_types, action.damage_type) then return nil, "no_damage_type" end
        plan.damage_type = action.damage_type
    end
    if spell.skill_choice then
        if not require("rules.stats").SKILL_ABILITY[action.skill] then return nil, "no_skill" end
        plan.skill = action.skill
    end
    return plan
end

local plan_cast

-- The aim and squares of an area cast: plan.point, plan.area (the template), plan.inside.
local function area_plan(ctx, caster, spell, action, plan)
    local aim = M.area_aim(spell)
    local point = nil
    if aim ~= "self" then
        point = point_of(action, aim)
        if not point then return nil, "no_" .. aim end
    end
    if aim == "point" then
        local ok, reason = area.point_in_range(ctx, caster, point, reach_of(spell, caster, ctx))
        if not ok then return nil, reason end
    end
    local toward = aim == "toward" and point or point_of(action, "toward")
    local template, reason = area.template(ctx, area_spec(spell, caster, { point = point, toward = toward }))
    if not template then return nil, reason end
    plan.point = point
    plan.area = template
    plan.inside = area.affected(ctx, template, { source = caster, include_source = spell.area.include_caster })
    return plan
end

-- A spell with effect code (rules/spells/all.lua): the code's `plan` checks the action itself;
-- else its `target` names the engine's check: "creatures" (`count` picks, default the spell's),
-- "point" (a square in range), "area" (the spell's `area`, or the code's) or "self".
local function custom_plan(ctx, caster, spell, slot, action, def)
    if def.plan then
        local plan, reason = def.plan(ctx, caster, spell, slot, action)
        if not plan then return nil, reason end
        plan.kind = "custom"
        plan.targets = plan.targets or {}
        return plan
    end
    local plan = { kind = "custom", targets = {} }
    local target = def.target or "self"
    if target == "creatures" then
        local count, repeats = M.target_count(ctx, spell, slot), false
        if def.count then
            count = def.count(caster, spell, slot) + (ctx.cast_mods and ctx.cast_mods.extra_targets or 0)
            repeats = true
        end
        return creature_plan(ctx, caster, spell, slot, action, plan, count, repeats)
    elseif target == "point" then
        local point = point_of(action, "point")
        if not point then return nil, "no_point" end
        local ok, reason = point_in_range(ctx, caster, point, reach_of(spell, caster, ctx))
        if not ok then return nil, reason end
        plan.point = point
        return plan
    elseif target == "area" then
        -- A cast-time form (`action.form`) picks one of the code's `area_forms` (Blade Barrier's ring).
        local form = def.area_forms and action.form and def.area_forms[action.form]
        if action.form and def.area_forms and not form then return nil, "unknown_form" end
        local shape = form or def.area
        local area_spell = shape and setmetatable({ area = shape }, { __index = spell }) or spell
        if not area_spell.area then return nil, "no_area" end
        local planned, reason = area_plan(ctx, caster, area_spell, action, plan)
        if not planned then return nil, reason end
        planned.area_form = form
        -- Creatures chosen inside the area (Mass Cure Wounds' six): `action.targets` ids, each caught
        -- by the area, at most `def.max_targets` (default the spell's `targets`).
        if action.targets then
            local limit = def.max_targets or spell.targets or #planned.inside
            if #action.targets > limit then return nil, "too_many_targets" end
            local caught = {}
            for _, entry in ipairs(planned.inside) do caught[entry.view.id] = entry.view end
            for _, id in ipairs(action.targets) do
                if not caught[id] then return nil, "not_in_area" end
                planned.targets[#planned.targets + 1] = caught[id]
                caught[id] = nil
            end
        end
        return planned
    elseif target == "self" then
        return plan
    end
    error("spell effect " .. spell.id .. ": unknown target " .. tostring(target))
end

-- Check the targets of a cast. Returns a plan { kind, targets, inside, point } or nil, reason.
function plan_cast(ctx, caster, spell, slot, action)
    local kind = kind_of(spell)
    local plan = { kind = kind, targets = {} }
    if kind == "custom" then return custom_plan(ctx, caster, spell, slot, action, def_of(spell)) end
    if kind == "darts" or (kind == "attack" and spell.rays) then
        local count = (spell.darts or spell.rays) + upcast(spell, spell.darts and "darts" or "rays", slot)
        local targets, reason = target_list(ctx, caster, spell, action, count)
        if not targets then return nil, reason end
        while #targets < count do targets[#targets + 1] = targets[#targets] end
        plan.targets = targets
    elseif kind == "heal" or kind == "aid" or kind == "buff" or kind == "save" or kind == "attack"
        or kind == "stabilize" or kind == "mark" then
        return creature_plan(ctx, caster, spell, slot, action, plan, M.target_count(ctx, spell, slot))
    elseif kind == "zone" then
        local point = point_of(action, "point")
        if not point then return nil, "no_point" end
        local ok, reason = point_in_range(ctx, caster, point, reach_of(spell, caster, ctx))
        if not ok then return nil, reason end
        plan.point = point
        plan.radius = spell.zone.radius + upcast(spell, "radius", slot)
    elseif kind == "self" then
        local armed = false
        for _, entry in ipairs(caster.stats.attacks) do
            if entry.weapon and util.contains(spell.weapons, entry.weapon) then armed = true end
        end
        if not armed then return nil, "no_spell_weapon" end
    elseif kind == "area" or kind == "persist" then
        return area_plan(ctx, caster, spell, action, plan)
    elseif kind == "teleport" then
        local point = point_of(action, "point")
        if not point then return nil, "no_point" end
        local ok, reason, distance = point_in_range(ctx, caster, point, spell.teleport)
        if not ok then return nil, reason end
        if distance == 0 then return nil, "same_square" end
        local occupants = grid.occupants(caster, state.all(ctx))
        local width = grid.width(caster.info.size)
        if not grid.space_open(ctx, point.col, point.row, width) or grid.occupied(point.col, point.row, width, occupants) then
            return nil, "occupied"
        end
        plan.point = point
    elseif kind == "summon" then
        local point = point_of(action, "point")
        if not point then return nil, "no_point" end
        local ok, reason = point_in_range(ctx, caster, point, reach_of(spell, caster, ctx))
        if not ok then return nil, reason end
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or not hostile(caster, target) then return nil, "invalid_target" end
        if grid.distance_between(point.col, point.row, 1, target.pos.col, target.pos.row, grid.width(target.info.size)) > 5 then
            return nil, "out_of_reach"
        end
        plan.point = point
        plan.targets = { target }
    elseif kind ~= "emanation" then
        return nil, "unsupported_spell"
    end
    return plan
end

-- The pool of a free cast of `spell_id` (a sheet's `free_use`: Favored Enemy's Hunter's Mark,
-- Magic Initiate's level 1 spell, Signature Spells' one pool per spell), when a use is left, or
-- "at_will" for a spell the sheet marks `at_will = true` (Spell Mastery: no use limit).
local function free_pool(caster, spell_id)
    local own = caster.stats.spellcasting.by_spell and caster.stats.spellcasting.by_spell[spell_id]
    if own and own.at_will then return "at_will" end
    local pool = own and own.free_use
    if pool and features.left(caster, pool) > 0 then return pool end
    return nil
end

--- The level `view` can cast `spell_id` at as a Reaction: its lowest slot of the spell's level or higher,
--- else the level of a free cast from its own pool (a monster's Shield or Counterspell), else nil.
function M.reaction_level(view, spell_id)
    local level = M.lowest_slot(view, data[spell_id].level)
    if level then return level end
    if free_pool(view, spell_id) then
        local own = view.stats.spellcasting.by_spell[spell_id]
        return own.level or data[spell_id].level
    end
    return nil
end

---------------------------------------------------------------- Sanctuary

-- Sanctuary (p. 159): a creature that targets the warded creature with an attack roll or a
-- damaging spell makes a Wisdom save; on a failure it must choose a new target or lose the attack.
-- Returns nil (go ahead), "turned" (failed now: the attack or spell is not made and nothing is
-- spent, so it may pick another target) or "refused" (it already failed against this creature this
-- turn). Disclosed: the attacker keeps the attack or spell for another target or another use.
function M.sanctuary(ctx, attacker, target)
    local entry = target.conditions.sanctuary
    if not entry or attacker.id == target.id then return nil end
    local failed = attacker.res.sanctuary_failed or {}
    if failed[target.id] == stamp() then return "refused" end
    local instance = entry.instances[1]
    local result = saves.roll(ctx, attacker, instance.ward_save or "wis", instance.dc,
        { reason = "sanctuary", source = instance.source })
    state.emit(ctx, "sanctuary", { attacker = attacker.id, target = target.id, saved = result.success })
    if result.success then return nil end
    failed[target.id] = stamp()
    attacker.res.sanctuary_failed = failed
    state.put(attacker, "res")
    return "turned"
end

-- Whether `attacker` already failed its Sanctuary save against `target` this turn.
function M.sanctuary_refused(attacker, target)
    return target.conditions.sanctuary ~= nil
        and (attacker.res.sanctuary_failed or {})[target.id] == stamp()
end

-- The ward ends when the warded creature makes an attack roll, casts a spell or deals damage.
function M.end_sanctuary(ctx, view, reason)
    if view.conditions.sanctuary then conditions.remove(ctx, view, "sanctuary", reason) end
end

local function ward_check(ctx, caster, spell, plan)
    if not spell.damage or not (plan.kind == "attack" or plan.kind == "save" or plan.kind == "darts"
        or plan.kind == "custom") then
        return nil
    end
    local seen = {}
    for _, target in ipairs(plan.targets) do
        if not seen[target.id] then
            seen[target.id] = true
            local ward = M.sanctuary(ctx, caster, target)
            if ward then return ward end
        end
    end
    return nil
end

-- The cast-option context handed to the `cast_options` hook and kept as `ctx.cast_mods` while the
-- cast resolves. Read-only: caster, spell, spell_data, slot, action, how. May change: cost,
-- reach, extra_targets, dc_bonus, duration_rounds, max_damage, careful (set of target ids),
-- disadvantage (set of target ids whose save has Disadvantage), subtle, refuse (a reason: the cast
-- is refused, nothing spent), notes (ids shown in the spell_cast event), data (free table for the
-- feature's own fields, read again in its spell_damage and spell_resolved hooks), commit (functions
-- run once the cast is paid for: spend Sorcery Points there, never in the hook).
local function cast_mods(ctx, caster, spell_id, spell, slot, action, how)
    local hooked = features.run("cast_options", ctx, { caster = caster, spell = spell_id, spell_data = spell,
        slot = slot, action = action, how = how, cost = spell.cast, reach = base_reach(spell, caster),
        extra_targets = 0, dc_bonus = 0, duration_rounds = spell.duration_rounds, max_damage = false,
        careful = {}, disadvantage = {}, subtle = false, refuse = nil, notes = {}, data = {}, commit = {} },
        { caster })
    return hooked
end

local COSTS = { action = true, bonus_action = true, reaction = true }

-- action: { kind = "cast", spell, level (slot level; default the lowest that fits), free (true: a
-- free cast from the sheet's `free_use` pool or `at_will`, at the spell's level), target | targets |
-- point | toward, command, damage_type, skill }.
-- how (for features that cast; the Magic action passes none): { no_slot = true (cast with no slot,
-- at `level` or the spell's, e.g. Divine Intervention), no_cost = true (the feature already paid
-- the action), ignore_known = true (the spell need not be prepared), reaction = true (a Reaction
-- cast: Counterspell) }.
local function cast_inner(ctx, caster, action, how)
    local spell_id = action.spell
    local spell = data[spell_id]
    if not spell then return false, "unknown_spell" end
    if not how.ignore_known and not M.known(caster, spell_id) then return false, "spell_not_prepared" end
    if conditions.incapacitated(caster) then return false, "incapacitated" end
    if spell.cast == "reaction" and not how.reaction then return false, "reaction_spell" end
    if action.token_command then return M.command_token(ctx, caster, action, spell) end
    local blocked = require("rules.zones").cast_blocked(ctx, caster, spell)
    if blocked then return false, blocked end
    if action.move then return M.move_zone(ctx, caster, action, spell) end
    if armor_cast_blocked(caster) then return false, "non_proficient_armor" end
    -- The slot the cast would use. A slot problem is reported after the action cost (a cast option
    -- may change the cost: Quickened Spell), so `slot_error` waits.
    local slot, pool, slot_error = 0, nil, nil
    if how.reaction and not action.free and spell.level > 0 and not M.lowest_slot(caster, spell.level)
        and free_pool(caster, spell_id) then
        -- A creature with no slot left casts its Reaction spell from its own pool (a monster's Shield).
        action = util.copy(action)
        action.free = true
    end
    if spell.level > 0 and how.no_slot then
        slot = how.level or spell.level
    elseif spell.level > 0 and action.free then
        pool = free_pool(caster, spell_id)
        if not pool then slot_error = "no_free_use" end
        local own = caster.stats.spellcasting.by_spell and caster.stats.spellcasting.by_spell[spell_id]
        slot = action.level or (own and own.level) or spell.level
    elseif spell.level > 0 then
        slot = action.level or M.lowest_slot(caster, spell.level)
        if slot_spent_this_turn(caster) then
            slot_error = "one_slot_per_turn"
        elseif math.type(slot) ~= "integer" or slot < spell.level then
            slot_error = "no_slot"
        else
            local pact = caster.stats.spellcasting.pact
            if pact and slot == pact.level and features.left(caster, "pact_magic") > 0 then
                pool = "pact_magic"
            elseif ((caster.res.slots or {})[slot] or 0) <= 0 then
                slot_error = "no_slot"
            end
        end
        if slot_error and math.type(slot) ~= "integer" then slot = spell.level end
    end
    local mods = cast_mods(ctx, caster, spell_id, spell, slot, action, how)
    if mods.refuse then return false, mods.refuse end
    local som_blocked, used_free_stow = somatic_blocked(caster, spell, mods, how)
    if som_blocked then return false, "no_free_hand" end
    if material_blocked(caster, spell_id, spell) then return false, "missing_material_component" end
    if not COSTS[mods.cost] then error("cast option cost " .. tostring(mods.cost) .. " is not a cost") end
    ctx.cast_mods = mods
    local cost = mods.cost
    if not how.no_cost and (caster.res[cost] or 0) <= 0 then return false, "no_" .. cost end
    if slot_error then return false, slot_error end
    local window = nil
    if spell.after_hit then
        -- A smite: cast as a Bonus Action right after a melee weapon hit (open_hit_window).
        window = caster.res.hit_window
        if not window or window.stamp ~= stamp() then return false, "no_hit_window" end
        action = util.copy(action)
        action.target = action.target or window.target
    end
    local plan, reason = plan_cast(ctx, caster, spell, slot, action)
    if not plan then return false, reason end
    if window then plan.hit_target = state.get(ctx, window.target) end
    local ward = ward_check(ctx, caster, spell, plan)
    if ward == "refused" then return false, "sanctuary" end
    if ward == "turned" then return true end
    local event = { kind = "spell_cast", caster = caster.id, spell = spell_id, level = slot, cast = cost,
        components = spell.components, point = plan.point }
    local counter = caster.res.countered
    if counter then
        -- Counterspell (p. 120) was cast and its save failed: the spell fails, no slot is expended.
        caster.res.countered = nil
        state.put(caster, "res")
        if not how.no_cost then caster.res[cost] = caster.res[cost] - 1 end
        state.put(caster, "res")
        state.emit(ctx, "spell_countered", { caster = caster.id, spell = spell_id, level = slot, by = counter.by })
        return true
    end
    -- Reactions that may interrupt the cast (Counterspell): offered to their casters, who choose.
    if next(how) == nil and require("rules.reactions").interrupt(ctx, caster, action, event) then return true end
    local countered_by = M.intercept(ctx, caster, spell_id, spell, slot, plan, cost)
    if countered_by then
        -- Counterspell (p. 120): the spell fails and no slot is expended; the action is.
        if not how.no_cost then caster.res[cost] = caster.res[cost] - 1 end
        state.put(caster, "res")
        state.emit(ctx, "spell_countered", { caster = caster.id, spell = spell_id, level = slot, by = countered_by })
        return true
    end

    if window then
        caster.res.hit_window = nil
    end
    if not how.no_cost then caster.res[cost] = caster.res[cost] - 1 end
    if pool == "at_will" then
        state.put(caster, "res")
    elseif pool then
        -- A Pact Magic slot is a spell slot: one per turn, like any other.
        if pool == "pact_magic" then caster.res.slot_turn = stamp() end
        features.spend(caster, pool)
    elseif slot > 0 and not how.no_slot then
        spend_cast_slot(ctx, caster, spell_id, slot)
    else
        state.put(caster, "res")
    end
    consume_material_component(caster, spell_id, spell)
    if used_free_stow then
        caster.res.turn = caster.res.turn or {}
        caster.res.turn.weapon_stowed = true
        state.put(caster, "res")
    end
    for _, commit in ipairs(mods.commit) do commit() end
    -- Each target's cover against the caster (rules/grid.lua), for the page's lines of fire.
    local ids, covers, everyone = {}, {}, state.all(ctx)
    for _, target in ipairs(plan.targets) do
        ids[#ids + 1] = target.id
        if target.id ~= caster.id then covers[target.id] = grid.cover(ctx, caster, target, everyone) end
    end
    if plan.kind == "area" and spell.damage then
        -- A blast uses cover from its origin. Keep plan.targets unchanged:
        -- a spell aimed at a point still resolves through plan.inside once.
        for _, entry in ipairs(plan.inside) do
            if area_target(caster, spell, entry.view) then
                ids[#ids + 1] = entry.view.id
                covers[entry.view.id] = entry.cover
            end
        end
    end
    local from_slot = slot > 0 and not pool and not how.no_slot
    state.emit(ctx, "spell_cast", { caster = caster.id, spell = spell_id, name = spell.name, level = slot,
        cast = cost, targets = ids, covers = next(covers) and covers or nil, point = plan.point,
        slots_left = from_slot and caster.res.slots[slot] or nil,
        free_use = pool, uses_left = (pool and pool ~= "at_will") and features.left(caster, pool) or nil,
        command = plan.command, damage_type = plan.damage_type, skill = plan.skill,
        area = plan.area and area.event(plan.area) or nil, options = #mods.notes > 0 and mods.notes or nil,
        subtle = mods.subtle or nil })
    -- A spell with a Verbal component ends Hide (p. 183); every spell here has one.
    if caster.conditions.hidden then
        conditions.remove(ctx, caster, "hidden", "cast_spell")
        conditions.remove(ctx, caster, "invisible", "cast_spell", function(i) return i.source == "hide" end)
    end
    M.end_sanctuary(ctx, caster, "cast_spell")
    if spell.concentration then concentration.start(ctx, caster, spell_id, rounds_of(ctx, spell)) end
    RESOLVE[plan.kind](ctx, caster, spell_id, spell, slot, plan.targets, plan)
    if caster.conditions.time_stop then
        for _, target in ipairs(plan.targets or {}) do
            if target.id ~= caster.id then
                M.break_time_stop(ctx, caster.id, "affected_other")
                break
            end
        end
    end
    features.run("spell_resolved", ctx, { caster = caster, spell = spell_id, spell_data = spell, slot = slot,
        plan = plan, mods = mods }, { caster })
    return true
end

--- Cast a spell. Returns true, or false and a reason. `how` is for features that cast (see above).
function M.cast(ctx, caster, action, how)
    local outer = ctx.cast_mods
    ctx.cast_mods = nil
    local ok, reason = cast_inner(ctx, caster, action, how or {})
    ctx.cast_mods = outer
    return ok, reason
end

--- A creature's Reactions that interrupt a cast: each other living creature that knows a spell whose
--- code has `intercept(ctx, reactor, event, slot)` (Counterspell) and a Reaction and slot left is
--- asked, in encounter order, with event = { kind = "spell_cast", caster = id, spell, level, cast,
--- components, point }. The code decides by its own policy and casts through M.cast_reaction; it
--- returns true when the cast is stopped. Returns the id of the creature that stopped it, or nil.
function M.intercept(ctx, caster, spell_id, spell, slot, plan, cost)
    local effects = require("rules.spells.all")
    local event = { kind = "spell_cast", caster = caster.id, spell = spell_id, level = slot, cast = cost,
        components = spell.components, point = plan.point }
    for _, view in ipairs(state.all(ctx)) do
        local casting = view.stats.spellcasting
        if view.id ~= caster.id and casting and not view.conditions.dead and (view.res.reaction or 0) > 0 then
            for _, id in ipairs(casting.prepared or {}) do
                local def = effects[id]
                local reactor_slot = def and def.intercept and M.reaction_level(view, id)
                if reactor_slot and def.intercept(ctx, view, event, reactor_slot) then return view.id end
            end
        end
    end
    return nil
end

--- React to something that happened (Hellish Rebuke after damage, Feather Fall on a fall): each living
--- creature that knows a spell whose code has `react(ctx, reactor, event, slot)` and a Reaction and slot
--- left is asked; the code decides and casts through M.cast_reaction and returns true when it did.
--- `event` = { kind = "damaged" | "falling" | ..., ... }. Returns how many reacted. C's code calls it
--- (requests-G.md).
function M.react(ctx, event)
    local effects = require("rules.spells.all")
    local count = 0
    for _, view in ipairs(state.all(ctx)) do
        local casting = view.stats.spellcasting
        if casting and not view.conditions.dead and (view.res.reaction or 0) > 0 then
            for _, id in ipairs(casting.prepared or {}) do
                local def = effects[id]
                local slot = def and def.react and M.reaction_level(view, id)
                if slot and (view.res.reaction or 0) > 0 and def.react(ctx, view, event, slot) then count = count + 1 end
            end
        end
    end
    return count
end

--- Open the window for a smite: `attacker` just hit `target` with a melee weapon attack or Unarmed
--- Strike; until its turn ends it may cast a spell flagged `after_hit` as a Bonus Action on that target
--- (Searing Smite, Shining Smite, Ensnaring Strike, Divine Smite). C's attack code calls it after the
--- hit's damage (requests-G.md).
function M.open_hit_window(ctx, attacker, target)
    attacker.res.hit_window = { target = target.id, stamp = stamp() }
    state.put(attacker, "res")
end

--- Extra turns in a row for `caster`, right after the current one (Time Stop: 1d4 + 1 turns). Nobody
--- else acts between them; each starts and ends like any turn. The caller rolls the count.
function M.extra_turns(ctx, caster, count)
    local turn = state.turn()
    local at = nil
    for index, id in ipairs(turn.order) do
        if id == caster.id and index >= turn.index then
            at = index
            break
        end
    end
    if not at then return false end
    for _ = 1, count do table.insert(turn.order, at + 1, caster.id) end
    state.set_turn(turn)
    state.emit(ctx, "extra_turns", { who = caster.id, count = count })
    return true
end

--- Everything that ends by itself, checked at every turn start and end: summons, shapes, banishments
--- and spells with an ending effect (`M.on_end`).
function M.sweep(ctx)
    require("rules.summons").sweep(ctx)
    require("rules.forms").sweep(ctx)
    require("rules.banish").sweep(ctx)
    for _, view in ipairs(state.all(ctx)) do
        local pending = view.res.on_end
        if pending then
            local ids = {}
            for id in pairs(pending) do ids[#ids + 1] = id end
            table.sort(ids)
            for _, id in ipairs(ids) do
                local entry = pending[id]
                if not view.conditions[entry.status] then
                    pending[id] = nil
                    state.put(view, "res")
                    local def = def_of(data[id])
                    if def and def.on_end then def.on_end(ctx, view, entry.record) end
                end
            end
        end
    end
end

--- Register an effect that happens when `caster`'s spell ends (Delayed Blast Fireball's burst): `record`
--- (plain data, kept in the ECS) is handed to the spell code's `on_end(ctx, caster, record)` once the
--- Concentration or duration is over. opts: { concentration = true, rounds = n } as the spell says.
function M.on_end(ctx, caster, spell_id, record, opts)
    opts = opts or {}
    local status = "pending_" .. spell_id
    conditions.add(ctx, caster, status, { source = caster.id, spell = spell_id, quiet = true,
        concentration = opts.concentration and caster.id or nil,
        ends = opts.rounds and duration_ends(caster, opts.rounds) or nil })
    caster.res.on_end = caster.res.on_end or {}
    caster.res.on_end[spell_id] = { status = status, record = record }
    state.put(caster, "res")
end

--- Move `view` to `point` ({ col, row }) at once (Dimension Door, Thunder Step, Teleport's arrival): the
--- square must be open and free. Returns true, or false and a reason.
function M.place(ctx, view, point, source)
    local width = grid.width(view.info.size)
    if not grid.space_open(ctx, point.col, point.row, width)
        or grid.occupied(point.col, point.row, width, grid.occupants(view, state.all(ctx))) then
        return false, "occupied"
    end
    require("rules.movement").teleport(ctx, view, point.col, point.row, source)
    return true
end

--- The zone move of a persistent spell cast again (Flaming Sphere's Bonus Action, Moonbeam's Magic
--- action): action { kind = "cast", spell, move = true, point }; the zone's `persist.move` = { cost, ft }.
function M.move_zone(ctx, caster, action, spell)
    local zones = require("rules.zones")
    local rec = zones.of(ctx, caster, spell.id)
    local move = rec and rec.instance.move
    if not move then return false, "no_zone" end
    local point = point_of(action, "point")
    if not point then return false, "no_point" end
    if (caster.res[move.cost] or 0) <= 0 then return false, "no_" .. move.cost end
    local from = rec.instance.origin
    if grid.distance_between(from.col, from.row, 1, point.col, point.row, 1) > move.ft then return false, "too_far" end
    caster.res[move.cost] = caster.res[move.cost] - 1
    state.put(caster, "res")
    local at, rammed = point, nil
    if move.ram then at, rammed = zones.ram_path(ctx, rec, from, point) end
    zones.move(ctx, rec, at, rec.instance.toward)
    if rammed then zones.ram(ctx, rec, rammed) end
    return true
end

--- Plan the command of the spell token `caster` made with `spell` (see M.command_token): returns the plan
--- { token, cost, to = { col, row } or nil, strike } or nil and the reason. `spell.token` = { cost =
--- "bonus_action" | "action" | "none", move = ft | { speed_multiple = n }, strike = false }.
function M.token_command_plan(ctx, caster, action, spell, opts)
    local summons = require("rules.summons")
    local rules = spell.token
    if not rules then return nil, "not_a_token_spell" end
    local token = nil
    for _, view in ipairs(summons.of(ctx, caster, spell.id)) do
        if view.info.token and view.conditions[summons.STATUS] then token = view end
    end
    if not token then return nil, "no_token" end
    -- `cost = "none"`: a token nobody commands (Conjure Elemental's spirit acts only through its trigger).
    if rules.cost == "none" then return nil, "token_not_commanded" end
    local free_cast = opts and opts.free -- the cast itself commands the token (Arcane Hand's first strike)
    if not free_cast and token.conditions[summons.STATUS].instances[1].made == stamp() then
        return nil, "token_made_this_turn"
    end
    local cost = rules.cost or "bonus_action"
    if not free_cast and (caster.res[cost] or 0) <= 0 then return nil, "no_" .. cost end
    -- `move` is feet, or { speed_multiple = n } times the caster's Speed (Mislead's double); a token with
    -- no `move` stays where it stands (Conjure Elemental's spirit).
    local feet = rules.move
    if type(feet) == "table" then feet = caster.stats.speed * feet.speed_multiple end
    local occupants = grid.occupants(token, state.all(ctx))
    local function free(col, row)
        return grid.space_open(ctx, col, row, 1) and not grid.occupied(col, row, 1, occupants)
    end
    local function moved(col, row)
        return grid.distance_between(token.pos.col, token.pos.row, 1, col, row, 1)
    end
    if rules.strike == false then
        -- A move only (Faithful Hound): to `action.point`, no attack.
        local point = point_of(action, "point")
        if not point then return nil, "no_point" end
        if not feet or moved(point.col, point.row) > feet then return nil, "too_far" end
        if not free(point.col, point.row) then return nil, "occupied" end
        return { token = token, cost = cost, to = point, strike = false }
    end
    local target = state.get(ctx, action.target)
    if not target or target.conditions.dead or target.info.token or not hostile(caster, target) then
        return nil, "no_target"
    end
    if not feet then return { token = token, cost = cost, strike = true, target = target } end
    -- The free square beside the target that costs the token the least move.
    local width = grid.width(target.info.size)
    local best, best_cost = nil, nil
    for row = target.pos.row - 1, target.pos.row + width do
        for col = target.pos.col - 1, target.pos.col + width do
            local inside = col >= target.pos.col and col < target.pos.col + width and row >= target.pos.row
                and row < target.pos.row + width
            if not inside and free(col, row) then
                local cost_ft = moved(col, row)
                if cost_ft <= feet and (not best_cost or cost_ft < best_cost) then
                    best, best_cost = { col = col, row = row }, cost_ft
                end
            end
        end
    end
    if not best then return nil, "too_far" end
    return { token = token, cost = cost, to = best, strike = true, target = target }
end

--- Command the spell token `caster` made with `spell` (Spiritual Weapon, Arcane Sword, Conjure Fey,
--- Faithful Hound): action { kind = "cast", spell, token_command = true, target | point }. The cost is
--- spent from the caster, the token moves (to the free square beside the target that costs it the least
--- move, or to `point` when the spell's `token.strike` is false) and, unless `strike` is false, makes
--- the spell's own attack from there with the caster's numbers at the slot it was made with. A token
--- cannot be commanded the turn it was made (`token_made_this_turn`). `opts.free` is the cast that made
--- the token commanding it at once (no cost, no wait).
function M.command_token(ctx, caster, action, spell, opts)
    local plan, reason = M.token_command_plan(ctx, caster, action, spell, opts)
    if not plan then return false, reason end
    local token = plan.token
    if plan.target then
        local ward = M.sanctuary(ctx, caster, plan.target)
        if ward == "refused" then return false, "sanctuary" end
        if ward == "turned" then return true end
    end
    if not (opts and opts.free) then caster.res[plan.cost] = caster.res[plan.cost] - 1 end
    state.put(caster, "res")
    if plan.to then
        token.pos.col, token.pos.row = plan.to.col, plan.to.row
        state.put(token, "pos")
        state.emit(ctx, "token_moved", { who = token.id, spell = spell.id, to = plan.to })
    end
    if plan.strike then
        local slot = token.conditions.summoned.instances[1].slot or spell.level
        -- The spell's code may give the token other things to do (`token_command(ctx, caster, spell, slot, plan,
        -- action)`, e.g. Arcane Hand's `action.option`); it returns false for the spell's own attack.
        local def = def_of(spell)
        if not (def and def.token_command and def.token_command(ctx, caster, spell, slot, plan, action)) then
            spell_attack(ctx, caster, plan.target, spell.id, spell, slot, { col = token.pos.col, row = token.pos.row })
        end
    end
    return true
end

--- Cancel the extra turns `caster` still has in a row (Time Stop ends): the copies of its id that follow
--- the current turn in the order.
function M.cancel_extra_turns(ctx, caster)
    local turn = state.turn()
    local kept, removed = {}, 0
    for index, id in ipairs(turn.order) do
        if id == caster.id and index > turn.index and turn.order[index - 1] == caster.id then
            removed = removed + 1
        else
            kept[#kept + 1] = id
        end
    end
    if removed == 0 then return 0 end
    turn.order = kept
    state.set_turn(turn)
    state.emit(ctx, "extra_turns_ended", { who = caster.id, removed = removed })
    return removed
end

--- End Time Stop for `caster_id` at once: the status goes and the extra turns still to come are
--- cancelled. Called when one of its actions or effects affects another creature (spell casts and zone
--- triggers call it here; C's attack and damage code calls it for weapon attacks, requests-G.md) or when
--- it moves more than 1,000 ft from where it was cast. Does nothing when Time Stop is not running.
function M.break_time_stop(ctx, caster_id, why)
    local caster = state.get(ctx, caster_id)
    if not caster or not caster.conditions.time_stop then return false end
    conditions.remove(ctx, caster, "time_stop", why)
    M.cancel_extra_turns(ctx, caster)
    state.emit(ctx, "time_stop_ended", { who = caster_id, why = why })
    return true
end

--- Check a cast without paying for it (Wish duplicating a spell): returns the plan, or nil and the reason.
function M.dry_run(ctx, caster, spell_id, slot, action)
    local spell = data[spell_id]
    if not spell then return nil, "unknown_spell" end
    local outer = ctx.cast_mods
    ctx.cast_mods = nil
    local plan, reason = plan_cast(ctx, caster, spell, slot, action)
    ctx.cast_mods = outer
    return plan, reason
end

--- Bring `target` back from death with `hit_points` (Revivify, p. 159).
function M.revive(ctx, target, hit_points, source)
    target.conditions.dead = nil
    target.health.hp = math.max(1, math.min(hit_points, target.health.max))
    target.death = { successes = 0, failures = 0, stable = false }
    state.put(target, "conditions")
    state.put(target, "health")
    state.put(target, "death")
    for _, name in ipairs({ "unconscious", "stable", "knocked_out" }) do
        conditions.remove(ctx, target, name, "revived")
    end
    state.emit(ctx, "revived", { who = target.id, source = source, hp = target.health.hp })
end

--- A Reaction cast of `spell_id` (Counterspell, Feather Fall, Hellish Rebuke, Shield-likes). `fields`
--- are the cast action's fields (target, level...). Returns true, or false and a reason.
function M.cast_reaction(ctx, caster, spell_id, fields)
    local action = { kind = "cast", spell = spell_id }
    for key, value in pairs(fields or {}) do action[key] = value end
    return M.cast(ctx, caster, action, { reaction = true })
end

--- Reaction offers of spell effect code for a trigger `event` (appended to `list`): each living
--- creature that knows a spell whose code has `reaction_offers(event, list, view, slot)` and has a
--- Reaction and a slot of its level left. C's reaction code calls this beside features.reaction_offers.
function M.reaction_offers(ctx, event, list)
    local effects = require("rules.spells.all")
    for _, view in ipairs(state.all(ctx)) do
        local casting = view.stats.spellcasting
        if casting and not view.conditions.dead and (view.res.reaction or 0) > 0 then
            for _, id in ipairs(casting.prepared or {}) do
                local def = effects[id]
                local slot = def and def.reaction_offers and M.reaction_level(view, id)
                if slot then def.reaction_offers(event, list, view, slot) end
            end
        end
    end
end

---------------------------------------------------------------- spells that change other rules

-- Hunter's Mark (p. 141): the extra damage part when `attacker` hits `target` with an attack roll.
function M.mark_damage(attacker, target)
    local instance = conditions.from(target, "hunters_mark", attacker.id)
    if not instance then return nil end
    return { dice = { instance.damage.dice[1], instance.damage.dice[2] }, bonus = 0, type = instance.damage.type,
        source = "hunters_mark" }
end

-- Hunter's Mark: a Bonus Action moves the mark to a new creature once the marked one has dropped
-- to 0 Hit Points (p. 141). action: { kind = "move_mark", target }.
function M.move_mark(ctx, caster, action)
    local spell = data.hunters_mark
    local concentrating = caster.conditions.concentrating
    if not concentrating or concentrating.instances[1].spell ~= "hunters_mark" then return false, "no_mark" end
    local found_down = false
    for _, other in ipairs(state.all(ctx)) do
        if conditions.from(other, spell.mark, caster.id) then
            if other.health.hp > 0 and not other.conditions.dead then
                return false, "mark_holds"
            end
            found_down = true
        end
    end
    if not found_down then return false, "mark_not_dropped" end
    if (caster.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
    if conditions.incapacitated(caster) then return false, "incapacitated" end
    local target = action.target and state.get(ctx, action.target)
    local ok, reason = valid_target(ctx, caster, spell, target)
    if not ok then return false, reason end
    caster.res.bonus_action = caster.res.bonus_action - 1
    state.put(caster, "res")
    for _, other in ipairs(state.all(ctx)) do
        conditions.remove(ctx, other, spell.mark, "moved", function(i) return i.source == caster.id end)
    end
    state.emit(ctx, "spell_effect", { caster = caster.id, spell = "hunters_mark", moved_to = target.id })
    RESOLVE.mark(ctx, caster, "hunters_mark", spell, 0, { target })
    return true
end

function M.move_mark_options(ctx, caster)
    local out = {}
    if (caster.res.bonus_action or 0) <= 0 then return out end
    local concentrating = caster.conditions.concentrating
    if not concentrating or concentrating.instances[1].spell ~= "hunters_mark" then return out end
    local found_down = false
    for _, other in ipairs(state.all(ctx)) do
        if conditions.from(other, "hunters_mark", caster.id) then
            if other.health.hp > 0 and not other.conditions.dead then return out end
            found_down = true
        end
    end
    if not found_down then return out end
    for _, other in ipairs(state.all(ctx)) do
        if valid_target(ctx, caster, data.hunters_mark, other) then
            out[#out + 1] = { kind = "move_mark", target = other.id, bonus_action = true }
        end
    end
    return out
end

-- Shillelagh (p. 162): the caster's Club or Quarterstaff attacks with its spellcasting ability and a
-- larger die while the spell lasts. Returns `entry` itself, or a changed copy.
function M.empowered(attacker, entry)
    if not attacker.conditions.shillelagh or not entry.weapon then return entry end
    local spell = data.shillelagh
    if not util.contains(spell.weapons, entry.weapon) then return entry end
    local casting = casting_of(attacker, "shillelagh")
    local level = attacker.stats.level or 1
    local count, sides = 1, 8
    for _, step in ipairs(spell.weapon_dice) do
        if level >= step[1] then count, sides = step[2], step[3] end
    end
    local copy = util.copy(entry)
    copy.to_hit = casting.attack
    copy.ability = casting.ability
    copy.damage[1].dice = { count, sides }
    copy.damage[1].bonus = casting.modifier
    copy.shillelagh = true
    return copy
end

-- The damage type the caster's enemies deal most (Resistance's choice in legal_actions; apply takes
-- any type the spell lists).
function M.likely_damage_type(ctx, caster)
    local counts, best, best_count = {}, data.resistance.damage_types[1], 0
    for _, other in ipairs(state.all(ctx)) do
        if hostile(caster, other) and not other.conditions.dead then
            for _, entry in ipairs(other.stats.attacks) do
                local damage_type = entry.damage_type
                if damage_type and util.contains(data.resistance.damage_types, damage_type) then
                    counts[damage_type] = (counts[damage_type] or 0) + 1
                end
            end
        end
    end
    for _, damage_type in ipairs(data.resistance.damage_types) do
        if (counts[damage_type] or 0) > best_count then best, best_count = damage_type, counts[damage_type] end
    end
    return best
end

-- Command (p. 116): at the start of its turn a commanded creature follows the word. Returns true
-- when its turn ends at once (Drop, Flee, Grovel, Halt, and Approach once within 5 feet).
-- Disclosed: Approach and Flee move by the cheapest path toward or away from the caster without
-- provoking Opportunity Attacks; Flee takes the Dash action; Drop has no held item to drop here.
function M.follow_command(ctx, view)
    M.sweep(ctx)
    if view.res.banished then return true end -- away: its turn passes (rules/banish.lua)
    require("rules.zones").turn_start(ctx, view)
    local entry = view.conditions.commanded
    if not entry or view.conditions.dead or conditions.incapacitated(view) then return false end
    local instance = entry.instances[1]
    local word = instance.word
    local caster = state.get(ctx, instance.source)
    state.emit(ctx, "command_followed", { who = view.id, word = word, source = instance.source })
    conditions.remove(ctx, view, "commanded", "followed")
    if word == "grovel" then
        conditions.add(ctx, view, "prone", { source = instance.source })
        return true
    end
    if word == "halt" or word == "drop" then return true end
    local movement = require("rules.movement")
    if not caster then return word ~= "approach" end
    if word == "flee" and (view.res.action or 0) > 0 then
        view.res.action = view.res.action - 1
        local turn = movement.turn_of(view)
        turn.dashes = (turn.dashes or 0) + 1
        movement.sync(view)
        state.emit(ctx, "dash", { who = view.id, reason = "command" })
    end
    local best = nil
    local here = grid.distance(view, caster)
    for _, square in ipairs(movement.reachable(ctx, view)) do
        local d = grid.distance_from(view, square.col, square.row, caster)
        local better
        if best == nil then
            better = (word == "approach" and d < here) or (word == "flee" and d > here)
        elseif word == "approach" then
            better = d < best.d or (d == best.d and square.cost < best.square.cost)
        else
            better = d > best.d or (d == best.d and square.cost < best.square.cost)
        end
        if better then best = { square = square, d = d } end
    end
    if best then movement.walk(ctx, view, best.square, "command") end
    if word == "flee" then return true end
    return grid.distance(view, caster) <= 5
end

---------------------------------------------------------------- helpers for spell effect code

-- What rules/spells/<slice>.lua code calls (see rules/features/HOOKS.md, "Spell engines (G)").

--- A spell attack with its damage and on-hit effects; returns the attack result (nil: Total Cover).
--- `from` = { col, row } when the attack comes from elsewhere than the caster (Spiritual Weapon).
M.spell_attack = spell_attack

--- Only the attack roll of a spell attack (no damage, no effects): the attack result and the hook
--- context. `result.hit` and `result.critical` say what happened.
M.spell_attack_roll = roll_spell_attack

--- One target's save against `spell` (its `save` field), taking `rolled` damage (one roll shared by
--- all targets) by the result: returns the save result (`success`, `damage_multiplier`).
M.save_against = save_against

--- Half of rolled parts.
M.halved = halved

--- A spell's saving throw with no damage: ability, DC and source from the cast. opts as saves.roll.
function M.spell_save(ctx, caster, target, spell_id, ability, opts)
    local given = { reason = spell_id, source = caster.id, spell = spell_id }
    for key, value in pairs(opts or {}) do given[key] = value end
    return saves.roll(ctx, target, ability, dc_of(ctx, caster, spell_id), given)
end

--- Roll `parts` (damage parts { dice, bonus, type }) as one spell damage roll of `spell_id` and deal
--- it to `target` ("spell_damage" hook included). `opts`: { slot, critical, half = true (halve it) }.
--- Returns the damage event and the rolled parts.
function M.deal(ctx, caster, target, spell_id, parts, opts)
    opts = opts or {}
    local spell = data[spell_id]
    local rolled = roll_damage(ctx, caster, spell_id, spell, opts.slot or 0, parts, opts.critical and 2 or 1)
    if opts.half then rolled = halved(rolled) end
    return damage.apply(ctx, target, rolled, { source = caster.id, critical = opts.critical, cause = "spell",
        spell = spell_id }), rolled
end

--- Heal `target` by the spell's `heal` field (dice, modifier, Disciple of Life); returns the amount.
function M.heal(ctx, caster, target, spell_id, slot)
    local spell = data[spell_id]
    local amount, detail = heal_amount(ctx, caster, spell, slot or 0)
    damage.heal(ctx, target, amount, caster.id, detail)
    return amount
end

--- Apply `effects` (a spell's on_hit / on_fail list: condition, mark, speed_penalty, push, command)
--- to `target`.
function M.apply_effects(ctx, caster, target, spell_id, effects, plan)
    apply_effects(ctx, caster, target, spell_id, data[spell_id], effects, plan or {})
end

--- Whether `target` is a valid single target of `spell` for `caster` now: true, or false and a reason.
M.valid_target = valid_target

--- The state of the cast under way (nil outside a cast): `dc_bonus`, `duration_rounds`, ...
function M.cast_mods(ctx) return ctx.cast_mods end

---------------------------------------------------------------- choices for legal_actions

local function option(spell_id, spell, slot, caster)
    local out = { kind = "cast", spell = spell_id, level = slot, cast = spell.cast }
    if spell.cast == "bonus_action" then out.bonus_action = true end
    if spell.damage then
        local parts = M.damage_parts(caster, spell, slot)
        out.damage_type = parts[1].type
        out.damage = average_of(parts) * (spell.darts or spell.rays or 1)
    end
    return out
end

-- Cast options open to `caster` now: one per sensible target or aim. Misty Step is not listed
-- (rules.apply takes any legal destination).
function M.options(ctx, caster)
    local out = {}
    local casting = caster.stats.spellcasting
    if not casting or conditions.incapacitated(caster) or armor_cast_blocked(caster) then return out end
    local known = {}
    for _, id in ipairs(casting.cantrips or {}) do known[#known + 1] = id end
    for _, id in ipairs(casting.prepared or {}) do known[#known + 1] = id end
    local everyone = state.all(ctx)
    -- One spell may be listed twice: cast with a slot, and as a free cast (`free = true`).
    local casts = {}
    for _, spell_id in ipairs(known) do
        local spell = data[spell_id]
        if not somatic_blocked(caster, spell, nil) and not material_blocked(caster, spell_id, spell) then
            if spell.level == 0 then
                casts[#casts + 1] = { id = spell_id, slot = 0 }
            else
                if not slot_spent_this_turn(caster) then
                    local slot = M.lowest_slot(caster, spell.level)
                    if slot then casts[#casts + 1] = { id = spell_id, slot = slot } end
                end
                if free_pool(caster, spell_id) then casts[#casts + 1] = { id = spell_id, slot = spell.level, free = true } end
            end
        end
    end
    for _, cast in ipairs(casts) do
        local spell_id, slot = cast.id, cast.slot
        local spell = data[spell_id]
        local kind = kind_of(spell)
        local def = def_of(spell)
        if def and def.area then spell = setmetatable({ area = def.area }, { __index = spell }) end
        local usable = spell.cast ~= "reaction" and (caster.res[spell.cast] or 0) > 0
        if kind == "custom" and def.options then
            for _, action in ipairs(def.options(ctx, caster, spell, slot)) do
                if cast.free then action.free = true end
                out[#out + 1] = action
            end
            usable = false
        elseif kind == "persist" then
            kind = "area"
        elseif kind == "custom" then
            kind = ({ creatures = "custom_creatures", point = "custom_point", area = "area", self = "custom_self" })[
                def.target or "self"]
        end
        if kind == nil then usable = false end
        if spell.after_hit then
            local window = caster.res.hit_window
            if not window or window.stamp ~= stamp() then usable = false end
        end
        if usable and kind ~= "teleport" then
            local function try(fields)
                local action = option(spell_id, spell, slot, caster)
                if cast.free then action.free = true end
                for key, value in pairs(fields) do action[key] = value end
                if spell.after_hit then action.target = action.target or caster.res.hit_window.target end
                for _, id in ipairs(action.targets or { action.target }) do
                    local target = state.get(ctx, id)
                    if spell.damage and target and M.sanctuary_refused(caster, target) then return end
                end
                if plan_cast(ctx, caster, spell, slot, action) then out[#out + 1] = action end
            end
            if kind == "custom_self" then
                try({})
            elseif kind == "custom_point" then
                for _, other in ipairs(everyone) do
                    if hostile(caster, other) and not other.conditions.dead then
                        try({ point = { col = other.pos.col, row = other.pos.row } })
                    end
                end
            elseif kind == "self" then
                if not caster.conditions[spell.effect] then try({}) end
            elseif kind == "zone" then
                if not caster.conditions[spell.effect] then
                    try({ point = { col = caster.pos.col, row = caster.pos.row } })
                end
            elseif kind == "emanation" then
                if not caster.conditions[spell.effect] then try({}) end
            elseif kind == "area" then
                local aim = M.area_aim(spell)
                if aim == "self" then
                    local template = area.template(ctx, area_spec(spell, caster, {}))
                    local affected = template and area.affected(ctx, template,
                        { source = caster, include_source = spell.area.include_caster }) or {}
                    local foes, allies = area.sides(caster, affected)
                    if #foes > 0 then try({ foes = foes, allies = allies }) end
                else
                    local function build(point) return area_spec(spell, caster, { point = point, toward = point }) end
                    for _, offer in ipairs(area.offers(ctx, caster, aim, reach_of(spell), build,
                        { include_source = spell.area.include_caster })) do
                        local square = offer[aim]
                        local target = nil
                        for _, other in ipairs(everyone) do
                            if hostile(caster, other) and other.pos.col == square.col and other.pos.row == square.row then
                                target = other.id
                            end
                        end
                        try({ [aim] = square, target = target, foes = offer.foes, allies = offer.allies })
                    end
                end
            elseif kind == "aid" or (kind == "buff" and (spell.targets or 1) > 1) then
                local picks = {}
                local count = (spell.targets or 1) + upcast(spell, "targets", slot)
                for _, other in ipairs(everyone) do
                    if #picks < count and not hostile(caster, other) and not other.conditions[spell.effect or "aided"]
                        and valid_target(ctx, caster, spell, other) then
                        picks[#picks + 1] = other.id
                    end
                end
                if #picks > 0 then try({ targets = picks }) end
            else
                for _, other in ipairs(everyone) do
                    local wanted = true
                    if kind == "heal" then wanted = other.health.hp < other.health.max end
                    if kind == "buff" then wanted = not other.conditions[spell.effect] and not hostile(caster, other) end
                    if kind == "mark" then wanted = not other.conditions[spell.mark] end
                    if wanted then
                        local choice = {}
                        if spell.command_words then
                            -- Halt costs the target its whole turn; apply takes any of the words.
                            choice.command = "halt"
                        end
                        if spell.damage_types then choice.damage_type = M.likely_damage_type(ctx, caster) end
                        if spell.skill_choice then choice.skill = other.conditions.grappled and "athletics" or "stealth" end
                        if kind == "custom_creatures" then
                            choice.target = other.id
                            try(choice)
                        elseif spell.darts or spell.rays then
                            try({ targets = { other.id } })
                        else
                            choice.target = other.id
                            try(choice)
                        end
                    end
                end
            end
        end
    end
    for _, option_entry in ipairs(M.move_mark_options(ctx, caster)) do out[#out + 1] = option_entry end
    -- Commands of the spell tokens the caster has made (Spiritual Weapon, Arcane Sword): one per target
    -- the token can reach this turn.
    for _, spell_id in ipairs(known) do
        local spell = data[spell_id]
        if spell.token and spell.token.cost ~= "none" and spell.token.strike == false then
            -- A move only: toward the nearest foe (a free square beside it) and a few squares around the token.
            local summons = require("rules.summons")
            local mine = nil
            for _, view in ipairs(summons.of(ctx, caster, spell_id)) do
                if view.info.token and view.conditions[summons.STATUS] then mine = view end
            end
            if mine then
                local spots, nearest, best = {}, nil, nil
                for _, other in ipairs(everyone) do
                    if hostile(caster, other) and not other.conditions.dead and not other.info.token then
                        local d = grid.distance(mine, other)
                        if not best or d < best then nearest, best = other, d end
                    end
                end
                if nearest then
                    local col, row = summons.free_square(ctx, nearest.pos.col, nearest.pos.row, 1, {}, mine)
                    if col then spots[#spots + 1] = { col = col, row = row } end
                end
                local feet = spell.token.move
                if type(feet) == "table" then feet = caster.stats.speed * feet.speed_multiple end
                local squares = (feet or 0) // 5
                local cols, rows = host.grid.size()
                for _, step in ipairs({ { 1, 0 }, { -1, 0 }, { 0, 1 }, { 0, -1 } }) do
                    local col = math.max(0, math.min(cols - 1, mine.pos.col + step[1] * squares))
                    local row = math.max(0, math.min(rows - 1, mine.pos.row + step[2] * squares))
                    spots[#spots + 1] = { col = col, row = row }
                end
                for _, spot in ipairs(spots) do
                    if M.token_command_plan(ctx, caster, { point = spot }, spell) then
                        local entry = { kind = "cast", spell = spell_id, token_command = true, point = spot,
                            cast = spell.token.cost or "bonus_action" }
                        if entry.cast == "bonus_action" then entry.bonus_action = true end
                        out[#out + 1] = entry
                    end
                end
            end
        end
        if spell.token and spell.token.cost ~= "none" and spell.token.strike ~= false then
            for _, other in ipairs(everyone) do
                if hostile(caster, other) and not other.conditions.dead and not other.info.token
                    and not M.sanctuary_refused(caster, other)
                    and M.token_command_plan(ctx, caster, { target = other.id }, spell) then
                    local entry = { kind = "cast", spell = spell_id, token_command = true, target = other.id,
                        cast = spell.token.cost or "bonus_action" }
                    if entry.cast == "bonus_action" then entry.bonus_action = true end
                    if spell.damage then
                        local parts = M.damage_parts(caster, spell, spell.level)
                        entry.damage_type, entry.damage = parts[1].type, average_of(parts)
                    end
                    out[#out + 1] = entry
                end
            end
        end
    end
    return out
end

return M
