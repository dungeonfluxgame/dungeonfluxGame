-- Level 9 effect code (data: data/spells/level9.lua). The spells whose data cannot say what they do:
-- Meteor Swarm (four Spheres, each creature hit once), Power Word Kill (dies at 100 Hit Points or
-- fewer), Power Word Heal (all Hit Points back, conditions end), Mass Heal (700 Hit Points split by
-- the caster), Shapechange and True Polymorph (rules/forms.lua), and Wish (duplicating a spell of
-- level 8 or lower), and Time Stop (extra turns that end early). Gate and Prismatic Wall wait on core
-- hooks (artifacts/tmp/battle-splat/requests-level9.md) and have no def, so they are refused as
-- unsupported until then.

local state = require("rules.state")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local dice = require("rules.dice")
local area = require("rules.area")
local grid = require("rules.grid")
local sight = require("rules.sight")
local util = require("rules.util")

local METEOR_POINTS = 4
local MASS_HEAL_TOTAL = 700 -- Mass Heal (p. 147): up to 700 Hit Points, divided by the caster
local WISH_DUPLICATE_LEVEL = 8 -- Wish (p. 175): duplicates a spell of level 8 or lower

-- Challenge Ratings as the stat blocks write them (data/monsters/cr_<band>.lua).
local CR_FRACTIONS = { ["1/8"] = 0.125, ["1/4"] = 0.25, ["1/2"] = 0.5 }
local function challenge(cr) return CR_FRACTIONS[cr] or tonumber(cr) end

local function hostile(a, b) return a.info.side ~= b.info.side end

local M = {}

-- Meteor Swarm (p. 149): four 40-ft-radius Spheres at points the caster sees within range. Each
-- creature in one or more of them makes one DEX save (half on a success) against 20d6 Fire and 20d6
-- Bludgeoning, and is affected only once. Objects are not modelled by the engine yet (requests-level9).
M.meteor_swarm = {
    target = "point",
    plan = function(ctx, caster, spell, _, action)
        local points = action.points or {}
        if #points ~= METEOR_POINTS then return nil, "wrong_point_count" end
        local seen, inside, cover_of = {}, {}, {}
        for index = 1, METEOR_POINTS do
            local point = points[index]
            if type(point) ~= "table" or math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then
                return nil, "no_point"
            end
            local key = point.col .. "," .. point.row
            if seen[key] then return nil, "repeated_point" end
            seen[key] = true
            local ok, reason = area.point_in_range(ctx, caster, point, spell.range)
            if not ok then return nil, reason end
            local sphere = area.template(ctx, { shape = spell.area.shape, size = spell.area.size, origin = point })
            if not sphere then return nil, "no_area" end
            for _, entry in ipairs(area.affected(ctx, sphere, { source = caster })) do
                if cover_of[entry.view.id] == nil then
                    cover_of[entry.view.id] = entry.cover
                    inside[#inside + 1] = entry
                end
            end
        end
        return { points = points, inside = inside }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local rolled = dice.parts(caster, "damage", spells.damage_parts(caster, spell, slot), 1)
        for _, entry in ipairs(plan.inside) do
            if not entry.view.conditions.dead then
                spells.save_against(ctx, caster, entry.view, spell.id, spell, rolled, entry.cover, plan)
            end
        end
    end,
}

-- Power Word Kill (p. 154): a creature with 100 Hit Points or fewer dies; otherwise 12d12 Psychic.
M.power_word_kill = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local target = plan.targets[1]
        if target.health.hp <= 100 then
            damage.die(ctx, target, spell.id)
            return
        end
        local parts = require("rules.spells").damage_parts(caster, spell, slot)
        damage.roll_and_apply(ctx, caster, target, parts, { source = caster.id, cause = "spell", spell = spell.id })
    end,
}

-- Power Word Heal (p. 154): the creature regains all its Hit Points; Charmed, Frightened, Paralyzed,
-- Poisoned and Stunned end. (Its Prone creature's Reaction to stand up is not modelled yet.)
M.power_word_heal = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        damage.heal(ctx, target, target.health.max - target.health.hp, caster.id, { spell = spell.name })
        for _, name in ipairs({ "charmed", "frightened", "paralyzed", "poisoned", "stunned" }) do
            conditions.remove(ctx, target, name, spell.id)
        end
    end,
}

-- Mass Heal (p. 147): action.heals = { { target = id, amount = n }, ... } at most 700 in total, each
-- creature one the caster sees within range and an ally. Blinded, Deafened and Poisoned end on
-- every creature healed.
M.mass_heal = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local heals = action.heals or {}
        if #heals == 0 then return nil, "no_target" end
        local seen, total, list = {}, 0, {}
        for _, heal in ipairs(heals) do
            local target = heal.target and state.get(ctx, heal.target)
            if not target then return nil, "unknown_target" end
            if seen[target.id] then return nil, "repeated_target" end
            seen[target.id] = true
            if target.conditions.dead then return nil, "target_dead" end
            if hostile(caster, target) then return nil, "not_an_ally" end
            if math.type(heal.amount) ~= "integer" or heal.amount < 1 then return nil, "no_amount" end
            total = total + heal.amount
            if total > MASS_HEAL_TOTAL then return nil, "over_total" end
            if grid.distance(caster, target) > spell.range then return nil, "out_of_range" end
            if not sight.can_see(ctx, caster, target) then return nil, "unseen_target" end
            list[#list + 1] = { view = target, amount = heal.amount }
        end
        return { heals = list }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        for _, heal in ipairs(plan.heals) do
            damage.heal(ctx, heal.view, heal.amount, caster.id, { spell = spell.name })
            for _, name in ipairs({ "blinded", "deafened", "poisoned" }) do
                conditions.remove(ctx, heal.view, name, spell.id)
            end
        end
    end,
}

-- Shapechange (p. 161): the caster takes the stat block of a form (action.form, a monster id) whose
-- Challenge Rating is no higher than its level, and not a Construct or Undead. Its Hit Points become
-- Temporary Hit Points, it keeps its Spellcasting, and the form ends with Concentration. Changing form
-- by a Magic action is not modelled: a caster already in a form is refused.
M.shapechange = {
    target = "self",
    plan = function(ctx, caster, _, _, action)
        if caster.res.form then return nil, "already_in_form" end
        local form = require("data.monsters")[action.form]
        if not form then return nil, "unknown_form" end
        if form.creature_type == "construct" or form.creature_type == "undead" then return nil, "form_not_allowed" end
        if challenge(form.cr) > caster.stats.level then return nil, "form_cr_too_high" end
        return { targets = {}, form = action.form }
    end,
    resolve = function(ctx, caster, _, _, plan)
        require("rules.forms").assume(ctx, caster, plan.form, { spell = "shapechange", source = caster.id,
            concentration = true, keep = { "spellcasting" } })
    end,
}

-- True Polymorph (p. 170): one creature the caster sees within 30 ft (action.target) that fails a
-- Wisdom save (the save is made after the check, so a refused cast spends nothing) becomes the form
-- action.form, whose Challenge Rating is no higher than the target's (its level for a hero). Its own
-- Hit Points stay; the form's Hit Points are Temporary Hit Points; it ends with Concentration. The
-- Object forms are not modelled.
M.true_polymorph = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target then return nil, "unknown_target" end
        if target.conditions.dead then return nil, "target_dead" end
        if target.res.form then return nil, "already_in_form" end
        if grid.distance(caster, target) > spell.range then return nil, "out_of_range" end
        if not sight.can_see(ctx, caster, target) then return nil, "unseen_target" end
        local form = require("data.monsters")[action.form]
        if not form then return nil, "unknown_form" end
        local own = target.stats.cr and challenge(target.stats.cr) or target.stats.level
        if challenge(form.cr) > own then return nil, "form_cr_too_high" end
        return { targets = { target }, form = action.form }
    end,
    resolve = function(ctx, caster, _, _, plan)
        local target = plan.targets[1]
        local save = require("rules.spells").spell_save(ctx, caster, target, "true_polymorph", "wis")
        if save.success then return end
        require("rules.forms").assume(ctx, target, plan.form, { spell = "true_polymorph", source = caster.id,
            concentration = true })
    end,
}

-- Wish (p. 175), its basic use: duplicate a spell of level 8 or lower (action.duplicate = a cast
-- action, e.g. { spell = "fireball", point = ... }). The duplicate needs no slot, components or
-- preparation and costs no further action, and it is cast at its own level. The other listed effects
-- and the stress of casting them wait on core hooks (requests-level9.md), so they are refused.
-- The duplicate is dry-run first, so one that cannot be cast spends nothing.
M.wish = {
    target = "self",
    plan = function(ctx, caster, _, _, action)
        local copy = action.duplicate
        if type(copy) ~= "table" or type(copy.spell) ~= "string" then return nil, "wish_effect_unsupported" end
        local inner = require("data.spells")[copy.spell]
        if not inner then return nil, "unknown_spell" end
        if inner.level > WISH_DUPLICATE_LEVEL then return nil, "spell_too_high" end
        local checked, reason = require("rules.spells").dry_run(ctx, caster, copy.spell, inner.level, copy)
        if not checked then return nil, reason end
        return { targets = {}, duplicate = copy, level = inner.level }
    end,
    resolve = function(ctx, caster, _, _, plan)
        local action = util.copy(plan.duplicate)
        action.kind = "cast"
        local ok, reason = require("rules.spells").cast(ctx, caster, action,
            { no_cost = true, no_slot = true, level = plan.level, ignore_known = true })
        if not ok then
            state.emit(ctx, "spell_effect", { who = caster.id, spell = "wish", duplicate = action.spell,
                refused = reason })
        end
    end,
}

-- Time Stop (p. 169): 1d4 + 1 turns in a row. It ends at once when one of the caster's actions or effects
-- affects another creature (spells.cast and zone triggers check) or when it moves more than 1,000 ft
-- from the cast point (movement calls spells.guardian_entered). Weapon attacks do not end it yet:
-- the core attack code must call spells.break_time_stop (requests-level9.md item 1).
M.time_stop = {
    target = "self",
    plan = function() return { targets = {} } end,
    resolve = function(ctx, caster, _, _, plan)
        local count = dice.faces(caster, "extra_turns", 1, 4)[1] + 1
        require("rules.conditions").add(ctx, caster, "time_stop", { source = caster.id, spell = "time_stop",
            origin = { col = caster.pos.col, row = caster.pos.row } })
        require("rules.spells").extra_turns(ctx, caster, count)
    end,
}

return M
