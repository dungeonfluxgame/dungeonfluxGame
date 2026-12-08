-- Damage, healing, Temporary Hit Points and dropping to 0 Hit Points (SRD 5.2.1 pp. 16-18).

local util = require("rules.util")
local state = require("rules.state")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local features = require("rules.features")

local M = {}

-- How a creature's defenses treat one damage type: "immune", "resistant", "vulnerable",
-- "resistant_vulnerable" (both apply) or "normal".
function M.defense(view, damage_type)
    local d = view.stats.defenses or {}
    if util.contains(d.immunities, damage_type) then return "immune" end
    local resistant = util.contains(d.resistances, damage_type) or view.conditions.petrified ~= nil
    local vulnerable = util.contains(d.vulnerabilities, damage_type)
    if resistant and vulnerable then return "resistant_vulnerable" end
    if resistant then return "resistant" end
    if vulnerable then return "vulnerable" end
    return "normal"
end

-- Apply defenses to one amount (p. 17 "Order of Application": Resistance second, Vulnerability
-- third; Immunity means no damage). `extra_resist` lists types a feature resists now (Rage).
function M.defended(view, damage_type, amount, extra_resist, ignore_resistance)
    local defense = M.defense(view, damage_type)
    if extra_resist and util.contains(extra_resist, damage_type) then
        if defense == "normal" then defense = "resistant" elseif defense == "vulnerable" then defense = "resistant_vulnerable" end
    end
    -- The source's damage of this type ignores Resistance (Elemental Adept, Overcome Defenses).
    if ignore_resistance and util.contains(ignore_resistance, damage_type) then
        if defense == "resistant" then defense = "normal" elseif defense == "resistant_vulnerable" then defense = "vulnerable" end
    end
    if defense == "immune" then return 0, defense end
    if defense == "resistant" or defense == "resistant_vulnerable" then amount = amount // 2 end
    if defense == "vulnerable" or defense == "resistant_vulnerable" then amount = amount * 2 end
    return amount, defense
end

-- Damage types the creature resists through its statuses: every status instance may carry
-- `resistance = { damage type, ... }` (Protection from Energy, p. 157), sorted and listed once.
function M.status_resistance(view)
    local seen, out = {}, {}
    for _, status in pairs(view.conditions or {}) do
        for _, instance in ipairs(type(status) == "table" and status.instances or {}) do
            for _, damage_type in ipairs(instance.resistance or {}) do
                if not seen[damage_type] then seen[damage_type] = true; out[#out + 1] = damage_type end
            end
        end
    end
    table.sort(out)
    return out
end

-- The first `resisting` instance that reduces damage of `damage_type` by a die (Resistance, p. 158).
local function reducing_ward(view, damage_type)
    local resisting = view.conditions.resisting
    for _, instance in ipairs(resisting and resisting.instances or {}) do
        if instance.reduce and instance.damage_type == damage_type then return instance end
    end
    return nil
end

-- The creature dies (p. 17).
function M.die(ctx, view, reason)
    if view.conditions.dead then return end
    view.health.hp = 0
    state.put(view, "health")
    -- The round of death: "within a minute" revivals (Revivify) read it.
    local turn = state.turn()
    view.conditions.dead = { source = reason, instances = { { source = reason, died_round = turn and turn.round or 0 } } }
    state.put(view, "conditions")
    if not view.conditions.unconscious then
        conditions.add(ctx, view, "unconscious", { source = reason, quiet = true })
    end
    require("rules.concentration").stop(ctx, view, "died")
    conditions.source_ended(ctx, view.id, "dead")
    require("rules.attack").detach(ctx, view, "died")
    state.emit(ctx, "died", { who = view.id, reason = reason })
end

local function fall_unconscious(ctx, view, source)
    if not view.conditions.unconscious then
        conditions.add(ctx, view, "unconscious", { source = source })
    end
    state.emit(ctx, "dropped", { who = view.id, items = "held", reason = "unconscious" })
end

-- Grant Temporary Hit Points (p. 18): they don't stack; the larger amount is kept.
function M.grant_temp(ctx, view, amount, source)
    local before = view.health.temp or 0
    local after = math.max(before, amount)
    view.health.temp = after
    state.put(view, "health")
    state.emit(ctx, "temp_hp", { who = view.id, source = source, offered = amount, before = before, after = after,
        kept = after == before and before > 0 and amount <= before and "old" or "new" })
    return after
end

-- Restore Hit Points (p. 17). A creature at 0 regains consciousness; death saves reset (p. 17).
function M.heal(ctx, view, amount, source, detail)
    if view.conditions.dead then
        state.emit(ctx, "heal_refused", { who = view.id, source = source, reason = "dead" })
        return 0
    end
    if conditions.any_instance(view, "no_healing") then
        state.emit(ctx, "heal_refused", { who = view.id, source = source, reason = "no_healing" })
        return 0
    end
    local before = view.health.hp
    local after = math.min(view.health.max, before + amount)
    view.health.hp = after
    state.put(view, "health")
    local event = { who = view.id, source = source, amount = amount, hp_before = before, hp_after = after }
    for key, value in pairs(detail or {}) do event[key] = value end
    state.emit(ctx, "healed", event)
    if before == 0 and after > 0 then
        view.death = { successes = 0, failures = 0, stable = false }
        state.put(view, "death")
        conditions.remove(ctx, view, "unconscious", "healed")
        conditions.remove(ctx, view, "stable", "healed")
        conditions.remove(ctx, view, "knocked_out", "healed")
    end
    return after - before
end

-- Reduce the Hit Point maximum (Life Drain). At 0 the creature dies (p. 17).
function M.reduce_max(ctx, view, amount, source)
    local before = view.health.max
    view.health.max = math.max(0, before - amount)
    view.health.hp = math.min(view.health.hp, view.health.max)
    state.put(view, "health")
    state.emit(ctx, "max_hp_reduced", { who = view.id, source = source, amount = amount, max_before = before,
        max_after = view.health.max })
    if view.health.max == 0 then M.die(ctx, view, "max_hp_zero") end
end

-- Undead Fortitude (zombie): CON save DC 5 + damage taken, unless Radiant or a Critical Hit.
local function undead_fortitude(ctx, view, trait, taken, critical, types)
    if critical then return false, "critical" end
    for _, damage_type in ipairs(types) do
        if util.contains(trait.except_types, damage_type) then return false, damage_type end
    end
    local saves = require("rules.saves")
    local result = saves.roll(ctx, view, "con", trait.dc_base + taken, { reason = "undead_fortitude" })
    return result.success, nil
end

-- How a part's defense is shown in the damage event.
local SHOWN_DEFENSE = { immune = "immune", resistant = "resisted", vulnerable = "vulnerable",
    resistant_vulnerable = "resisted_vulnerable" }

-- Apply rolled damage parts { { type, total, faces, sides, bonus } } to `target`. The event lists
-- each part as { dice = "2d6", faces, bonus, total (before defenses), type, doubled (Critical
-- Hit dice), defense = "resisted" | "vulnerable" | "immune" | "resisted_vulnerable" | nil, taken }.
-- opts: { source = attacker id, critical, melee, knockout, cause = "attack" | "spell" | ...,
-- attack_roll = true when an attack roll that hit dealt it (weapon or spell) }.
-- Returns the damage event payload.
function M.apply(ctx, target, parts, opts)
    opts = opts or {}
    local event = { target = target.id, source = opts.source, cause = opts.cause, critical = opts.critical or false,
        parts = {}, hp_before = target.health.hp, temp_before = target.health.temp or 0, max = target.health.max }
    local total, before = 0, 0
    local dealt_types = {}
    -- Hook damage_taken (rules/features/HOOKS.md): parts and extra resisted types before defenses.
    local source_view = opts.source and require("rules.state").get(ctx, opts.source) or nil
    local hooked = {}
    for index, part in ipairs(parts) do
        hooked[index] = {}
        for key, value in pairs(part) do hooked[index][key] = value end
    end
    local taken = features.run("damage_taken", ctx, { target = target, source = source_view, parts = hooked,
        resist = M.status_resistance(target), critical = opts.critical or false, melee = opts.melee or false, cause = opts.cause,
        attack_roll = opts.attack_roll or false, spell = opts.spell, notes = {}, ignore_resistance = {} },
        { target, source_view }, { target })
    parts = taken.parts
    event.notes = #taken.notes > 0 and taken.notes or nil
    for _, part in ipairs(parts) do
        local amount, defense = M.defended(target, part.type, part.total, taken.resist, taken.ignore_resistance)
        local faces = part.faces or {}
        event.parts[#event.parts + 1] = {
            dice = #faces > 0 and (#faces .. "d" .. part.sides) or nil, faces = faces, bonus = part.bonus or 0,
            total = part.total, type = part.type, doubled = (opts.critical and #faces > 0) or false,
            halved = part.halved, defense = SHOWN_DEFENSE[defense], taken = amount,
        }
        before = before + part.total
        total = total + amount
        if amount > 0 then dealt_types[#dealt_types + 1] = part.type end
    end
    event.before_defenses = before
    -- Resistance (p. 158): damage of the chosen type is reduced by its die, once per turn.
    local now = state.turn() and (state.turn().round .. ":" .. state.turn().index) or "setup"
    if not target.conditions.dead then
        for _, shown in ipairs(event.parts) do
            local ward = reducing_ward(target, shown.type)
            if ward and shown.taken > 0 and ward.used ~= now then
                local face = dice.faces(target, "resistance", ward.reduce[1], ward.reduce[2])[1]
                local reduced = math.min(face, shown.taken)
                shown.taken = shown.taken - reduced
                shown.reduced = reduced
                total = total - reduced
                ward.used = now
                state.put(target, "conditions")
                event.resistance_spell = { faces = { face }, reduced = reduced, type = ward.damage_type }
            end
        end
    end
    event.total = total
    if total <= 0 or target.conditions.dead then
        event.hp_after = target.health.hp
        event.temp_after = target.health.temp or 0
        event.result = target.conditions.dead and "already_dead" or "no_damage"
        state.emit(ctx, "damage", event)
        return event
    end
    -- Temporary Hit Points are lost first (p. 18).
    local temp = target.health.temp or 0
    local absorbed = math.min(temp, total)
    target.health.temp = temp - absorbed
    local remaining = total - absorbed
    event.temp_after = target.health.temp
    local hp = target.health.hp
    local regeneration = target.stats.traits and target.stats.traits.regeneration
    if regeneration then
        for _, damage_type in ipairs(dealt_types) do
            if util.contains(regeneration.inhibited_by, damage_type) then
                target.res.regeneration_blocked = true
                state.put(target, "res")
                event.regeneration_blocked = true
            end
        end
    end
    local result = "hurt"
    if remaining == 0 then
        result = "absorbed"
    elseif hp > 0 and remaining < hp then
        target.health.hp = hp - remaining
    elseif hp > 0 then
        -- Dropping to 0 Hit Points (p. 17).
        local fortitude = target.stats.traits and target.stats.traits.undead_fortitude
        local saved, blocked_by = false, nil
        -- Hook reduced_to_zero: a feature may keep the creature at `hp_after` (Relentless Rage).
        local zero = features.run("reduced_to_zero", ctx, { target = target, source = source_view, total = total,
            critical = opts.critical or false, melee = opts.melee or false, types = dealt_types, hp_after = 0 },
            { target })
        if opts.knockout and opts.melee then
            target.health.hp = 1
            result = "knocked_out"
        elseif zero.hp_after > 0 then
            target.health.hp = zero.hp_after
            result = "kept_up"
            event.kept_up_by = zero.kept_up_by
        elseif fortitude then
            saved, blocked_by = undead_fortitude(ctx, target, fortitude, total, opts.critical, dealt_types)
            event.fortitude_blocked_by = blocked_by
            if saved then
                target.health.hp = 1
                result = "undead_fortitude"
            end
        end
        if result == "hurt" then
            target.health.hp = 0
            if target.stats.source == "monster" and not regeneration then
                result = "dead"
            elseif target.stats.source == "monster" then
                result = "unconscious"
            elseif remaining - hp >= target.health.max then
                result = "dead"
                event.massive_damage = true
            else
                result = "unconscious"
            end
        end
    else
        -- Damage at 0 Hit Points (p. 18).
        if target.stats.source == "hero" then
            if remaining >= target.health.max then
                result = "dead"
                event.massive_damage = true
            else
                local death = target.death
                death.failures = math.min(3, (death.failures or 0) + (opts.critical and 2 or 1))
                death.stable = false
                state.put(target, "death")
                conditions.remove(ctx, target, "stable", "damaged")
                event.death_failures = death.failures
                result = death.failures >= 3 and "dead" or "failure"
            end
        else
            result = "at_zero"
        end
    end
    state.put(target, "health")
    event.hp_after = target.health.hp
    event.result = result
    state.emit(ctx, "damage", event)
    if result == "dead" then
        M.die(ctx, target, opts.critical and "critical" or "damage")
    elseif result == "knocked_out" then
        conditions.add(ctx, target, "knocked_out", { source = opts.source })
        fall_unconscious(ctx, target, opts.source)
    elseif result == "unconscious" then
        target.death = { successes = 0, failures = 0, stable = false }
        state.put(target, "death")
        fall_unconscious(ctx, target, opts.source)
    end
    -- Effects that end when the creature takes damage (Sleep p. 163, Turn Undead p. 37), or damage
    -- from the caster's side (Animal Friendship p. 107).
    local dealer = opts.source and state.get(ctx, opts.source)
    local dealer_side = dealer and dealer.info and dealer.info.side
    for _, name in ipairs(conditions.present(target)) do
        conditions.remove(ctx, target, name, "ended_by_damage", function(i)
            return i.ends_on_damage == true or (dealer_side ~= nil and i.ends_on_damage_by_side == dealer_side)
        end)
    end
    -- Sanctuary (p. 159) ends when the warded creature deals damage.
    if dealer and dealer.conditions and dealer.conditions.sanctuary then
        conditions.remove(ctx, dealer, "sanctuary", "dealt_damage")
    end
    -- Concentration (p. 179): a CON save, DC 10 or half the damage, whichever is higher, up to 30.
    if not target.conditions.dead and target.conditions.concentrating then
        require("rules.concentration").damaged(ctx, target, total)
    end
    -- Time Stop (p. 170) ends when its caster's damage affects another creature.
    if opts.source and opts.source ~= target.id then
        require("rules.spells").break_time_stop(ctx, opts.source, "affected_other")
    end
    -- Reactions to taking damage (Hellish Rebuke): spell code decides (rules/spells.lua react).
    require("rules.spells").react(ctx, { kind = "damaged", target = target.id, source = opts.source, amount = total })
    return event
end

-- Roll damage parts for `who` and apply them (spells and riders without an attack roll).
function M.roll_and_apply(ctx, who, target, parts, opts)
    local rolled = dice.parts(who, "damage", parts, opts and opts.critical and 2 or 1)
    return M.apply(ctx, target, rolled, opts), rolled
end

return M
