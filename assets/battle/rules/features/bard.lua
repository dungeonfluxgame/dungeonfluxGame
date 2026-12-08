-- Bard features (SRD 5.2.1 pp. 31-35) and the College of Lore subclass (p. 35). Numbers by level
-- come from data/classes/bard.lua; a sheet feature set to `true` takes them at the Bard level.
--
-- Bardic Inspiration: the die is a condition `bardic_inspiration` on the inspired creature (source =
-- the Bard, sides = the die). The Bard's aura reaches that creature wherever it stands, so the die
-- is rolled on the holder's failed test. Disclosed policies:
--  - The holder's die is rolled on its first failed attack roll or saving throw that the Bard's aura
--    can see; the die is expended when rolled, whether or not it turns the result.
--  - "A creature you can see or hear within 60 feet" is taken as range only (no sight check).
--  - Cutting Words is eligible on any creature within 60 feet of the Bard (SRD p. 35: "a creature that
--    you can see"; the Bard and allies included). Until a player or tactics choice pause exists, the
--    rules take it automatically, and only against a creature hostile to the Bard: never on the Bard's
--    own roll or an ally's. It applies to a successful attack roll, a successful ability check, or a
--    damage roll that deals damage. The die is taken from the attack or check total, or from the damage
--    dealt (a weapon's or a spell's), and is rolled when the roll happens. A natural 1 or 20 is never changed.
--  - Peerless Skill spends a use only when the die turns the Bard's failed attack roll into a hit.
-- Ability checks take Bardic Inspiration, Cutting Words and Peerless Skill through `check_result`
-- (the check's total and DC are known there). Countercharm is taken by the rules when a Charmed or
-- Frightened save fails within 30 feet of the Bard (it needs the save's `against`).

local features = require("rules.features")
local state = require("rules.state")
local util = require("rules.util")
local grid = require("rules.grid")
local dice = require("rules.dice")
local conditions = require("rules.conditions")
local bard = require("data.classes.bard")

-- The Bardic Inspiration die of a Bard at `level` (sides).
local function die_sides(level)
    return bard.columns.bardic_die[level]
end

-- Bardic Inspiration uses: Charisma modifier, minimum one (p. 31); a short rest from level 5 (p. 32).
local function inspiration_recharge(stats)
    return stats.level >= 5 and "short" or "long"
end

-- Bardic Inspiration (p. 31): a Bonus Action, a creature within 60 feet gains the die; the die is
-- rolled on its failed attack roll or save.
features.define("bardic_inspiration", {
    name = "Bardic Inspiration", page = 31,
    uses = function(stats, params)
        local uses = type(params) == "table" and params.uses or math.max(1, util.modifier(stats.abilities.cha))
        return { max = uses, recharge = inspiration_recharge(stats) }
    end,
    offers = function(view, list, _, rules_ctx)
        if features.left(view, "bardic_inspiration") <= 0 or (view.res.bonus_action or 0) <= 0 then return end
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.id ~= view.id and not other.conditions.dead
                and grid.distance(view, other) <= bard.inspiration_range_ft then
                list[#list + 1] = { kind = "feature", feature = "bardic_inspiration", bonus_action = true, uses = 1,
                    target = other.id }
            end
        end
    end,
    apply = function(me, action, _, rules_ctx)
        if (me.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
        if features.left(me, "bardic_inspiration") <= 0 then return false, "no_uses" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target or target.id == me.id or target.conditions.dead then return false, "no_target" end
        if grid.distance(me, target) > bard.inspiration_range_ft then return false, "out_of_range" end
        me.res.bonus_action = me.res.bonus_action - 1
        state.put(me, "res")
        features.spend(me, "bardic_inspiration")
        -- A creature has only one Bardic Inspiration die at a time (p. 31): a new one replaces it.
        conditions.remove(rules_ctx, target, "bardic_inspiration", "replaced")
        conditions.add(rules_ctx, target, "bardic_inspiration", { source = me.id, sides = die_sides(me.stats.level) })
        state.emit(rules_ctx, "bardic_inspiration", { who = me.id, target = target.id, sides = die_sides(me.stats.level),
            uses_left = features.left(me, "bardic_inspiration") })
        return true
    end,
    aura = function()
        -- The holder's die is rolled on its own test: the aura reaches any creature holding this Bard's die.
        return {
            range = math.huge, affects = "all",
            attack_hit = function(ctx, holder, _, hook_ctx, subject)
                if ctx.attacker.id ~= subject.id or ctx.hit or ctx.natural == 1 then return end
                local die = conditions.from(subject, "bardic_inspiration", holder.id)
                if not die then return end
                conditions.remove(hook_ctx, subject, "bardic_inspiration", "rolled")
                local faces = dice.faces(subject, "bardic_inspiration", 1, die.sides)
                if ctx.total + faces[1] >= ctx.ac then ctx.hit = true end
                state.emit(hook_ctx, "bardic_inspiration_roll", { who = subject.id, from = holder.id,
                    faces = faces, total = ctx.total + faces[1], ac = ctx.ac, hit = ctx.hit })
            end,
            save_result = function(ctx, holder, _, hook_ctx, subject)
                if ctx.saver.id ~= subject.id or ctx.success or ctx.total == nil then return end
                local die = conditions.from(subject, "bardic_inspiration", holder.id)
                if not die then return end
                conditions.remove(hook_ctx, subject, "bardic_inspiration", "rolled")
                local faces = dice.faces(subject, "bardic_inspiration", 1, die.sides)
                local total = ctx.total + faces[1]
                if total >= ctx.dc then
                    ctx.success = true
                    ctx.changed_by = holder.id
                end
                state.emit(hook_ctx, "bardic_inspiration_roll", { who = subject.id, from = holder.id,
                    faces = faces, total = total, dc = ctx.dc, success = ctx.success })
            end,
            check_result = function(ctx, holder, _, hook_ctx, subject)
                if ctx.checker.id ~= subject.id or ctx.dc == nil or ctx.success then return end
                local die = conditions.from(subject, "bardic_inspiration", holder.id)
                if not die then return end
                conditions.remove(hook_ctx, subject, "bardic_inspiration", "rolled")
                local faces = dice.faces(subject, "bardic_inspiration", 1, die.sides)
                ctx.total = ctx.total + faces[1]
                ctx.notes[#ctx.notes + 1] = "bardic_inspiration"
                state.emit(hook_ctx, "bardic_inspiration_roll", { who = subject.id, from = holder.id,
                    faces = faces, total = ctx.total, dc = ctx.dc, success = ctx.total >= ctx.dc })
            end,
        }
    end,
})

-- Font of Inspiration (p. 32): the short rest that refills Bardic Inspiration is in its `recharge`
-- (level 5). Expending a spell slot (no action) regains one expended use: action { kind = "feature",
-- feature = "font_of_inspiration", slot = <level> }.
features.define("font_of_inspiration", {
    name = "Font of Inspiration", page = 32,
    offers = function(view, list)
        local record = view.res.uses and view.res.uses.bardic_inspiration
        if not record or record.left >= record.max then return end
        for level, left in ipairs(view.res.slots or {}) do
            if left > 0 then
                list[#list + 1] = { kind = "feature", feature = "font_of_inspiration", slot = level, uses = 0 }
            end
        end
    end,
    apply = function(me, action)
        local record = me.res.uses and me.res.uses.bardic_inspiration
        if not record or record.left >= record.max then return false, "no_expended_use" end
        local level = action.slot
        if math.type(level) ~= "integer" or ((me.res.slots or {})[level] or 0) <= 0 then return false, "no_slot" end
        require("rules.spells").spend_slot(me, level, true)
        record.left = record.left + 1
        state.put(me, "res")
        return true
    end,
})

-- Jack of All Trades (p. 32): half the Proficiency Bonus (round down) on a check with a skill the Bard
-- lacks proficiency in. The check_roll hook gives `proficient`; Initiative names no skill.
features.define("jack_of_all_trades", {
    name = "Jack of All Trades", page = 32,
    check_roll = function(ctx, me)
        if ctx.checker.id ~= me.id or ctx.skill == nil or ctx.proficient then return end
        ctx.bonus = ctx.bonus + math.floor(me.stats.proficiency / 2)
    end,
})

-- Countercharm (p. 33): a Reaction; a failed save against Charmed or Frightened, by the Bard or a
-- creature within 30 feet, is rerolled with Advantage (the new roll is kept, even when lower). Taken by
-- the aura when the save fails; an Incapacitated Bard takes no Reaction.
local COUNTERCHARM_CONDITIONS = { charmed = true, frightened = true }

features.define("countercharm", {
    name = "Countercharm", page = 33,
    aura = function(me)
        if conditions.incapacitated(me) then return nil end
        return {
            range = bard.countercharm_range_ft, affects = "all",
            save_result = function(ctx, holder, _, hook_ctx, subject)
                if ctx.saver.id ~= subject.id or ctx.success or ctx.total == nil then return end
                if not COUNTERCHARM_CONDITIONS[ctx.against] then return end
                if (holder.res.reaction or 0) <= 0 then return end
                holder.res.reaction = holder.res.reaction - 1
                state.put(holder, "res")
                local roll = dice.d20(subject, "countercharm", true, false)
                -- The save's modifiers (bonus, Cover, Exhaustion, Bless) stay: only the d20 is rolled again.
                local total = roll.kept + (ctx.total - ctx.natural)
                ctx.natural = roll.kept
                ctx.total = total
                ctx.success = total >= ctx.dc
                ctx.changed_by = holder.id
                state.emit(hook_ctx, "countercharm", { who = subject.id, from = holder.id, against = ctx.against,
                    faces = roll.faces, kept = roll.kept, total = total, dc = ctx.dc, success = ctx.success })
            end,
        }
    end,
})

-- Magical Secrets (p. 33): spells from the Bard, Cleric, Druid and Wizard lists are chosen on the
-- sheet (the spell lists are another agent's): out of the fight.
features.define("magical_secrets", { name = "Magical Secrets", page = 33 })

-- Superior Inspiration (p. 33): when the Bard rolls Initiative it regains Bardic Inspiration uses
-- until it has two (or its maximum, when that is one).
features.define("superior_inspiration", {
    name = "Superior Inspiration", page = 33,
    check_roll = function(ctx, me, _, rules_ctx)
        if ctx.checker.id ~= me.id or not ctx.initiative then return end
        local record = me.res.uses and me.res.uses.bardic_inspiration
        if not record then return end
        local wanted = math.min(bard.superior_inspiration_floor, record.max)
        if record.left >= wanted then return end
        record.left = wanted
        state.put(me, "res")
        state.emit(rules_ctx, "superior_inspiration", { who = me.id, uses_left = record.left })
    end,
})

-- Words of Creation (p. 33): Power Word Heal and Power Word Kill are always prepared (the sheet's
-- spell list); a second target within 10 feet of the first needs a spell-targeting hook (requests-bard.md).
features.define("words_of_creation", { name = "Words of Creation", page = 33 })

-- College of Lore: Bonus Proficiencies (p. 35) are three skills on the sheet.
features.define("bonus_proficiencies", { name = "Bonus Proficiencies", page = 35 })

-- Cutting Words (p. 35): a Reaction; a creature within 60 feet that the Bard can see makes a damage
-- roll or a successful attack roll or ability check; the Bard expends a Bardic Inspiration use, rolls
-- the die and subtracts it. Eligibility is any creature in range (the Bard's own and allies'
-- rolls included); the automatic trigger below takes only hostile creatures (module header).
local function cutting_words_eligible(me, roller)
    return grid.distance(me, roller) <= bard.inspiration_range_ft
end

local function cutting_words_open(me, roller)
    if roller.info.side == me.info.side or not cutting_words_eligible(me, roller) then return false end
    return (me.res.reaction or 0) > 0 and features.left(me, "bardic_inspiration") > 0
end

-- Spend the Reaction and one use, and roll the Bard's die: the faces (or nil when not open). `needed`
-- is the least subtraction that changes the outcome (the margin over the AC or DC, plus one; 1 for
-- damage): when the die cannot reach it, the Bard keeps the Reaction and the use.
local function cutting_words_roll(me, roller, rules_ctx, needed)
    if not cutting_words_open(me, roller) then return nil end
    local sides = die_sides(me.stats.level)
    if needed > sides then return nil end
    me.res.reaction = me.res.reaction - 1
    state.put(me, "res")
    features.spend(me, "bardic_inspiration")
    local faces = dice.faces(me, "cutting_words", 1, sides)
    state.emit(rules_ctx, "cutting_words", { who = me.id, target = roller.id, sides = sides, faces = faces,
        uses_left = features.left(me, "bardic_inspiration") })
    return faces[1]
end

features.define("cutting_words", {
    name = "Cutting Words", page = 35,
    aura = function()
        return {
            range = math.huge, affects = "all",
            attack_hit = function(ctx, me, _, rules_ctx, subject)
                if ctx.attacker.id ~= subject.id or not ctx.hit or ctx.natural == 1 or ctx.natural == 20 then return end
                local cut = cutting_words_roll(me, subject, rules_ctx, ctx.total - ctx.ac + 1)
                if cut and ctx.total - cut < ctx.ac then ctx.hit = false end
            end,
            damage_taken = function(ctx, me, _, rules_ctx)
                local roller = ctx.source
                if not roller or ctx.parts == nil then return end
                local total = 0
                for _, part in ipairs(ctx.parts) do total = total + part.total end
                if total <= 0 then return end
                local cut = cutting_words_roll(me, roller, rules_ctx, 1)
                if not cut then return end
                for _, part in ipairs(ctx.parts) do
                    local taken = math.min(part.total, cut)
                    part.total = part.total - taken
                    cut = cut - taken
                end
            end,
            check_result = function(ctx, me, _, rules_ctx, subject)
                if ctx.checker.id ~= subject.id or not ctx.success or ctx.natural == 1 or ctx.natural == 20 then return end
                local cut = cutting_words_roll(me, subject, rules_ctx, ctx.total - ctx.dc + 1)
                if not cut then return end
                ctx.total = ctx.total - cut
                ctx.notes[#ctx.notes + 1] = "cutting_words"
            end,
        }
    end,
})

-- Magical Discoveries (p. 35): two spells from the Cleric, Druid and Wizard lists are always prepared
-- (on the sheet).
features.define("magical_discoveries", { name = "Magical Discoveries", page = 35 })

-- Peerless Skill (p. 35): on the Bard's failed attack roll, a use of Bardic Inspiration (not expended
-- when the die does not turn the failure) adds its die to the d20; an ability check that fails is
-- taken the same way through `check_result`.
features.define("peerless_skill", {
    name = "Peerless Skill", page = 35,
    attack_hit = function(ctx, me, _, rules_ctx)
        if ctx.attacker.id ~= me.id or ctx.hit or ctx.natural == 1 then return end
        if features.left(me, "bardic_inspiration") <= 0 then return end
        local faces = dice.faces(me, "peerless_skill", 1, die_sides(me.stats.level))
        local total = ctx.total + faces[1]
        state.emit(rules_ctx, "peerless_skill", { who = me.id, faces = faces, total = total, ac = ctx.ac,
            success = total >= ctx.ac })
        if total < ctx.ac then return end
        features.spend(me, "bardic_inspiration")
        ctx.hit = true
    end,
    check_result = function(ctx, me, _, rules_ctx)
        if ctx.checker.id ~= me.id or ctx.success ~= false then return end
        if features.left(me, "bardic_inspiration") <= 0 then return end
        local faces = dice.faces(me, "peerless_skill", 1, die_sides(me.stats.level))
        local total = ctx.total + faces[1]
        state.emit(rules_ctx, "peerless_skill", { who = me.id, faces = faces, total = total, dc = ctx.dc,
            success = total >= ctx.dc })
        if total < ctx.dc then return end
        features.spend(me, "bardic_inspiration")
        ctx.total = total
        ctx.notes[#ctx.notes + 1] = "peerless_skill"
    end,
})
