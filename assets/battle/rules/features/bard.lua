-- Bard features (SRD 5.2.1 pp. 31-35) and the College of Lore subclass (p. 35). Numbers by level
-- come from data/classes/bard.lua; a sheet feature set to `true` takes them at the Bard level.
--
-- Bardic Inspiration: the die is a condition `bardic_inspiration` on the inspired creature (source =
-- the Bard, sides = the die). The Bard's aura reaches that creature wherever it stands, so the die
-- is rolled on the holder's failed test. Disclosed policies:
--  - The holder's die is rolled on its first failed attack roll or saving throw that the Bard's aura
--    can see; the die is expended when rolled, whether or not it turns the result.
--  - "A creature you can see or hear within 60 feet" is taken as range only (no sight check).
--  - Cutting Words is taken by the rules, with the Bard's Reaction and one use, when it helps: an
--    enemy's attack that hits, or an enemy's damage roll that deals damage, within 60 feet of the Bard.
--    A natural 1 or 20 is never changed, and the Bard's own rolls are never reduced.
--  - Peerless Skill spends a use only when the die turns the Bard's failed attack roll into a hit.
-- Ability checks cannot yet take Bardic Inspiration, Cutting Words or Peerless Skill: the check_roll
-- hook runs before the d20 and no hook sees the result (requests-bard.md).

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
        }
    end,
})

-- Font of Inspiration (p. 32): the short rest that refills Bardic Inspiration is in its `recharge`
-- (level 5). Expending a spell slot for one use is a request (requests-bard.md).
features.define("font_of_inspiration", { name = "Font of Inspiration", page = 32 })

-- Jack of All Trades (p. 32): half the Proficiency Bonus (round down) on a check with a skill the Bard
-- lacks proficiency in. The check_roll hook gives `proficient`; Initiative names no skill.
features.define("jack_of_all_trades", {
    name = "Jack of All Trades", page = 32,
    check_roll = function(ctx, me)
        if ctx.checker.id ~= me.id or ctx.skill == nil or ctx.proficient then return end
        ctx.bonus = ctx.bonus + math.floor(me.stats.proficiency / 2)
    end,
})

-- Countercharm (p. 33): a Reaction; a save against Charmed or Frightened, by the Bard or a creature
-- within 30 feet, is rerolled with Advantage. Waits for the save result to name the condition (the
-- save_result context has no `against` yet): requests-bard.md.
features.define("countercharm", { name = "Countercharm", page = 33 })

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
-- the die and subtracts it. Enemies only; the policy is in the module header.
local function cutting_words_open(me, roller)
    if roller.id == me.id or roller.info.side == me.info.side then return false end
    if grid.distance(me, roller) > bard.inspiration_range_ft then return false end
    return (me.res.reaction or 0) > 0 and features.left(me, "bardic_inspiration") > 0
end

-- Spend the Reaction and one use, and roll the Bard's die: the faces (or nil when not open).
local function cutting_words_roll(me, roller, rules_ctx)
    if not cutting_words_open(me, roller) then return nil end
    me.res.reaction = me.res.reaction - 1
    state.put(me, "res")
    features.spend(me, "bardic_inspiration")
    local sides = die_sides(me.stats.level)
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
                local cut = cutting_words_roll(me, subject, rules_ctx)
                if cut and ctx.total - cut < ctx.ac then ctx.hit = false end
            end,
            damage_taken = function(ctx, me, _, rules_ctx)
                local roller = ctx.source
                if not roller or ctx.parts == nil then return end
                local total = 0
                for _, part in ipairs(ctx.parts) do total = total + part.total end
                if total <= 0 then return end
                local cut = cutting_words_roll(me, roller, rules_ctx)
                if not cut then return end
                for _, part in ipairs(ctx.parts) do
                    local taken = math.min(part.total, cut)
                    part.total = part.total - taken
                    cut = cut - taken
                end
            end,
        }
    end,
})

-- Magical Discoveries (p. 35): two spells from the Cleric, Druid and Wizard lists are always prepared
-- (on the sheet).
features.define("magical_discoveries", { name = "Magical Discoveries", page = 35 })

-- Peerless Skill (p. 35): on the Bard's failed attack roll, a use of Bardic Inspiration (not expended
-- when the die does not turn the failure) adds its die to the d20. Ability checks: requests-bard.md.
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
})
