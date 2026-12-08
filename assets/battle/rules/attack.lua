-- Attack rolls and weapon attacks (SRD 5.2.1 pp. 7-8 D20 Tests, Advantage/Disadvantage; p. 15
-- Ranged and Melee Attacks, Cover; p. 16 Critical Hits; pp. 89-90 weapon properties and mastery
-- properties; p. 87 Savage Attacker; p. 49 Champion).

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local data_conditions = require("data.conditions").conditions

local M = {}

local function hostile(a, b) return a.info.side ~= b.info.side end

-- Whether the attack can be made now. Returns ok, reason, info { distance, cover }.
-- `at` = { col, row } checks from another square (for planning); nil uses the attacker's square.
function M.check(ctx, attacker, entry, target, mode, at)
    if conditions.incapacitated(attacker) then return false, "incapacitated" end
    if target.id == attacker.id or not hostile(attacker, target) then return false, "invalid_target" end
    if target.conditions.dead then return false, "target_dead" end
    if conditions.from(attacker, "charmed", target.id) then return false, "charmed" end
    local col, row = attacker.pos.col, attacker.pos.row
    if at then col, row = at.col, at.row end
    local distance = grid.distance_from(attacker, col, row, target)
    local thrown = attacker.res.uses and attacker.res.uses.thrown and attacker.res.uses.thrown[entry.id]
    if thrown ~= nil and thrown <= 0 then return false, "no_weapon" end
    if entry.save then
        if distance > (entry.reach or 5) then return false, "out_of_reach" end
    elseif mode == "melee" then
        if not entry.melee then return false, "not_melee" end
        if distance > (entry.reach or 5) then return false, "out_of_reach" end
        if distance <= 5 and not at and not grid.adjacent_reachable(ctx, attacker, target) then
            return false, "blocked"
        end
    elseif mode == "ranged" then
        if not entry.ranged then return false, "not_ranged" end
        if not entry.range or distance > entry.range[2] then return false, "out_of_range" end
        if entry.ammunition then
            local left = attacker.res.uses and attacker.res.uses.ammunition and attacker.res.uses.ammunition[entry.ammunition]
            if not left or left <= 0 then return false, "no_ammunition" end
        end
    else
        return false, "unknown_mode"
    end
    local cover = grid.cover(ctx, attacker, target, state.all(ctx), col, row)
    if cover == "total" then return false, "total_cover" end
    return true, nil, { distance = distance, cover = cover }
end

local function add(list, reason) list[#list + 1] = reason end

-- Sources of Advantage and Disadvantage on an attack roll (they cancel, p. 8). No marks consumed.
-- spec: { mode, range = {normal, long}, heavy_ability, spell, distance (from a Spiritual Weapon) }
function M.reasons(ctx, attacker, target, spec)
    local advantage, disadvantage = {}, {}
    local distance = spec.distance or grid.distance(attacker, target)
    local sees_target = sight.can_see(ctx, attacker, target)
    local seen_by_target = sight.can_see(ctx, target, attacker)
    if not sees_target then add(disadvantage, "unseen_target") end
    if not seen_by_target then add(advantage, "unseen_attacker") end
    -- Conditions on the attacker.
    if attacker.conditions.blinded then add(disadvantage, "blinded") end
    if attacker.conditions.poisoned then add(disadvantage, "poisoned") end
    if attacker.conditions.prone then add(disadvantage, "prone") end
    if attacker.conditions.restrained then add(disadvantage, "restrained") end
    if attacker.conditions.frightened then
        local source = attacker.conditions.frightened.source
        local feared = source and state.get(ctx, source)
        if feared and grid.line_of_sight(attacker, feared) then add(disadvantage, "frightened") end
    end
    if attacker.conditions.grappled and not conditions.from(attacker, "grappled", target.id) then
        add(disadvantage, "grappled")
    end
    if attacker.conditions.sapped then add(disadvantage, "sapped") end
    -- Conditions on the target.
    for name, definition in pairs(data_conditions) do
        if target.conditions[name] and definition.attacks_against == "advantage" then add(advantage, name) end
    end
    if target.conditions.prone then
        if distance <= 5 then add(advantage, "prone_target") else add(disadvantage, "prone_target") end
    end
    if target.conditions.dodging and seen_by_target and not conditions.incapacitated(target)
        and not conditions.speed_zero(target) then
        add(disadvantage, "dodging")
    end
    -- The attack itself.
    if spec.heavy_ability and attacker.stats.abilities[spec.heavy_ability] < 13 then add(disadvantage, "heavy") end
    if spec.mode == "ranged" then
        if spec.range and distance > spec.range[1] then add(disadvantage, "long_range") end
        for _, other in ipairs(state.all(ctx)) do
            if hostile(other, attacker) and not conditions.incapacitated(other)
                and grid.distance(other, attacker) <= 5 and sight.can_see(ctx, other, attacker) then
                add(disadvantage, "hostile_nearby")
                break
            end
        end
    end
    local traits = attacker.stats.traits or {}
    if traits.sunlight_sensitivity and sight.lighting() == "sunlight" then add(disadvantage, "sunlight") end
    if traits.pack_tactics then
        for _, ally in ipairs(state.all(ctx)) do
            if ally.id ~= attacker.id and not hostile(ally, attacker) and not conditions.incapacitated(ally)
                and grid.distance(ally, target) <= 5 then
                add(advantage, "pack_tactics")
                break
            end
        end
    end
    -- Marks on the target.
    if conditions.from(target, "vexed", attacker.id) then add(advantage, "vex") end
    local helped = target.conditions.helped
    if helped then
        for _, instance in ipairs(helped.instances or {}) do
            local helper = state.get(ctx, instance.source)
            if helper and helper.id ~= attacker.id and not hostile(helper, attacker) then
                add(advantage, "help")
                break
            end
        end
    end
    if target.conditions.guided then add(advantage, "guided") end
    return advantage, disadvantage
end

-- Armor Class against this attack, with cover and effects (Shield of Faith, Shield).
function M.armor_class(target, cover)
    local ac = target.stats.ac + (grid.COVER_BONUS[cover] or 0)
    if target.conditions.shield_of_faith then ac = ac + 2 end
    if target.conditions.shielded then ac = ac + 5 end
    return ac
end

local function consume_marks(ctx, attacker, target, advantage)
    conditions.remove(ctx, attacker, "sapped", "used")
    conditions.remove(ctx, target, "vexed", "used", function(i) return i.source == attacker.id end)
    if util.contains(advantage, "help") then
        conditions.remove(ctx, target, "helped", "used", function(i)
            local helper = state.get(ctx, i.source)
            return helper ~= nil and not hostile(helper, attacker)
        end)
    end
    if util.contains(advantage, "guided") then conditions.remove(ctx, target, "guided", "used") end
    -- Hide (p. 183): a hidden creature stops being hidden when it makes an attack roll.
    if attacker.conditions.hidden then
        conditions.remove(ctx, attacker, "hidden", "attacked")
        conditions.remove(ctx, attacker, "invisible", "attacked", function(i) return i.source == "hide" end)
    end
end

-- The Shield spell (p. 161): a reaction when hit. Policy: cast it when +5 AC turns the hit into a
-- miss (disclosed: the rules choose this reaction for the target).
local function shield_reaction(ctx, target, total, ac, natural_twenty)
    if natural_twenty or total >= ac + 5 then return false end
    local spells = require("rules.spells")
    return spells.react_shield(ctx, target)
end

-- Roll an attack. spec: { to_hit, mode, range, heavy_ability, crit_range, name, attack, spell }.
-- Returns the roll result (also emitted as "attack_roll").
function M.roll(ctx, attacker, target, spec, info)
    local advantage, disadvantage = M.reasons(ctx, attacker, target, spec)
    local roll = dice.d20(attacker, "attack", #advantage > 0, #disadvantage > 0)
    consume_marks(ctx, attacker, target, advantage)
    local bless = 0
    if attacker.conditions.blessed then bless = dice.faces(attacker, "bless", 1, 4)[1] end
    local exhaustion = 2 * conditions.exhaustion(attacker)
    local total = roll.kept + spec.to_hit + bless - exhaustion
    local ac = M.armor_class(target, info.cover)
    local crit_range = spec.crit_range or 20
    -- A 1 always misses; a 20 (or a Champion's 19) always hits (pp. 7, 16, 49).
    local hit = roll.kept ~= 1 and (roll.kept >= crit_range or total >= ac)
    local shielded = false
    if hit and roll.kept < crit_range and target.stats.spellcasting then
        shielded = shield_reaction(ctx, target, total, ac, false)
        if shielded then
            ac = M.armor_class(target, info.cover)
            hit = total >= ac
        end
    end
    local critical = hit and roll.kept >= crit_range
    local auto_critical = false
    if hit and not critical and info.distance <= 5 then
        for name, definition in pairs(data_conditions) do
            if target.conditions[name] and definition.auto_critical_within then auto_critical = true end
        end
        critical = auto_critical
    end
    local result = {
        attacker = attacker.id, target = target.id, attack = spec.attack, name = spec.name, mode = spec.mode,
        spell = spec.spell, distance = info.distance, cover = info.cover, ac = ac,
        faces = roll.faces, kept = roll.kept, roll_mode = roll.mode, advantage = advantage, disadvantage = disadvantage,
        bonus = spec.to_hit, bless = bless, exhaustion_penalty = exhaustion, total = total,
        hit = hit, critical = critical, auto_critical = auto_critical, shield = shielded,
        natural = roll.kept == 20 and "twenty" or (roll.kept == 1 and "one" or nil),
    }
    state.emit(ctx, "attack_roll", result)
    return result
end

-- Push a creature up to `feet` straight away from `from` (Push mastery p. 90, Thunderwave).
function M.push(ctx, from, target, feet)
    local dc = target.pos.col - from.pos.col
    local dr = target.pos.row - from.pos.row
    dc = dc > 0 and 1 or (dc < 0 and -1 or 0)
    dr = dr > 0 and 1 or (dr < 0 and -1 or 0)
    if dc == 0 and dr == 0 then return 0 end
    local width = grid.width(target.info.size)
    local occupants = grid.occupants(target, state.all(ctx))
    local moved = 0
    local start = { col = target.pos.col, row = target.pos.row }
    for _ = 1, feet // 5 do
        local col, row = target.pos.col + dc, target.pos.row + dr
        if not grid.space_open(ctx, col, row, width) or grid.occupied(col, row, width, occupants) then break end
        target.pos = { col = col, row = row }
        moved = moved + 5
    end
    if moved > 0 then
        state.put(target, "pos")
        state.emit(ctx, "pushed", { who = target.id, by = from.id, from = start, to = target.pos, feet = moved })
    end
    return moved
end

local function weapon_parts(attacker, entry, opts, roll_mode)
    local source = entry.damage
    if opts.mode == "ranged" and entry.thrown_damage then source = entry.thrown_damage end
    local parts = {}
    for index, part in ipairs(source) do
        if part.requires == nil or (part.requires == "advantage" and roll_mode == "advantage") then
            local copy = util.copy(part)
            -- Light extra attack and Cleave: no ability modifier unless negative (pp. 89-90).
            if index == 1 and opts.no_modifier and entry.ability then
                local mod = util.modifier(attacker.stats.abilities[entry.ability])
                copy.bonus = (copy.bonus or 0) - mod + math.min(0, mod)
            end
            parts[#parts + 1] = copy
        end
    end
    return parts
end

-- Savage Attacker (p. 87): once per turn on a weapon hit, roll the weapon's damage dice twice and
-- use either roll; the rules keep the higher.
local function savage(ctx, attacker, rolled, parts, critical, opts)
    local features = attacker.stats.features or {}
    if not features.savage_attacker or opts.savage == false then return nil end
    if attacker.res.turn and attacker.res.turn.savage_used then return nil end
    local first = parts[1]
    if not first or (first.dice[1] or 0) == 0 then return nil end
    local again = dice.parts(attacker, "damage", { first }, critical and 2 or 1)[1]
    local event = { who = attacker.id, first = rolled[1].faces, second = again.faces }
    if again.total > rolled[1].total then
        rolled[1] = again
        event.kept = "second"
    else
        event.kept = "first"
    end
    attacker.res.turn = attacker.res.turn or {}
    attacker.res.turn.savage_used = true
    state.put(attacker, "res")
    state.emit(ctx, "savage_attacker", event)
    return event
end

local function apply_riders(ctx, attacker, target, riders)
    for _, rider in ipairs(riders or {}) do
        if rider.kind == "condition" and not target.conditions.dead then
            local fits = rider.max_size == nil
                or (util.SIZE_RANK[target.info.size] or 2) <= (util.SIZE_RANK[rider.max_size] or 2)
            if fits then
                local ends = nil
                if rider.ends == "end_of_target_next_turn" then ends = conditions.next_turn(target, "turn_end") end
                conditions.add(ctx, target, rider.condition, { source = attacker.id, ends = ends })
            end
        end
    end
end

local function mastery_on_hit(ctx, attacker, target, entry, opts, dealt)
    local mastery = entry.mastery
    if not mastery or opts.mastery == false or target.conditions.dead then return end
    local event = { who = attacker.id, target = target.id, mastery = mastery }
    if mastery == "vex" and dealt > 0 then
        conditions.add(ctx, target, "vexed", { source = attacker.id, ends = conditions.next_turn(attacker, "turn_end") })
    elseif mastery == "sap" then
        conditions.add(ctx, target, "sapped", { source = attacker.id, ends = conditions.next_turn(attacker, "turn_start") })
    elseif mastery == "slow" and dealt > 0 then
        conditions.add(ctx, target, "slowed", { source = attacker.id, ends = conditions.next_turn(attacker, "turn_start") })
    elseif mastery == "topple" then
        local mod = util.modifier(attacker.stats.abilities[entry.ability or "str"])
        local dc = 8 + mod + attacker.stats.proficiency
        local result = require("rules.saves").roll(ctx, target, "con", dc, { reason = "topple", source = attacker.id })
        if not result.success then conditions.add(ctx, target, "prone", { source = attacker.id }) end
    elseif mastery == "push" and opts.push then
        if (util.SIZE_RANK[target.info.size] or 2) <= util.SIZE_RANK.large then M.push(ctx, attacker, target, 10) end
    elseif mastery == "cleave" and opts.mode == "melee" then
        local turn = attacker.res.turn or {}
        if not turn.cleave_used then
            turn.cleave_from = target.id
            turn.cleave_weapon = entry.id
            attacker.res.turn = turn
            state.put(attacker, "res")
        end
    else
        return
    end
    state.emit(ctx, "mastery", event)
end

local function spend_pieces(ctx, attacker, entry, opts)
    local uses = attacker.res.uses or {}
    if opts.mode == "ranged" and entry.ammunition then
        uses.ammunition[entry.ammunition] = uses.ammunition[entry.ammunition] - 1
        uses.ammunition_used = uses.ammunition_used or {}
        uses.ammunition_used[entry.ammunition] = (uses.ammunition_used[entry.ammunition] or 0) + 1
    elseif opts.mode == "ranged" and entry.thrown and uses.thrown and uses.thrown[entry.id] then
        uses.thrown[entry.id] = uses.thrown[entry.id] - 1
    else
        return
    end
    attacker.res.uses = uses
    state.put(attacker, "res")
end

-- A weapon (or natural weapon) attack. opts: { mode, knockout, mastery, push, savage, no_modifier,
-- spend }. Returns the roll result.
function M.weapon_attack(ctx, attacker, target, entry, opts)
    local ok, reason, info = M.check(ctx, attacker, entry, target, opts.mode)
    if not ok then return nil, reason end
    local heavy_ability = nil
    if entry.heavy then heavy_ability = opts.mode == "ranged" and not entry.thrown and "dex" or "str" end
    local features = attacker.stats.features or {}
    local spec = {
        to_hit = entry.to_hit, mode = opts.mode, range = entry.range, heavy_ability = heavy_ability,
        crit_range = features.critical_range, name = entry.name, attack = entry.id,
    }
    local result = M.roll(ctx, attacker, target, spec, info)
    spend_pieces(ctx, attacker, entry, opts)
    if result.hit then
        local parts = weapon_parts(attacker, entry, opts, result.roll_mode)
        local rolled = dice.parts(attacker, "damage", parts, result.critical and 2 or 1)
        if not entry.natural then savage(ctx, attacker, rolled, parts, result.critical, opts) end
        local melee = opts.mode == "melee"
        local event = damage.apply(ctx, target, rolled, {
            source = attacker.id, critical = result.critical, melee = melee, knockout = opts.knockout and melee,
            cause = "attack",
        })
        result.damage = event
        apply_riders(ctx, attacker, target, entry.riders)
        mastery_on_hit(ctx, attacker, target, entry, opts, event.total)
        -- Remarkable Athlete (p. 49): after a Critical Hit, move up to half Speed without provoking.
        if result.critical and features.remarkable_athlete then
            local movement = require("rules.movement")
            movement.grant_free_move(ctx, attacker, "remarkable_athlete")
        end
    elseif entry.mastery == "graze" and opts.mastery ~= false then
        -- Graze (p. 90): on a miss, damage equal to the attack's ability modifier.
        local mod = util.modifier(attacker.stats.abilities[entry.ability or "str"])
        if mod > 0 then
            state.emit(ctx, "mastery", { who = attacker.id, target = target.id, mastery = "graze" })
            result.damage = damage.apply(ctx, target, { { type = entry.damage[1].type, total = mod, faces = {} } },
                { source = attacker.id, cause = "graze" })
        end
    end
    return result
end

-- A stat-block action that forces a saving throw instead of an attack roll (Life Drain).
function M.save_action(ctx, attacker, target, entry)
    local ok, reason = M.check(ctx, attacker, entry, target, "melee")
    if not ok then return nil, reason end
    local saves = require("rules.saves")
    local result = saves.roll(ctx, target, entry.save.ability, entry.save.dc, { reason = entry.id, source = attacker.id })
    local outcome = { attacker = attacker.id, target = target.id, attack = entry.id, save = result }
    if not result.success then
        local event = damage.roll_and_apply(ctx, attacker, target, entry.damage, { source = attacker.id, cause = entry.id })
        outcome.damage = event
        for _, rider in ipairs(entry.riders or {}) do
            if rider.kind == "reduce_max_hp" and event.total > 0 and not target.conditions.dead then
                damage.reduce_max(ctx, target, event.total, attacker.id)
            end
        end
        apply_riders(ctx, attacker, target, entry.riders)
    end
    return outcome
end

return M
