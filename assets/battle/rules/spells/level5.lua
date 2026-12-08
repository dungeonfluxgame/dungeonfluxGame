-- Level 5 spell effects the engine cannot run from data (data: data/spells/level5.lua). Area spells
-- with a save run through the core's area kind (rules/area.lua). The defs below are the custom
-- kind (rules/spells.lua custom_plan); the tests of the spells without a def print PENDING
-- (requests-level5.md names the missing piece for each).

local dice = require("rules.dice")
local damage = require("rules.damage")
local conditions = require("rules.conditions")
local grid = require("rules.grid")
local state = require("rules.state")
local util = require("rules.util")
local features = require("rules.features")
local zones = require("rules.zones")
local area = require("rules.area")

local M = {}

-- Creature types Dispel Evil and Good turns away (p. 124).
local DISPELLED_TYPES = { "celestial", "elemental", "fey", "fiend", "undead" }

-- Wall of Stone (p. 173): each 10-ft panel is 6 inches thick, so 30 x 6 = 180 Hit Points; AC 15;
-- immune to Poison and Psychic damage.
local STONE_PANEL = { hp = 180, ac = 15, squares_per = 2, immune = { "poison", "psychic" } }

-- Greater Restoration (p. 137): the removals the cast may name here. The other options (exhaustion,
-- a curse, a reduced ability score or Hit Point maximum) wait on requests-level5.md R16.
local RESTORATIONS = { "charmed", "petrified" }

-- Telekinesis (p. 167): a failed Strength save moves the creature 30 ft away from the caster and
-- Restrains it. The later Magic actions that move it again are not modelled (requests-level5.md R16).
local TELEKINESIS_ON_FAIL = {
    { kind = "push", ft = 30 },
    { kind = "condition", condition = "restrained" },
}

-- Mass Cure Wounds (p. 147): up to six creatures chosen in a 30-ft Sphere each regain 5d8 plus the
-- spellcasting ability modifier; +1d8 for each spell slot level above 5. The core's area branch
-- (target = "area") plans the Sphere and passes the chosen creatures as plan.targets.
M.mass_cure_wounds = {
    target = "area",
    area = { shape = "sphere", size = 30, origin = "point" },
    max_targets = 6,
    resolve = function(ctx, caster, spell, slot, plan)
        local casting = require("rules.spells").casting_of(caster, spell.id)
        local count = 5 + spell.upcast.dice * math.max(0, slot - spell.level)
        for _, target in ipairs(plan.targets) do
            local faces = dice.faces(caster, "heal", count, 8)
            local amount = require("rules.util").sum(faces) + casting.modifier
            -- Disciple of Life (Life Domain, p. 40): +2 + the slot's level.
            local disciple = caster.stats.features.disciple_of_life and 2 + slot or 0
            damage.heal(ctx, target, math.max(0, amount + disciple), caster.id,
                { spell = spell.name, faces = faces, modifier = casting.modifier, disciple_of_life = disciple })
        end
    end,
}

-- Greater Restoration (p. 137): a touched ally (5 ft, self included) ends one of RESTORATIONS.
M.greater_restoration = {
    plan = function(ctx, caster, spell, slot, action)
        if not util.contains(RESTORATIONS, action.choice) then return nil, "no_choice" end
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead then return nil, "invalid_target" end
        if target.info.side ~= caster.info.side then return nil, "not_an_ally" end
        if grid.distance(caster, target) > 5 then return nil, "out_of_range" end
        return { targets = { target }, choice = action.choice }
    end,
    resolve = function(ctx, _, spell, _, plan)
        conditions.remove(ctx, plan.targets[1], plan.choice, spell.id)
    end,
}

-- Telekinesis (p. 167): a creature in reach (60 ft, as the data) makes a Strength save; a failed
-- save pushes it 30 ft and Restrains it. A Gargantuan creature cannot be moved. The core's
-- valid_target checks the range and the sight; the data has no `allies`, so only foes are named.
M.telekinesis = {
    plan = function(ctx, caster, spell, slot, action)
        local target = action.target and state.get(ctx, action.target)
        local ok, reason = require("rules.spells").valid_target(ctx, caster, spell, target)
        if not ok then return nil, reason end
        if target.info.size == "gargantuan" then return nil, "too_large" end
        return { targets = { target } }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local result = spells.spell_save(ctx, caster, target, spell.id, "str")
        if not result.success then spells.apply_effects(ctx, caster, target, spell.id, TELEKINESIS_ON_FAIL, plan) end
    end,
}

-- Dispel Evil and Good (p. 124): while it lasts, the creature types above have Disadvantage on attack
-- rolls against the caster. Dismissal (a Magic action on this status) is not modelled (requests-level5.md R11).
features.define("dispel_evil_and_good", {
    name = "Dispel Evil and Good", page = 124,
    attack_roll = function(ctx, owner)
        if ctx.target ~= owner or not util.contains(DISPELLED_TYPES, ctx.attacker.stats.creature_type) then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "dispel_evil_and_good"
    end,
})

M.dispel_evil_and_good = {
    target = "self",
    resolve = function(ctx, caster, spell)
        conditions.add(ctx, caster, "dispel_evil_and_good", { source = caster.id, spell = spell.id,
            concentration = caster.id })
    end,
}

-- A cast point for a spell token (Arcane Hand, Conjure Elemental): within the spell's reach and an open
-- square no creature occupies (the token occupies no space itself).
local function token_point(ctx, caster, spell, action)
    local point = action.point
    if type(point) ~= "table" or math.type(point.col) ~= "integer" or math.type(point.row) ~= "integer" then
        return nil, "no_point"
    end
    local ok, reason = area.point_in_range(ctx, caster, point, require("rules.spells").reach_of(spell, caster, ctx))
    if not ok then return nil, reason end
    if not grid.space_open(ctx, point.col, point.row, 1)
        or grid.occupied(point.col, point.row, 1, grid.occupants(caster, state.all(ctx))) then
        return nil, "occupied"
    end
    return { point = { col = point.col, row = point.row } }
end

-- Arcane Hand (p. 110): a Large hand in an unoccupied space within range. The hand is a targetable
-- token (data/monsters/summons.lua: AC 20, Hit Points equal to the caster's maximum); a Bonus Action
-- command makes its Clenched Fist (the core's token command). The other three hand options and the
-- strike at the cast are not modelled (requests-level5.md R17, R22); the hand's destruction ending the
-- spell waits on R19.
M.arcane_hand = {
    target = "point",
    plan = function(ctx, caster, spell, _, action) return token_point(ctx, caster, spell, action) end,
    resolve = function(ctx, caster, spell, slot, plan)
        require("rules.summons").create(ctx, caster, { kind = "arcane_hand", at = plan.point, spell = spell.id,
            slot = slot, concentration = true })
    end,
}

-- Conjure Elemental (p. 118): a Large, intangible spirit of the chosen element in an unoccupied space
-- within range. It acts only through its trigger: a creature that enters its 5-ft Emanation makes a
-- DEX save, 8d8 of the element (1d8 more per slot level above 5) or Restrained. The spirit takes no
-- command (`token.cost = "none"` in the data). Not modelled (requests-level5.md R21): a creature that
-- starts its turn in the Emanation, the one-creature-at-a-time limit, the Restrained creature's repeat
-- save at the start of its turns, and the caster's choice to force the save.
M.conjure_elemental = {
    target = "point",
    plan = function(ctx, caster, spell, _, action)
        if not util.contains(spell.damage_types, action.damage_type) then
            return nil, "bad_element"
        end
        local plan, reason = token_point(ctx, caster, spell, action)
        if not plan then return nil, reason end
        plan.damage_type = action.damage_type
        return plan
    end,
    resolve = function(ctx, caster, spell, slot, plan)
        local made = require("rules.summons").create(ctx, caster, { kind = "elemental_spirit", at = plan.point,
            spell = spell.id, slot = slot, concentration = true, damage_type = plan.damage_type })
        if not made[1] then return end
        local spirit = state.get(ctx, made[1])
        local template = area.template(ctx, { shape = "emanation", size = 5, source = spirit })
        local with_area = setmetatable({ area = { shape = "emanation", size = 5, origin = "self" } }, { __index = spell })
        zones.create(ctx, caster, with_area, slot, { area = template }, {
            triggers = { enter = true },
            save = { ability = "dex" },
            parts = { { dice = { 8 + math.max(0, slot - spell.level), 8 }, type = plan.damage_type } },
            effects = { { kind = "condition", condition = "restrained" } },
        })
    end,
}

-- Mislead (p. 150): the caster gains Invisible (from this status) when cast. The Invisible ends right after
-- the caster's own attack roll, or once a spell it cast resolves. The illusory double's move (a Magic
-- action) waits on requests-level5.md R17.
local function end_mislead_invisibility(rules_ctx, owner)
    conditions.remove(rules_ctx, owner, "invisible", "mislead", function(i) return i.source == "mislead" end)
end

features.define("mislead", {
    name = "Mislead", page = 150,
    attack_roll = function(ctx, owner, _, rules_ctx)
        if ctx.attacker ~= owner then return end
        end_mislead_invisibility(rules_ctx, owner)
    end,
    spell_resolved = function(ctx, owner, _, rules_ctx)
        if ctx.spell == "mislead" then return end
        end_mislead_invisibility(rules_ctx, owner)
    end,
})

M.mislead = {
    target = "self",
    resolve = function(ctx, caster, spell, slot)
        conditions.add(ctx, caster, "mislead", { source = caster.id, spell = spell.id, concentration = caster.id })
        conditions.add(ctx, caster, "invisible", { source = "mislead", spell = spell.id, concentration = caster.id })
        require("rules.summons").create(ctx, caster, { kind = "illusory_double", spell = spell.id, slot = slot,
            concentration = true })
    end,
}

-- Wall of Stone (p. 173): a 100-ft wall of ten 10-ft panels (the data's line) that blocks movement. Each panel
-- has Hit Points and breaks into a gap at 0. Its AC and the enclosed-creature Reaction are not modelled.
M.wall_of_stone = {
    target = "area",
    resolve = function(ctx, caster, spell, slot, plan)
        zones.create(ctx, caster, spell, slot, plan, { blocks = true, panel = STONE_PANEL })
    end,
}

return M
