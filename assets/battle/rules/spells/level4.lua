-- Level 4 effect code that data alone cannot express (data: data/spells/level4.lua). Statuses are
-- features keyed by the status name (requests-F.md R2); spell defs follow rules/spells/all.lua.
-- Waiting on the core (requests in artifacts/tmp/battle-splat/requests-level4.md): Aura of Life (an aura
-- carried by a status), Control Water (its effects on each Magic action) and Giant Insect (its stat block
-- is in data, its summon effect is not yet). Until then those are refused. Faithful Hound is live except
-- its Magic-action move (requests-level4 R6).

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local util = require("rules.util")

-- Death Ward (p. 122): the first drop to 0 Hit Points instead drops the target to 1, and the ward ends.
features.define("death_ward", {
    name = "Death Ward", page = 122,
    reduced_to_zero = function(ctx, owner, _, rules_ctx)
        if ctx.target.id ~= owner.id then return end
        ctx.hp_after = 1
        ctx.kept_up_by = owner.id
        conditions.remove(rules_ctx, owner, "death_ward", "used")
    end,
})

-- Stoneskin (p. 165): Resistance to Bludgeoning, Piercing and Slashing damage.
features.define("stoneskin", {
    name = "Stoneskin", page = 165,
    damage_taken = function(ctx, owner)
        if ctx.target.id ~= owner.id then return end
        for _, damage_type in ipairs({ "bludgeoning", "piercing", "slashing" }) do
            ctx.resist[#ctx.resist + 1] = damage_type
        end
    end,
})

-- Fire Shield (p. 132): the warm shield (fire) resists Cold and burns a melee attacker; the chill
-- shield (cold) resists Fire and chills it. The chosen type is the cast's damage_type.
local OPPOSITE = { fire = "cold", cold = "fire" }
features.define("fire_shield", {
    name = "Fire Shield", page = 132,
    damage_taken = function(ctx, owner)
        local entry = owner.conditions.fire_shield
        if ctx.target.id ~= owner.id or not entry then return end
        ctx.resist[#ctx.resist + 1] = OPPOSITE[entry.instances[1].damage_type]
    end,
    attack_hit = function(ctx, owner, _, rules_ctx)
        local entry = owner.conditions.fire_shield
        if ctx.target.id ~= owner.id or ctx.mode ~= "melee" or not ctx.hit or not entry then return end
        local kind = entry.instances[1].damage_type
        local attacker_id = ctx.attacker.id
        ctx.after_damage[#ctx.after_damage + 1] = function()
            local attacker = state.get(rules_ctx, attacker_id)
            if attacker.conditions.dead then return end
            local faces = dice.faces(owner, "damage", 2, 8)
            damage.apply(rules_ctx, attacker, { { type = kind, sides = 8, faces = faces, bonus = 0,
                total = util.sum(faces) } }, { source = owner.id, cause = "spell", spell = "fire_shield" })
        end
    end,
})

-- Phantasmal Killer (p. 152): Disadvantage on the target's ability checks and attack rolls while
-- the spell lasts.
features.define("phantasmal_killer", {
    name = "Phantasmal Killer", page = 152,
    attack_roll = function(ctx, owner)
        if ctx.attacker.id ~= owner.id then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "phantasmal_killer"
    end,
    check_roll = function(ctx, owner)
        if ctx.checker.id ~= owner.id then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "phantasmal_killer"
    end,
})

-- Vitriolic Sphere (p. 172): a target that failed its save takes 5d4 Acid at the end of its next turn.
features.define("vitriolic_sphere", {
    name = "Vitriolic Sphere", page = 172,
    turn_end = function(me, _, rules_ctx)
        local entry = me.conditions.vitriolic_sphere
        if not entry or me.conditions.dead then return end
        local source = entry.instances[1].source
        local faces = dice.faces(me, "damage", 5, 4)
        conditions.remove(rules_ctx, me, "vitriolic_sphere", "burst")
        damage.apply(rules_ctx, me, { { type = "acid", sides = 4, faces = faces, bonus = 0,
            total = util.sum(faces) } }, { source = source, cause = "spell", spell = "vitriolic_sphere" })
    end,
})

local M = {}

-- Wall of Fire (p. 172): the 60-ft wall is a Line from the point toward the aim (rules/area.lua); the
-- ringed wall is not modelled. Each creature in it makes a Dexterity save when the wall appears
-- (5d8 Fire, half on a success); then creatures that enter it or end their turn in it take the
-- damage again, with no save (the zone of rules/zones.lua).
local WALL_AREA = { shape = "line", size = 60, origin = "point", width = 5 }
M.wall_of_fire = {
    target = "area",
    area = WALL_AREA,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local zones = require("rules.zones")
        local parts = spells.damage_parts(caster, spell, slot)
        local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, parts, 1)
        local like = setmetatable({ save = { ability = "dex", half = true } }, { __index = spell })
        for _, entry in ipairs(plan.inside) do
            spells.save_against(ctx, caster, entry.view, spell.id, like, rolled, nil, plan)
        end
        local zone_spell = setmetatable({ area = WALL_AREA }, { __index = spell })
        zones.create(ctx, caster, zone_spell, slot, plan, { triggers = { enter = true, turn_end = true },
            parts = parts, affects = "all" })
    end,
}

-- Guardian of Faith (p. 137): a Large guardian at a point within 30 ft. Each enemy that moves into or
-- starts its turn in the 10-ft Sphere makes a Dexterity save, 20 Radiant or half on a success (the zone
-- of rules/zones.lua). The guardian vanishes once it has dealt 60 damage (zone_trigger below).
local GUARDIAN_AREA = { shape = "sphere", size = 10, origin = "point" }
M.guardian_of_faith = {
    target = "area",
    area = GUARDIAN_AREA,
    resolve = function(ctx, caster, spell, slot, plan)
        local zones = require("rules.zones")
        local zone_spell = setmetatable({ area = GUARDIAN_AREA }, { __index = spell })
        zones.create(ctx, caster, zone_spell, slot, plan, { triggers = { enter = true, turn_start = true },
            save = { ability = "dex", half = true }, parts = { { dice = { 0, 4 }, bonus = 20, type = "radiant" } } })
    end,
    zone_trigger = function(ctx, rec, _, _, result)
        local instance = rec.instance
        instance.dealt = (instance.dealt or 0) + ((result and result.damage and result.damage.total) or 0)
        state.put(rec.holder, "conditions")
        if instance.dealt >= 60 then conditions.remove(ctx, rec.holder, rec.name, "burst") end
    end,
}

-- The Challenge Rating of a stat block ("1/8", "0", "2"): a number.
local function cr_value(cr)
    local top, bottom = tostring(cr):match("^(%d+)/(%d+)$")
    if top then return tonumber(top) / tonumber(bottom) end
    return tonumber(cr) or 0
end

-- Polymorph (p. 153): a Wisdom save; on a failure the target takes the Beast form the caster chose (the
-- cast's `form`: a Beast stat block whose Challenge Rating is no higher than the target's), for as long
-- as Concentration lasts (rules/forms.lua).
M.polymorph = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local spells = require("rules.spells")
        local target = action.target and state.get(ctx, action.target)
        local ok, reason = spells.valid_target(ctx, caster, spell, target)
        if not ok then return nil, reason end
        if target.res.form then return nil, "already_in_form" end
        if require("rules.grid").distance(caster, target) > spells.reach_of(spell, caster, ctx) then
            return nil, "out_of_range"
        end
        local beast = require("data.monsters")[action.form]
        if not beast or beast.creature_type ~= "beast" then return nil, "not_a_beast" end
        local limit = target.stats.cr and cr_value(target.stats.cr) or target.stats.level
        if cr_value(beast.cr) > limit then return nil, "cr_too_high" end
        return { kind = "custom", targets = { target }, form = action.form }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local result = spells.spell_save(ctx, caster, target, spell.id, "wis", {})
        if result.success then return end
        require("rules.forms").assume(ctx, target, plan.form, { spell = spell.id, source = caster.id,
            concentration = caster.id, rounds = require("rules.spells").rounds_of(ctx, spell) })
    end,
}

-- Faithful Hound (p. 129): a phantom watchdog, the token `phantom_hound` (data/monsters/summons.lua), on an
-- unoccupied square within 30 ft. The caster holds the status `faithful_hound` (one instance per hound) so
-- that its turn-start hook runs: at the start of each of the caster's turns the hound bites one enemy within
-- 5 ft, a Dexterity save or 4d8 Force on a failure. Disclosed: the enemy is the first in battle order (no
-- choice is asked at turn start); the square the caster can see is not checked; the Magic-action move of the
-- hound waits on the core (requests-level4 R6: a token command makes a spell attack, not a move).
-- The hound is dismissed when it is more than 300 ft from the caster (the SRD's "more than 300 feet apart").
local HOUND = "faithful_hound"
local HOUND_BITE_FT = 5
local HOUND_LEASH_FT = 300

-- The hound's bite: the first living enemy within 5 ft (battle order) makes a Dexterity save; a failure
-- takes 4d8 Force. The spell's own data gives the damage; no upcast.
local function hound_bite(ctx, caster, hound)
    local spells = require("rules.spells")
    local grid = require("rules.grid")
    local spell = require("data.spells").faithful_hound
    for _, view in ipairs(state.all(ctx)) do
        if view.info.side ~= caster.info.side and not view.conditions.dead and not view.info.token
            and grid.distance_between(hound.pos.col, hound.pos.row, 1, view.pos.col, view.pos.row,
                grid.width(view.info.size)) <= HOUND_BITE_FT then
            local result = spells.spell_save(ctx, caster, view, HOUND, "dex", {})
            if not result.success then
                spells.deal(ctx, caster, view, HOUND, spells.damage_parts(caster, spell, spell.level),
                    { slot = spell.level })
            end
            return
        end
    end
end

features.define(HOUND, {
    name = "Faithful Hound", page = 129,
    turn_start = function(me, entry, rules_ctx)
        local summons = require("rules.summons")
        local grid = require("rules.grid")
        for _, instance in ipairs({ table.unpack(entry.instances) }) do
            local hound = state.get(rules_ctx, instance.hound)
            local gone = hound.conditions.dead or not hound.conditions[summons.STATUS]
            if not gone and grid.distance(me, hound) > HOUND_LEASH_FT then
                summons.dismiss(rules_ctx, hound, "too_far")
                gone = true
            end
            if gone then
                conditions.remove(rules_ctx, me, HOUND, "hound_gone", function(i) return i.hound == instance.hound end)
            else
                hound_bite(rules_ctx, me, hound)
            end
        end
    end,
})

local function hound_plan(ctx, caster, spell, _, action)
    local spells = require("rules.spells")
    local grid = require("rules.grid")
    if not action.point then return nil, "no_point" end
    local point = action.point
    if grid.distance_between(caster.pos.col, caster.pos.row, grid.width(caster.info.size),
        point.col, point.row, 1) > spells.reach_of(spell, caster, ctx) then
        return nil, "out_of_range"
    end
    local occupants = grid.occupants(caster, state.all(ctx))
    if not grid.space_open(ctx, point.col, point.row, 1) or grid.occupied(point.col, point.row, 1, occupants) then
        return nil, "occupied"
    end
    return { kind = "custom", targets = {}, point = { col = point.col, row = point.row } }
end

M.faithful_hound = {
    target = "point",
    plan = hound_plan,
    -- The cast's own choices: a free square beside the caster (a guard), then beside each foe within range.
    options = function(ctx, caster, spell, slot)
        local out = {}
        local nearest = nil
        for _, other in ipairs(state.all(ctx)) do
            if other.info.side ~= caster.info.side and not other.conditions.dead and not other.info.token
                and (nearest == nil or require("rules.grid").distance(caster, other) < require("rules.grid").distance(caster, nearest)) then
                nearest = other
            end
        end
        local function step(from, to) return from + (to > from and 1 or (to < from and -1 or 0)) end
        local aim = nearest and { col = step(caster.pos.col, nearest.pos.col), row = step(caster.pos.row, nearest.pos.row) }
            or caster.pos
        local near, row_near = require("rules.summons").free_square(ctx, aim.col, aim.row, 1, {})
        if near then
            local action = { kind = "cast", spell = spell.id, level = slot, cast = spell.cast,
                point = { col = near, row = row_near } }
            if hound_plan(ctx, caster, spell, slot, action) then out[#out + 1] = action end
        end
        for _, other in ipairs(state.all(ctx)) do
            if other.info.side ~= caster.info.side and not other.conditions.dead and not other.info.token then
                local col, row = require("rules.summons").free_square(ctx, other.pos.col, other.pos.row, 1, {})
                local action = { kind = "cast", spell = spell.id, level = slot, cast = spell.cast,
                    point = col and { col = col, row = row } or nil }
                if col and hound_plan(ctx, caster, spell, slot, action) then out[#out + 1] = action end
            end
        end
        return out
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local summons = require("rules.summons")
        local spells = require("rules.spells")
        local rounds = spells.rounds_of(ctx, spell)
        local made = summons.create(ctx, caster, { kind = "phantom_hound", count = 1, at = plan.point,
            spell = spell.id, slot = slot, rounds = rounds })
        conditions.add(ctx, caster, HOUND, { source = caster.id, spell = spell.id, hound = made[1],
            ends = spells.duration_ends(caster, rounds) })
    end,
}

-- Control Water (p. 119) and Giant Insect (p. 135) wait on the core (requests-level4 R5, R6). Until their
-- effects land, a cast in range is refused with nothing spent, rather than resolving as the data's partial
-- effect. Range is checked first, as the spell's own reach.
local function waiting_on_core(ctx, caster, spell, _, action)
    local spells = require("rules.spells")
    local grid = require("rules.grid")
    if not action.point then return nil, "no_point" end
    local distance = grid.distance_between(caster.pos.col, caster.pos.row, grid.width(caster.info.size),
        action.point.col, action.point.row, 1)
    if distance > spells.reach_of(spell, caster, ctx) then return nil, "out_of_range" end
    return nil, "waiting_on_core"
end
-- The plan refuses every cast, so resolve is never reached; it is required of every def.
local function never_resolves(id)
    return function() error(id .. " has no effect code yet: its plan refuses every cast") end
end
M.control_water = { target = "point", plan = waiting_on_core, resolve = never_resolves("control_water") }
M.giant_insect = { target = "point", plan = waiting_on_core, resolve = never_resolves("giant_insect") }

return M
