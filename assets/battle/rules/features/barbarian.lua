-- Barbarian features (SRD 5.2.1 pp. 28-30) and the Path of the Berserker (p. 30). The numbers are
-- in data/classes/barbarian.lua. Rage is the Conditions status `raging`: its end is an instance
-- `ends` that the core expires (the next turn's end, extended by an attack, a forced save or the
-- Bonus Action extension, p. 29), so Persistent Rage (p. 30) has no `ends`.
--
-- Policies (disclosed): Reckless Attack is a free choice offered until the first attack roll of
-- the turn; it lasts as the `reckless` status until the start of the next turn. Intimidating
-- Presence frightens every hostile creature in its 30 ft Emanation (the choice of targets is not
-- modelled) for 10 of its turns, with its Wisdom save repeated at the end of each of its turns.
-- Persistent Rage regains expended Rage uses on the first Initiative roll of the battle (once until
-- a Long Rest). Relentless Rage's massive-damage test uses the whole damage (temporary Hit Points
-- are not subtracted yet).
--
-- PENDING, see artifacts/tmp/battle-splat/requests-barbarian.md: Retaliation (R4), the approach
-- move of Forceful Blow and the Opportunity Attack part of Staggering Blow (R3), and Relentless
-- Rage's remaining-HP test (R8).
--
-- Not defined here: Extra Attack (fighter.lua, granted by id); Weapon Mastery (the core reads the
-- sheet's masteries); Ability Score Improvement (the feats).

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local conditions = require("rules.conditions")
local concentration = require("rules.concentration")
local movement = require("rules.movement")
local saves = require("rules.saves")
local grid = require("rules.grid")
local barbarian = require("data.classes.barbarian")

local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return barbarian.columns[column][stats.level]
end

local function column(stats, name) return barbarian.columns[name][stats.level] end

-- Heavy armour (p. 28, p. 29, p. 30): the worn armour category from the sheet (Stats.armor).
local function heavy_armor(view) return view.stats.armor == "heavy" end

local function raging(view) return conditions.has(view, "raging") end

local function attack_rolls_this_turn(view) return (view.res.turn or {}).attack_rolls or 0 end

-- Whether the Rage ends at the end of this turn, so that it can be extended now (p. 29).
local function extendable(view)
    local entry = view.conditions.raging
    local ends = entry and entry.instances[1] and entry.instances[1].ends
    return ends ~= nil and ends.turn == (view.res.turn_count or 0)
end

-- Extend the Rage to the end of the next turn (p. 29).
local function extend(ctx, view)
    if not extendable(view) then return false end
    conditions.remove(ctx, view, "raging", "extended")
    conditions.add(ctx, view, "raging", { source = view.id, ends = conditions.next_turn(view, "turn_end") })
    state.emit(ctx, "rage_extended", { who = view.id, until_turn = (view.res.turn_count or 0) + 1 })
    return true
end

-- Rage ends early on Heavy armour, and on Incapacitated (p. 28); Persistent Rage ends only on
-- Unconscious (p. 30).
local function rage_ends_early(view)
    if heavy_armor(view) then return true end
    if features.has(view, "persistent_rage") then return view.conditions.unconscious ~= nil end
    return conditions.incapacitated(view)
end

local function end_rage_if_unfit(ctx, view)
    if raging(view) and rage_ends_early(view) then conditions.remove(ctx, view, "raging", "ended") end
end

-- Rage (p. 28): a Bonus Action to enter (uses by level, long rest), with the numbers of p. 29
-- while it lasts. Bonus Action extension is offered on the next turn only (p. 29).
features.define("rage", {
    name = "Rage", page = 28,
    uses = function(stats, params) return { max = scaled(stats, params, "uses", "rages"), recharge = "long" } end,
    offers = function(view, list)
        if raging(view) then
            if extendable(view) and (view.res.bonus_action or 0) > 0 then
                list[#list + 1] = { kind = "feature", feature = "rage", bonus_action = true, option = "extend" }
            end
        elseif features.left(view, "rage") > 0 and (view.res.bonus_action or 0) > 0 and not heavy_armor(view) then
            list[#list + 1] = { kind = "feature", feature = "rage", bonus_action = true, uses = 1, option = "enter" }
        end
    end,
    apply = function(view, action, _, rules_ctx)
        if action.option == "extend" then
            if not raging(view) then return false, "not_raging" end
            if not extendable(view) then return false, "not_extendable" end
            if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
            view.res.bonus_action = view.res.bonus_action - 1
            state.put(view, "res")
            return extend(rules_ctx, view)
        end
        if raging(view) then return false, "already_raging" end
        if features.left(view, "rage") <= 0 then return false, "no_uses" end
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if heavy_armor(view) then return false, "heavy_armor" end
        view.res.bonus_action = view.res.bonus_action - 1
        features.spend(view, "rage")
        -- Mindless Rage (p. 30): a Charmed or Frightened creature that enters the Rage is freed.
        if features.has(view, "mindless_rage") then
            conditions.remove(rules_ctx, view, "charmed", "mindless_rage")
            conditions.remove(rules_ctx, view, "frightened", "mindless_rage")
        end
        -- No Concentration while raging (p. 28): the Concentration ends when the Rage starts.
        concentration.stop(rules_ctx, view, "rage")
        local ends = nil
        if not features.has(view, "persistent_rage") then ends = conditions.next_turn(view, "turn_end") end
        conditions.add(rules_ctx, view, "raging", { source = view.id, ends = ends })
        state.emit(rules_ctx, "rage", { who = view.id, uses_left = features.left(view, "rage"), persistent = ends == nil })
        -- Instinctive Pounce (p. 29): as part of this Bonus Action, move up to half Speed; it provokes.
        if features.has(view, "instinctive_pounce") then
            movement.grant_free_move(rules_ctx, view, "instinctive_pounce", { provokes = true })
        end
        return true
    end,
    -- No spellcasting while raging (p. 28): a cast by the Barbarian is refused.
    cast_options = function(ctx, me)
        if ctx.caster.id == me.id and raging(me) then ctx.refuse = ctx.refuse or "raging" end
    end,
    turn_start = function(view, _, rules_ctx) end_rage_if_unfit(rules_ctx, view) end,
    attack_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not raging(me) then return end
        end_rage_if_unfit(rules_ctx, me)
        if raging(me) then extend(rules_ctx, me) end
    end,
    -- Resistance to Bludgeoning, Piercing and Slashing (p. 29).
    damage_taken = function(ctx, me)
        if ctx.target.id ~= me.id or not raging(me) then return end
        for _, damage_type in ipairs({ "bludgeoning", "piercing", "slashing" }) do
            if not util.contains(ctx.resist, damage_type) then ctx.resist[#ctx.resist + 1] = damage_type end
        end
    end,
    -- Rage Damage (p. 29): a Strength attack that hits adds the Rage Damage bonus of the level.
    damage_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id or not raging(me) then return end
        if not ctx.entry or ctx.entry.ability ~= "str" then return end
        local bonus = column(me.stats, "rage_damage")
        ctx.rolled[#ctx.rolled + 1] = { type = ctx.entry.damage_type, sides = 0, faces = {}, bonus = bonus, total = bonus }
    end,
    -- Strength Advantage (p. 29) on Strength saves and checks; a Rage is extended by a forced save (p. 29).
    save_roll = function(ctx, me, _, rules_ctx)
        if ctx.saver.id == me.id and ctx.ability == "str" and raging(me) then
            ctx.advantage[#ctx.advantage + 1] = "rage"
        end
        if ctx.source and ctx.source.id == me.id and ctx.saver.id ~= me.id and raging(me) then
            extend(rules_ctx, me)
        end
    end,
    check_roll = function(ctx, me)
        if ctx.checker.id == me.id and ctx.ability == "str" and raging(me) then
            ctx.advantage[#ctx.advantage + 1] = "rage"
        end
    end,
})

-- Unarmored Defense (p. 29): AC 10 + DEX + CON without armour. The sheet's AC has it; the monk
-- uses the same id.
features.define("unarmored_defense", { name = "Unarmored Defense", page = 29 })

-- Danger Sense (p. 29): Advantage on Dexterity saves unless Incapacitated.
features.define("danger_sense", {
    name = "Danger Sense", page = 29,
    save_roll = function(ctx, me)
        if ctx.saver.id ~= me.id or ctx.ability ~= "dex" or conditions.incapacitated(me) then return end
        ctx.advantage[#ctx.advantage + 1] = "danger_sense"
    end,
})

-- Reckless Attack (p. 29): before the first attack roll of the turn, Advantage on Strength attacks
-- until the start of the next turn, and attack rolls against you have Advantage meanwhile. A free
-- choice (no action cost), offered only before the first attack roll.
features.define("reckless_attack", {
    name = "Reckless Attack", page = 29,
    offers = function(view, list)
        if attack_rolls_this_turn(view) == 0 and not conditions.has(view, "reckless") then
            list[#list + 1] = { kind = "feature", feature = "reckless_attack" }
        end
    end,
    apply = function(view, _, _, rules_ctx)
        if conditions.has(view, "reckless") then return false, "already_reckless" end
        if attack_rolls_this_turn(view) > 0 then return false, "not_first_roll" end
        conditions.add(rules_ctx, view, "reckless", { source = view.id, ends = conditions.next_turn(view, "turn_start") })
        state.emit(rules_ctx, "reckless_attack", { who = view.id })
        return true
    end,
    attack_roll = function(ctx, me)
        if ctx.attacker.id == me.id then
            local turn = me.res.turn or {}
            turn.attack_rolls = attack_rolls_this_turn(me) + 1
            me.res.turn = turn
            state.put(me, "res")
        end
        if not conditions.has(me, "reckless") then return end
        if ctx.attacker.id == me.id and ctx.entry and ctx.entry.ability == "str" then
            ctx.advantage[#ctx.advantage + 1] = "reckless_attack"
        end
        if ctx.target.id == me.id then
            ctx.advantage[#ctx.advantage + 1] = "reckless_attack"
        end
    end,
})

-- Fast Movement (p. 29): Speed +10 ft while not in Heavy armour.
features.define("fast_movement", {
    name = "Fast Movement", page = 29,
    speed = function(me, ctx)
        if heavy_armor(me) then return end
        ctx.speed = ctx.speed + barbarian.fast_movement_ft
    end,
})

-- Feral Instinct (p. 29): Advantage on Initiative rolls.
features.define("feral_instinct", {
    name = "Feral Instinct", page = 29,
    check_roll = function(ctx, me)
        if ctx.checker.id == me.id and ctx.initiative then ctx.advantage[#ctx.advantage + 1] = "feral_instinct" end
    end,
})

-- Instinctive Pounce (p. 29): its movement is granted by the Rage entry above (grant_free_move
-- with provokes).
features.define("instinctive_pounce", { name = "Instinctive Pounce", page = 29 })

-- Brutal Strike (p. 29), Improved Brutal Strike (p. 30): with Reckless Attack on, one Strength
-- attack roll forgoes its Advantage (not with Disadvantage). On a hit: 1d10 of the weapon's type
-- and one effect; from level 17 (the column's 2), 2d10 and two different effects. The choice is
-- the attack option `action.brutal_strike` (a list of effect ids), once per turn.
local function brutal_choice(view, chosen)
    local turn = view.res.turn or {}
    if turn.brutal_used or not conditions.has(view, "reckless") then return nil, "brutal_strike_unavailable" end
    if #chosen > column(view.stats, "brutal_strike_dice") then return nil, "too_many_brutal_strike_effects" end
    local seen = {}
    for _, id in ipairs(chosen) do
        local level = barbarian.brutal_strike_effects[id]
        if not level or view.stats.level < level or seen[id] then return nil, "brutal_strike_effect" end
        seen[id] = true
    end
    return chosen
end

-- The effects, run after the hit's damage (p. 29-30). Each lasts until the start of the
-- Barbarian's next turn; a target has only the most recent one of each.
local BRUTAL_EFFECTS = {
    forceful_blow = function(ctx, me, target)
        movement.push(ctx, me, target, barbarian.forceful_blow_ft)
        state.emit(ctx, "brutal_strike_effect", { who = me.id, target = target.id, effect = "forceful_blow" })
    end,
    hamstring_blow = function(ctx, me, target)
        conditions.remove(ctx, target, "hamstrung", "replaced")
        conditions.add(ctx, target, "hamstrung", { source = me.id, ends = conditions.next_turn(me, "turn_start") })
        state.emit(ctx, "brutal_strike_effect", { who = me.id, target = target.id, effect = "hamstring_blow" })
    end,
    staggering_blow = function(ctx, me, target)
        conditions.remove(ctx, target, "staggered", "replaced")
        conditions.add(ctx, target, "staggered", { source = me.id, ends = conditions.next_turn(me, "turn_start") })
        state.emit(ctx, "brutal_strike_effect", { who = me.id, target = target.id, effect = "staggering_blow" })
    end,
    sundering_blow = function(ctx, me, target)
        conditions.remove(ctx, target, "sundered", "replaced")
        conditions.add(ctx, target, "sundered", { source = me.id, ends = conditions.next_turn(me, "turn_start") })
        state.emit(ctx, "brutal_strike_effect", { who = me.id, target = target.id, effect = "sundering_blow" })
    end,
}

features.define("brutal_strike", {
    name = "Brutal Strike", page = 29,
    attack_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.entry or ctx.entry.ability ~= "str" then return end
        local chosen = ctx.options and ctx.options.action and ctx.options.action.brutal_strike
        if not chosen or #chosen == 0 then return end
        if #ctx.disadvantage > 0 then
            state.emit(rules_ctx, "brutal_strike_refused", { who = me.id, reason = "disadvantage" })
            return
        end
        local effects, reason = brutal_choice(me, chosen)
        if not effects then
            state.emit(rules_ctx, "brutal_strike_refused", { who = me.id, reason = reason })
            return
        end
        ctx.forgo_advantage = true
        local turn = me.res.turn or {}
        turn.brutal_used = true
        turn.brutal_pending = effects
        me.res.turn = turn
        state.put(me, "res")
    end,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id then return end
        local turn = me.res.turn or {}
        local effects = turn.brutal_pending
        if not effects then return end
        turn.brutal_pending = nil
        me.res.turn = turn
        state.put(me, "res")
        if not ctx.hit then return end
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { column(me.stats, "brutal_strike_dice"), 10 }, bonus = 0,
            type = ctx.entry.damage_type }
        local target = ctx.target
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if target.conditions.dead then return end
            for _, id in ipairs(effects) do BRUTAL_EFFECTS[id](rules_ctx, me, target) end
        end
    end,
})
features.define("improved_brutal_strike", { name = "Improved Brutal Strike", page = 30 })

-- Brutal Strike statuses (p. 29-30), carried by the target while they last.
features.define("hamstrung", {
    name = "Hamstring Blow", page = 29, status = true,
    speed = function(me, ctx) ctx.speed = ctx.speed - barbarian.hamstring_blow_ft end,
})

-- Staggering Blow (p. 30): Disadvantage on the next saving throw the target makes.
-- PENDING (R3): it can't make Opportunity Attacks until the start of the Barbarian's next turn.
features.define("staggered", {
    name = "Staggering Blow", page = 30, status = true,
    save_roll = function(ctx, me, entry)
        local instance = entry.instances[1]
        if ctx.saver.id == me.id and instance and not instance.saved then
            ctx.disadvantage[#ctx.disadvantage + 1] = "staggering_blow"
        end
    end,
    save_result = function(ctx, me, entry)
        local instance = entry.instances[1]
        if ctx.saver.id ~= me.id or not instance or instance.saved then return end
        instance.saved = true
        state.put(me, "conditions")
    end,
})

-- Sundering Blow (p. 30): the next attack roll by another creature against the target gains +5.
features.define("sundered", {
    name = "Sundering Blow", page = 30, status = true,
    attack_roll = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or ctx.attacker.id == me.id then return end
        ctx.bonus = ctx.bonus + barbarian.sundering_blow_bonus
        conditions.remove(rules_ctx, me, "sundered", "used")
    end,
})

-- Relentless Rage (p. 30): at 0 Hit Points while raging, and not dying outright, a DC 10
-- Constitution save (+5 for each use after the first) keeps the Barbarian up at twice its level.
features.define("relentless_rage", {
    name = "Relentless Rage", page = 30,
    reduced_to_zero = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or not raging(me) then return end
        if ctx.total - me.health.hp >= me.health.max then return end
        local used = me.res.relentless_uses or 0
        local dc = barbarian.relentless_rage.dc + barbarian.relentless_rage.step * used
        me.res.relentless_uses = used + 1
        state.put(me, "res")
        local result = saves.roll(rules_ctx, me, "con", dc, { reason = "relentless_rage" })
        if result.success then
            ctx.hp_after = 2 * me.stats.level
            ctx.kept_up_by = me.id
        end
    end,
})

-- Persistent Rage (p. 30): the first Initiative roll regains every expended use of Rage (once
-- until a Long Rest), and the Rage lasts without extension (see rage_ends_early).
features.define("persistent_rage", {
    name = "Persistent Rage", page = 30,
    check_roll = function(ctx, me, _, rules_ctx)
        if not ctx.initiative or ctx.checker.id ~= me.id or me.res.rage_regained then return end
        local record = me.res.uses and me.res.uses.rage
        if not record or record.left >= record.max then return end
        record.left = record.max
        me.res.rage_regained = true
        state.put(me, "res")
        state.emit(rules_ctx, "rage_regained", { who = me.id, uses_left = record.left })
    end,
})

-- Indomitable Might (p. 30): a Strength save whose total is below the Strength score may use the
-- score instead.
features.define("indomitable_might", {
    name = "Indomitable Might", page = 30,
    save_result = function(ctx, me, _, rules_ctx)
        if ctx.saver.id ~= me.id or ctx.ability ~= "str" or ctx.success or ctx.total == nil then return end
        local score = me.stats.abilities.str
        if ctx.total >= score or ctx.dc > score then return end
        ctx.success = true
        ctx.damage_multiplier = ctx.half and 0.5 or 0
        ctx.changed_by = me.id
        state.emit(rules_ctx, "indomitable_might", { who = me.id, total = ctx.total, strength = score, dc = ctx.dc })
    end,
    -- The same for a Strength check with a DC (the total moves; the success follows it).
    check_result = function(ctx, me, _, rules_ctx)
        if ctx.checker.id ~= me.id or ctx.ability ~= "str" or ctx.dc == nil or ctx.success or ctx.total == nil then return end
        local score = me.stats.abilities.str
        if ctx.total >= score or ctx.dc > score then return end
        ctx.total = score
        ctx.notes[#ctx.notes + 1] = "indomitable_might"
        state.emit(rules_ctx, "indomitable_might", { who = me.id, check = true, strength = score, dc = ctx.dc })
    end,
})

-- In the sheet's numbers (p. 30): Primal Champion raises Strength and Constitution by 4 (to 25);
-- Epic Boon is a feat the sheet holds.
features.define("primal_champion", { name = "Primal Champion", page = 30 })
features.define("epic_boon", { name = "Epic Boon", page = 30 })

-- Primal Knowledge (p. 29): while raging, a check of one of five skills may use Strength. Disclosed
-- policy: Strength is used when its modifier is the higher (the player's choice is not modelled).
features.define("primal_knowledge", {
    name = "Primal Knowledge", page = 29,
    check_roll = function(ctx, me)
        if ctx.checker.id ~= me.id or not ctx.skill or not raging(me) then return end
        if not util.contains(barbarian.primal_knowledge_skills, ctx.skill) then return end
        if util.modifier(me.stats.abilities.str) <= util.modifier(me.stats.abilities[ctx.ability]) then return end
        ctx.ability = "str"
    end,
})

-- Frenzy (Berserker 3, p. 30): with Reckless Attack while raging, the first target hit by a
-- Strength attack takes extra damage: d6s equal to the Rage Damage bonus.
features.define("frenzy", {
    name = "Frenzy", page = 30,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or not raging(me) or not conditions.has(me, "reckless") then return end
        if not ctx.entry or ctx.entry.ability ~= "str" then return end
        local turn = me.res.turn or {}
        turn.frenzy_target = turn.frenzy_target or ctx.target.id
        me.res.turn = turn
        state.put(me, "res")
        if turn.frenzy_target ~= ctx.target.id then return end
        local count = column(me.stats, "rage_damage")
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { count, 6 }, bonus = 0, type = ctx.entry.damage_type }
        state.emit(rules_ctx, "frenzy", { who = me.id, target = ctx.target.id, dice = count })
    end,
})

-- Mindless Rage (Berserker 6, p. 30): entering the Rage ends Charmed and Frightened (in rage apply),
-- and the Rage gives Immunity to both while it lasts.
features.define("mindless_rage", {
    name = "Mindless Rage", page = 30,
    condition_immunity = function(ctx, me)
        if ctx.target.id ~= me.id or not raging(me) then return end
        if ctx.condition == "charmed" or ctx.condition == "frightened" then ctx.immune = true end
    end,
})

-- PENDING (R4): Retaliation (p. 30) is a Reaction to damage taken, which the core cannot pause yet.
features.define("retaliation", { name = "Retaliation", page = 30 })

-- Intimidating Presence (Berserker 14, p. 30): a Bonus Action; each hostile creature within 30 ft
-- makes a Wisdom save against 8 + STR modifier + PB. A failure is Frightened for 1 minute (10 of
-- its turns), and its save repeats at the end of each of its turns. Once per Long Rest; a Rage use
-- restores it (no action required).
features.define("intimidating_presence", {
    name = "Intimidating Presence", page = 30,
    uses = function() return { max = 1, recharge = "long" } end,
    offers = function(view, list)
        if features.left(view, "intimidating_presence") > 0 then
            if (view.res.bonus_action or 0) > 0 then
                list[#list + 1] = { kind = "feature", feature = "intimidating_presence", bonus_action = true, uses = 1 }
            end
        elseif features.left(view, "rage") > 0 then
            list[#list + 1] = { kind = "feature", feature = "intimidating_presence", option = "restore" }
        end
    end,
    apply = function(view, action, _, rules_ctx)
        if action.option == "restore" then
            if features.left(view, "intimidating_presence") > 0 then return false, "not_spent" end
            if not features.spend(view, "rage") then return false, "no_uses" end
            local record = view.res.uses.intimidating_presence
            record.left = record.max
            state.put(view, "res")
            state.emit(rules_ctx, "intimidating_presence", { who = view.id, restored = true,
                uses_left = features.left(view, "rage") })
            return true
        end
        if features.left(view, "intimidating_presence") <= 0 then return false, "no_uses" end
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        view.res.bonus_action = view.res.bonus_action - 1
        features.spend(view, "intimidating_presence")
        local dc = 8 + util.modifier(view.stats.abilities.str) + view.stats.proficiency
        local frightened = {}
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= view.id and other.info.side ~= view.info.side and not other.conditions.dead
                and grid.distance(view, other) <= barbarian.intimidating_presence_ft then
                local result = saves.roll(rules_ctx, other, "wis", dc, { reason = "intimidating_presence", source = view.id })
                if not result.success then
                    conditions.add(rules_ctx, other, "frightened", { source = view.id,
                        ends = { at = "turn_end", of = other.id, turn = (other.res.turn_count or 0) + 10 },
                        save = { ability = "wis", dc = dc, at = "turn_end" } })
                    frightened[#frightened + 1] = other.id
                end
            end
        end
        state.emit(rules_ctx, "intimidating_presence", { who = view.id, dc = dc, frightened = frightened })
        return true
    end,
})
