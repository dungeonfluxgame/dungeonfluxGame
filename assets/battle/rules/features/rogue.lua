-- Rogue features (SRD 5.2.1 pp. 61-64) and the Thief subclass (p. 64). Numbers by level come from
-- data/classes/rogue.lua; a sheet feature set to `true` (or any non-table) uses the Rogue level in
-- Stats.level, a table may override them (`sneak_attack = { dice = 3 }`).
--
-- An attack action may choose Cunning Strike effects: `cunning_strike = { "trip", "withdraw" }`.
-- Reactions the rules take for the Rogue when they help (disclosed policy, like the Shield spell):
-- Uncanny Dodge halves the first attack damage it can; Stroke of Luck turns the first failed save,
-- or a missed attack roll, into a 20.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local grid = require("rules.grid")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local movement = require("rules.movement")
local weapons = require("data.weapons")
local rogue = require("data.classes.rogue")

local M = {}

-- A level-scaled number: the feature's own parameter, else the class column at Stats.level.
local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return rogue.columns[column][stats.level]
end

local function turn_of(view)
    view.res.turn = view.res.turn or {}
    return view.res.turn
end

-- The save DC of Cunning Strike effects (p. 63): 8 + DEX modifier + Proficiency Bonus.
function M.cunning_dc(stats)
    return 8 + util.modifier(stats.abilities.dex) + stats.proficiency
end

-- Whether an attack qualifies for Sneak Attack by its weapon (p. 62): Finesse or Ranged.
local function finesse_or_ranged(entry, mode)
    if not entry or entry.natural then return false end
    local weapon = entry.weapon and weapons[entry.weapon]
    if entry.finesse or (weapon and weapon.properties.finesse) then return true end
    return mode == "ranged" and weapon ~= nil and weapon.kind == "ranged"
end

-- An ally of `me` within 5 ft of `target` that isn't Incapacitated (p. 62).
local function ally_beside(rules_ctx, me, target)
    for _, other in ipairs(state.all(rules_ctx)) do
        if other.id ~= me.id and other.info.side == me.info.side and not conditions.incapacitated(other)
            and grid.distance(other, target) <= 5 then
            return true
        end
    end
    return false
end

-- The Cunning Strike effects `me` may choose now (pp. 63-64), by id.
function M.cunning_options(view)
    local out = {}
    if not features.has(view, "cunning_strike") then return out end
    for id, effect in pairs(rogue.cunning_strikes) do
        local open = view.stats.level >= effect.level
        if effect.level >= 14 then open = open and features.has(view, "devious_strikes") ~= nil end
        if effect.subclass then open = open and features.has(view, "supreme_sneak") ~= nil end
        if open then out[id] = effect end
    end
    return out
end

-- The chosen effects of an attack action: a list of ids, validated against the options open, the
-- count allowed (two with Improved Cunning Strike, p. 63) and the dice available. Returns the list
-- and the dice they cost, or nil and a reason.
function M.choose_cunning(view, chosen, dice)
    if chosen == nil then return {}, 0 end
    if type(chosen) == "string" then chosen = { chosen } end
    local options = M.cunning_options(view)
    local allowed = features.has(view, "improved_cunning_strike") and 2 or 1
    if #chosen > allowed then return nil, "too_many_cunning_strikes" end
    local cost, seen = 0, {}
    for _, id in ipairs(chosen) do
        local effect = options[id]
        if not effect then return nil, "cunning_strike_" .. tostring(id) end
        if seen[id] then return nil, "cunning_strike_twice" end
        seen[id] = true
        cost = cost + effect.cost
    end
    if cost > dice then return nil, "cunning_strike_cost" end
    return chosen, cost
end

local CUNNING = {}

-- Poison (p. 63): CON save or Poisoned for 1 minute, repeating the save at the end of each turn.
function CUNNING.poison(rules_ctx, me, target, dc)
    local result = require("rules.saves").roll(rules_ctx, target, "con", dc,
        { reason = "cunning_strike_poison", source = me.id, against = "poisoned" })
    if not result.success then
        conditions.add(rules_ctx, target, "poisoned", { source = me.id, save = { ability = "con", dc = dc, at = "turn_end" } })
    end
end

-- Trip (p. 63): a Large or smaller target makes a DEX save or has the Prone condition.
function CUNNING.trip(rules_ctx, me, target, dc)
    if (util.SIZE_RANK[target.info.size] or 2) > util.SIZE_RANK.large then return end
    local result = require("rules.saves").roll(rules_ctx, target, "dex", dc, { reason = "cunning_strike_trip", source = me.id })
    if not result.success then conditions.add(rules_ctx, target, "prone", { source = me.id }) end
end

-- Withdraw (p. 63): move up to half Speed without provoking Opportunity Attacks.
function CUNNING.withdraw(rules_ctx, me)
    movement.grant_free_move(rules_ctx, me, "cunning_strike_withdraw")
end

-- Stealth Attack (Supreme Sneak, p. 64): the attack doesn't end the Hide action's Invisible
-- condition (the attack marks it; the core keeps it when the turn ends behind Three-Quarters Cover).
function CUNNING.stealth_attack(rules_ctx, me)
    turn_of(me).stealth_attack = true
    state.put(me, "res")
end

-- Daze (p. 63): CON save or, on its next turn, only one of move, action or Bonus Action.
function CUNNING.daze(rules_ctx, me, target, dc)
    local result = require("rules.saves").roll(rules_ctx, target, "con", dc, { reason = "cunning_strike_daze", source = me.id })
    if not result.success then
        conditions.add(rules_ctx, target, "dazed", { source = me.id, one_thing = true,
            ends = conditions.next_turn(target, "turn_end") })
    end
end

-- Knock Out (p. 63): CON save or Unconscious for 1 minute or until it takes damage, repeating the
-- save at the end of each of its turns.
function CUNNING.knock_out(rules_ctx, me, target, dc)
    local result = require("rules.saves").roll(rules_ctx, target, "con", dc, { reason = "cunning_strike_knock_out", source = me.id })
    if not result.success then
        conditions.add(rules_ctx, target, "unconscious", { source = me.id, ends_on_damage = true,
            save = { ability = "con", dc = dc, at = "turn_end" } })
    end
end

-- Obscure (p. 63): DEX save or Blinded until the end of its next turn.
function CUNNING.obscure(rules_ctx, me, target, dc)
    local result = require("rules.saves").roll(rules_ctx, target, "dex", dc, { reason = "cunning_strike_obscure", source = me.id })
    if not result.success then
        conditions.add(rules_ctx, target, "blinded", { source = me.id, ends = conditions.next_turn(target, "turn_end") })
    end
end

-- Sneak Attack (p. 62): once per turn, extra d6s on a hit with a Finesse or Ranged weapon when the
-- roll has Advantage, or an ally not Incapacitated is within 5 ft of the target and the roll has no
-- Disadvantage. Cunning Strike effects (p. 63) take dice away before the roll and act after the damage.
features.define("sneak_attack", {
    name = "Sneak Attack", page = 62,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell then return end
        if not finesse_or_ranged(ctx.entry, ctx.mode) then return end
        local turn = turn_of(me)
        if turn.sneak_attack_used then return end
        local qualifies = ctx.roll_mode == "advantage"
            or (ctx.roll_mode ~= "disadvantage" and ally_beside(rules_ctx, me, ctx.target))
        if not qualifies then return end
        local dice = scaled(me.stats, params, "dice", "sneak_attack")
        local chosen, cost = M.choose_cunning(me, ctx.options and ctx.options.action and ctx.options.action.cunning_strike, dice)
        if not chosen then
            state.emit(rules_ctx, "cunning_strike_refused", { who = me.id, reason = cost })
            chosen, cost = {}, 0
        end
        turn.sneak_attack_used = true
        state.put(me, "res")
        if dice - cost > 0 then
            ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { dice - cost, rogue.sneak_attack_sides },
                type = ctx.entry.damage[1].type, source = "sneak_attack" }
        end
        state.emit(rules_ctx, "sneak_attack", { who = me.id, target = ctx.target.id, dice = dice - cost,
            cunning_strike = #chosen > 0 and table.concat(chosen, ",") or nil, cost = cost })
        if #chosen > 0 then
            local dc = M.cunning_dc(me.stats)
            local target = ctx.target
            ctx.after_damage = ctx.after_damage or {}
            ctx.after_damage[#ctx.after_damage + 1] = function()
                for _, id in ipairs(chosen) do
                    if not target.conditions.dead or id == "withdraw" or id == "stealth_attack" then
                        CUNNING[id](rules_ctx, me, target, dc)
                    end
                end
            end
        end
    end,
})

-- Cunning Action (p. 62): Dash, Disengage or Hide as a Bonus Action.
features.define("cunning_action", {
    name = "Cunning Action", page = 62,
    build = function(stats)
        stats.bonus_actions = stats.bonus_actions or {}
        stats.bonus_actions.cunning_action = { options = { "dash", "disengage", "hide" } }
    end,
})

-- Steady Aim (p. 62): a Bonus Action before moving this turn; Advantage on the next attack roll
-- this turn, and Speed 0 until the turn ends.
features.define("steady_aim", {
    name = "Steady Aim", page = 62,
    offers = function(view, list)
        local turn = view.res.turn or {}
        if (view.res.bonus_action or 0) > 0 and (turn.moved_ft or 0) == 0 and not turn.steady_aim_used then
            list[#list + 1] = { kind = "feature", feature = "steady_aim", bonus_action = true }
        end
    end,
    apply = function(view, _, _, rules_ctx)
        local turn = turn_of(view)
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if (turn.moved_ft or 0) > 0 then return false, "already_moved" end
        if turn.steady_aim_used then return false, "once_per_turn" end
        view.res.bonus_action = view.res.bonus_action - 1
        turn.steady_aim_used = true
        turn.steady_aim = true
        movement.sync(view)
        state.put(view, "res")
        state.emit(rules_ctx, "steady_aim", { who = view.id })
        return true
    end,
    attack_roll = function(ctx, me)
        local turn = me.res.turn or {}
        if ctx.attacker.id == me.id and turn.steady_aim then
            ctx.advantage[#ctx.advantage + 1] = "steady_aim"
            turn.steady_aim = nil
            state.put(me, "res")
        end
    end,
    speed = function(view, ctx)
        if (view.res.turn or {}).steady_aim_used then ctx.speed = 0 end
    end,
})

-- Uncanny Dodge (p. 63): a Reaction when an attacker the Rogue can see hits it with an attack roll:
-- the attack's damage is halved (round down).
features.define("uncanny_dodge", {
    name = "Uncanny Dodge", page = 63,
    damage_taken = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or ctx.cause ~= "attack" or not ctx.source then return end
        if (me.res.reaction or 0) <= 0 or conditions.incapacitated(me) then return end
        if not sight.can_see(rules_ctx, me, ctx.source) then return end
        local total = 0
        for _, part in ipairs(ctx.parts) do total = total + part.total end
        if total <= 0 then return end
        local cut = total - total // 2
        for index = #ctx.parts, 1, -1 do
            local part = ctx.parts[index]
            local take = math.min(cut, part.total)
            part.total = part.total - take
            cut = cut - take
        end
        me.res.reaction = 0
        state.put(me, "res")
        state.emit(rules_ctx, "uncanny_dodge", { who = me.id, attacker = ctx.source.id, before = total, after = total // 2 })
    end,
})

-- Evasion (Rogue p. 63, Monk p. 51): against an effect with a DEX save for half damage, no damage
-- on a success and half on a failure; not while Incapacitated.
function M.evasion(ctx, me)
    if ctx.saver.id ~= me.id or ctx.ability ~= "dex" or not ctx.half then return end
    if conditions.incapacitated(me) then return end
    ctx.damage_multiplier = ctx.success and 0 or 0.5
end
features.define("evasion", { name = "Evasion", page = 63, save_result = M.evasion })

-- Reliable Talent (p. 63): on a check with a skill proficiency, a d20 of 9 or lower counts as 10.
features.define("reliable_talent", {
    name = "Reliable Talent", page = 63,
    check_roll = function(ctx, me)
        if ctx.checker.id == me.id and ctx.skill and ctx.proficient then
            ctx.min_d20 = math.max(ctx.min_d20 or 1, rogue.reliable_talent_floor)
        end
    end,
})

-- Elusive (p. 63): no attack roll has Advantage against the Rogue unless it is Incapacitated.
features.define("elusive", {
    name = "Elusive", page = 63,
    attack_roll = function(ctx, me)
        if ctx.target.id == me.id and not conditions.incapacitated(me) and #ctx.advantage > 0 then
            for index = #ctx.advantage, 1, -1 do ctx.advantage[index] = nil end
            ctx.notes = ctx.notes or {}
            ctx.notes[#ctx.notes + 1] = "elusive"
        end
    end,
})

-- Stroke of Luck (p. 63): a failed D20 Test becomes a 20, once per Short or Long Rest.
features.define("stroke_of_luck", {
    name = "Stroke of Luck", page = 63,
    uses = function() return { max = 1, recharge = "short" } end,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or ctx.hit or features.left(me, "stroke_of_luck") <= 0 then return end
        features.spend(me, "stroke_of_luck")
        ctx.hit, ctx.critical, ctx.natural = true, true, 20
        state.emit(rules_ctx, "stroke_of_luck", { who = me.id, test = "attack", target = ctx.target.id })
    end,
    save_result = function(ctx, me, _, rules_ctx)
        if ctx.saver.id ~= me.id or ctx.success or features.left(me, "stroke_of_luck") <= 0 then return end
        features.spend(me, "stroke_of_luck")
        ctx.success = true
        state.emit(rules_ctx, "stroke_of_luck", { who = me.id, test = "save", ability = ctx.ability })
    end,
})

-- Second-Story Work (Thief p. 64): a Climb Speed equal to the Speed.
features.define("second_story_work", {
    name = "Second-Story Work", page = 64,
    build = function(stats) stats.climb = math.max(stats.climb or 0, stats.speed) end,
})

-- Features whose effect is already in the sheet's numbers or outside a fight: Expertise and
-- Slippery Mind (skill and save bonuses), Thieves' Cant, Fast Hands (Utilize and magic items are
-- not in these fights), Use Magic Device. Cunning Strike, Improved Cunning Strike, Devious Strikes
-- and Supreme Sneak are read by Sneak Attack.
for id, page in pairs({ cunning_strike = 63, improved_cunning_strike = 63, devious_strikes = 63, supreme_sneak = 64,
    slippery_mind = 63, expertise = 61, thieves_cant = 62, fast_hands = 64, use_magic_device = 64 }) do
    features.define(id, { name = id, page = page })
end

return M
