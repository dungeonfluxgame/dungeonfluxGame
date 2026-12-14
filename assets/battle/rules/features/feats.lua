-- Feats (SRD 5.2.1 pp. 87-88): Origin, General, Fighting Style and Epic Boon feats. A feat's id is
-- its name in snake case; a Fighting Style feat is `fighting_style_<style>` (the Fighter, Paladin and
-- Ranger Fighting Style features grant one). A feat with several benefits lists each benefit's id
-- in the sheet. Feats whose effect is in the sheet's numbers (Ability Score Improvement, Skilled,
-- Magic Initiate's spells and free casts) are defined by name only.

local features = require("rules.features")
local state = require("rules.state")
local dice = require("rules.dice")
local util = require("rules.util")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local area = require("rules.area")
local movement = require("rules.movement")
local weapons = require("data.weapons")

-- Great Weapon Fighting applies to a melee weapon held in two hands (p. 88): a 1 or 2 on a weapon's
-- damage die counts as 3. Only the weapon's own dice are changed (parts without a `source`).
local function great_weapon_applies(me, ctx)
    return ctx.attacker.id == me.id and ctx.weapon and ctx.options.mode == "melee"
        and (ctx.entry.two_handed or ctx.entry.two_hands) and features.has(me, "fighting_style_great_weapon_fighting") ~= nil
end

-- Rescore a rolled damage part with its dice treated as Great Weapon Fighting says.
local function treat_low_faces(rolled)
    local total = rolled.bonus
    for _, face in ipairs(rolled.faces) do total = total + math.max(face, 3) end
    rolled.total = math.max(0, total)
end

-- Savage Attacker (p. 87): once per turn on a weapon hit, roll the weapon's damage dice twice and
-- use either roll; the rules keep the higher (an action may pass `savage = false`).
features.define("savage_attacker", {
    name = "Savage Attacker", page = 87,
    damage_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.weapon or ctx.options.savage == false then return end
        if me.res.turn and me.res.turn.savage_used then return end
        local first = ctx.parts[1]
        if not first or (first.dice[1] or 0) == 0 then return end
        local reroll = { dice = first.dice, bonus = ctx.rolled[1].bonus, type = first.type }
        local again = dice.parts(me, "damage", { reroll }, ctx.critical and 2 or 1)[1]
        if great_weapon_applies(me, ctx) then treat_low_faces(again) end
        local event = { who = me.id, first = ctx.rolled[1].faces, second = again.faces }
        if again.total > ctx.rolled[1].total then
            ctx.rolled[1] = again
            event.kept = "second"
        else
            event.kept = "first"
        end
        me.res.turn = me.res.turn or {}
        me.res.turn.savage_used = true
        state.put(me, "res")
        state.emit(rules_ctx, "savage_attacker", event)
    end,
})

-- Archery (Fighting Style, p. 87): +2 to attack rolls with Ranged weapons.
features.define("fighting_style_archery", {
    name = "Archery", page = 87,
    attack_roll = function(ctx, me)
        local weapon = ctx.entry and ctx.entry.weapon and weapons[ctx.entry.weapon]
        if ctx.attacker.id == me.id and weapon and weapon.kind == "ranged" then
            ctx.bonus = ctx.bonus + 2
            ctx.notes[#ctx.notes + 1] = "archery"
        end
    end,
})

-- Defense (Fighting Style, p. 88): +1 AC in armor, already in the build's Armor Class.
features.define("fighting_style_defense", { name = "Defense", page = 88 })

-- Great Weapon Fighting (Fighting Style, p. 88): see great_weapon_applies.
features.define("fighting_style_great_weapon_fighting", {
    name = "Great Weapon Fighting", page = 88,
    damage_roll = function(ctx, me, _, rules_ctx)
        if not great_weapon_applies(me, ctx) then return end
        local treated = 0
        for index, rolled in ipairs(ctx.rolled) do
            if not ctx.parts[index].source then
                for _, face in ipairs(rolled.faces) do
                    if face <= 2 then treated = treated + 1 end
                end
                treat_low_faces(rolled)
            end
        end
        state.emit(rules_ctx, "great_weapon_fighting", { who = me.id, treated = treated })
    end,
})

-- Two-Weapon Fighting (Fighting Style, p. 88): the extra attack of a Light weapon (the core's
-- `no_modifier` attack) adds the ability modifier to its damage, as the main attack does.
features.define("fighting_style_two_weapon_fighting", {
    name = "Two-Weapon Fighting", page = 88,
    damage_roll = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.weapon or not ctx.entry.light or not ctx.options.no_modifier then return end
        if not ctx.entry.ability then return end
        -- The core removed the modifier when it is positive (no negative part is removed).
        local mod = util.modifier(me.stats.abilities[ctx.entry.ability])
        local added = math.max(mod, 0)
        if added == 0 then return end
        local first = ctx.rolled[1]
        first.bonus = first.bonus + added
        first.total = first.total + added
        state.emit(rules_ctx, "two_weapon_fighting", { who = me.id, bonus = added })
    end,
})

-- Alert (Origin, p. 87): add the Proficiency Bonus to Initiative. Initiative Swap (swap with a
-- willing ally right after Initiative is rolled) needs a hook after the order is set: PENDING, see
-- artifacts/tmp/battle-splat/requests-feats.md.
features.define("alert", {
    name = "Alert", page = 87,
    check_roll = function(ctx, me)
        if ctx.checker.id == me.id and ctx.initiative then ctx.bonus = ctx.bonus + me.stats.proficiency end
    end,
})

-- Magic Initiate (Origin, p. 87): the cantrips, the level 1 spell and its free cast are in the sheet's
-- spellcasting numbers (free_use pool), read by rules/spells.lua.
features.define("magic_initiate", { name = "Magic Initiate", page = 87 })

-- Savage Attacker: see above. Skilled (Origin, p. 87): its proficiencies are in the sheet's skills.
features.define("skilled", { name = "Skilled", page = 87 })

-- Ability Score Improvement (General, p. 87): the scores are in the sheet's ability numbers.
features.define("ability_score_improvement", { name = "Ability Score Improvement", page = 87 })

-- Grappler (General, p. 87): Attack Advantage. Punch and Grab (use the Grapple option with a hit by
-- an Unarmed Strike) and Fast Wrestler (no extra movement to drag) need a grapple hook after damage
-- and a drag rule: PENDING, see artifacts/tmp/battle-splat/requests-feats.md.
features.define("grappler", {
    name = "Grappler", page = 87,
    attack_roll = function(ctx, me)
        if ctx.attacker.id == me.id and conditions.from(ctx.target, "grappled", me.id) then
            ctx.advantage[#ctx.advantage + 1] = "grappler"
        end
    end,
})
features.define("punch_and_grab", { name = "Punch and Grab", page = 87 })
features.define("fast_wrestler", { name = "Fast Wrestler", page = 87 })

-- Boon of Combat Prowess (Epic Boon, p. 88): Peerless Aim, once until the start of the next turn
-- (the turn's state is cleared then): a miss becomes a hit.
features.define("boon_of_combat_prowess", {
    name = "Boon of Combat Prowess", page = 88,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or ctx.hit then return end
        me.res.turn = me.res.turn or {}
        if me.res.turn.peerless_aim_used then return end
        ctx.hit = true
        me.res.turn.peerless_aim_used = true
        state.put(me, "res")
        state.emit(rules_ctx, "peerless_aim", { who = me.id, target = ctx.target.id, total = ctx.total, ac = ctx.ac })
    end,
})

-- Boon of Dimensional Travel (Epic Boon, p. 88): Blink Steps. The Attack or Magic action (an action
-- spent) opens one teleport up to 30 feet to an unoccupied space the creature can see; it costs
-- nothing and is used at once. `action_done` is read-only, so it only sets the turn's flag.
local BLINK_ACTIONS = { attack = true, cast = true }
features.define("boon_of_dimensional_travel", {
    name = "Boon of Dimensional Travel", page = 88,
    action_done = function(ctx, me)
        if ctx.actor.id ~= me.id or not util.contains(ctx.used, "action") or not BLINK_ACTIONS[ctx.action.kind] then return end
        me.res.turn = me.res.turn or {}
        me.res.turn.blink_ready = true
        state.put(me, "res")
    end,
    offers = function(view, list)
        if (view.res.turn or {}).blink_ready then list[#list + 1] = { kind = "feature", feature = "boon_of_dimensional_travel" } end
    end,
    apply = function(me, action, _, rules_ctx)
        if not (me.res.turn or {}).blink_ready then return false, "no_blink_steps" end
        if not action.point then return false, "no_point" end
        local ok, reason = area.point_in_range(rules_ctx, me, action.point, 30)
        if not ok then return false, reason end
        ok, reason = movement.teleport(rules_ctx, me, action.point.col, action.point.row, "blink_steps")
        if not ok then return false, reason end
        me.res.turn.blink_ready = nil
        state.put(me, "res")
        return true
    end,
})

-- Boon of Fate (Epic Boon, p. 88): Improve Fate adds 2d4 to a D20 Test after its roll: needs a
-- hook after a d20 is rolled: PENDING, see artifacts/tmp/battle-splat/requests-feats.md.
features.define("boon_of_fate", { name = "Boon of Fate", page = 88 })

-- Boon of Irresistible Offense (Epic Boon, p. 88): Overwhelming Strike, a natural 20 on an attack
-- roll adds extra damage equal to the score of the ability it raised (params `ability`, "str" or
-- "dex"), of the attack's damage type. Overcome Defenses: the Bludgeoning, Piercing and Slashing
-- damage the creature deals ignores Resistance (damage_taken `ignore_resistance`, read by damage.lua).
local PHYSICAL = { bludgeoning = true, piercing = true, slashing = true }
features.define("boon_of_irresistible_offense", {
    name = "Boon of Irresistible Offense", page = 88,
    damage_taken = function(ctx, me)
        if not ctx.source or ctx.source.id ~= me.id then return end
        for _, part in ipairs(ctx.parts) do
            if PHYSICAL[part.type] then ctx.ignore_resistance[#ctx.ignore_resistance + 1] = part.type end
        end
    end,
    attack_hit = function(ctx, me, params, rules_ctx)
        if ctx.attacker.id ~= me.id or not ctx.hit or ctx.spell or not ctx.entry or ctx.natural ~= 20 then return end
        local ability = type(params) == "table" and params.ability
        if not ability then return end
        local score = me.stats.abilities[ability]
        local type_ = ctx.entry.damage[1].type
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 0, 0 }, bonus = score, type = type_, source = "overwhelming_strike" }
        state.emit(rules_ctx, "overwhelming_strike", { who = me.id, target = ctx.target.id, damage = score, type = type_ })
    end,
})

-- Boon of Spell Recall (Epic Boon, p. 88): Free Casting: casting with a level 1-4 slot rolls a d4; when
-- it equals the slot's level the slot is not expended (the slot_spend hook).
features.define("boon_of_spell_recall", {
    name = "Boon of Spell Recall", page = 88,
    slot_spend = function(ctx, me, _, rules_ctx)
        if ctx.caster.id ~= me.id or ctx.level > 4 then return end
        local roll = dice.faces(me, "spell_recall", 1, 4)[1]
        state.emit(rules_ctx, "spell_recall", { who = me.id, roll = roll, level = ctx.level })
        if roll == ctx.level then ctx.free = true end
    end,
})

-- Boon of the Night Spirit (Epic Boon, p. 88): Shadowy Form, Resistance to all damage except Psychic
-- and Radiant in Dim Light or Darkness; Merge with Shadows, Invisible as a Bonus Action in that light,
-- ending right after the creature takes an action, Bonus Action or Reaction (the Merge itself is
-- its Bonus Action, so it does not end the condition). Disclosed: the lighting is the encounter's
-- (rules/sight.lua).
local SHADOW_LIGHTS = { dim = true, darkness = true }
features.define("boon_of_the_night_spirit", {
    name = "Boon of the Night Spirit", page = 88,
    damage_taken = function(ctx, me)
        if ctx.target.id ~= me.id then return end
        if not SHADOW_LIGHTS[sight.lighting()] then return end
        for _, part in ipairs(ctx.parts) do
            if part.type ~= "psychic" and part.type ~= "radiant" then ctx.resist[#ctx.resist + 1] = part.type end
        end
    end,
    offers = function(view, list)
        if (view.res.bonus_action or 0) > 0 and SHADOW_LIGHTS[sight.lighting()] and not view.conditions.invisible then
            list[#list + 1] = { kind = "feature", feature = "boon_of_the_night_spirit", bonus_action = true }
        end
    end,
    apply = function(me, _, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if not SHADOW_LIGHTS[sight.lighting()] then return false, "not_in_dim_light_or_darkness" end
        if me.conditions.invisible then return false, "already_invisible" end
        me.res.bonus_action = me.res.bonus_action - 1
        state.put(me, "res")
        conditions.add(rules_ctx, me, "invisible", { source = "merge_with_shadows" })
        state.emit(rules_ctx, "merge_with_shadows", { who = me.id })
        return true
    end,
    action_done = function(ctx, me, _, rules_ctx)
        if ctx.actor.id ~= me.id or #ctx.used == 0 or ctx.action.feature == "boon_of_the_night_spirit" then return end
        conditions.remove(rules_ctx, me, "invisible", "acted", function(instance)
            return instance.source == "merge_with_shadows"
        end)
    end,
})

-- Boon of Truesight (Epic Boon, p. 88): Truesight 60 ft. The sight rules (rules/sight.lua) read
-- `stats.senses.truesight` for invisible creatures and darkness within its range.
features.define("boon_of_truesight", {
    name = "Boon of Truesight", page = 88,
    build = function(stats)
        stats.senses = stats.senses or {}
        stats.senses.truesight = 60
    end,
})
