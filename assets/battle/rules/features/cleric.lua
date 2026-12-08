-- Cleric features (SRD 5.2.1 pp. 36-40) and the Life Domain (p. 40). Numbers by level come from
-- data/classes/cleric.lua; a sheet feature set to `true` (or any non-table) uses the Cleric level in
-- Stats.level, a table may override them (`divine_spark = { dice = 2 }`, `divine_strike = { damage_type = "necrotic" }`).
--
-- Channel Divinity (p. 37) is one limited-use record, `channel_divinity`; its effects are Magic
-- actions: Divine Spark, Turn Undead and (Life Domain) Preserve Life. Each effect spends one use and
-- one Action. Turn Undead's Sear Undead (p. 38) is an option of the action: `sear = true`.
-- Divine Strike (p. 37) is once per turn, on a weapon hit. Potent Spellcasting (p. 37) adds the
-- Wisdom modifier to the damage of a Cleric cantrip (the core's Evoker Potent Cantrip is its own id).
--
-- Not defined here (the core reads them from the sheet): spellcasting, divine_order.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local grid = require("rules.grid")
local sight = require("rules.sight")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local conditions = require("rules.conditions")
local classes = require("data.classes")
local spells = require("data.spells")
local cast_engine = require("rules.spells")

-- A level-scaled number: the feature's own parameter, else the class column at Stats.level.
local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return classes[stats.class].columns[column][stats.level]
end

local function turn_of(view)
    view.res.turn = view.res.turn or {}
    return view.res.turn
end

-- Channel Divinity can be used now: an Action and one use left (p. 37).
local function channel_ready(view)
    if (view.res.action or 0) <= 0 then return false, "no_action" end
    if features.left(view, "channel_divinity") <= 0 then return false, "no_uses" end
    return true
end

-- Spend the Action and one use of Channel Divinity.
local function spend_channel(view)
    view.res.action = view.res.action - 1
    state.put(view, "res")
    features.spend(view, "channel_divinity")
end

-- The duration of 1 minute (10 rounds) from now, as rules/spells.lua measures it.
local function minute_ends(caster)
    local ends = conditions.next_turn(caster, "turn_start")
    ends.turn = ends.turn + 9
    return ends
end

-- Bloodied (p. 16): at or below half of the Hit Point maximum.
local function bloodied(view)
    return view.health.hp * 2 <= view.health.max
end

local function wisdom_modifier(view)
    return util.modifier(view.stats.abilities.wis)
end

-- Channel Divinity uses by the class column (Cleric; Paladin has its own column, p. 37 names the
-- Cleric's). Two uses at Cleric level 2 (p. 37), three from 6, four from 18.
features.define("channel_divinity", {
    name = "Channel Divinity", page = 37,
    uses = function(stats)
        local column = classes[stats.class] and classes[stats.class].columns.channel_divinity
        local max = column and column[stats.level] or 0
        if max <= 0 then return nil end
        return { max = max, recharge = "short" }
    end,
})

-- Divine Spark (p. 37): a Magic action (Channel Divinity) at a creature within 30 ft that you can
-- see. Roll 1d8 per dice level (2d8 at 7, 3d8 at 13, 4d8 at 18) and add the Wisdom modifier. Restore
-- that many Hit Points, or the target makes a CON save: on a failure it takes Necrotic or Radiant
-- damage equal to the total, half on a success (round down). Supreme Healing (p. 40) makes the
-- healing dice their maximum. Option: "heal", "radiant" or "necrotic".
features.define("divine_spark", {
    name = "Divine Spark", page = 37,
    offers = function(view, list, _, rules_ctx)
        if not channel_ready(view) then return end
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= view.id and not other.conditions.dead and grid.distance(view, other) <= 30
                and sight.can_see(rules_ctx, view, other) then
                if other.health.hp < other.health.max then
                    list[#list + 1] = { kind = "feature", feature = "divine_spark", action = true, uses = 1,
                        option = "heal", target = other.id }
                end
                for _, option in ipairs({ "radiant", "necrotic" }) do
                    list[#list + 1] = { kind = "feature", feature = "divine_spark", action = true, uses = 1,
                        option = option, target = other.id }
                end
            end
        end
    end,
    apply = function(view, action, params, rules_ctx)
        local ready, reason = channel_ready(view)
        if not ready then return false, reason end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target then return false, "no_target" end
        if target.id == view.id then return false, "target_self" end
        if target.conditions.dead then return false, "target_dead" end
        if grid.distance(view, target) > 30 then return false, "out_of_range" end
        if not sight.can_see(rules_ctx, view, target) then return false, "not_seen" end
        local option = action.option
        if option ~= "heal" and option ~= "radiant" and option ~= "necrotic" then return false, "bad_option" end
        local count = scaled(view.stats, params, "dice", "divine_spark_dice")
        local healing = option == "heal"
        local faces = {}
        if healing and features.has(view, "supreme_healing") then
            for index = 1, count do faces[index] = 8 end
        else
            faces = dice.faces(view, "divine_spark", count, 8)
        end
        local modifier = wisdom_modifier(view)
        local total = math.max(0, util.sum(faces) + modifier)
        spend_channel(view)
        if healing then
            damage.heal(rules_ctx, target, total, view.id, { reason = "divine_spark", faces = faces, bonus = modifier })
            state.emit(rules_ctx, "divine_spark", { who = view.id, target = target.id, option = option, faces = faces,
                bonus = modifier, total = total })
            return true
        end
        local dc = view.stats.spellcasting.dc
        local result = saves.roll(rules_ctx, target, "con", dc, { reason = "divine_spark", source = view.id, half = true })
        local share = total
        if result.damage_multiplier == 0.5 then share = total // 2 end
        if result.damage_multiplier == 0 then share = 0 end
        if share > 0 then
            damage.apply(rules_ctx, target, { { type = option, total = share, faces = faces, sides = 8, bonus = modifier } },
                { source = view.id, cause = "spell", spell = "divine_spark" })
        end
        state.emit(rules_ctx, "divine_spark", { who = view.id, target = target.id, option = option, faces = faces,
            bonus = modifier, total = total, saved = result.success, damage = share })
        return true
    end,
})

-- Turn Undead (p. 37): a Magic action (Channel Divinity). Each Undead of the chosen targets within
-- 30 ft makes a WIS save against the spell save DC; on a failure it is Frightened and Incapacitated
-- for 1 minute, and moves away on its turns. The effect ends early on damage. Sear Undead (p. 38)
-- is `sear = true`: the roll of max(1, WIS modifier) d8s is radiant damage to each Undead that fails,
-- dealt before the conditions (the damage does not end the effect). Targets: `action.targets` (a
-- list), or `action.target` (one).
features.define("turn_undead", {
    name = "Turn Undead", page = 37,
    offers = function(view, list, _, rules_ctx)
        if not channel_ready(view) then return end
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.stats.creature_type == "undead" and not other.conditions.dead and other.id ~= view.id
                and grid.distance(view, other) <= 30 then
                list[#list + 1] = { kind = "feature", feature = "turn_undead", action = true, uses = 1, target = other.id }
            end
        end
    end,
    apply = function(view, action, _, rules_ctx)
        local ready, reason = channel_ready(view)
        if not ready then return false, reason end
        local ids = action.targets or { action.target }
        local undead = {}
        for _, id in ipairs(ids) do
            local target = state.get(rules_ctx, id)
            if not target then return false, "no_target" end
            if target.stats.creature_type ~= "undead" then return false, "not_undead" end
            if target.conditions.dead then return false, "target_dead" end
            if grid.distance(view, target) > 30 then return false, "out_of_range" end
            undead[#undead + 1] = target
        end
        if #undead == 0 then return false, "no_target" end
        spend_channel(view)
        local dc = view.stats.spellcasting.dc
        local sear_faces = nil
        if features.has(view, "sear_undead") and action.sear then
            sear_faces = dice.faces(view, "sear_undead", math.max(1, wisdom_modifier(view)), 8)
        end
        local sear_total = sear_faces and util.sum(sear_faces) or 0
        for _, target in ipairs(undead) do
            local result = saves.roll(rules_ctx, target, "wis", dc, { reason = "turn_undead", source = view.id })
            if not result.success then
                if sear_faces then
                    damage.apply(rules_ctx, target, { { type = "radiant", total = sear_total, faces = sear_faces, sides = 8,
                        bonus = 0 } }, { source = view.id, cause = "channel_divinity" })
                end
                conditions.add(rules_ctx, target, "frightened", { source = view.id, ends = minute_ends(view), ends_on_damage = true })
                conditions.add(rules_ctx, target, "incapacitated", { source = view.id, ends = minute_ends(view),
                    ends_on_damage = true })
            end
            state.emit(rules_ctx, "turn_undead", { who = view.id, target = target.id, dc = dc, saved = result.success,
                sear = sear_total })
        end
        return true
    end,
})

-- Sear Undead (p. 38, level 5): the option of Turn Undead above (`sear = true` on its action).
features.define("sear_undead", { name = "Sear Undead", page = 38 })

-- Divine Strike (p. 37, Blessed Strikes option): once on each of your turns, a weapon hit adds
-- 1d8 Radiant (or Necrotic: `divine_strike = { damage_type = "necrotic" }`) damage, 2d8 from level 14.
features.define("divine_strike", {
    name = "Divine Strike", page = 37,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell or not ctx.entry or ctx.entry.natural then return end
        local turn = turn_of(me)
        if turn.divine_strike_used then return end
        local count = scaled(me.stats, params, "dice", "divine_strike_dice")
        if count <= 0 then return end
        local kind = type(params) == "table" and params.damage_type or "radiant"
        turn.divine_strike_used = true
        state.put(me, "res")
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { count, 8 }, bonus = 0, type = kind }
        state.emit(rules_ctx, "divine_strike", { who = me.id, target = ctx.target.id, dice = count, type = kind })
    end,
})

-- Potent Spellcasting (p. 37, Blessed Strikes option; the Druid's too): the Wisdom modifier is added
-- to the damage of a Cleric cantrip the caster deals. Minimum 0 damage.
features.define("potent_spellcasting", {
    name = "Potent Spellcasting", page = 37,
    damage_taken = function(ctx, me, _, rules_ctx)
        if not ctx.source or ctx.source.id ~= me.id or ctx.cause ~= "spell" or not ctx.spell then return end
        local spell = spells[ctx.spell]
        if not spell or spell.level ~= 0 or #ctx.parts == 0 then return end
        local modifier = wisdom_modifier(me)
        local first = ctx.parts[1]
        first.total = math.max(0, first.total + modifier)
        state.emit(rules_ctx, "potent_spellcasting", { who = me.id, spell = ctx.spell, bonus = modifier })
    end,
})

-- Blessed Strikes (p. 37): the chosen option is its own feature id (divine_strike or
-- potent_spellcasting). The feature itself has no effect of its own.
features.define("blessed_strikes", { name = "Blessed Strikes", page = 37 })

-- Improved Blessed Strikes (p. 38, level 14): Divine Strike grows to 2d8 (divine_strike_dice column).
-- Potent Spellcasting: a Cleric cantrip that deals damage to a creature can give Temporary Hit Points
-- equal to twice the Wisdom modifier to yourself or another creature within 60 ft. The chosen creature
-- is `action.temp_hp_to` (absent: none). `cast_options` records each target's Hit Points before the
-- cast, `spell_resolved` checks that one of them lost Hit Points (Temporary Hit Points included).
features.define("improved_blessed_strikes", {
    name = "Improved Blessed Strikes", page = 38,
    cast_options = function(ctx, me, _, rules_ctx)
        if ctx.caster.id ~= me.id or ctx.spell_data.level ~= 0 or not ctx.spell_data.damage then return end
        if not features.has(me, "potent_spellcasting") then return end
        local before = {}
        for _, id in ipairs(ctx.action.targets or { ctx.action.target }) do
            local target = state.get(rules_ctx, id)
            if target then before[id] = target.health.hp + (target.health.temp or 0) end
        end
        ctx.data.improved_blessed_strikes = { before = before, to = ctx.action.temp_hp_to }
    end,
    spell_resolved = function(ctx, me, _, rules_ctx)
        local record = ctx.mods.data.improved_blessed_strikes
        if ctx.caster.id ~= me.id or not record or not record.to then return end
        local hit = false
        for id, before in pairs(record.before) do
            local target = state.get(rules_ctx, id)
            if target and target.health.hp + (target.health.temp or 0) < before then hit = true end
        end
        if not hit then return end
        local receiver = state.get(rules_ctx, record.to)
        if not receiver or receiver.conditions.dead or grid.distance(me, receiver) > 60 then return end
        local amount = 2 * wisdom_modifier(me)
        if amount <= 0 then return end
        damage.grant_temp(rules_ctx, receiver, amount, me.id)
        state.emit(rules_ctx, "improved_blessed_strikes", { who = me.id, target = receiver.id, amount = amount })
    end,
})

-- Divine Intervention (p. 38, level 10): a Magic action. Cast a Cleric spell of level 5 or lower that
-- needs no Reaction, with no spell slot and no Material components (the action is the Magic action,
-- so the cast costs nothing more). `action = { spell = id, target | targets | point | toward }`.
-- Once per Long Rest. The Cleric spell list is the sheet's: data/spells has no class lists yet.
-- Greater Divine Intervention (p. 38, level 20): Wish may be chosen; its basic use duplicates a
-- spell from `action.duplicate` (rules/spells/level9.lua). The 2d4 Long Rests wait is not modelled
-- yet (requests-cleric.md).
features.define("divine_intervention", {
    name = "Divine Intervention", page = 38,
    uses = function() return { max = 1, recharge = "long" } end,
    apply = function(view, action, _, rules_ctx)
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        if features.left(view, "divine_intervention") <= 0 then return false, "no_uses" end
        local spell = spells[action.spell]
        if not spell then return false, "unknown_spell" end
        if action.spell == "wish" then
            if not features.has(view, "greater_divine_intervention") then return false, "spell_level" end
        elseif spell.level > 5 then
            return false, "spell_level"
        end
        local cast = util.copy(action)
        cast.feature = nil
        cast.kind = "cast"
        local ok, reason = cast_engine.cast(rules_ctx, view, cast,
            { no_slot = true, no_cost = true, ignore_known = true })
        if not ok then return false, reason end
        view.res.action = view.res.action - 1
        state.put(view, "res")
        features.spend(view, "divine_intervention")
        return true
    end,
})

-- Greater Divine Intervention (p. 38, level 20): the Wish spell may be chosen (the apply above). Its
-- 2d4 Long Rests wait is not modelled: requests-cleric.md.
features.define("greater_divine_intervention", { name = "Greater Divine Intervention", page = 38 })

-- Life Domain (p. 40). Disciple of Life (level 3) is in rules/spells.lua (heal_amount): +2 + the slot
-- level on a healing spell cast with a slot. Life Domain Spells (level 3) are always prepared from
-- the sheet's list. Named here so the sheet shows them.
features.define("disciple_of_life", { name = "Disciple of Life", page = 40 })
features.define("life_domain_spells", { name = "Life Domain Spells", page = 40 })

-- Preserve Life (p. 40, level 3): a Magic action that uses Channel Divinity. Heal Bloodied creatures
-- within 30 ft (the caster may be one) for up to 5 x Cleric level in total, divided among them, no
-- creature raised above half its maximum. Targets: `action.targets`.
features.define("preserve_life", {
    name = "Preserve Life", page = 40,
    offers = function(view, list, _, rules_ctx)
        if not channel_ready(view) then return end
        for _, other in ipairs(state.all(rules_ctx)) do
            if not other.conditions.dead and grid.distance(view, other) <= 30
                and other.health.hp < other.health.max // 2 then
                list[#list + 1] = { kind = "feature", feature = "preserve_life", action = true, uses = 1, target = other.id }
            end
        end
    end,
    apply = function(view, action, _, rules_ctx)
        local ready, reason = channel_ready(view)
        if not ready then return false, reason end
        local ids = action.targets or { action.target }
        local pool = 5 * view.stats.level
        local shares = {}
        for _, id in ipairs(ids) do
            local target = state.get(rules_ctx, id)
            if not target then return false, "no_target" end
            if target.conditions.dead then return false, "target_dead" end
            if grid.distance(view, target) > 30 then return false, "out_of_range" end
            if not bloodied(target) then return false, "not_bloodied" end
            local cap = target.health.max // 2 - target.health.hp
            if cap <= 0 then return false, "not_bloodied" end
            shares[#shares + 1] = { target = target, cap = cap }
        end
        if #shares == 0 then return false, "no_target" end
        spend_channel(view)
        local left = #shares
        for _, share in ipairs(shares) do
            local give = math.min(share.cap, pool // left)
            pool = pool - give
            left = left - 1
            if give > 0 then
                damage.heal(rules_ctx, share.target, give, view.id, { reason = "preserve_life" })
            end
        end
        return true
    end,
})

-- Blessed Healer (p. 40, level 6): immediately after a healing spell cast with a spell slot (not a
-- feature's free cast, not a free use) that restores Hit Points to a creature other than the caster,
-- the caster regains 2 + the slot level. `cast_options` records whether the cast used a slot.
features.define("blessed_healer", {
    name = "Blessed Healer", page = 40,
    cast_options = function(ctx, me)
        if ctx.caster.id ~= me.id then return end
        ctx.data.blessed_healer = ctx.slot > 0 and not ctx.how.no_slot and not ctx.action.free
    end,
    spell_resolved = function(ctx, me, _, rules_ctx)
        if ctx.caster.id ~= me.id or not ctx.mods.data.blessed_healer or not ctx.spell_data.heal then return end
        local others = false
        for _, target in ipairs(ctx.plan.targets or {}) do
            if target.id ~= me.id then others = true end
        end
        if not others then return end
        damage.heal(rules_ctx, me, 2 + ctx.slot, me.id, { reason = "blessed_healer" })
    end,
})

-- Supreme Healing (p. 40, level 17): the healing dice of Divine Spark and of healing spells take their
-- maximum (the heal_roll hook, run by rules/spells.lua).
features.define("supreme_healing", {
    name = "Supreme Healing", page = 40,
    heal_roll = function(ctx, me)
        if ctx.caster.id == me.id then ctx.maximize = true end
    end,
})
