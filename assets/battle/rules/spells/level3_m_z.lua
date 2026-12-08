-- Level 3 spell effects, M to Z, that data alone cannot express (data: data/spells/level3_m_z.lua).
-- Spells the core resolves from their data (Mass Healing Word, Spirit Guardians) need no entry here.
-- Statuses are features keyed by the status name (rules/features/HOOKS.md); spell defs follow
-- rules/spells/all.lua. Zones (Sleet Storm, Stinking Cloud, Plant Growth) go through rules/zones.lua.

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local concentration = require("rules.concentration")
local zones = require("rules.zones")
local damage = require("rules.damage")

-- Slow (p. 163): a time_slowed status. It carries no Reactions (`no_reactions`, read by the core) and
-- a -2 to Dexterity saves (the save_roll hook). Speed halving and the -2 to AC are requested hooks.
features.define("time_slowed", {
    name = "Slow", page = 163,
    save_roll = function(ctx, owner)
        if ctx.saver.id == owner.id and ctx.ability == "dex" then ctx.bonus = ctx.bonus - 2 end
    end,
})

local SPHERE_20 = { shape = "sphere", size = 20, origin = "point" }
local SPHERE_100 = { shape = "sphere", size = 100, origin = "point" }

-- A zone's area for a spell whose data has none (the spell's own area is used when it has one).
local function zone_of(spell, area)
    return setmetatable({ area = area }, { __index = spell })
end

local M = {}

-- Vampiric Touch (p. 171): one melee spell attack; on a hit the caster regains Hit Points equal to
-- half the Necrotic damage dealt. The attack again on later turns (a Magic action) waits on the core.
M.vampiric_touch = {
    target = "creatures",
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local result = spells.spell_attack(ctx, caster, plan.targets[1], spell.id, spell, slot)
        if not result or not result.damage then return end
        damage.heal(ctx, caster, result.damage.total // 2, caster.id, { spell = spell.name })
    end,
}

-- Slow (p. 163): a 40-ft Cube at a point; each creature makes a WIS save or is slowed until it succeeds
-- at the end of one of its turns. Up to six creatures: the cast's picks (`targets`), else every one inside.
M.slow = {
    target = "area",
    max_targets = 6,
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        local list = {}
        if #plan.targets > 0 then
            list = plan.targets
        else
            for _, entry in ipairs(plan.inside) do list[#list + 1] = entry.view end
        end
        local dc = spells.dc_of(ctx, caster, spell.id)
        for _, target in ipairs(list) do
            if not target.conditions.dead then
                local result = spells.spell_save(ctx, caster, target, spell.id, "wis")
                if not result.success then
                    conditions.add(ctx, target, "time_slowed", { source = caster.id, spell = spell.id,
                        concentration = caster.id, no_reactions = true,
                        save = { ability = "wis", dc = dc, at = "turn_end" } })
                end
            end
        end
    end,
}

-- Sleet Storm (p. 163): a 20-ft-radius, 40-ft-tall Cylinder at a point; Heavily Obscured, Difficult
-- Terrain. A creature that enters it, or starts its turn there, makes a DEX save or is Prone and
-- loses Concentration. No effect at the cast itself.
M.sleet_storm = {
    target = "area",
    resolve = function(ctx, caster, spell, slot, plan)
        zones.create(ctx, caster, spell, slot, plan, {
            difficult = true, heavily_obscured = true, triggers = { enter = true, turn_start = true },
            save = { ability = "dex" }, effects = { { kind = "condition", condition = "prone" } },
        })
    end,
    zone_trigger = function(ctx, _, target, _, result)
        if result ~= true and not result.success then concentration.stop(ctx, target, "sleet_storm") end
    end,
}

-- Stinking Cloud (p. 165): a 20-ft-radius Sphere at a point, Heavily Obscured. A creature that starts
-- its turn in it makes a CON save or is Poisoned until the end of that turn. The cloud's extra limit
-- (no action or Bonus Action while Poisoned this way) is requested.
M.stinking_cloud = {
    target = "area",
    area = SPHERE_20,
    resolve = function(ctx, caster, spell, slot, plan)
        zones.create(ctx, caster, zone_of(spell, SPHERE_20), slot, plan, {
            heavily_obscured = true, triggers = { turn_start = true }, save = { ability = "con" },
        })
    end,
    -- Poisoned runs to the end of the turn it was made on (conditions.this_turn), so it is set here.
    zone_trigger = function(ctx, rec, target, _, result)
        if result ~= true and not result.success then
            conditions.add(ctx, target, "poisoned", { source = rec.holder.id, spell = "stinking_cloud",
                ends = conditions.this_turn(target, "turn_end") })
        end
    end,
}

-- Wind Wall (p. 174): a 50-ft Line at a point, aimed by `toward` (one 5-ft row here; its 1-ft thickness
-- rounds up). Each creature in it makes a STR save when the wall appears: 4d8 Bludgeoning, half on a
-- success. The wall itself (deflected missiles, gas) is requested.
M.wind_wall = {
    target = "area",
    area = { shape = "line", size = 50, width = 5, origin = "point" },
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        local parts = spells.damage_parts(caster, spell, slot)
        local rolled = spells.roll_damage(ctx, caster, spell.id, spell, slot, parts, 1)
        for _, entry in ipairs(plan.inside) do
            if not entry.view.conditions.dead then
                spells.save_against(ctx, caster, entry.view, spell.id, spell, rolled, entry.cover, plan)
            end
        end
    end,
}

-- Revivify (p. 159): touch a creature that died within the last minute (10 rounds); it returns with 1
-- Hit Point. The death round is read from the dead record (`died_round`); a death the core did not record
-- is refused.
M.revivify = {
    plan = function(ctx, caster, spell, _, action)
        local target = action.target and state.get(ctx, action.target)
        if not target then return nil, "unknown_target" end
        if not target.conditions.dead then return nil, "not_dead" end
        if target.info.side ~= caster.info.side then return nil, "invalid_target" end
        if require("rules.grid").distance(caster, target) > require("rules.spells").reach_of(spell, caster, ctx) then
            return nil, "out_of_range"
        end
        local died = target.conditions.dead.instances[1].died_round
        if died == nil then return nil, "death_not_recorded" end
        if state.turn().round - died > 10 then return nil, "too_long_dead" end
        return { kind = "custom", targets = { target } }
    end,
    resolve = function(ctx, caster, _, _, plan)
        require("rules.spells").revive(ctx, plan.targets[1], 1, caster.id)
    end,
}

-- Protection from Energy (p. 157): Resistance to the chosen damage type while Concentration lasts (the
-- status `resistance` list, read by the core as halving). The type list is the spell's `damage_types`.
M.protection_from_energy = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        conditions.add(ctx, plan.targets[1], "protection_from_energy", { source = caster.id, spell = spell.id,
            concentration = caster.id, resistance = { plan.damage_type } })
    end,
}

-- Plant Growth (p. 153), Overgrowth: a 100-ft Sphere at a point of difficult terrain that lasts (no
-- Concentration). The SRD cost (4 feet per foot) is modelled as the zone's Difficult Terrain (+5 feet a
-- square); the exclusion of areas and the Enrichment use are requested.
M.plant_growth = {
    target = "area",
    area = SPHERE_100,
    resolve = function(ctx, caster, spell, slot, plan)
        zones.create(ctx, caster, zone_of(spell, SPHERE_100), slot, plan,
            { difficult = true })
    end,
}

return M
