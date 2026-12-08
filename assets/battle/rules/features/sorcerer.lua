-- Sorcerer features (SRD 5.2.1 pp. 64-70) and the Draconic Sorcery subclass (pp. 69-70). Numbers
-- by level come from data/classes/sorcerer.lua; a sheet feature set to `true` uses them, a table
-- may override: innate_sorcery = { uses = n }, font_of_magic = { points = n }.
--
-- Spellcasting (p. 64) is read by the core and is not defined here. "Sorcerer spell" means a spell
-- the Sorcerer casts from its own spellcasting (not a feat's or a free use's entry in by_spell).
--
-- Disclosed policy: Seeking Spell rerolls the first missed spell attack roll of a caster who has a
-- Sorcery Point to spend, and spends it; the reroll counts 20 as the crit (the attack_hit context
-- has no crit range). Dragon Wings' restored use costs 3 Sorcery Points when no use is left.
--
-- Waiting on the core (requests-sorcerer.md): the cast-time Metamagic options (Careful, Distant,
-- Empowered, Extended, Heightened, Quickened, Subtle, Transmuted, Twinned, and Arcane Apotheosis's
-- free option), Innate Sorcery's +1 save DC, Empowered Spell's damage rerolls, Elemental Affinity's
-- +CHA to spell damage, and Dragon Wings' flight movement. Their tests are PENDING.
--
-- In the sheet's numbers, or outside a fight: Draconic Resilience (Hit Point maximum and base AC),
-- Draconic Spells (always prepared), Dragon Companion (Summon Dragon, a free cast), Sorcerous
-- Restoration (a Short Rest), Sorcery Incarnate's second option, Arcane Apotheosis (waits on the
-- cast hook above), and the Metamagic option names.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local dice = require("rules.dice")
local conditions = require("rules.conditions")
local sorcerer = require("data.classes.sorcerer")

local M = {}

local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return sorcerer.columns[column][stats.level]
end

local function points(view) return features.left(view, "font_of_magic") end

local function spend_points(view, count) return features.spend(view, "font_of_magic", count) end

-- Regain Sorcery Points up to the table's number (p. 65): points past the maximum are lost.
local function gain_points(view, count)
    local record = view.res.uses and view.res.uses.font_of_magic
    if not record then return 0 end
    local gained = math.min(count, record.max - record.left)
    record.left = record.left + gained
    state.put(view, "res")
    return gained
end

local function innate_active(view) return conditions.from(view, "innate_sorcery", view.id) ~= nil end

local function wings_up(view) return conditions.from(view, "dragon_wings", view.id) ~= nil end

local function sorcerer_spell(view, spell)
    local casting = view.stats.spellcasting
    return spell ~= nil and casting ~= nil and not (casting.by_spell and casting.by_spell[spell])
end

-- The Sorcery Points Innate Sorcery needs now (p. 66): 0 with a use left, 2 with Sorcery Incarnate
-- and none left, else nil (no use).
local function innate_cost(view)
    if features.left(view, "innate_sorcery") > 0 then return 0 end
    if features.has(view, "sorcery_incarnate") then return sorcerer.sorcery_incarnate_cost end
    return nil
end

-- Innate Sorcery (p. 65): a Bonus Action for 1 minute: +1 spell save DC (waits on the core) and
-- Advantage on the attack rolls of the Sorcerer's spells. Two uses per Long Rest.
features.define("innate_sorcery", {
    name = "Innate Sorcery", page = 65,
    uses = function(_, params)
        local max = type(params) == "table" and params.uses or sorcerer.innate_sorcery_uses
        return { max = max, recharge = "long" }
    end,
    offers = function(view, list)
        local cost = innate_cost(view)
        if cost == nil or innate_active(view) or (view.res.bonus_action or 0) <= 0 or cost > points(view) then return end
        list[#list + 1] = { kind = "feature", feature = "innate_sorcery", bonus_action = true,
            uses = cost == 0 and 1 or nil }
    end,
    apply = function(view, _, _, rules_ctx)
        if innate_active(view) then return false, "already_active" end
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        local cost = innate_cost(view)
        if cost == nil then return false, "no_uses" end
        if cost > 0 then
            if not spend_points(view, cost) then return false, "not_enough_points" end
        else
            features.spend(view, "innate_sorcery")
        end
        view.res.bonus_action = view.res.bonus_action - 1
        state.put(view, "res")
        conditions.add(rules_ctx, view, "innate_sorcery", { source = view.id,
            ends = { at = "turn_start", of = view.id, turn = (view.res.turn_count or 0) + sorcerer.innate_sorcery_turns } })
        state.emit(rules_ctx, "innate_sorcery", { who = view.id, points = cost, uses_left = features.left(view, "innate_sorcery") })
        return true
    end,
    attack_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id or not innate_active(me) or not sorcerer_spell(me, ctx.spell) then return end
        ctx.advantage[#ctx.advantage + 1] = "innate_sorcery"
    end,
})

-- Create a spell slot (p. 66) for a Bonus Action; the slot vanishes at the Long Rest.
local function create_slot(view, action, rules_ctx)
    if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
    local rule = sorcerer.create_slot[action.level]
    if not rule then return false, "slot_level" end
    if view.stats.level < rule.level then return false, "sorcerer_level" end
    if not spend_points(view, rule.cost) then return false, "not_enough_points" end
    view.res.bonus_action = view.res.bonus_action - 1
    view.res.slots[action.level] = (view.res.slots[action.level] or 0) + 1
    state.put(view, "res")
    state.emit(rules_ctx, "create_spell_slot", { who = view.id, level = action.level, cost = rule.cost,
        points_left = points(view) })
    return true
end

-- Convert an expended spell slot into Sorcery Points equal to its level (p. 66). No action.
local function convert_slot(view, action, rules_ctx)
    local level = action.level
    if math.type(level) ~= "integer" or level < 1 or level > 9 then return false, "slot_level" end
    if not view.res.uses or not view.res.uses.font_of_magic then return false, "no_uses" end
    if (view.res.slots[level] or 0) <= 0 then return false, "no_slot" end
    local room = view.res.uses.font_of_magic.max - points(view)
    if room <= 0 then return false, "points_full" end
    view.res.slots[level] = view.res.slots[level] - 1
    local gained = gain_points(view, level)
    state.put(view, "res")
    state.emit(rules_ctx, "convert_spell_slot", { who = view.id, level = level, points = gained, points_left = points(view) })
    return true
end

-- Font of Magic (p. 66): Sorcery Points equal to the Sorcerer level, regained at a Long Rest.
features.define("font_of_magic", {
    name = "Font of Magic", page = 66,
    uses = function(stats, params) return { max = scaled(stats, params, "points", "sorcery_points"), recharge = "long" } end,
    offers = function(view, list)
        if (view.res.bonus_action or 0) <= 0 then return end
        for level, rule in ipairs(sorcerer.create_slot) do
            if view.stats.level >= rule.level and points(view) >= rule.cost then
                list[#list + 1] = { kind = "feature", feature = "font_of_magic", bonus_action = true,
                    option = "create_slot", level = level }
            end
        end
    end,
    apply = function(view, action, _, rules_ctx)
        if action.option == "create_slot" then return create_slot(view, action, rules_ctx) end
        if action.option == "convert_slot" then return convert_slot(view, action, rules_ctx) end
        return false, "unknown_option"
    end,
})

-- Metamagic (p. 66): the chosen options are sheet features (each its own id below). The cast
-- itself is the core's (requests-sorcerer.md).
features.define("metamagic", { name = "Metamagic", page = 66 })

-- The Sorcery Points that the Metamagic options `chosen` (ids) cost on one spell, or nil and a
-- reason. Each must be known and cost no more than the points left; one option per spell unless it
-- stacks (Empowered and Seeking), with two allowed while Innate Sorcery is active and the Sorcerer
-- has Sorcery Incarnate (pp. 66-67).
function M.metamagic_cost(view, chosen)
    local limit = (features.has(view, "sorcery_incarnate") and innate_active(view)) and 2 or 1
    local cost, counted, seen = 0, 0, {}
    for _, id in ipairs(chosen) do
        local option = sorcerer.metamagic[id]
        if not option or not features.has(view, id) then return nil, "unknown_metamagic" end
        if seen[id] then return nil, "metamagic_twice" end
        seen[id] = true
        cost = cost + option.cost
        if not option.stacks then counted = counted + 1 end
    end
    if counted > limit then return nil, "too_many_metamagic" end
    if cost > points(view) then return nil, "not_enough_points" end
    return cost
end

local OPTION_PAGES = {
    careful_spell = { "Careful Spell", 66 }, distant_spell = { "Distant Spell", 67 },
    empowered_spell = { "Empowered Spell", 67 }, extended_spell = { "Extended Spell", 67 },
    heightened_spell = { "Heightened Spell", 67 }, quickened_spell = { "Quickened Spell", 67 },
    subtle_spell = { "Subtle Spell", 67 }, transmuted_spell = { "Transmuted Spell", 67 },
    twinned_spell = { "Twinned Spell", 67 },
}
for id, option in pairs(OPTION_PAGES) do
    features.define(id, { name = option[1], page = option[2] })
end

-- Seeking Spell (p. 67): a missed spell attack roll is rerolled, and the new roll stands.
features.define("seeking_spell", {
    name = "Seeking Spell", page = 67,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.spell or ctx.hit then return end
        if not spend_points(me, sorcerer.metamagic.seeking_spell.cost) then return end
        local roll = dice.d20(me, "attack", false, false)
        local total = ctx.total - ctx.natural + roll.kept
        local hit = roll.kept ~= 1 and (roll.kept == 20 or total >= ctx.ac)
        ctx.hit = hit
        ctx.critical = hit and roll.kept == 20
        state.emit(rules_ctx, "seeking_spell", { who = me.id, target = ctx.target.id, spell = ctx.spell,
            faces = roll.faces, total = total, ac = ctx.ac, hit = hit, points_left = points(me) })
    end,
})

-- Elemental Affinity (p. 70): Resistance to the chosen type (the feature's parameter `type`).
-- The +CHA on spell damage waits on the core.
features.define("elemental_affinity", {
    name = "Elemental Affinity", page = 70,
    damage_taken = function(ctx, me, params)
        if ctx.target.id ~= me.id or type(params) ~= "table" then return end
        if not util.contains(sorcerer.elemental_affinity_types, params.type) then return end
        for _, part in ipairs(ctx.parts) do
            if part.type == params.type then
                ctx.resist[#ctx.resist + 1] = params.type
                ctx.notes = ctx.notes or {}
                ctx.notes[#ctx.notes + 1] = "elemental_affinity"
                return
            end
        end
    end,
})

-- Dragon Wings (p. 70): a Bonus Action for 1 hour, Fly Speed 60 ft. One use per Long Rest, or 3
-- Sorcery Points to restore it. The flight itself waits on the core's movement (requests).
local function wings_fly(view, active)
    if active then
        view.stats.fly = sorcerer.dragon_wings.fly_ft
    else
        view.stats.fly = nil
    end
    state.put(view, "stats")
end

features.define("dragon_wings", {
    name = "Dragon Wings", page = 70,
    uses = function() return { max = 1, recharge = "long" } end,
    offers = function(view, list)
        if (view.res.bonus_action or 0) <= 0 or wings_up(view) then return end
        local restore = features.left(view, "dragon_wings") <= 0
        if restore and points(view) < sorcerer.dragon_wings.restore_cost then return end
        list[#list + 1] = { kind = "feature", feature = "dragon_wings", bonus_action = true,
            uses = (not restore) and 1 or nil }
    end,
    apply = function(view, _, _, rules_ctx)
        if wings_up(view) then return false, "already_active" end
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        local restored = features.left(view, "dragon_wings") <= 0
        if restored then
            if not spend_points(view, sorcerer.dragon_wings.restore_cost) then return false, "not_enough_points" end
            view.res.uses.dragon_wings.left = view.res.uses.dragon_wings.max
        end
        features.spend(view, "dragon_wings")
        view.res.bonus_action = view.res.bonus_action - 1
        state.put(view, "res")
        wings_fly(view, true)
        conditions.add(rules_ctx, view, "dragon_wings", { source = view.id,
            ends = { at = "turn_start", of = view.id, turn = (view.res.turn_count or 0) + sorcerer.dragon_wings.turns } })
        state.emit(rules_ctx, "dragon_wings", { who = view.id, fly_ft = sorcerer.dragon_wings.fly_ft, restored = restored,
            points_left = points(view) })
        return true
    end,
    turn_start = function(view)
        if view.stats.fly and not wings_up(view) then wings_fly(view, false) end
    end,
})

-- In the sheet's numbers, or outside a fight (see the header).
for id, page in pairs({ sorcerous_restoration = 66, sorcery_incarnate = 66, arcane_apotheosis = 66,
    draconic_resilience = 69, draconic_spells = 70, dragon_companion = 70 }) do
    features.define(id, { name = id, page = page })
end

return M
