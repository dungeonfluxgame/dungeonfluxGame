-- Level 8 effect code (data: data/spells/level8.lua). Statuses are features keyed by the status
-- name (requests-F.md R2); spell defs follow rules/spells/all.lua. Lazy requires keep the core
-- modules' load order unchanged.

local features = require("rules.features")
local conditions = require("rules.conditions")

-- Holy Aura (p. 141): in the 30-ft Emanation, allies have Advantage on saving throws and attacks
-- against them have Disadvantage; a Fiend or Undead that hits one in melee must succeed on a
-- Constitution save or be Blinded until the end of its next turn. Disclosed: the caster's
-- "creatures of your choice" is approximated as the caster's allies.
features.define("holy_aura", {
    name = "Holy Aura", page = 141,
    aura = function(holder)
        local dc = require("rules.spells").casting_of(holder, "holy_aura").dc
        return { range = 30, affects = "allies",
            save_roll = function(ctx, _, _, _, subject)
                if ctx.saver == subject then ctx.advantage[#ctx.advantage + 1] = "holy_aura" end
            end,
            attack_roll = function(ctx, _, _, _, subject)
                if ctx.target == subject and ctx.attacker.info.side ~= subject.info.side then
                    ctx.disadvantage[#ctx.disadvantage + 1] = "holy_aura"
                end
            end,
            attack_hit = function(ctx, holder_view, _, rules_ctx, subject)
                if not ctx.hit or ctx.mode ~= "melee" or ctx.target ~= subject then return end
                local kind = ctx.attacker.stats.creature_type
                if kind ~= "fiend" and kind ~= "undead" then return end
                local result = require("rules.saves").roll(rules_ctx, ctx.attacker, "con", dc,
                    { reason = "holy_aura", source = holder_view.id })
                if not result.success then
                    conditions.add(rules_ctx, ctx.attacker, "blinded", { source = holder_view.id, spell = "holy_aura",
                        ends = conditions.next_turn(ctx.attacker, "turn_end") })
                end
            end,
        }
    end,
})

-- Mind Blank (p. 149): the touched creature has Immunity to Psychic damage. Disclosed: its
-- Charmed immunity needs a condition-immunity hook (requests-level8.md).
features.define("mind_blank", {
    name = "Mind Blank", page = 149,
    damage_taken = function(ctx, owner)
        if ctx.target ~= owner then return end
        for index = #ctx.parts, 1, -1 do
            if ctx.parts[index].type == "psychic" then table.remove(ctx.parts, index) end
        end
    end,
})

local M = {}

-- Antimagic Field (p. 109): a 10-ft Emanation around the caster that moves with it (Concentration,
-- 1 hour). No spell can be cast from or into it (`antimagic` zone, rules/zones.lua cast_blocked).
-- Disclosed: magic items, teleports and suppressed ongoing spells inside it are not modelled
-- (requests-level8.md item 3).
M.antimagic_field = {
    target = "area",
    resolve = function(ctx, caster, spell, slot, plan)
        require("rules.zones").create(ctx, caster, spell, slot, plan, { follows = "caster", antimagic = true, include_origin = true })
    end,
}

-- Maze (p. 148): the target is banished to a labyrinth for up to 10 minutes (Concentration). Disclosed:
-- the escape check (its turn's Study action, DC 20 Intelligence (Investigation)) is not wired, so the
-- target stays away until Concentration ends (requests-level8.md item 5).
M.maze = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        require("rules.banish").send(ctx, plan.targets[1], { spell = spell.id, source = caster.id,
            rounds = require("rules.spells").rounds_of(ctx, spell), concentration = true })
    end,
}

-- Power Word Stun (p. 154): a creature with 150 Hit Points or fewer is Stunned and repeats its
-- Constitution save at the end of each of its turns. Disclosed: the Speed 0 branch (above 150
-- Hit Points, until the start of the caster's next turn) waits on a Speed 0 condition
-- (requests-level8.md).
M.power_word_stun = {
    target = "creatures",
    resolve = function(ctx, caster, spell, _, plan)
        local target = plan.targets[1]
        if target.health.hp > 150 then return end
        local dc = require("rules.spells").casting_of(caster, spell.id).dc
        conditions.add(ctx, target, "stunned", { source = caster.id, spell = spell.id,
            save = { ability = "con", dc = dc, at = "turn_end" } })
    end,
}

-- Animal Shapes (p. 108): each willing creature in reach takes the shape of the Beast the cast gives
-- it (`forms[id]`): a Beast of Large or smaller with Challenge Rating 4 or lower. Its Temporary Hit
-- Points are the form's Hit Points (forms.lua). Disclosed: the Magic action that transforms again and
-- the Bonus Action that ends the form are not wired yet (requests-level8.md).
local function beast_form(kind)
    local monster = kind and require("data.monsters")[kind]
    if not monster or monster.creature_type ~= "beast" then return false end
    local rank = require("rules.util").SIZE_RANK
    if rank[monster.size] > rank.large then return false end
    -- Fractional Challenge Ratings (1/8, 1/4, 1/2) do not parse as numbers; all of them are 4 or lower.
    return (tonumber(monster.cr) or 0) <= 4
end

M.animal_shapes = {
    plan = function(ctx, caster, spell, _, action)
        local spells = require("rules.spells")
        local ids = action.targets or {}
        if #ids == 0 then return nil, "no_target" end
        local plan = { kind = "custom", targets = {}, forms = {} }
        for _, id in ipairs(ids) do
            if plan.forms[id] then return nil, "repeated_target" end
            local view = require("rules.state").get(ctx, id)
            local ok, reason = spells.valid_target(ctx, caster, spell, view)
            if not ok then return nil, reason end
            if view.res.form then return nil, "already_in_form" end
            local kind = action.forms and action.forms[id]
            if not beast_form(kind) then return nil, "no_beast_form" end
            plan.targets[#plan.targets + 1] = view
            plan.forms[id] = kind
        end
        return plan
    end,
    resolve = function(ctx, caster, spell, _, plan)
        local forms = require("rules.forms")
        for _, target in ipairs(plan.targets) do
            forms.assume(ctx, target, plan.forms[target.id],
                { spell = spell.id, source = caster.id, rounds = require("rules.spells").rounds_of(ctx, spell) })
        end
    end,
}

return M
