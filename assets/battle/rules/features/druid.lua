-- Druid features (SRD 5.2.1 pp. 41-46) and the Circle of the Land subclass (p. 46). Numbers by
-- level come from data/classes/druid.lua; a sheet feature set to `true` uses the Druid level in
-- Stats.level, a table may override them (wild_shape = { uses = n }, lands_aid = { dice = n }).
--
-- Parameters the sheet cannot carry yet (requests-druid.md): Wild Shape's known forms
-- `wild_shape = { forms = { monster ids } }`, the Primal Order choice `primal_order = { order =
-- "magician" }`, the Elemental Fury option `elemental_fury = { option = "primal_strike",
-- damage_type = "fire" }` (the type is chosen per hit; the sheet names the one it means), the land
-- `circle_of_the_land_spells = { land = "arid" }` (chosen after each Long Rest).
--
-- Disclosed policy: Wild Shape ends when the Druid is knocked to 0 Hit Points or becomes Incapacitated
-- (the SRD's "Incapacitated" end, checked when the damage lands and at the start of each round).
-- Temporary Hit Points do not end it, as the SRD text does not say so.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local grid = require("rules.grid")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local conditions = require("rules.conditions")
local monsters = require("data.monsters")
local druid = require("data.classes.druid")

local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return druid.columns[column][stats.level]
end

local function turn_of(view)
    view.res.turn = view.res.turn or {}
    return view.res.turn
end

local function set_left(view, id, left)
    view.res.uses[id].left = left
    state.put(view, "res")
end

-- A Challenge Rating as a number: "1/4" is 0.25.
local function cr_value(text)
    local top, bottom = tostring(text):match("^(%d+)/(%d+)$")
    if top then return tonumber(top) / tonumber(bottom) end
    return tonumber(text)
end

-- Why the monster `form` may not be a Wild Shape form at `level` (p. 42), or nil when it may.
local function form_refusal(level, form)
    local source = monsters[form]
    if not source then return "unknown_form" end
    if source.creature_type ~= "beast" then return "not_a_beast" end
    if cr_value(source.cr) > druid.columns.beast_max_cr[level] then return "form_too_strong" end
    if source.fly and not druid.columns.beast_fly[level] then return "fly_speed_not_yet" end
    return nil
end

-- Why `form` can't be taken by `view` now: the sheet's known forms, their number, then the form itself.
local function wild_shape_refusal(view, params, form)
    local forms = type(params) == "table" and params.forms or {}
    if not util.contains(forms, form) then return "unknown_form" end
    if #forms > druid.columns.known_forms[view.stats.level] then return "too_many_known_forms" end
    return form_refusal(view.stats.level, form)
end

-- Wild Shape (p. 42): a Bonus Action, one of the known Beast forms; temporary Hit Points equal to the
-- Druid level; the form lasts until another use of Wild Shape, Incapacitated, or death, or it ends by
-- the Bonus Action `option = "end"`. Keeps its own Hit Points and mental stats.
-- Not modelled yet: the form's AC, speeds, attacks and abilities replace the Druid's (requests-druid.md,
-- stat swap); Beast form spellcasting ban (Beast Spells gate).
features.define("wild_shape", {
    name = "Wild Shape", page = 42,
    -- Recharge "long": a Short Rest's one use back is not a battle event; the sheet's record decides.
    uses = function(stats, params) return { max = scaled(stats, params, "uses", "wild_shape"), recharge = "long" } end,
    offers = function(view, list, params)
        if (view.res.bonus_action or 0) <= 0 then return end
        if conditions.has(view, "wild_shaped") then
            list[#list + 1] = { kind = "feature", feature = "wild_shape", bonus_action = true, option = "end" }
        end
        if features.left(view, "wild_shape") <= 0 or type(params) ~= "table" then return end
        for _, form in ipairs(params.forms or {}) do
            if not wild_shape_refusal(view, params, form) then
                list[#list + 1] = { kind = "feature", feature = "wild_shape", bonus_action = true, uses = 1, option = form }
            end
        end
    end,
    apply = function(view, action, params, ctx)
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if action.option == "end" then
            if not conditions.has(view, "wild_shaped") then return false, "not_in_wild_shape" end
            view.res.bonus_action = view.res.bonus_action - 1
            state.put(view, "res")
            conditions.remove(ctx, view, "wild_shaped", "ended")
            state.emit(ctx, "wild_shape_end", { who = view.id })
            return true
        end
        if features.left(view, "wild_shape") <= 0 then return false, "no_uses" end
        local refusal = wild_shape_refusal(view, params, action.option)
        if refusal then return false, refusal end
        view.res.bonus_action = view.res.bonus_action - 1
        state.put(view, "res")
        features.spend(view, "wild_shape")
        conditions.remove(ctx, view, "wild_shaped", "replaced")
        conditions.add(ctx, view, "wild_shaped", { source = view.id, form = action.option })
        damage.grant_temp(ctx, view, view.stats.level, "wild_shape")
        local source = monsters[action.option]
        state.emit(ctx, "wild_shape", { who = view.id, form = action.option, cr = source.cr, ac = source.ac,
            speed = source.speed, temp_hp = view.stats.level, uses_left = features.left(view, "wild_shape") })
        return true
    end,
    -- Knocked to 0 Hit Points: the form ends (the Druid is Unconscious, so Incapacitated).
    reduced_to_zero = function(ctx, me, _, rules_ctx)
        if ctx.target.id == me.id and conditions.has(me, "wild_shaped") then
            conditions.remove(rules_ctx, me, "wild_shaped", "knocked_to_zero")
        end
    end,
    round_start = function(me, _, rules_ctx)
        if conditions.incapacitated(me) and conditions.has(me, "wild_shaped") then
            conditions.remove(rules_ctx, me, "wild_shaped", "incapacitated")
        end
    end,
})

-- Wild Companion (p. 43): Find Familiar without Material components, for a spell slot or a Wild Shape
-- use. Needs core: the summoned familiar (requests-druid.md).
features.define("wild_companion", { name = "Wild Companion", page = 43 })

-- Druidic (p. 41): the secret language, and Speak with Animals always prepared. Sheet numbers only.
features.define("druidic", { name = "Druidic", page = 41 })

-- Primal Order (p. 41): Magician adds Wisdom modifier (minimum +1) to Intelligence (Arcana or Nature)
-- checks; Warden's Martial weapons and Medium armor are sheet proficiencies.
features.define("primal_order", {
    name = "Primal Order", page = 41,
    check_roll = function(ctx, me, params)
        if ctx.checker.id ~= me.id or type(params) ~= "table" or params.order ~= "magician" then return end
        if ctx.ability ~= "int" or (ctx.skill ~= "arcana" and ctx.skill ~= "nature") then return end
        ctx.bonus = ctx.bonus + math.max(1, util.modifier(me.stats.abilities.wis))
    end,
})

-- Wild Resurgence (p. 43), once on each of the Druid's turns: with no Wild Shape uses left, expend a
-- spell slot (no action) for one use ("regain_use", the slot in `action.slot`). Once per Long Rest:
-- expend a Wild Shape use for a level 1 spell slot ("make_slot").
features.define("wild_resurgence", {
    name = "Wild Resurgence", page = 43,
    uses = function() return { max = 1, recharge = "long" } end,
    offers = function(view, list)
        if features.left(view, "wild_resurgence") > 0 and features.left(view, "wild_shape") > 0 then
            list[#list + 1] = { kind = "feature", feature = "wild_resurgence", option = "make_slot", uses = 1 }
        end
        if not turn_of(view).wild_resurgence and features.left(view, "wild_shape") <= 0 then
            list[#list + 1] = { kind = "feature", feature = "wild_resurgence", option = "regain_use" }
        end
    end,
    apply = function(view, action, _, ctx)
        if action.option == "make_slot" then
            if features.left(view, "wild_resurgence") <= 0 then return false, "once_per_long_rest" end
            if features.left(view, "wild_shape") <= 0 then return false, "no_uses" end
            features.spend(view, "wild_resurgence")
            features.spend(view, "wild_shape")
            view.res.slots = view.res.slots or {}
            view.res.slots[1] = (view.res.slots[1] or 0) + 1
            state.put(view, "res")
            state.emit(ctx, "wild_resurgence", { who = view.id, option = "make_slot", slot = 1 })
            return true
        end
        if action.option ~= "regain_use" then return false, "unknown_option" end
        local turn = turn_of(view)
        if turn.wild_resurgence then return false, "once_per_turn" end
        if features.left(view, "wild_shape") > 0 then return false, "wild_shape_uses_left" end
        local level = action.slot
        if not level or ((view.res.slots or {})[level] or 0) <= 0 then return false, "no_slot" end
        view.res.slots[level] = view.res.slots[level] - 1
        turn.wild_resurgence = true
        set_left(view, "wild_shape", 1)
        state.emit(ctx, "wild_resurgence", { who = view.id, option = "regain_use", slot = level })
        return true
    end,
})

-- Elemental Fury (p. 43), the option chosen at level 7. Primal Strike: once on each of the Druid's
-- turns, a hit with a weapon or a Beast form's attack adds 1d8 Cold, Fire, Lightning or Thunder
-- damage (2d8 with Improved Elemental Fury, level 15). The type is the sheet's `damage_type` (the
-- choice made on the hit is not a rules pause yet). Potent Spellcasting belongs to the Cleric's id.
local function primal_strike(me, params)
    return type(params) == "table" and params.option == "primal_strike"
end

features.define("elemental_fury", {
    name = "Elemental Fury", page = 43,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell or not primal_strike(me, params) then return end
        local entry = ctx.entry
        if not entry or entry.id == "unarmed_strike" then return end
        if entry.natural and not conditions.has(me, "wild_shaped") then return end
        local kind = params.damage_type
        if not util.contains(druid.primal_strike_types, kind) then return end
        local turn = turn_of(me)
        if turn.primal_strike then return end
        turn.primal_strike = true
        state.put(me, "res")
        local count = features.has(me, "improved_elemental_fury") and 2 or 1
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { count, 8 }, bonus = 0, type = kind }
        state.emit(rules_ctx, "primal_strike", { who = me.id, dice = count, type = kind })
    end,
})

-- Improved Elemental Fury (p. 43): the Primal Strike dice (elemental_fury reads this id).
features.define("improved_elemental_fury", { name = "Improved Elemental Fury", page = 43 })

-- Beast Spells (p. 43): cast spells in a Beast form. Needs core: the Beast form's casting gate
-- (requests-druid.md).
features.define("beast_spells", { name = "Beast Spells", page = 43 })

-- Archdruid (p. 43): Evergreen Wild Shape (on Initiative with no Wild Shape uses, one use comes back)
-- and Nature Magician (once per Long Rest: a number of Wild Shape uses, up to four, become a spell slot of
-- twice that level). Longevity is outside fights.
features.define("archdruid", {
    name = "Archdruid", page = 43,
    uses = function() return { max = 1, recharge = "long" } end,
    check_roll = function(ctx, me, _, rules_ctx)
        if ctx.checker.id ~= me.id or not ctx.initiative or features.left(me, "wild_shape") > 0 then return end
        local record = me.res.uses and me.res.uses.wild_shape
        if not record or record.left >= record.max then return end
        set_left(me, "wild_shape", 1)
        state.emit(rules_ctx, "evergreen_wild_shape", { who = me.id, uses_left = 1 })
    end,
    offers = function(view, list)
        if features.left(view, "archdruid") > 0 and features.left(view, "wild_shape") > 0 then
            list[#list + 1] = { kind = "feature", feature = "archdruid", option = "nature_magician", uses = 1 }
        end
    end,
    apply = function(view, action, _, ctx)
        if action.option ~= "nature_magician" then return false, "unknown_option" end
        local count = action.uses or 1
        if count < 1 or count > 4 then return false, "uses_out_of_range" end
        if features.left(view, "archdruid") <= 0 then return false, "once_per_long_rest" end
        if features.left(view, "wild_shape") < count then return false, "no_uses" end
        local level = 2 * count
        features.spend(view, "archdruid")
        features.spend(view, "wild_shape", count)
        view.res.slots = view.res.slots or {}
        view.res.slots[level] = (view.res.slots[level] or 0) + 1
        state.put(view, "res")
        state.emit(ctx, "nature_magician", { who = view.id, uses = count, slot = level })
        return true
    end,
})

-- Land's Aid (p. 45): a Magic action and a Wild Shape use: a 10-foot-radius Sphere within 60 feet of the
-- Druid. Each creature chosen in it makes a Constitution save against the spell save DC, taking
-- necrotic damage (half on a success); one creature chosen in it regains the same dice in Hit Points.
-- `action.point`, `action.targets` (creature ids) and `action.heal` (one of the targets). Dice order:
-- the damage dice, each save, then the healing dice.
features.define("lands_aid", {
    name = "Land's Aid", page = 45,
    offers = function(view, list)
        if (view.res.action or 0) > 0 and features.left(view, "wild_shape") > 0 then
            list[#list + 1] = { kind = "feature", feature = "lands_aid", action = true, uses = 1 }
        end
    end,
    apply = function(view, action, params, ctx)
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        if features.left(view, "wild_shape") <= 0 then return false, "no_uses" end
        local casting = view.stats.spellcasting
        if not casting then return false, "no_spellcasting" end
        local point = action.point
        if not point then return false, "no_point" end
        local width = grid.width(view.info.size)
        if grid.distance_between(view.pos.col, view.pos.row, width, point.col, point.row, 1) > druid.lands_aid_range_ft then
            return false, "out_of_range"
        end
        local targets = {}
        for _, id in ipairs(action.targets or {}) do
            local target = state.get(ctx, id)
            if not target or target.conditions.dead then return false, "unknown_target" end
            if grid.distance_between(point.col, point.row, 1, target.pos.col, target.pos.row,
                grid.width(target.info.size)) > druid.lands_aid_radius_ft then
                return false, "outside_area"
            end
            targets[#targets + 1] = target
        end
        local healer = nil
        for _, target in ipairs(targets) do
            if target.id == action.heal then healer = target end
        end
        if action.heal and not healer then return false, "heal_outside_area" end

        view.res.action = view.res.action - 1
        state.put(view, "res")
        features.spend(view, "wild_shape")
        local count = scaled(view.stats, params, "dice", "lands_aid_dice")
        local faces = dice.faces(view, "damage", count, 6)
        local total = util.sum(faces)
        for _, target in ipairs(targets) do
            local result = saves.roll(ctx, target, "con", casting.dc, { reason = "lands_aid", source = view.id,
                half = true })
            local amount = math.floor(total * result.damage_multiplier)
            if amount > 0 then
                damage.apply(ctx, target, { { type = "necrotic", sides = 6, faces = faces, bonus = 0, total = amount } },
                    { source = view.id, cause = "spell" })
            end
        end
        if healer then
            local heal_faces = dice.faces(view, "heal", count, 6)
            damage.heal(ctx, healer, util.sum(heal_faces), view.id, { reason = "lands_aid", faces = heal_faces })
        end
        state.emit(ctx, "lands_aid", { who = view.id, dc = casting.dc, dice = count, damage = total,
            targets = #targets, heal = action.heal })
        return true
    end,
})

-- Circle Spells (p. 46): the land chosen after each Long Rest and its spells, prepared on the sheet.
features.define("circle_of_the_land_spells", { name = "Circle Spells", page = 46 })

-- Natural Recovery (p. 45): a free cast of a Circle spell once per Long Rest, and spell slots back
-- after a Short Rest. Needs core (requests-druid.md).
features.define("natural_recovery", { name = "Natural Recovery", page = 45 })

-- Nature's Ward (p. 45): immune to Poisoned, and Resistance to the land's damage type (the Circle's
-- land). Immunity from the build; the Resistance by the damage_taken hook.
features.define("natures_ward", {
    name = "Nature's Ward", page = 45,
    build = function(stats)
        local immune = stats.defenses.condition_immunities
        if not util.contains(immune, "poisoned") then immune[#immune + 1] = "poisoned" end
    end,
    damage_taken = function(ctx, me, _, _)
        if ctx.target.id ~= me.id then return end
        local circle = me.stats.features.circle_of_the_land_spells
        local land = type(circle) == "table" and circle.land or nil
        local kind = land and druid.natures_ward[land]
        if kind then ctx.resist[#ctx.resist + 1] = kind end
    end,
})

-- Nature's Sanctuary (p. 46): a Magic action and a Wild Shape use: spectral trees and vines in a
-- 15-foot Cube (Half Cover, and the allies' Resistance). Needs core: the area's cover and zone
-- (requests-druid.md).
features.define("natures_sanctuary", { name = "Nature's Sanctuary", page = 46 })
