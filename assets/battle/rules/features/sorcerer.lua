-- Sorcerer features (SRD 5.2.1 pp. 64-70) and the Draconic Sorcery subclass (pp. 69-70). Numbers
-- by level come from data/classes/sorcerer.lua; a sheet feature set to `true` uses them, a table
-- may override: innate_sorcery = { uses = n }, font_of_magic = { points = n }.
--
-- Spellcasting (p. 64) is read by the core and is not defined here. Every spell the Sorcerer casts from
-- its sheet counts as a Sorcerer spell: the sheet does not yet mark a feat's spell apart (requests-sorcerer.md).
--
-- Disclosed policy: Seeking Spell rerolls the first missed spell attack roll of a cast that names it
-- (action.metamagic) while the caster has a Sorcery Point, and spends that point then; the reroll
-- counts 20 as the crit (the attack_hit context has no crit range). Dragon Wings' restored use costs 3 Sorcery Points when no use is left.
-- Innate Sorcery's +1 save DC and Advantage apply to every spell the Sorcerer casts, since the sheet
-- does not mark a feat's spell apart (requests-sorcerer.md item 7). Arcane Apotheosis's free option is
-- the first option named on a cast. Extended Spell's Advantage on Concentration saves waits on the core
-- (requests-sorcerer.md item 8).
--
-- Metamagic (the cast_options hook of `metamagic`): a cast names its options in `action.metamagic`
-- (a list of option ids) and their choices as action fields: `careful_targets` (ids, up to the
-- Charisma modifier), `heightened_target` (an id), `transmute_to` (a damage type).
--
-- In the sheet's numbers, or outside a fight: Draconic Resilience (Hit Point maximum and base AC),
-- Draconic Spells (always prepared), Dragon Companion (Summon Dragon, a free cast), Sorcerous
-- Restoration (a Short Rest), Sorcery Incarnate's second option, and the Metamagic option names.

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

-- The Sorcery Points Innate Sorcery needs now (p. 66): 0 with a use left, 2 with Sorcery Incarnate
-- and none left, else nil (no use).
local function innate_cost(view)
    if features.left(view, "innate_sorcery") > 0 then return 0 end
    if features.has(view, "sorcery_incarnate") then return sorcerer.sorcery_incarnate_cost end
    return nil
end

-- Innate Sorcery (p. 65): a Bonus Action for 1 minute: +1 spell save DC and Advantage on the attack
-- rolls of the Sorcerer's spells. Two uses per Long Rest.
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
        if ctx.attacker.id ~= me.id or not ctx.spell or not innate_active(me) or not me.stats.spellcasting then return end
        ctx.advantage[#ctx.advantage + 1] = "innate_sorcery"
    end,
    cast_options = function(mods, me)
        if mods.caster.id ~= me.id or not innate_active(me) then return end
        mods.dc_bonus = mods.dc_bonus + 1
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

-- Metamagic (p. 66): the chosen options are sheet features (each its own id below). A cast names
-- them in `action.metamagic` (see the header); `metamagic_cast_options` validates them, sets the
-- cast's options and pays the Sorcery Points at commit. Seeking Spell is paid when its reroll is used.
local MAX_DURATION_ROUNDS = 8640 -- 24 hours at 10 rounds a minute (p. 67)

-- Whether the cast under way (`mods`, the cast's options) has Metamagic option `id`.
local function chose(mods, id)
    return mods ~= nil and mods.data ~= nil and mods.data.metamagic ~= nil and mods.data.metamagic[id] == true
end

-- The Sorcery Points that the Metamagic options `chosen` (ids) cost on one spell, or nil and a
-- reason. Each must be known and cost no more than the points left; `free` (an id) costs nothing
-- (Arcane Apotheosis). One option per spell unless it stacks (Empowered and Seeking), with two
-- allowed while Innate Sorcery is active and the Sorcerer has Sorcery Incarnate (pp. 66-67).
function M.metamagic_cost(view, chosen, free)
    local limit = (features.has(view, "sorcery_incarnate") and innate_active(view)) and 2 or 1
    local cost, counted, seen = 0, 0, {}
    for _, id in ipairs(chosen) do
        local option = sorcerer.metamagic[id]
        if not option or not features.has(view, id) then return nil, "unknown_metamagic" end
        if seen[id] then return nil, "metamagic_twice" end
        seen[id] = true
        if id ~= free then cost = cost + option.cost end
        if not option.stacks then counted = counted + 1 end
    end
    if counted > limit then return nil, "too_many_metamagic" end
    if cost > points(view) then return nil, "not_enough_points" end
    return cost
end

-- Whether the spell deals damage of a type that Transmuted Spell can change to `to` (p. 67).
local function deals_transmutable(spell, to)
    for _, part in ipairs(spell.damage or {}) do
        if part.type ~= to and util.contains(sorcerer.transmuted_types, part.type) then return true end
    end
    return false
end

-- One option's cast-time check and its effect on this cast (`mods`). Returns false and a reason.
local function apply_option(mods, me, id, action)
    local spell = mods.spell_data
    if id == "quickened_spell" then
        if spell.cast ~= "action" then return false, "not_an_action_spell" end
        if (me.res.turn or {}).leveled_cast then return false, "quickened_after_leveled" end
        mods.cost = "bonus_action"
    elseif id == "careful_spell" then
        if not spell.save then return false, "no_save" end
        local targets = action.careful_targets or {}
        if #targets > math.max(1, util.modifier(me.stats.abilities.cha)) then return false, "too_many_careful" end
        for _, target in ipairs(targets) do mods.careful[target] = true end
    elseif id == "distant_spell" then
        if (mods.reach or 0) <= 0 then return false, "no_range" end
        mods.reach = spell.range == "touch" and 30 or mods.reach * 2
    elseif id == "extended_spell" then
        local rounds = mods.duration_rounds or 0
        if rounds < 10 then return false, "no_long_duration" end
        mods.duration_rounds = math.min(rounds * 2, MAX_DURATION_ROUNDS)
    elseif id == "heightened_spell" then
        if not spell.save then return false, "no_save" end
        if not action.heightened_target then return false, "no_target" end
        mods.disadvantage[action.heightened_target] = true
    elseif id == "subtle_spell" then
        mods.subtle = true
    elseif id == "twinned_spell" then
        local extra = spell.upcast and spell.upcast.targets
        if not extra then return false, "not_twinnable" end
        mods.extra_targets = mods.extra_targets + extra
    elseif id == "transmuted_spell" then
        if not util.contains(sorcerer.transmuted_types, action.transmute_to) then return false, "bad_transmute" end
        if not deals_transmutable(spell, action.transmute_to) then return false, "not_transmutable" end
        mods.data.transmute = action.transmute_to
    end
    return true
end

-- The cast_options hook of `metamagic`: refuses a level 1+ spell after a Quickened Spell this turn
-- (p. 67), and validates and pays for the options a cast names.
local function metamagic_cast_options(mods, me)
    if mods.caster.id ~= me.id then return end
    local turn = me.res.turn or {}
    if turn.quickened and (mods.spell_data.level or 0) >= 1 then
        mods.refuse = "quickened_this_turn"
        return
    end
    local action = mods.action
    local chosen = action.metamagic
    if chosen == nil then return end
    if type(chosen) ~= "table" then
        mods.refuse = "bad_metamagic"
        return
    end
    -- Seeking Spell is paid on its reroll; the other options are paid now.
    local upfront, seeking = {}, false
    for _, id in ipairs(chosen) do
        if id == "seeking_spell" then seeking = true else upfront[#upfront + 1] = id end
    end
    if seeking and not features.has(me, "seeking_spell") then
        mods.refuse = "unknown_metamagic"
        return
    end
    local free = nil
    if features.has(me, "arcane_apotheosis") and innate_active(me) and not turn.apotheosis_used then free = upfront[1] end
    local cost, reason = M.metamagic_cost(me, upfront, free)
    if not cost then
        mods.refuse = reason
        return
    end
    local set = {}
    for _, id in ipairs(chosen) do
        set[id] = true
        mods.notes[#mods.notes + 1] = id
    end
    mods.data.metamagic = set
    for _, id in ipairs(upfront) do
        local ok, why = apply_option(mods, me, id, action)
        if not ok then
            mods.refuse = why
            return
        end
    end
    mods.commit[#mods.commit + 1] = function()
        if cost > 0 then spend_points(me, cost) end
        if free then
            turn.apotheosis_used = true
            me.res.turn = turn
            state.put(me, "res")
        end
    end
end

-- After a cast resolves: a level 1+ spell and a Quickened Spell are noted for the rest of the turn.
local function metamagic_spell_resolved(ctx, me)
    if ctx.caster.id ~= me.id then return end
    local turn = me.res.turn or {}
    me.res.turn = turn
    if (ctx.spell_data.level or 0) >= 1 then turn.leveled_cast = true end
    if chose(ctx.mods, "quickened_spell") then turn.quickened = true end
    state.put(me, "res")
end

features.define("metamagic", {
    name = "Metamagic", page = 66,
    cast_options = metamagic_cast_options,
    spell_resolved = metamagic_spell_resolved,
})

local OPTION_PAGES = {
    careful_spell = { "Careful Spell", 66 }, distant_spell = { "Distant Spell", 67 },
    extended_spell = { "Extended Spell", 67 }, heightened_spell = { "Heightened Spell", 67 },
    quickened_spell = { "Quickened Spell", 67 }, subtle_spell = { "Subtle Spell", 67 },
    twinned_spell = { "Twinned Spell", 67 },
}
for id, option in pairs(OPTION_PAGES) do
    features.define(id, { name = option[1], page = option[2] })
end

-- Empowered Spell (p. 67): reroll up to the Charisma modifier (at least one) of the cast's damage
-- dice, across the roll; the new rolls stand. The lowest dice are rerolled first (disclosed policy).
features.define("empowered_spell", {
    name = "Empowered Spell", page = 67,
    spell_damage = function(ctx, me, _, rules_ctx)
        if ctx.caster.id ~= me.id or not chose(ctx.mods, "empowered_spell") then return end
        local dice_list = {}
        for _, part in ipairs(ctx.rolled) do
            for index, face in ipairs(part.faces) do
                dice_list[#dice_list + 1] = { part = part, index = index, face = face }
            end
        end
        table.sort(dice_list, function(a, b) return a.face < b.face end)
        local count = math.min(math.max(1, util.modifier(me.stats.abilities.cha)), #dice_list)
        for n = 1, count do
            local die = dice_list[n]
            die.part.faces[die.index] = dice.faces(me, "damage", 1, die.part.sides)[1]
        end
        for _, part in ipairs(ctx.rolled) do
            if count > 0 then
                local total = part.bonus
                for _, face in ipairs(part.faces) do total = total + face end
                part.total = math.max(0, total)
            end
        end
        if count > 0 then state.emit(rules_ctx, "empowered_spell", { who = me.id, rerolled = count }) end
    end,
})

-- Transmuted Spell (p. 67): damage of a type from the list becomes the type chosen with the cast.
features.define("transmuted_spell", {
    name = "Transmuted Spell", page = 67,
    spell_damage = function(ctx, me)
        if ctx.caster.id ~= me.id or not chose(ctx.mods, "transmuted_spell") then return end
        local to = ctx.mods.data.transmute
        for _, part in ipairs(ctx.rolled) do
            if util.contains(sorcerer.transmuted_types, part.type) then part.type = to end
        end
    end,
})

-- Seeking Spell (p. 67): a missed spell attack roll is rerolled, and the new roll stands.
features.define("seeking_spell", {
    name = "Seeking Spell", page = 67,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.spell or ctx.hit then return end
        if not chose(rules_ctx.cast_mods, "seeking_spell") then return end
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

-- Elemental Affinity (p. 70): Resistance to the chosen type (the feature's parameter `type`), and
-- the Charisma modifier added to one damage roll of a spell of that type (once per cast).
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
    spell_damage = function(ctx, me, params)
        if ctx.caster.id ~= me.id or type(params) ~= "table" then return end
        local data = ctx.mods.data or {}
        if data.affinity_used then return end
        for _, part in ipairs(ctx.rolled) do
            if part.type == params.type then
                local charisma = util.modifier(me.stats.abilities.cha)
                part.bonus = part.bonus + charisma
                part.total = math.max(0, part.total + charisma)
                data.affinity_used = true
                return
            end
        end
    end,
})

-- Dragon Wings (p. 70): a Bonus Action for 1 hour, Fly Speed 60 ft. One use per Long Rest, or 3
-- Sorcery Points to restore it. The Fly Speed is `stats.fly`, which the core's movement reads.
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
