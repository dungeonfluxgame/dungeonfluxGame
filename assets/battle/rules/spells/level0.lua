-- Cantrip effects that data alone cannot express (data: data/spells/level0.lua). Statuses are
-- features keyed by the status name (requests-F.md R2); spell defs follow rules/spells/all.lua.

local features = require("rules.features")
local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local util = require("rules.util")

-- The cantrip's tier at the caster's character level: 0, then 1 at 5, 2 at 11, 3 at 17.
local function tier(caster)
    local level = caster.stats.level or 1
    return (level >= 5 and 1 or 0) + (level >= 11 and 1 or 0) + (level >= 17 and 1 or 0)
end

-- Vicious Mockery (p. 171): Disadvantage on the next attack roll before the end of its next turn.
features.define("mocked", {
    name = "Vicious Mockery", page = 171,
    attack_roll = function(ctx, owner, _, rules_ctx)
        if ctx.attacker ~= owner then return end
        ctx.disadvantage[#ctx.disadvantage + 1] = "vicious_mockery"
        conditions.remove(rules_ctx, owner, "mocked", "used")
    end,
})

-- Produce Flame (p. 156): while the flame lasts, a Magic action hurls it (a ranged spell attack,
-- 60 ft). The status offers the hurl as a feature action { kind = "feature", feature =
-- "produce_flame", target }.
local function hurl_of()
    local hurl = util.copy(require("data.spells").produce_flame)
    hurl.id, hurl.range, hurl.attack = "produce_flame", hurl.hurl.range, hurl.hurl.attack
    return hurl
end

features.define("produce_flame", {
    name = "Produce Flame", page = 156,
    offers = function(view, list, _, rules_ctx)
        if (view.res.action or 0) <= 0 or conditions.incapacitated(view) then return end
        local grid = require("rules.grid")
        for _, other in ipairs(state.all(rules_ctx)) do
            if other.info.side ~= view.info.side and not other.conditions.dead
                and grid.distance(view, other) <= hurl_of().range then
                list[#list + 1] = { kind = "feature", feature = "produce_flame", target = other.id }
            end
        end
    end,
    apply = function(view, action, _, rules_ctx)
        if (view.res.action or 0) <= 0 then return false, "no_action" end
        local target = action.target and state.get(rules_ctx, action.target)
        if not target or target.conditions.dead or target.info.side == view.info.side then
            return false, "invalid_target"
        end
        local grid = require("rules.grid")
        local hurl = hurl_of()
        if grid.distance(view, target) > hurl.range then return false, "out_of_range" end
        view.res.action = view.res.action - 1
        state.put(view, "res")
        require("rules.spells").spell_attack(rules_ctx, view, target, "produce_flame", hurl, 0)
        return true
    end,
})

local M = {}

M.produce_flame = {
    target = "self",
    options = function(_, caster, spell)
        if caster.conditions.produce_flame then return {} end
        return { { kind = "cast", spell = spell.id, level = 0, cast = "bonus_action", bonus_action = true } }
    end,
    resolve = function(ctx, caster, spell)
        conditions.remove(ctx, caster, "produce_flame", "cast_again")
        conditions.add(ctx, caster, "produce_flame", { source = caster.id, spell = spell.id,
            ends = { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + require("rules.spells").rounds_of(ctx, spell) } })
    end,
}

-- Eldritch Blast (p. 127): one beam, two at level 5, three at 11, four at 17; a separate attack
-- roll each, at one target or several.
M.eldritch_blast = {
    target = "creatures",
    count = function(caster) return 1 + tier(caster) end,
    resolve = function(ctx, caster, spell, slot, plan)
        local spells = require("rules.spells")
        for _, target in ipairs(plan.targets) do
            if not target.conditions.dead then spells.spell_attack(ctx, caster, target, spell.id, spell, slot) end
        end
    end,
}

-- Sorcerous Burst (p. 163): the chosen damage type; each 8 rolled adds another d8, at most the
-- spellcasting modifier of extra dice.
M.sorcerous_burst = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        local spells = require("rules.spells")
        local target = plan.targets[1]
        local result = spells.spell_attack_roll(ctx, caster, target, spell.id, spell)
        if not result or not result.hit then return end
        local count = (1 + tier(caster)) * (result.critical and 2 or 1)
        local faces = dice.faces(caster, "damage", count, 8)
        local limit = math.max(0, spells.casting_of(caster, spell.id).modifier)
        local extra, pending = 0, 0
        for _, face in ipairs(faces) do if face == spell.explode_on then pending = pending + 1 end end
        while pending > 0 and extra < limit do
            pending = pending - 1
            extra = extra + 1
            local face = dice.faces(caster, "damage", 1, 8)[1]
            faces[#faces + 1] = face
            if face == spell.explode_on then pending = pending + 1 end
        end
        state.emit(ctx, "spell_effect", { caster = caster.id, spell = spell.id, target = target.id, exploded = extra })
        damage.apply(ctx, target, { { type = plan.damage_type, sides = 8, faces = faces, bonus = 0,
            total = util.sum(faces) } }, { source = caster.id, critical = result.critical, cause = "spell",
            spell = spell.id })
    end,
}

-- True Strike (p. 171): one attack with a weapon the caster holds, using the spellcasting ability;
-- Radiant or the weapon's type; extra Radiant dice from level 5. action: { weapon = attack id,
-- target, damage_type = "radiant" (optional), mode = "melee" | "ranged" (optional) }.
M.true_strike = {
    target = "creatures",
    plan = function(ctx, caster, spell, _, action)
        local entry = nil
        for _, attack in ipairs(caster.stats.attacks) do
            if attack.weapon and attack.id == action.weapon then entry = attack end
        end
        if not entry then return nil, "no_weapon" end
        local target = action.target and state.get(ctx, action.target)
        if not target then return nil, "unknown_target" end
        local mode = action.mode or (entry.melee and "melee" or "ranged")
        local ok, reason = require("rules.attack").check(ctx, caster, entry, target, mode)
        if not ok then return nil, reason end
        return { kind = "custom", targets = { target }, entry = entry, mode = mode, damage_type = action.damage_type }
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local casting = require("rules.spells").casting_of(caster, spell.id)
        local entry = util.copy(plan.entry)
        local ability_mod = util.modifier(caster.stats.abilities[entry.ability or "str"])
        entry.to_hit = entry.to_hit - ability_mod + casting.modifier
        entry.damage[1].bonus = (entry.damage[1].bonus or 0) - ability_mod + casting.modifier
        if plan.damage_type == "radiant" then entry.damage[1].type = "radiant" end
        local level = caster.stats.level or 1
        for _, step in ipairs(spell.extra_damage) do
            if level >= step[1] then entry.extra = { dice = { step[2], step[3] }, bonus = 0, type = spell.extra_type } end
        end
        if entry.extra then entry.damage[#entry.damage + 1] = entry.extra end
        entry.extra = nil
        require("rules.attack").weapon_attack(ctx, caster, plan.targets[1], entry, { mode = plan.mode, mastery = false })
    end,
}

return M
