-- Ranger features (SRD 5.2.1 pp. 57-59) and the Hunter subclass (p. 61). Numbers by level come from
-- data/classes/ranger.lua; a sheet feature set to `true` (or any non-table) uses the Ranger level in
-- Stats.level, a table may override them (`favored_enemy = { uses = 3 }`, `tireless = { uses = 2 }`).
--
-- Shared ids are not defined here: Spellcasting, Weapon Mastery and Fighting Style are read from the
-- sheet by the core, Extra Attack is fighter.lua's and Expertise is rogue.lua's. Hunter's Mark is the
-- spell rules/spells.lua casts; Favored Enemy only supplies its free casts.
--
-- Disclosed policies (the rules choose for the Ranger, like the Shield spell):
-- Superior Hunter's Defense spends the Reaction on the first damage of a type the Ranger takes this
-- turn; the resistance then lasts until the end of that turn. Superior Hunter's Prey deals its extra
-- damage to the nearest other creature the Ranger can see within 30 feet of the marked one.

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local grid = require("rules.grid")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local dice = require("rules.dice")
local attack = require("rules.attack")
local stats_mod = require("rules.stats")
local ranger = require("data.classes.ranger")

local function scaled(stats, params, key, column)
    if type(params) == "table" and params[key] then return params[key] end
    return ranger.columns[column][stats.level]
end

local function turn_of(view)
    view.res.turn = view.res.turn or {}
    return view.res.turn
end

-- Wisdom modifier, at least once (Tireless and Nature's Veil uses, p. 59).
local function wisdom_uses(stats)
    return math.max(1, util.modifier(stats.abilities.wis))
end

-- Favored Enemy (p. 58): Hunter's Mark is always prepared (the sheet's spell entry) and can be cast
-- free by level (the column) per Long Rest. The sheet's limited_uses record replaces these uses.
features.define("favored_enemy", {
    name = "Favored Enemy", page = 58,
    uses = function(stats, params) return { max = scaled(stats, params, "uses", "favored_enemy"), recharge = "long" } end,
})

-- Roving (p. 59): the +10 feet of Speed is in the sheet's Speed; a Climb Speed and a Swim Speed equal
-- to the Speed (movement does not read Swim Speed yet: requests-ranger.md).
features.define("roving", {
    name = "Roving", page = 59,
    build = function(stats)
        stats.climb = math.max(stats.climb or 0, stats.speed)
        stats.swim = math.max(stats.swim or 0, stats.speed)
    end,
})

-- Tireless (p. 59): Magic action, Temporary Hit Points 1d8 + Wisdom modifier (at least 1), uses
-- equal to the Wisdom modifier (at least once) per Long Rest.
features.define("tireless", {
    name = "Tireless", page = 59,
    uses = function(stats) return { max = wisdom_uses(stats), recharge = "long" } end,
    offers = function(view, list)
        if (view.res.action or 0) > 0 and features.left(view, "tireless") > 0 then
            list[#list + 1] = { kind = "feature", feature = "tireless", action = true, uses = 1 }
        end
    end,
    apply = function(view, _, _, rules_ctx)
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        if features.left(view, "tireless") <= 0 then return false, "no_uses" end
        view.res.action = view.res.action - 1
        features.spend(view, "tireless")
        local faces = dice.faces(view, "tireless", 1, 8)
        local bonus = util.modifier(view.stats.abilities.wis)
        local amount = math.max(1, faces[1] + bonus)
        damage.grant_temp(rules_ctx, view, amount, "tireless")
        state.emit(rules_ctx, "tireless", { who = view.id, faces = faces, bonus = bonus, amount = amount,
            uses_left = features.left(view, "tireless") })
        return true
    end,
})

-- Relentless Hunter (p. 59): damage can't break Concentration on Hunter's Mark (core hook
-- `concentration`: no save is made).
features.define("relentless_hunter", {
    name = "Relentless Hunter", page = 59,
    concentration = function(ctx, me)
        if ctx.caster.id == me.id and ctx.spell == "hunters_mark" then ctx.keep = true end
    end,
})

-- Nature's Veil (p. 59): Bonus Action, Invisible until the end of the Ranger's next turn; uses equal
-- to the Wisdom modifier (at least once) per Long Rest.
features.define("natures_veil", {
    name = "Nature's Veil", page = 59,
    uses = function(stats) return { max = wisdom_uses(stats), recharge = "long" } end,
    offers = function(view, list)
        if (view.res.bonus_action or 0) > 0 and features.left(view, "natures_veil") > 0 then
            list[#list + 1] = { kind = "feature", feature = "natures_veil", bonus_action = true, uses = 1 }
        end
    end,
    apply = function(view, _, _, rules_ctx)
        if (view.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(view, "natures_veil") <= 0 then return false, "no_uses" end
        view.res.bonus_action = view.res.bonus_action - 1
        features.spend(view, "natures_veil")
        conditions.add(rules_ctx, view, "invisible", { source = view.id, ends = conditions.next_turn(view, "turn_end") })
        state.emit(rules_ctx, "natures_veil", { who = view.id, uses_left = features.left(view, "natures_veil") })
        return true
    end,
})

-- Precise Hunter (p. 59): Advantage on attack rolls against the creature the Ranger's Hunter's Mark
-- marks now.
features.define("precise_hunter", {
    name = "Precise Hunter", page = 59,
    attack_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id or not conditions.from(ctx.target, "hunters_mark", me.id) then return end
        ctx.advantage[#ctx.advantage + 1] = "precise_hunter"
    end,
})

-- Feral Senses (p. 59): Blindsight 30 feet (rules/sight.lua reads Stats.senses).
features.define("feral_senses", {
    name = "Feral Senses", page = 59,
    build = function(stats)
        stats.senses = stats.senses or {}
        stats.senses.blindsight = ranger.feral_senses_blindsight_ft
    end,
})

-- Foe Slayer (p. 59): the damage die of Hunter's Mark is a d10 rather than a d6. The mark's part is
-- rolled again with the larger die, the same count and bonus (the damage_roll and spell_damage hooks).
local function foe_slayer_reroll(me, parts, rolled, critical)
    for index, part in ipairs(parts) do
        if part.source == "hunters_mark" and (part.dice[1] or 0) > 0 then
            local die = { dice = { part.dice[1], ranger.foe_slayer_dice[2] }, bonus = part.bonus or 0, type = part.type }
            rolled[index] = dice.parts(me, "damage", { die }, critical and 2 or 1)[1]
        end
    end
end

features.define("foe_slayer", {
    name = "Foe Slayer", page = 59,
    damage_roll = function(ctx, me)
        if ctx.attacker.id ~= me.id then return end
        foe_slayer_reroll(me, ctx.parts, ctx.rolled, ctx.critical)
    end,
    spell_damage = function(ctx, me)
        if ctx.caster.id ~= me.id then return end
        foe_slayer_reroll(me, ctx.parts, ctx.rolled, ctx.critical)
    end,
})

-- Hunter's Lore (Hunter p. 61): knowing the marked creature's Immunities, Resistances and
-- Vulnerabilities is information for the sheet only.
features.define("hunters_lore", { name = "Hunter's Lore", page = 61 })

-- Hunter's Prey (p. 61): the chosen option (Colossus Slayer or Horde Breaker) is the feature below.
features.define("hunters_prey", { name = "Hunter's Prey", page = 61 })

-- Colossus Slayer (p. 61): once per turn, a weapon hit on a creature missing Hit Points deals an extra
-- 1d8 damage.
features.define("colossus_slayer", {
    name = "Colossus Slayer", page = 61,
    attack_hit = function(ctx, me)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell or not ctx.entry or ctx.entry.natural then return end
        if ctx.target.health.hp >= ctx.target.health.max then return end
        local turn = turn_of(me)
        if turn.colossus_used then return end
        turn.colossus_used = true
        state.put(me, "res")
        local sides = ranger.colossus_slayer_dice
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { sides[1], sides[2] }, bonus = 0,
            type = ctx.entry.damage[1].type, source = "colossus_slayer" }
    end,
})

-- Horde Breaker (p. 61): once per turn, after an attack with a weapon, another attack with the same
-- weapon against a different creature within 5 feet of the first target, within the weapon's reach
-- or range, not attacked yet this turn. Offered per creature; the attack costs no action (no cost
-- field in the offer: the rules take it from the Attack action in progress).
features.define("horde_breaker", {
    name = "Horde Breaker", page = 61,
    attack_hit = function(ctx, me)
        if ctx.attacker.id ~= me.id or ctx.spell or not ctx.entry or ctx.entry.natural then return end
        local turn = turn_of(me)
        turn.attacked = turn.attacked or {}
        turn.attacked[ctx.target.id] = true
        turn.horde = { weapon = ctx.entry.id, mode = ctx.mode, target = ctx.target.id }
        state.put(me, "res")
    end,
    offers = function(view, list, _, rules_ctx)
        local turn = view.res.turn or {}
        if not turn.horde or turn.horde_used then return end
        local entry = stats_mod.attack(view.stats, turn.horde.weapon)
        local first = state.get(rules_ctx, turn.horde.target)
        if not entry or not first then return end
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= view.id and other.id ~= first.id and not other.conditions.dead
                and grid.distance(first, other) <= 5 and not (turn.attacked or {})[other.id] then
                if attack.check(rules_ctx, view, entry, other, turn.horde.mode) then
                    list[#list + 1] = { kind = "feature", feature = "horde_breaker", target = other.id }
                end
            end
        end
    end,
    apply = function(view, action, _, rules_ctx)
        local turn = turn_of(view)
        if turn.horde_used then return false, "once_per_turn" end
        if not turn.horde then return false, "no_attack" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target then return false, "no_target" end
        local first = state.get(rules_ctx, turn.horde.target)
        if (turn.attacked or {})[target.id] or grid.distance(first, target) > 5 then return false, "not_beside_target" end
        local entry = stats_mod.attack(view.stats, turn.horde.weapon)
        local ok, reason = attack.check(rules_ctx, view, entry, target, turn.horde.mode)
        if not ok then return false, reason end
        turn.horde_used = true
        state.put(view, "res")
        state.emit(rules_ctx, "horde_breaker", { who = view.id, target = target.id, weapon = turn.horde.weapon })
        attack.weapon_attack(rules_ctx, view, target, entry, { mode = turn.horde.mode })
        return true
    end,
})

-- Defensive Tactics (Hunter p. 61): the chosen option (Escape the Horde or Multiattack Defense).
features.define("defensive_tactics", { name = "Defensive Tactics", page = 61 })

-- Escape the Horde (p. 61): Opportunity Attacks against the Ranger have Disadvantage. The core must
-- mark the Opportunity Attack in the attack's options (requests-ranger.md).
features.define("escape_the_horde", {
    name = "Escape the Horde", page = 61,
    attack_roll = function(ctx, me)
        if ctx.target.id ~= me.id or not (ctx.options and ctx.options.opportunity) then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "escape_the_horde"
    end,
})

-- Multiattack Defense (p. 61): after a creature hits the Ranger with an attack roll, it has
-- Disadvantage on its other attack rolls against the Ranger this turn (its own turn).
features.define("multiattack_defense", {
    name = "Multiattack Defense", page = 61,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id or not ctx.hit then return end
        me.res.multiattack = me.res.multiattack or {}
        me.res.multiattack[ctx.attacker.id] = ctx.attacker.res.turn_count or 0
        state.put(me, "res")
    end,
    attack_roll = function(ctx, me)
        if ctx.target.id ~= me.id or ctx.attacker.id == me.id then return end
        local marked = (me.res.multiattack or {})[ctx.attacker.id]
        if marked ~= nil and marked == (ctx.attacker.res.turn_count or 0) then
            ctx.disadvantage[#ctx.disadvantage + 1] = "multiattack_defense"
        end
    end,
})

-- Superior Hunter's Prey (Hunter p. 61): once per turn, when the Ranger damages the creature its
-- Hunter's Mark marks, the mark's extra damage also hits the nearest other creature the Ranger can
-- see within 30 feet of the marked one (the choice is made by the rules).
features.define("superior_hunters_prey", {
    name = "Superior Hunter's Prey", page = 61,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell then return end
        local mark = conditions.from(ctx.target, "hunters_mark", me.id)
        if not mark or not mark.damage then return end
        if turn_of(me).superior_prey_used then return end
        local marked = ctx.target
        ctx.after_damage[#ctx.after_damage + 1] = function()
            local turn = turn_of(me)
            if turn.superior_prey_used or marked.conditions.dead then return end
            local nearest, nearest_feet = nil, nil
            for _, other in ipairs(state.all(rules_ctx)) do
                local feet = other.id ~= marked.id and other.id ~= me.id and not other.conditions.dead
                    and grid.distance(marked, other)
                if feet and feet <= 30 and sight.can_see(rules_ctx, me, other)
                    and (nearest_feet == nil or feet < nearest_feet) then
                    nearest, nearest_feet = other, feet
                end
            end
            if not nearest then return end
            turn.superior_prey_used = true
            state.put(me, "res")
            local parts = { { dice = { mark.damage.dice[1], mark.damage.dice[2] }, bonus = 0, type = mark.damage.type } }
            damage.roll_and_apply(rules_ctx, me, nearest, parts, { source = me.id, cause = "attack" })
            state.emit(rules_ctx, "superior_hunters_prey", { who = me.id, marked = marked.id, target = nearest.id })
        end
    end,
})

-- Superior Hunter's Defense (Hunter p. 61): a Reaction when the Ranger takes damage: Resistance to
-- that damage and to any other damage of the same type until the end of the current turn.
features.define("superior_hunters_defense", {
    name = "Superior Hunter's Defense", page = 61,
    damage_taken = function(ctx, me, _, rules_ctx)
        if ctx.target.id ~= me.id then return end
        for _, instance in ipairs((me.conditions.superior_defense or {}).instances or {}) do
            for _, kind in ipairs(instance.types) do ctx.resist[#ctx.resist + 1] = kind end
        end
        if (me.res.reaction or 0) <= 0 or conditions.incapacitated(me) then return end
        local fresh = {}
        for _, part in ipairs(ctx.parts) do
            if part.total > 0 and not util.contains(ctx.resist, part.type) then fresh[#fresh + 1] = part.type end
        end
        if #fresh == 0 then return end
        me.res.reaction = 0
        state.put(me, "res")
        local turn = state.turn()
        local active = state.get(rules_ctx, turn.active)
        conditions.add(rules_ctx, me, "superior_defense", { source = me.id, types = fresh,
            ends = conditions.this_turn(active, "turn_end") })
        for _, kind in ipairs(fresh) do ctx.resist[#ctx.resist + 1] = kind end
        state.emit(rules_ctx, "superior_hunters_defense", { who = me.id, types = fresh })
    end,
})

-- Deft Explorer (p. 59): its Expertise and languages are in the sheet's numbers; outside the fight.
features.define("deft_explorer", { name = "Deft Explorer", page = 59 })
