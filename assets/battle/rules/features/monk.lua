-- Monk features (SRD 5.2.1 pp. 49-52) and the Warrior of the Open Hand subclass (p. 52). Numbers by
-- level come from data/classes/monk.lua; a sheet feature set to `true` uses the Monk level in
-- Stats.level, a table may override them (`monks_focus = { points = n }`, `martial_arts = { die = n }`,
-- `unarmored_movement = { feet = n }`). Extra Attack (fighter.lua) and Evasion (rogue.lua) are defined
-- there and only granted here by id.
--
-- Disclosed policies (the rules choose these, as they do for Uncanny Dodge and Indomitable):
-- - Uncanny Metabolism regains the expended Focus Points at the Initiative roll, before the d20.
-- - Perfect Focus applies only when Uncanny Metabolism is already spent in this battle.
-- - Deflect Attacks reduces the first attack it can. When that brings the damage to 0 it redirects
--   the attack's type at the attacker, when the attacker is in reach (melee 5 ft; ranged 60 ft and
--   not behind Total Cover).
-- - Disciplined Survivor rerolls the first failed roll it can (never an automatic failure).
-- - Superior Defense starts at the start of the Monk's turn when no such effect is active and three
--   Focus Points are left.
-- - The Focus save DC (8 + WIS + PB, p. 50) is used for every save these features ask for (a reading:
--   the text gives the DC for Focus Point features; the Open Hand Technique and redirects use them).
--
-- Core work this file waits on is in artifacts/tmp/battle-splat/requests-monk.md; each one has a
-- PENDING test in rules/tests/classes/monk_test.lua.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local conditions = require("rules.conditions")
local attack = require("rules.attack")
local grid = require("rules.grid")
local sight = require("rules.sight")
local movement = require("rules.movement")
local stats_mod = require("rules.stats")
local weapons = require("data.weapons")
local monk = require("data.classes.monk")

-- A level-scaled number: the feature's own parameter, else the class column at Stats.level.
local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return monk.columns[column][stats.level]
end

local function mod(view, ability) return util.modifier(view.stats.abilities[ability]) end

local function focus(view) return features.left(view, "monks_focus") end

local function turn_of(view)
    view.res.turn = view.res.turn or {}
    return view.res.turn
end

-- The Martial Arts die at the Monk's level (p. 50).
local function martial_die(view)
    return scaled(view.stats, features.has(view, "martial_arts"), "die", "martial_arts_die")
end

-- The save DC of Focus Point features (p. 50): 8 + Wisdom modifier + Proficiency Bonus.
local function focus_dc(view)
    return 8 + mod(view, "wis") + view.stats.proficiency
end

-- An Unarmed Strike, or a Monk weapon: a simple melee weapon or a martial melee weapon with Light (p. 50).
local function monk_strike(entry)
    if not entry then return false end
    if entry.id == "unarmed_strike" then return true end
    local weapon = entry.weapon and weapons[entry.weapon]
    if not weapon or weapon.kind ~= "melee" then return false end
    return weapon.category == "simple" or (weapon.category == "martial" and weapon.properties.light == true)
end

-- Martial Arts applies to a monk strike while the Monk is unarmored and not using a Shield (p. 50).
-- Worn armour is Stats.armor (a build's `armor`, a stat block's gear).
local function martial_strike(view, entry)
    return monk_strike(entry) and not view.stats.shield and not view.stats.armor
end

-- Takes up to `amount` off `parts`, from the last part forward. Returns the amount taken off.
local function reduce_parts(parts, amount)
    local cut = amount
    for index = #parts, 1, -1 do
        local part = parts[index]
        local take = math.min(cut, part.total)
        part.total = part.total - take
        cut = cut - take
    end
    return amount - cut
end

local PHYSICAL = { bludgeoning = true, piercing = true, slashing = true }

---------------------------------------------------------------- Level 1

-- Martial Arts (p. 50). An Unarmed Strike's damage is a Martial Arts die plus Dexterity (Dexterous
-- Attacks). A monk strike uses Dexterity for the attack roll in place of Strength (or any ability it
-- uses lower than Dexterity). Bonus Unarmed Strike: a Bonus Action melee Unarmed Strike at an adjacent
-- enemy. A Monk weapon's own dice are rolled by the core before the hook runs, so its Martial Arts die
-- in their place is the `damage_dice` hook: the weapon's die is replaced before it is rolled.
features.define("martial_arts", {
    name = "Martial Arts", page = 50,
    attack_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id or not martial_strike(me, ctx.entry) then return end
        local used = mod(me, ctx.entry.ability or "str")
        local dex = mod(me, "dex")
        if dex > used then ctx.bonus = ctx.bonus + dex - used end
    end,
    damage_dice = function(ctx, me)
        if ctx.attacker.id ~= me.id or ctx.entry.id == "unarmed_strike" or not martial_strike(me, ctx.entry) then return end
        local first = ctx.parts[1]
        if first then first.dice = { 1, martial_die(me) } end
    end,
    damage_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id or not martial_strike(me, ctx.entry) then return end
        local first = ctx.rolled[1]
        local dex = mod(me, "dex")
        if ctx.entry.id ~= "unarmed_strike" then
            -- Dexterous Attacks on a Monk weapon: the Dexterity modifier in place of the ability used.
            local used = mod(me, ctx.entry.ability or "str")
            if dex > used and first and not (ctx.options and ctx.options.no_modifier) then
                first.bonus = first.bonus + dex - used
                first.total = first.total + dex - used
            end
            return
        end
        if not first then return end
        local die = martial_die(me)
        local faces = dice.faces(me, "martial_arts", ctx.critical and 2 or 1, die)
        local total = dex
        for _, face in ipairs(faces) do total = total + face end
        ctx.rolled[1] = { type = first.type, sides = die, faces = faces, bonus = dex, total = math.max(0, total) }
    end,
    offers = function(me, list, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 or me.stats.shield then return end
        local unarmed = stats_mod.attack(me.stats, "unarmed_strike")
        for _, other in ipairs(state.all(rules_ctx)) do
            if attack.check(rules_ctx, me, unarmed, other, "melee") then
                list[#list + 1] = { kind = "feature", feature = "martial_arts", bonus_action = true, target = other.id }
            end
        end
    end,
    apply = function(me, action, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target then return false, "unknown_target" end
        local unarmed = stats_mod.attack(me.stats, "unarmed_strike")
        local ok, reason = attack.check(rules_ctx, me, unarmed, target, "melee")
        if not ok then return false, reason end
        me.res.bonus_action = me.res.bonus_action - 1
        state.put(me, "res")
        state.emit(rules_ctx, "bonus_unarmed_strike", { who = me.id, target = target.id })
        attack.weapon_attack(rules_ctx, me, target, unarmed, { mode = "melee", action = action })
        return true
    end,
})

-- Unarmored Defense (p. 50): base AC 10 + DEX + WIS. It is in the sheet's AC; the id is owned by
-- barbarian.lua (no-op there), so this file does not define it.

---------------------------------------------------------------- Level 2

-- Monk's Focus (p. 50): Focus Points by level, regained on a Short or Long Rest.
features.define("monks_focus", {
    name = "Monk's Focus", page = 50,
    uses = function(stats, params) return { max = scaled(stats, params, "points", "focus_points"), recharge = "short" } end,
})

-- Flurry of Blows (p. 50): 1 Focus Point, two Unarmed Strikes as a Bonus Action (three with Heightened
-- Focus, p. 51). Each strike may carry the Open Hand Technique (`technique` on the action).
features.define("flurry_of_blows", {
    name = "Flurry of Blows", page = 50,
    offers = function(me, list, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 or focus(me) <= 0 then return end
        local unarmed = stats_mod.attack(me.stats, "unarmed_strike")
        for _, other in ipairs(state.all(rules_ctx)) do
            if attack.check(rules_ctx, me, unarmed, other, "melee") then
                list[#list + 1] = { kind = "feature", feature = "flurry_of_blows", bonus_action = true, uses = 1, target = other.id }
            end
        end
    end,
    apply = function(me, action, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if focus(me) <= 0 then return false, "no_focus" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target then return false, "unknown_target" end
        local unarmed = stats_mod.attack(me.stats, "unarmed_strike")
        local ok, reason = attack.check(rules_ctx, me, unarmed, target, "melee")
        if not ok then return false, reason end
        me.res.bonus_action = me.res.bonus_action - 1
        features.spend(me, "monks_focus")
        state.put(me, "res")
        local strikes = features.has(me, "heightened_focus") and 3 or 2
        state.emit(rules_ctx, "flurry_of_blows", { who = me.id, target = target.id, strikes = strikes, focus_left = focus(me) })
        for _ = 1, strikes do
            if target.conditions.dead then break end
            attack.weapon_attack(rules_ctx, me, target, unarmed, { mode = "melee", flurry = true, action = action })
        end
        return true
    end,
})

-- Patient Defense (p. 50): the Disengage action as a Bonus Action; with 1 Focus Point, Disengage and
-- Dodge together. Heightened Focus (p. 51) adds two Martial Arts dice of temporary Hit Points then.
features.define("patient_defense", {
    name = "Patient Defense", page = 50,
    offers = function(me, list)
        if (me.res.bonus_action or 0) <= 0 then return end
        list[#list + 1] = { kind = "feature", feature = "patient_defense", bonus_action = true, option = "disengage" }
        if focus(me) > 0 then
            list[#list + 1] = { kind = "feature", feature = "patient_defense", bonus_action = true, uses = 1, option = "dodge" }
        end
    end,
    apply = function(me, action, _, rules_ctx)
        local dodge = action.option == "dodge"
        if action.option ~= "disengage" and not dodge then return false, "unknown_option" end
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if dodge and focus(me) <= 0 then return false, "no_focus" end
        me.res.bonus_action = me.res.bonus_action - 1
        turn_of(me).disengaged = true
        state.put(me, "res")
        if dodge then
            features.spend(me, "monks_focus")
            conditions.add(rules_ctx, me, "dodging", { source = me.id, ends = conditions.next_turn(me, "turn_start") })
            if features.has(me, "heightened_focus") then
                local faces = dice.faces(me, "patient_defense", 2, martial_die(me))
                damage.grant_temp(rules_ctx, me, faces[1] + faces[2], me.id)
            end
        end
        state.emit(rules_ctx, "patient_defense", { who = me.id, option = action.option, focus_left = focus(me) })
        return true
    end,
})

-- Step of the Wind (p. 50): the Dash action as a Bonus Action; with 1 Focus Point, Disengage and Dash,
-- and the jump distance is doubled (no jump is modelled in the battle rules yet). Heightened Focus
-- (p. 51) moves a creature with the Monk: requests-monk.md R3. `free` (Fleet Step, p. 52) takes it
-- without a Bonus Action; the Focus Point cost stays.
local function step_of_the_wind(me, option, rules_ctx, free)
    if option ~= "dash" and option ~= "dash_disengage" then return false, "unknown_option" end
    if not free and (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
    if option == "dash_disengage" and focus(me) <= 0 then return false, "no_focus" end
    if movement.speed(me) <= 0 then return false, "no_speed" end
    if not free then me.res.bonus_action = me.res.bonus_action - 1 end
    local turn = turn_of(me)
    turn.dashes = (turn.dashes or 0) + 1
    if option == "dash_disengage" then
        features.spend(me, "monks_focus")
        turn.disengaged = true
    end
    movement.sync(me)
    state.emit(rules_ctx, "step_of_the_wind", { who = me.id, option = option, remaining_ft = movement.remaining(me),
        focus_left = focus(me), free = free == true })
    return true
end

features.define("step_of_the_wind", {
    name = "Step of the Wind", page = 50,
    offers = function(me, list)
        if (me.res.bonus_action or 0) <= 0 then return end
        list[#list + 1] = { kind = "feature", feature = "step_of_the_wind", bonus_action = true, option = "dash" }
        if focus(me) > 0 then
            list[#list + 1] = { kind = "feature", feature = "step_of_the_wind", bonus_action = true, uses = 1, option = "dash_disengage" }
        end
    end,
    apply = function(me, action, _, rules_ctx)
        return step_of_the_wind(me, action.option, rules_ctx, false)
    end,
})

-- Unarmored Movement (p. 50): Speed rises by 10 ft at Monk level 2, 15 ft at 6, 20 ft at 10, 25 ft at
-- 14 and 30 ft at 18, while the Monk is unarmored and without a Shield.
features.define("unarmored_movement", {
    name = "Unarmored Movement", page = 51,
    speed = function(me, ctx, params)
        if me.stats.shield or me.stats.armor then return end
        ctx.speed = ctx.speed + scaled(me.stats, params, "feet", "unarmored_movement")
    end,
})

-- Uncanny Metabolism (p. 51): at the Initiative roll, regain all expended Focus Points and heal the
-- Monk level plus a Martial Arts die. Once until a Long Rest.
features.define("uncanny_metabolism", {
    name = "Uncanny Metabolism", page = 51,
    uses = function() return { max = 1, recharge = "long" } end,
    check_roll = function(ctx, me, _, rules_ctx)
        if ctx.checker.id ~= me.id or not ctx.initiative then return end
        local record = me.res.uses and me.res.uses.monks_focus
        if features.left(me, "uncanny_metabolism") <= 0 or not record or record.left >= record.max then return end
        features.spend(me, "uncanny_metabolism")
        local regained = record.max - record.left
        record.left = record.max
        state.put(me, "res")
        local face = dice.faces(me, "uncanny_metabolism", 1, martial_die(me))[1]
        damage.heal(rules_ctx, me, me.stats.level + face, me.id, { reason = "uncanny_metabolism", faces = { face },
            bonus = me.stats.level })
        state.emit(rules_ctx, "uncanny_metabolism", { who = me.id, points_regained = regained, faces = { face },
            bonus = me.stats.level })
    end,
})

---------------------------------------------------------------- Level 3

-- Deflect Attacks (p. 51): a Reaction when an attack that hits deals Bludgeoning, Piercing or Slashing
-- damage (any type with Deflect Energy, p. 52): the damage is reduced by 1d10 + DEX + Monk level. At 0
-- damage, 1 Focus Point redirects the attack: the attacker makes a DEX save (Focus DC) or takes two
-- Martial Arts dice + DEX of the attack's type. The reduction happens in damage_taken.
features.define("deflect_attacks", {
    name = "Deflect Attacks", page = 51,
    damage_taken = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or ctx.cause ~= "attack" or not ctx.source then return end
        if (me.res.reaction or 0) <= 0 or conditions.incapacitated(me) then return end
        local energy = features.has(me, "deflect_energy") ~= nil
        local applies, total, attack_type = false, 0, nil
        for _, part in ipairs(ctx.parts) do
            if PHYSICAL[part.type] or energy then applies = true end
            total = total + part.total
            attack_type = attack_type or part.type
        end
        if not applies or total <= 0 then return end
        local face = dice.faces(me, "deflect_attacks", 1, 10)[1]
        local reduction = face + mod(me, "dex") + me.stats.level
        local reduced = reduce_parts(ctx.parts, reduction)
        local after = total - reduced
        me.res.reaction = 0
        state.put(me, "res")
        state.emit(rules_ctx, "deflect_attacks", { who = me.id, attacker = ctx.source.id, faces = { face },
            before = total, reduction = reduction, after = after })
        if after > 0 or focus(me) <= 0 then return end
        local source = ctx.source
        local melee = ctx.melee == true
        local reach = monk.deflect_redirect_ft
        local distance = grid.distance(me, source)
        if source.conditions.dead or not sight.can_see(rules_ctx, me, source) then return end
        if melee and distance > reach.melee then return end
        if not melee then
            if distance > reach.ranged then return end
            if grid.cover(rules_ctx, me, source, state.all(rules_ctx), me.pos.col, me.pos.row) == "total" then return end
        end
        features.spend(me, "monks_focus")
        local dc = focus_dc(me)
        local save = saves.roll(rules_ctx, source, "dex", dc, { reason = "deflect_attacks", source = me.id })
        local redirect = { who = me.id, target = source.id, dc = dc, success = save.success, total = save.total }
        if not save.success then
            local die = martial_die(me)
            local faces = dice.faces(me, "deflect_attacks", 2, die)
            local amount = math.max(0, faces[1] + faces[2] + mod(me, "dex"))
            damage.apply(rules_ctx, source, { { type = attack_type, sides = die, faces = faces, bonus = mod(me, "dex"),
                total = amount } }, { source = me.id, cause = "deflect_attacks" })
            redirect.faces, redirect.damage = faces, amount
        end
        state.emit(rules_ctx, "deflect_redirect", redirect)
    end,
})

-- Open Hand Technique (Warrior of the Open Hand p. 52): on a hit with a Flurry of Blows strike, one of
-- Addle, Push or Topple (`technique` on the action). The saves use the Focus DC (see the header).
-- Addle (no save): the target can't make Opportunity Attacks until the start of its next turn (the
-- `addled` status with `no_opportunity_attacks`).
features.define("open_hand_technique", {
    name = "Open Hand Technique", page = 52,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell then return end
        local options = ctx.options
        if not (options and options.flurry and options.action and options.action.technique) then return end
        local technique = options.action.technique
        local target = ctx.target
        if technique == "addle" then
            ctx.after_damage = ctx.after_damage or {}
            ctx.after_damage[#ctx.after_damage + 1] = function()
                if target.conditions.dead then return end
                conditions.add(rules_ctx, target, "addled", { source = me.id,
                    ends = conditions.next_turn(target, "turn_start"), no_opportunity_attacks = true })
                state.emit(rules_ctx, "open_hand_technique", { who = me.id, target = target.id, technique = technique,
                    applied = true })
            end
            return
        end
        if technique ~= "push" and technique ~= "topple" then return end
        local dc = focus_dc(me)
        ctx.after_damage = ctx.after_damage or {}
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if target.conditions.dead then return end
            if technique == "push" then
                local save = saves.roll(rules_ctx, target, "str", dc, { reason = "open_hand_push", source = me.id })
                if not save.success then attack.push(rules_ctx, me, target, monk.open_hand_push_ft) end
                state.emit(rules_ctx, "open_hand_technique", { who = me.id, target = target.id, technique = technique,
                    dc = dc, success = save.success, feet = monk.open_hand_push_ft })
            else
                local save = saves.roll(rules_ctx, target, "dex", dc, { reason = "open_hand_topple", source = me.id })
                if not save.success then conditions.add(rules_ctx, target, "prone", { source = me.id }) end
                state.emit(rules_ctx, "open_hand_technique", { who = me.id, target = target.id, technique = technique,
                    dc = dc, success = save.success })
            end
        end
    end,
})

---------------------------------------------------------------- Level 4

-- Slow Fall (p. 51): a Reaction when falling reduces the fall's damage by five times the Monk level.
features.define("slow_fall", {
    name = "Slow Fall", page = 51,
    damage_taken = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or ctx.cause ~= "fall" then return end
        if (me.res.reaction or 0) <= 0 or conditions.incapacitated(me) then return end
        local total = 0
        for _, part in ipairs(ctx.parts) do total = total + part.total end
        local reduction = 5 * me.stats.level
        local reduced = reduce_parts(ctx.parts, reduction)
        me.res.reaction = 0
        state.put(me, "res")
        state.emit(rules_ctx, "slow_fall", { who = me.id, before = total, reduction = reduction, reduced = reduced,
            after = total - reduced })
    end,
})

---------------------------------------------------------------- Level 5

-- Stunning Strike (p. 51): once per turn, a hit with a monk strike may spend 1 Focus Point (the
-- action's `stunning_strike = true`). The target makes a CON save (Focus DC). On a failure it is
-- Stunned until the start of the Monk's next turn. On a success its Speed is halved and the next attack
-- roll against it (by anyone) has Advantage, both until the start of the Monk's next turn: two statuses,
-- since the Advantage mark is spent by that roll. The save is made and reported either way.
features.define("stunning_strike", {
    name = "Stunning Strike", page = 51,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell then return end
        local action = ctx.options and ctx.options.action
        if not (action and action.stunning_strike) then return end
        local refused = nil
        if not monk_strike(ctx.entry) then refused = "not_monk_strike"
        elseif turn_of(me).stunning_used then refused = "once_per_turn"
        elseif focus(me) <= 0 then refused = "no_focus" end
        if refused then
            state.emit(rules_ctx, "stunning_strike_refused", { who = me.id, reason = refused })
            return
        end
        features.spend(me, "monks_focus")
        turn_of(me).stunning_used = true
        state.put(me, "res")
        local target = ctx.target
        local dc = focus_dc(me)
        ctx.after_damage = ctx.after_damage or {}
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if target.conditions.dead then return end
            local save = saves.roll(rules_ctx, target, "con", dc, { reason = "stunning_strike", source = me.id })
            local ends = conditions.next_turn(me, "turn_start")
            if not save.success then
                conditions.add(rules_ctx, target, "stunned", { source = me.id, ends = ends })
            else
                conditions.add(rules_ctx, target, "stunning_speed", { source = me.id, ends = ends, speed_halved = true })
                conditions.add(rules_ctx, target, "stunning_mark", { source = me.id, ends = ends,
                    attacks_against = "advantage", once = true })
            end
            state.emit(rules_ctx, "stunning_strike", { who = me.id, target = target.id, dc = dc, total = save.total,
                success = save.success, focus_left = focus(me) })
        end
    end,
})

-- Extra Attack (p. 51) is fighter.lua's: granted by its id in data/classes/monk.lua.

---------------------------------------------------------------- Level 6

-- Empowered Strikes (p. 51): an Unarmed Strike's damage may be Force instead of its normal type (the
-- action's `strike_type = "force"`).
features.define("empowered_strikes", {
    name = "Empowered Strikes", page = 51,
    damage_roll = function(ctx, me)
        local action = ctx.options and ctx.options.action
        if ctx.attacker.id ~= me.id or not ctx.entry or ctx.entry.id ~= "unarmed_strike" then return end
        if not (action and action.strike_type == "force") then return end
        for _, part in ipairs(ctx.rolled) do part.type = "force" end
    end,
})

-- Wholeness of Body (Open Hand p. 52): a Bonus Action to heal a Martial Arts die plus WIS (at least 1).
-- Uses equal to the WIS modifier (at least one) per Long Rest.
features.define("wholeness_of_body", {
    name = "Wholeness of Body", page = 52,
    uses = function(stats) return { max = math.max(1, util.modifier(stats.abilities.wis)), recharge = "long" } end,
    offers = function(me, list)
        if features.left(me, "wholeness_of_body") > 0 and (me.res.bonus_action or 0) > 0 and me.health.hp < me.health.max then
            list[#list + 1] = { kind = "feature", feature = "wholeness_of_body", bonus_action = true, uses = 1 }
        end
    end,
    apply = function(me, _, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "wholeness_of_body") <= 0 then return false, "no_uses" end
        me.res.bonus_action = me.res.bonus_action - 1
        features.spend(me, "wholeness_of_body")
        state.put(me, "res")
        local face = dice.faces(me, "wholeness_of_body", 1, martial_die(me))[1]
        local amount = math.max(1, face + mod(me, "wis"))
        damage.heal(rules_ctx, me, amount, me.id, { reason = "wholeness_of_body", faces = { face }, bonus = mod(me, "wis") })
        return true
    end,
})

---------------------------------------------------------------- Level 7

-- Evasion (p. 51) is rogue.lua's: granted by its id in data/classes/monk.lua.

---------------------------------------------------------------- Level 9

-- Acrobatic Movement (p. 51): moving along vertical surfaces and across liquids without falling while
-- unarmored. No battle movement rule for climbing or liquids exists yet: sheet entry only.
features.define("acrobatic_movement", { name = "Acrobatic Movement", page = 51 })

---------------------------------------------------------------- Level 10

-- Heightened Focus (p. 51): Flurry of Blows makes three strikes, Patient Defense grants temporary
-- Hit Points, and Step of the Wind may carry a creature (requests-monk.md R3). Read by the features
-- above; the entry itself has no hook of its own.
features.define("heightened_focus", { name = "Heightened Focus", page = 51 })

-- Self-Restoration (p. 52): at the end of each of its turns the Monk ends Charmed, Frightened and
-- Poisoned on itself. (Exhaustion from going without food is outside the battle rules.)
features.define("self_restoration", {
    name = "Self-Restoration", page = 52,
    turn_end = function(me, _, rules_ctx)
        for _, name in ipairs(monk.self_restoration) do
            conditions.remove(rules_ctx, me, name, "self_restoration")
        end
    end,
})

---------------------------------------------------------------- Level 11

-- Fleet Step (Open Hand p. 52): when a Bonus Action other than Step of the Wind is taken, Step of the
-- Wind may follow at once, without a Bonus Action. `action_done` opens the window after that Bonus
-- Action and closes it after any other action (including the Step of the Wind it allows).
features.define("fleet_step", {
    name = "Fleet Step", page = 52,
    action_done = function(ctx, me)
        local step = ctx.action.kind == "feature" and ctx.action.feature == "step_of_the_wind"
        turn_of(me).fleet_step = (util.contains(ctx.used, "bonus_action") and not step) or nil
        state.put(me, "res")
    end,
    offers = function(me, list)
        if not turn_of(me).fleet_step then return end
        list[#list + 1] = { kind = "feature", feature = "fleet_step", option = "dash" }
        if focus(me) > 0 then
            list[#list + 1] = { kind = "feature", feature = "fleet_step", uses = 1, option = "dash_disengage" }
        end
    end,
    apply = function(me, action, _, rules_ctx)
        if not turn_of(me).fleet_step then return false, "no_fleet_step" end
        return step_of_the_wind(me, action.option, rules_ctx, true)
    end,
})

---------------------------------------------------------------- Level 13

-- Deflect Energy (p. 52): Deflect Attacks works on every damage type (read by deflect_attacks).
features.define("deflect_energy", { name = "Deflect Energy", page = 52 })

---------------------------------------------------------------- Level 14

-- Disciplined Survivor (p. 52): proficiency in every save (in the sheet's saving throws). Once a
-- failed roll is made, 1 Focus Point rerolls it and the new roll stands (disclosed policy: the first
-- failure it can turn). An automatic failure is not a roll and is not rerolled.
features.define("disciplined_survivor", {
    name = "Disciplined Survivor", page = 52,
    save_result = function(ctx, me, _, rules_ctx)
        if ctx.saver.id ~= me.id or ctx.success or ctx.total == nil or focus(me) <= 0 then return end
        features.spend(me, "monks_focus")
        local roll = dice.d20(me, "save", false, false)
        local total = roll.kept + (me.stats.saves[ctx.ability] or 0)
        ctx.success = total >= ctx.dc
        ctx.changed_by = ctx.success and "disciplined_survivor" or nil
        if ctx.success then ctx.damage_multiplier = ctx.half and 0.5 or 0 end
        state.emit(rules_ctx, "disciplined_survivor", { who = me.id, ability = ctx.ability, faces = roll.faces,
            total = total, dc = ctx.dc, success = ctx.success, focus_left = focus(me) })
    end,
})

---------------------------------------------------------------- Level 15

-- Perfect Focus (p. 52): at the Initiative roll, when Uncanny Metabolism is not used, regain Focus
-- Points until the Monk has 4 if it has 3 or fewer. Uncanny Metabolism runs after this hook (the
-- features sort by id), so this hook leaves the points to it while it is still open.
features.define("perfect_focus", {
    name = "Perfect Focus", page = 52,
    check_roll = function(ctx, me, _, rules_ctx)
        if ctx.checker.id ~= me.id or not ctx.initiative then return end
        local record = me.res.uses and me.res.uses.monks_focus
        if not record or record.left >= record.max or record.left > monk.perfect_focus_floor - 1 then return end
        if features.left(me, "uncanny_metabolism") > 0 then return end
        local before = record.left
        record.left = math.min(monk.perfect_focus_floor, record.max)
        state.put(me, "res")
        state.emit(rules_ctx, "perfect_focus", { who = me.id, before = before, focus_left = record.left })
    end,
})

---------------------------------------------------------------- Level 17

-- Quivering Palm (Open Hand p. 52): on a hit with an Unarmed Strike (`quivering_palm = true` on the
-- action), 4 Focus Points start vibrations in the target. Only one creature at a time: a new one ends
-- the earlier vibrations harmlessly. An action on the Monk's turn ends them: the target makes a CON
-- save (Focus DC) and takes 10d12 Force damage, half on a success. Ending them harmlessly (`option =
-- "harmless"`) costs nothing and deals no damage. Forgoing an attack of the Attack action to end them
-- waits on requests-monk.md R7; the duration in days is not modelled.
features.define("quivering_palm", {
    name = "Quivering Palm", page = 52,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell then return end
        local action = ctx.options and ctx.options.action
        if not (action and action.quivering_palm) then return end
        local refused = nil
        if not ctx.entry or ctx.entry.id ~= "unarmed_strike" then refused = "not_unarmed_strike"
        elseif focus(me) < monk.quivering_palm.cost then refused = "no_focus" end
        if refused then
            state.emit(rules_ctx, "quivering_palm_refused", { who = me.id, reason = refused })
            return
        end
        features.spend(me, "monks_focus", monk.quivering_palm.cost)
        local target = ctx.target
        ctx.after_damage = ctx.after_damage or {}
        ctx.after_damage[#ctx.after_damage + 1] = function()
            if target.conditions.dead then return end
            for _, other in ipairs(state.all(rules_ctx)) do
                conditions.remove(rules_ctx, other, "quivering_palm", "replaced", function(i) return i.source == me.id end)
            end
            conditions.add(rules_ctx, target, "quivering_palm", { source = me.id, days = me.stats.level })
            state.emit(rules_ctx, "quivering_palm", { who = me.id, target = target.id, focus_left = focus(me) })
        end
    end,
    offers = function(me, list, _, rules_ctx)
        for _, other in ipairs(state.all(rules_ctx)) do
            if conditions.from(other, "quivering_palm", me.id) then
                if (me.res.action or 0) > 0 then
                    list[#list + 1] = { kind = "feature", feature = "quivering_palm", action = true, target = other.id }
                end
                list[#list + 1] = { kind = "feature", feature = "quivering_palm", option = "harmless", target = other.id }
            end
        end
    end,
    apply = function(me, action, _, rules_ctx)
        local harmless = action.option == "harmless"
        if not harmless and (me.res.action or 0) <= 0 then return false, "no_action" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target or not conditions.from(target, "quivering_palm", me.id) then return false, "not_vibrating" end
        if harmless then
            conditions.remove(rules_ctx, target, "quivering_palm", "ended", function(i) return i.source == me.id end)
            state.emit(rules_ctx, "quivering_palm_end", { who = me.id, target = target.id, harmless = true })
            return true
        end
        me.res.action = me.res.action - 1
        state.put(me, "res")
        conditions.remove(rules_ctx, target, "quivering_palm", "ended", function(i) return i.source == me.id end)
        local dc = focus_dc(me)
        local save = saves.roll(rules_ctx, target, "con", dc, { reason = "quivering_palm", source = me.id })
        local rolled = dice.parts(me, "quivering_palm", { { dice = monk.quivering_palm.dice, bonus = 0, type = "force" } }, 1)
        if save.success then rolled[1].total = rolled[1].total // 2 end
        damage.apply(rules_ctx, target, rolled, { source = me.id, cause = "quivering_palm" })
        state.emit(rules_ctx, "quivering_palm_end", { who = me.id, target = target.id, dc = dc, total = save.total,
            success = save.success, damage = rolled[1].total })
        return true
    end,
})

---------------------------------------------------------------- Level 18

-- Superior Defense (p. 52): at the start of its turn the Monk may spend 3 Focus Points for a minute
-- (ten rounds): Resistance to every damage type except Force, while not Incapacitated. Disclosed
-- policy: it starts whenever no such effect is active and the points are there.
features.define("superior_defense", {
    name = "Superior Defense", page = 52,
    turn_start = function(me, _, rules_ctx)
        if conditions.has(me, "superior_defense") or conditions.incapacitated(me) then return end
        if focus(me) < monk.superior_defense_cost then return end
        features.spend(me, "monks_focus", monk.superior_defense_cost)
        local turn = me.res.turn_count or 0
        conditions.add(rules_ctx, me, "superior_defense", { source = me.id,
            ends = { at = "turn_start", of = me.id, turn = turn + 10 } })
        state.emit(rules_ctx, "superior_defense", { who = me.id, focus_left = focus(me), until_turn = turn + 10 })
    end,
    damage_taken = function(ctx, me)
        if ctx.target.id ~= me.id or not conditions.has(me, "superior_defense") or conditions.incapacitated(me) then return end
        for _, part in ipairs(ctx.parts) do
            if part.type ~= "force" and not util.contains(ctx.resist, part.type) then
                ctx.resist[#ctx.resist + 1] = part.type
            end
        end
    end,
})

---------------------------------------------------------------- Level 20

-- Body and Mind (p. 52): DEX and WIS up by 4 (to 25), in the sheet's ability scores. Sheet entry only.
features.define("body_and_mind", { name = "Body and Mind", page = 52 })
