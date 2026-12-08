-- Fighter features (SRD 5.2.1 pp. 47-49) and the Champion subclass (p. 49). First written by C when
-- the hooks arrived; E owns this file. The Fighting Style feats (Archery, Defense, ...) and Savage
-- Attacker are feats: rules/features/feats.lua.
--
-- A sheet feature set to `true` takes its numbers from data/classes/fighter.lua at Stats.level; a
-- table may override them: second_wind = { uses = n }, action_surge = { uses = n },
-- indomitable = { uses = n }, extra_attack = { attacks = n }, improved_critical = { range = 19 }.
-- Extra Attack, Two Extra Attacks and Three Extra Attacks are shared by every class that has them.
-- Disclosed policy: the rules use Indomitable on the first failed save it can turn.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local dice = require("rules.dice")
local damage = require("rules.damage")
local conditions = require("rules.conditions")
local movement = require("rules.movement")
local fighter = require("data.classes.fighter")

local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return fighter.columns[column][stats.level]
end

-- Second Wind (p. 47): a Bonus Action, regain 1d10 + Fighter level Hit Points. With Tactical
-- Shift (p. 48) the fighter may also move half its Speed without provoking Opportunity Attacks.
features.define("second_wind", {
    name = "Second Wind", page = 47,
    uses = function(stats, params) return { max = scaled(stats, params, "uses", "second_wind"), recharge = "long" } end,
    offers = function(view, list)
        if features.left(view, "second_wind") > 0 and (view.res.bonus_action or 0) > 0
            and view.health.hp < view.health.max then
            list[#list + 1] = { kind = "feature", feature = "second_wind", bonus_action = true, uses = 1 }
        end
    end,
    apply = function(view, _, _, ctx)
        if features.left(view, "second_wind") <= 0 then return false, "no_uses" end
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        view.res.bonus_action = view.res.bonus_action - 1
        features.spend(view, "second_wind")
        local faces = dice.faces(view, "heal", 1, 10)
        damage.heal(ctx, view, faces[1] + view.stats.level, view.id, { reason = "second_wind", faces = faces,
            bonus = view.stats.level, uses_left = features.left(view, "second_wind") })
        if features.has(view, "tactical_shift") then movement.grant_free_move(ctx, view, "tactical_shift") end
        return true
    end,
})

features.define("tactical_shift", { name = "Tactical Shift", page = 48 })

-- Action Surge (p. 48): one more action this turn; once per turn (two uses from level 17).
features.define("action_surge", {
    name = "Action Surge", page = 48,
    uses = function(stats, params) return { max = scaled(stats, params, "uses", "action_surge"), recharge = "short" } end,
    offers = function(view, list)
        if features.left(view, "action_surge") > 0 and not (view.res.turn or {}).surged then
            list[#list + 1] = { kind = "feature", feature = "action_surge", uses = 1 }
        end
    end,
    apply = function(view, _, _, ctx)
        local turn = movement.turn_of(view)
        if turn.surged then return false, "once_per_turn" end
        if features.left(view, "action_surge") <= 0 then return false, "no_uses" end
        features.spend(view, "action_surge")
        turn.surged = true
        view.res.action = (view.res.action or 0) + 1
        state.put(view, "res")
        state.emit(ctx, "action_surge", { who = view.id, uses_left = features.left(view, "action_surge") })
        return true
    end,
})

-- Extra Attack (p. 48 and every class with it), Two Extra Attacks (11), Three Extra Attacks (20):
-- attacks per Attack action.
local function attacks_feature(id, name, count)
    features.define(id, {
        name = name, page = 48,
        build = function(stats, params)
            local attacks = type(params) == "table" and params.attacks or count
            stats.attacks_per_action = math.max(stats.attacks_per_action or 1, attacks)
        end,
    })
end
attacks_feature("extra_attack", "Extra Attack", 2)
attacks_feature("two_extra_attacks", "Two Extra Attacks", 3)
attacks_feature("three_extra_attacks", "Three Extra Attacks", 4)

-- Indomitable (p. 48): reroll a failed save with a bonus equal to the Fighter level; the new roll
-- stands. Uses 1 (level 9), 2 (13), 3 (17) per Long Rest.
features.define("indomitable", {
    name = "Indomitable", page = 48,
    uses = function(stats, params) return { max = scaled(stats, params, "uses", "indomitable"), recharge = "long" } end,
    save_result = function(ctx, me, _, rules_ctx)
        if ctx.saver.id ~= me.id or ctx.success or features.left(me, "indomitable") <= 0 then return end
        features.spend(me, "indomitable")
        local roll = dice.d20(me, "save", false, false)
        local total = roll.kept + (me.stats.saves[ctx.ability] or 0) + me.stats.level
        ctx.success = total >= ctx.dc
        ctx.changed_by = ctx.success and "indomitable" or nil
        if ctx.success then ctx.damage_multiplier = ctx.half and 0.5 or 0 end
        state.emit(rules_ctx, "indomitable", { who = me.id, ability = ctx.ability, faces = roll.faces,
            bonus = me.stats.level, total = total, dc = ctx.dc, success = ctx.success })
    end,
})

-- Studied Attacks (p. 48): after a missed attack roll against a creature, Advantage on the next
-- attack roll against it before the end of the Fighter's next turn.
features.define("studied_attacks", {
    name = "Studied Attacks", page = 48,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or ctx.hit or ctx.target.conditions.dead then return end
        conditions.remove(rules_ctx, ctx.target, "studied", "replaced", function(i) return i.source == me.id end)
        conditions.add(rules_ctx, ctx.target, "studied", { source = me.id, ends = conditions.next_turn(me, "turn_end") })
    end,
    attack_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not conditions.from(ctx.target, "studied", me.id) then return end
        ctx.advantage[#ctx.advantage + 1] = "studied_attacks"
        conditions.remove(rules_ctx, ctx.target, "studied", "used", function(i) return i.source == me.id end)
    end,
})

-- Improved Critical (Champion 3) and Superior Critical (Champion 15), p. 49: weapon and Unarmed
-- Strike attacks score a Critical Hit on 19-20, then 18-20.
local function critical_feature(id, name, range)
    features.define(id, {
        name = name, page = 49,
        attack_roll = function(ctx, me, params)
            if ctx.attacker.id == me.id and not ctx.spell then
                ctx.crit_range = math.min(ctx.crit_range, type(params) == "table" and params.range or range)
            end
        end,
    })
end
critical_feature("improved_critical", "Improved Critical", 19)
critical_feature("superior_critical", "Superior Critical", 18)

-- Remarkable Athlete (Champion, p. 49): Advantage on Initiative and Strength (Athletics) checks;
-- after a Critical Hit, move up to half Speed without provoking Opportunity Attacks.
features.define("remarkable_athlete", {
    name = "Remarkable Athlete", page = 49,
    check_roll = function(ctx, me)
        if ctx.checker.id == me.id and (ctx.initiative or ctx.skill == "athletics") then
            ctx.advantage[#ctx.advantage + 1] = "remarkable_athlete"
        end
    end,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id == me.id and ctx.hit and ctx.critical then
            movement.grant_free_move(rules_ctx, me, "remarkable_athlete")
        end
    end,
})

-- Survivor (Champion 18, p. 49), Heroic Rally: at the start of its turn a Bloodied fighter with at
-- least 1 Hit Point regains 5 + its CON modifier. (Defy Death needs a death-save hook.)
features.define("survivor", {
    name = "Survivor", page = 49,
    turn_start = function(view, _, rules_ctx)
        local hp = view.health.hp
        if hp >= 1 and hp <= view.health.max // 2 and not view.conditions.dead then
            local amount = 5 + util.modifier(view.stats.abilities.con)
            damage.heal(rules_ctx, view, amount, view.id, { reason = "heroic_rally" })
        end
    end,
})

-- In the sheet's numbers or outside these fights: Fighting Style (the chosen style feat is its own
-- id), Weapon Mastery (the core reads the sheet's masteries), Tactical Mind and Tactical Master
-- (need a check-result hook and a per-attack mastery choice: requests-E.md), Additional Fighting
-- Style, Heroic Warrior (Heroic Inspiration is not modelled).
for id, page in pairs({ fighting_style = 47, tactical_mind = 48, tactical_master = 48, additional_fighting_style = 49,
    heroic_warrior = 49 }) do
    features.define(id, { name = id, page = page })
end
