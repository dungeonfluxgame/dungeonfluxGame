-- Level 3 effects, A to L, that data alone cannot express (data: data/spells/level3_a_l.lua).
-- Statuses are features keyed by the status name (requests-F.md R2); spell defs follow
-- rules/spells/all.lua (R3). Fireball, Lightning Bolt, Call Lightning, Fear, Hypnotic Pattern,
-- Haste, Fly, Gaseous Form and Beacon of Hope resolve from data (area, save, buff).

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local concentration = require("rules.concentration")
local saves = require("rules.saves")
local util = require("rules.util")
local grid = require("rules.grid")

local ABILITIES = { "str", "dex", "con", "int", "wis", "cha" }
local CURSES = { ability = true, attacks_against_caster = true, dodge_each_turn = true, necrotic = true }

-- Beacon of Hope (p. 112): Advantage on Wisdom saves (Death Saves and healing: requested).
features.define("beacon_of_hope", {
    name = "Beacon of Hope", page = 112,
    save_roll = function(ctx, owner)
        if ctx.saver.id == owner.id and ctx.ability == "wis" then
            ctx.advantage[#ctx.advantage + 1] = "beacon_of_hope"
        end
    end,
})

-- Haste (p. 139): Speed doubled (the Speed hook for statuses is requested), +2 AC, Advantage on
-- Dexterity saves. The extra action is requested.
features.define("hasted", {
    name = "Haste", page = 139,
    save_roll = function(ctx, owner)
        if ctx.saver.id == owner.id and ctx.ability == "dex" then
            ctx.advantage[#ctx.advantage + 1] = "hasted"
        end
    end,
    -- +2 AC: a hit on the hasted creature must reach its AC plus 2 (a Critical Hit still hits).
    attack_hit = function(ctx, owner)
        if ctx.target ~= owner or not ctx.hit or ctx.critical then return end
        if ctx.total < ctx.ac + 2 then ctx.hit = false end
    end,
    speed = function(_, speed_ctx)
        speed_ctx.speed = speed_ctx.speed * 2
    end,
})

-- Fear (p. 130): at the end of each of its turns a Frightened creature without line of sight to the
-- caster repeats its Wisdom save; a success ends the Fear (requests-level3_a_l.md 8).
features.define("frightened", {
    name = "Fear", page = 130,
    turn_end = function(bearer, entry, rules_ctx)
        if bearer.conditions.dead then return end
        local spells = require("rules.spells")
        for _, instance in ipairs({ table.unpack(entry.instances) }) do
            if instance.spell == "fear" then
                local caster = state.get(rules_ctx, instance.source)
                if not grid.line_of_sight(bearer, caster) then
                    local dc = spells.dc_of(rules_ctx, caster, "fear")
                    local result = saves.roll(rules_ctx, bearer, "wis", dc, { reason = "fear",
                        source = caster.id, spell = "fear" })
                    if result.success then
                        conditions.remove(rules_ctx, bearer, "frightened", "fear_ended",
                            function(i) return i.spell == "fear" end)
                    end
                end
            end
        end
    end,
})

-- Gaseous Form (p. 134): Advantage on Strength, Dexterity and Constitution saves; Resistance to
-- Bludgeoning, Piercing and Slashing. The movement and action limits and Fly Speed 10 ft are requested.
features.define("gaseous_form", {
    name = "Gaseous Form", page = 134,
    save_roll = function(ctx, owner)
        if ctx.saver.id == owner.id and util.contains({ "str", "dex", "con" }, ctx.ability) then
            ctx.advantage[#ctx.advantage + 1] = "gaseous_form"
        end
    end,
})

-- Bestow Curse (p. 112): the curse the caster chose, from the status instance. The ability curse
-- gives Disadvantage on that ability's checks and saves; the attacks curse, on attack rolls
-- against the caster; the necrotic curse, an extra 1d8 Necrotic on the caster's hits; the Dodge
-- curse, the Dodge action at the start of each of the creature's turns.
features.define("cursed", {
    name = "Bestow Curse", page = 112,
    save_roll = function(ctx, owner, entry)
        local instance = entry.instances[1]
        if ctx.saver.id == owner.id and instance.curse == "ability" and ctx.ability == instance.ability then
            ctx.disadvantage[#ctx.disadvantage + 1] = "bestow_curse"
        end
    end,
    attack_roll = function(ctx, owner, entry)
        local instance = entry.instances[1]
        if instance.curse == "attacks_against_caster" and ctx.attacker.id == owner.id
            and ctx.target.id == instance.source then
            ctx.disadvantage[#ctx.disadvantage + 1] = "bestow_curse"
        end
    end,
    attack_hit = function(ctx, owner, entry)
        local instance = entry.instances[1]
        if instance.curse ~= "necrotic" or ctx.target ~= owner or ctx.attacker.id ~= instance.source or not ctx.hit then
            return
        end
        ctx.extra_damage[#ctx.extra_damage + 1] = { dice = { 1, 8 }, bonus = 0, type = "necrotic" }
    end,
    turn_start = function(bearer, entry, rules_ctx)
        if bearer.conditions.dead or entry.instances[1].curse ~= "dodge_each_turn" then return end
        require("rules.actions").dodge(rules_ctx, bearer)
    end,
})

local M = {}

-- Bestow Curse (p. 112): touch, a Wisdom save; on a failure the chosen curse. The cast action gives
-- `curse` (ability | attacks_against_caster | dodge_each_turn | necrotic) and, for the ability curse,
-- `ability`. The Dodge and Necrotic riders are requested hooks.
M.bestow_curse = {
    target = "creatures",
    plan = function(ctx, caster, _, _, action)
        if not CURSES[action.curse] then return nil, "no_curse" end
        if action.curse == "ability" and not util.contains(ABILITIES, action.ability) then
            return nil, "no_ability"
        end
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if target.info.side == caster.info.side then return nil, "invalid_target" end
        if grid.distance(caster, target) > 5 then return nil, "out_of_range" end
        return { kind = "custom", targets = { target }, curse = action.curse, ability = action.ability }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        local result = saves.roll(ctx, target, "wis", dc, { reason = "bestow_curse", source = caster.id,
            spell = spell.id })
        if result.success then return end
        conditions.add(ctx, target, "cursed", { source = caster.id, spell = spell.id, curse = plan.curse,
            ability = plan.ability, concentration = caster.id })
    end,
}

-- Blink (p. 113): the Ethereal Plane shift each turn is requested. The status lasts one minute
-- (10 rounds) and is not Concentration.
M.blink = {
    target = "self",
    resolve = function(ctx, caster, spell)
        conditions.add(ctx, caster, "blinking", { source = caster.id, spell = spell.id,
            ends = { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + spell.duration_rounds } })
    end,
}

-- Gaseous Form (p. 134): a willing creature touched, Concentration; Resistance to Bludgeoning,
-- Piercing and Slashing (the status `resistance` list, read by the core as halving).
M.gaseous_form = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        for _, target in ipairs(plan.targets) do
            conditions.add(ctx, target, "gaseous_form", { source = caster.id, spell = spell.id,
                concentration = caster.id, resistance = { "bludgeoning", "piercing", "slashing" } })
        end
    end,
}

-- Conjure Animals (p. 117): a pack appears at a point within range. Its moves and its saves on
-- entering its reach are requested hooks; the pack's damage parts are kept on the status for them.
M.conjure_animals = {
    target = "point",
    resolve = function(ctx, caster, spell, slot, plan)
        local parts = require("rules.spells").damage_parts(caster, spell, slot)
        conditions.add(ctx, caster, "conjured_animals", { source = caster.id, spell = spell.id, slot = slot,
            col = plan.point.col, row = plan.point.row, parts = parts, concentration = caster.id })
    end,
}

-- Dispel Magic (p. 124): ends the ongoing spells of level 3 or lower on the target (or of the slot's
-- level or lower); a level 4+ spell needs a spellcasting-ability check, DC 10 + its level.
M.dispel_magic = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local target = plan.targets[1]
        local casting = require("rules.spells").casting_of(caster, spell.id)
        local data = require("data.spells")
        local ids, seen = {}, {}
        for _, name in ipairs(conditions.present(target)) do
            for _, instance in ipairs(target.conditions[name].instances or {}) do
                if instance.spell and data[instance.spell] and not seen[instance.spell] then
                    seen[instance.spell] = true
                    ids[#ids + 1] = instance.spell
                end
            end
        end
        for _, id in ipairs(ids) do
            local other = data[id]
            local ends = other.level <= slot
            if not ends and other.level >= 4 then
                ends = saves.check(ctx, caster, casting.ability, nil, 10 + other.level,
                    { reason = "dispel_magic" }).success
            end
            if ends then
                for _, name in ipairs(conditions.present(target)) do
                    conditions.remove(ctx, target, name, "dispelled", function(i) return i.spell == id end)
                end
                local own = target.conditions.concentrating
                if own and own.instances[1].spell == id then concentration.stop(ctx, target, "dispelled") end
            end
        end
    end,
}

-- Counterspell (p. 120): a Reaction, when a creature within 60 ft casts a spell with V, S or M
-- components. That creature makes a Constitution save; on a failure its spell is wasted (a slot it
-- used is not spent). The core offers it with the casting event (requests-level3_a_l.md).
M.counterspell = {
    target = "creatures",
    -- The core asks this before a cast is paid (rules/spells.lua `intercept`): a creature of the other
    -- side within 60 ft casting with V, S or M components. Returns true when the spell is stopped.
    intercept = function(ctx, reactor, event, slot)
        local spells = require("rules.spells")
        local caster = state.get(ctx, event.caster)
        if caster.info.side == reactor.info.side or grid.distance(reactor, caster) > 60 then return false end
        if #(event.components or {}) == 0 then return false end
        ctx.counterspell_result = nil
        local ok = spells.cast_reaction(ctx, reactor, "counterspell", { target = caster.id, level = slot })
        local stopped = ok and ctx.counterspell_result == "countered"
        ctx.counterspell_result = nil
        return stopped
    end,
    reaction_offers = function(event, list, view, slot)
        if not require("rules.spells").known(view, "counterspell") or (view.res.reaction or 0) <= 0 then return end
        list[#list + 1] = { kind = "reaction", spell = "counterspell", level = slot, target = event.caster,
            cast_event = event }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        local result = saves.roll(ctx, target, "con", dc, { reason = "counterspell", source = caster.id,
            spell = spell.id })
        if result.success then return end
        ctx.counterspell_result = "countered"
    end,
}

return M
