-- Level 2 spell effects, ids A to L, for what the data (data/spells/level2_a_l.lua) cannot say.
-- Statuses are features keyed by the status name (requests-F.md R2); spell defs follow
-- rules/spells/all.lua (requests-F.md R3). Requests: artifacts/tmp/battle-splat/requests-level2_a_l.md.

local features = require("rules.features")
local conditions = require("rules.conditions")
local state = require("rules.state")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local grid = require("rules.grid")
local area = require("rules.area")

-- Slot levels above the spell's own level (each adds the upcast amount).
local function above(spell, slot)
    return math.max(0, slot - spell.level)
end

-- How many targets a spell picks at `slot`.
local function picks(spell, slot)
    return (spell.targets or 1) + (spell.upcast and spell.upcast.targets or 0) * above(spell, slot)
end

-- The option `value` from the spell's `choices`, or nil and "no_choice".
local function choose(spell, value)
    for _, option in ipairs(spell.choices or {}) do
        if option == value then return value end
    end
    return nil, "no_choice"
end

-- Acid Arrow (p. 107): on a hit, 2d4 more Acid at the end of the target's next turn (+1d4 per
-- slot level above 2); on a miss, half the initial damage and nothing more.
features.define("acid_arrow", {
    name = "Acid Arrow", page = 107,
    turn_end = function(me, params, rules_ctx)
        for _, instance in ipairs(params.instances) do
            local source = state.get(rules_ctx, instance.source)
            damage.apply(rules_ctx, me, dice.parts(source, "damage", instance.parts, 1),
                { source = source.id, cause = "spell", spell = "acid_arrow" })
        end
        conditions.remove(rules_ctx, me, "acid_arrow", "ended")
    end,
})

-- Blur (p. 114): any creature has Disadvantage on attack rolls against the blurred creature.
features.define("blurred", {
    name = "Blur", page = 114,
    attack_roll = function(ctx, owner)
        if ctx.target == owner then ctx.disadvantage[#ctx.disadvantage + 1] = "blur" end
    end,
})

-- Enhance Ability (p. 127): Advantage on ability checks with the chosen ability.
features.define("enhanced_ability", {
    name = "Enhance Ability", page = 127,
    check_roll = function(ctx, owner, params)
        if ctx.checker ~= owner then return end
        for _, instance in ipairs(params.instances) do
            if ctx.ability == instance.ability then
                ctx.advantage[#ctx.advantage + 1] = "enhance_ability"
                return
            end
        end
    end,
})

-- Heat Metal (p. 139): a creature that failed its Constitution save has Disadvantage on attack
-- rolls and ability checks until the start of the caster's next turn.
features.define("heated", {
    name = "Heat Metal", page = 139,
    attack_roll = function(ctx, owner)
        if ctx.attacker == owner then ctx.disadvantage[#ctx.disadvantage + 1] = "heat_metal" end
    end,
    check_roll = function(ctx, owner)
        if ctx.checker == owner then ctx.disadvantage[#ctx.disadvantage + 1] = "heat_metal" end
    end,
})

-- Flame Blade (p. 132): the caster's Magic action makes a melee spell attack with the blade
-- (within 5 ft), as Produce Flame's hurl.
features.define("flame_blade", {
    name = "Flame Blade", page = 132,
    offers = function(view, list, _, rules_ctx)
        if (view.res.action or 0) <= 0 or conditions.incapacitated(view) then return end
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.info.side ~= view.info.side and not other.conditions.dead and grid.distance(view, other) <= 5 then
                list[#list + 1] = { kind = "feature", feature = "flame_blade", action = true, target = other.id }
            end
        end
    end,
    apply = function(view, action, _, rules_ctx)
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        local entry = view.conditions.flame_blade
        if not entry then return false, "no_blade" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target or target.conditions.dead or target.info.side == view.info.side then
            return false, "invalid_target"
        end
        if grid.distance(view, target) > 5 then return false, "out_of_range" end
        view.res.action = view.res.action - 1
        state.put(view, "res")
        local spell = require("data.spells").flame_blade
        require("rules.spells").spell_attack(rules_ctx, view, target, "flame_blade", spell, entry.instances[1].slot)
        return true
    end,
})

-- Dragon's Breath (p. 126): the target's Magic action exhales a 15-ft Cone of the chosen type;
-- each creature in it makes a Dexterity save, 3d6 (+1d6 per slot level above 2) or half on a success.
features.define("dragons_breath", {
    name = "Dragon's Breath", page = 126,
    offers = function(view, list, _, rules_ctx)
        if (view.res.action or 0) <= 0 or conditions.incapacitated(view) then return end
        list[#list + 1] = { kind = "feature", feature = "dragons_breath", action = true }
    end,
    apply = function(view, action, _, rules_ctx)
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        local entry = view.conditions.dragons_breath
        if not entry then return false, "no_breath" end
        local instance = entry.instances[1]
        local template, reason = area.template(rules_ctx, { shape = "cone", size = 15, source = view,
            toward = action.toward })
        if not template then return false, reason end
        view.res.action = view.res.action - 1
        state.put(view, "res")
        local spell = require("data.spells").dragon_s_breath
        local parts = require("rules.spells").damage_parts(view, spell, instance.slot)
        parts[1].type = instance.damage_type
        local rolled = dice.parts(view, "damage", parts, 1)
        for _, hit in ipairs(area.affected(rules_ctx, template, { source = view })) do
            local result = saves.roll(rules_ctx, hit.view, "dex", instance.dc, { reason = "dragons_breath",
                source = view.id, spell = "dragon_s_breath", cover = hit.cover })
            local taken = result.success and require("rules.spells").halved(rolled) or rolled
            damage.apply(rules_ctx, hit.view, taken, { source = view.id, cause = "spell", spell = "dragon_s_breath" })
        end
        return true
    end,
})

local M = {}

-- Alter Self (p. 107): the chosen option lasts while Concentration does. The Natural Weapons
-- damage replacement waits on the core's unarmed-strike hook (requests-level2_a_l.md).
M.alter_self = {
    target = "self",
    plan = function(_, caster, spell, _, action)
        local choice, reason = choose(spell, action.choice)
        if not choice then return nil, reason end
        return { targets = { caster }, choice = choice }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        conditions.add(ctx, caster, "altered_self", { source = caster.id, spell = spell.id, option = plan.choice,
            concentration = caster.id })
    end,
}

-- Blindness/Deafness (p. 113): a Constitution save or the chosen condition; repeated at the end of
-- each of the target's turns.
M.blindness_deafness = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local choice, reason = choose(spell, action.choice)
        if not choice then return nil, reason end
        local targets, why = require("rules.spells").target_list(ctx, caster, spell, action, picks(spell, slot))
        if not targets then return nil, why end
        return { targets = targets, choice = choice }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        for _, target in ipairs(plan.targets) do
            local result = saves.roll(ctx, target, "con", dc, { reason = spell.id, source = caster.id,
                    spell = spell.id })
            if not result.success then
                conditions.add(ctx, target, plan.choice, { source = caster.id, spell = spell.id,
                    ends = require("rules.spells").duration_ends(caster, require("rules.spells").rounds_of(ctx, spell)), save = { ability = "con", dc = dc,
                            at = "turn_end" } })
            end
        end
    end,
}

-- Acid Arrow (p. 107): a ranged spell attack; damage on a hit, half on a miss, and the later
-- damage on a hit.
M.acid_arrow = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local result = spells.spell_attack_roll(ctx, caster, target, spell.id, spell)
        local initial = spells.damage_parts(caster, spell, slot)
        if result.hit then
            damage.apply(ctx, target, dice.parts(caster, "damage", initial, result.critical and 2 or 1),
                { source = caster.id, critical = result.critical, cause = "spell", spell = spell.id,
                        attack_roll = true })
            conditions.add(ctx, target, "acid_arrow", { source = caster.id, spell = spell.id,
                parts = { { dice = { 2 + above(spell, slot), 4 }, bonus = 0, type = "acid" } },
                ends = conditions.next_turn(target, "turn_end") })
        else
            damage.apply(ctx, target, spells.halved(dice.parts(caster, "damage", initial, 1)),
                { source = caster.id, cause = "spell", spell = spell.id })
        end
    end,
}

-- Dragon's Breath (p. 126): the touched creature gets the breath for the chosen damage type.
M.dragon_s_breath = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        conditions.add(ctx, plan.targets[1], "dragons_breath", { source = caster.id, spell = spell.id,
            damage_type = plan.damage_type, slot = slot, dc = require("rules.spells").casting_of(caster, spell.id).dc,
            concentration = caster.id })
    end,
}

-- Enhance Ability (p. 127): one ability per target, from `choices` (aligned with the targets).
M.enhance_ability = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local targets, why = require("rules.spells").target_list(ctx, caster, spell, action, picks(spell, slot))
        if not targets then return nil, why end
        local abilities = {}
        for index in ipairs(targets) do
            local ability, reason = choose(spell, (action.choices or {})[index])
            if not ability then return nil, reason end
            abilities[index] = ability
        end
        return { targets = targets, choices = abilities }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        for index, target in ipairs(plan.targets) do
            conditions.add(ctx, target, "enhanced_ability", { source = caster.id, spell = spell.id,
                ability = plan.choices[index], concentration = caster.id })
        end
    end,
}

-- Enlarge/Reduce (p. 127): an unwilling creature saves (Constitution); the size change itself
-- waits on the core's size model (requests-level2_a_l.md).
M.enlarge_reduce = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local choice, reason = choose(spell, action.choice)
        if not choice then return nil, reason end
        local targets, why = require("rules.spells").target_list(ctx, caster, spell, action, picks(spell, slot))
        if not targets then return nil, why end
        return { targets = targets, choice = choice, willing = action.willing == true }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        for _, target in ipairs(plan.targets) do
            local saved = false
            if not plan.willing then
                saved = saves.roll(ctx, target, "con", dc, { reason = spell.id, source = caster.id,
                        spell = spell.id }).success
            end
            if not saved then
                conditions.add(ctx, target, "enlarge_reduce", { source = caster.id, spell = spell.id,
                        mode = plan.choice,
                    concentration = caster.id })
            end
        end
    end,
}

-- Flame Blade (p. 132): the blade lasts while Concentration does; its attacks are the status's.
M.flame_blade = {
    target = "self",
    resolve = function(ctx, caster, spell, slot)
        conditions.add(ctx, caster, "flame_blade", { source = caster.id, spell = spell.id, slot = slot,
            concentration = caster.id })
    end,
}

-- Flaming Sphere (p. 132): a 5-ft-radius sphere placed within 60 ft, kept as a zone on the caster.
-- A creature ending its turn within 5 ft of the sphere saves (Dexterity, half on a success); its
-- Bonus Action moves it up to 30 ft and stops at the first creature's space, which saves at once. The
-- sphere fills its own square; the zone covers the squares within 5 ft of it.
M.flaming_sphere = {
    target = "point",
    plan = function(ctx, caster, spell, _, action)
        local point = action.point
        if type(point) ~= "table" or math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then
            return nil, "no_point"
        end
        local ok, reason = area.point_in_range(ctx, caster, point, spell.range)
        if not ok then return nil, reason end
        return { targets = {}, point = { col = point.col, row = point.row } }
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        -- zones.create reads the area and the duration from the spell it is given: the sphere's
        -- reach for its turn-end check (5 ft from the sphere), with the data's concentration and duration.
        local reach = { id = spell.id, concentration = spell.concentration, duration_rounds = require("rules.spells").rounds_of(ctx, spell),
            area = { shape = "sphere", size = 5, origin = "point" } }
        plan.area = area.template(ctx, { shape = "sphere", size = 5, origin = plan.point })
        require("rules.zones").create(ctx, caster, reach, slot, plan, {
            triggers = { turn_end = true }, parts = spells.damage_parts(caster, spell, slot), save = spell.save,
            move = { cost = "bonus_action", ft = 30, ram = true } })
    end,
}

-- Barkskin (p. 112): the touched creature's Armor Class is at least 17 while the spell lasts.
M.barkskin = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        for _, target in ipairs(plan.targets) do
            conditions.add(ctx, target, "barkskin", { source = caster.id, spell = spell.id, ac_floor = spell.ac_floor,
                ends = require("rules.spells").duration_ends(caster, require("rules.spells").rounds_of(ctx, spell)) })
        end
    end,
}

-- Heat Metal (p. 139): 2d8 Fire to the creature holding the metal (no save for the heat), then a
-- Constitution save: on a failure it has Disadvantage until the start of the caster's next turn.
-- Dropping the object and the Bonus Action re-heat wait on the core (requests-level2_a_l.md).
M.heat_metal = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        damage.apply(ctx, target, dice.parts(caster, "damage", spells.damage_parts(caster, spell, slot), 1),
            { source = caster.id, cause = "spell", spell = spell.id })
        local dc = spells.casting_of(caster, spell.id).dc
        if not saves.roll(ctx, target, "con", dc, { reason = spell.id, source = caster.id,
                spell = spell.id }).success then
            conditions.add(ctx, target, "heated", { source = caster.id, spell = spell.id,
                ends = conditions.next_turn(caster, "turn_start") })
        end
    end,
}

-- Lesser Restoration (p. 144): ends the chosen condition on the touched creature.
M.lesser_restoration = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local choice, reason = choose(spell, action.choice)
        if not choice then return nil, reason end
        local targets, why = require("rules.spells").target_list(ctx, caster, spell, action, picks(spell, slot))
        if not targets then return nil, why end
        return { targets = targets, choice = choice }
    end,
    resolve = function(ctx, _, spell, _, plan)
        conditions.remove(ctx, plan.targets[1], plan.choice, spell.id)
    end,
}

-- Levitate (p. 144): a Constitution save unless willing; the altitude and its movement wait on
-- the core (requests-level2_a_l.md).
M.levitate = {
    target = "creatures",
    plan = function(ctx, caster, spell, slot, action)
        local targets, why = require("rules.spells").target_list(ctx, caster, spell, action, picks(spell, slot))
        if not targets then return nil, why end
        return { targets = targets, willing = action.willing == true }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        for _, target in ipairs(plan.targets) do
            local saved = false
            if not plan.willing then
                saved = saves.roll(ctx, target, "con", dc, { reason = spell.id, source = caster.id,
                        spell = spell.id }).success
            end
            if not saved then
                conditions.add(ctx, target, "levitating", { source = caster.id, spell = spell.id, feet = 20,
                    concentration = caster.id })
            end
        end
    end,
}

return M
