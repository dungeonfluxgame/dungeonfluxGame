-- Level 9 effect code (data: data/spells/level9.lua). Four spells need what the data cannot say:
-- Meteor Swarm (four Spheres, each creature hit once), Power Word Kill (dies at 100 Hit Points or
-- fewer), Power Word Heal (all Hit Points back, conditions end) and Mass Heal (700 Hit Points split
-- by the caster). Their defs wait on R3 (rules/spells.lua calls defs; artifacts/tmp/battle-splat/
-- requests-level9.md). Until then the core resolves Meteor Swarm as one Sphere (kind "area").

local state = require("rules.state")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local dice = require("rules.dice")
local area = require("rules.area")
local grid = require("rules.grid")
local sight = require("rules.sight")

local METEOR_POINTS = 4
local MASS_HEAL_TOTAL = 700 -- Mass Heal (p. 147): up to 700 Hit Points, divided by the caster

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

return M
