-- Spellcasting in a fight (SRD 5.2.1 "Spells" pp. 102-106; spell descriptions pp. 107-169).
-- Spell attack = ability modifier + Proficiency Bonus; save DC = 8 + ability modifier + PB
-- (p. 104). On a turn a caster can expend only one spell slot (p. 105). Damage that hits several
-- targets at once is rolled once for all of them (p. 16). Cantrips gain a die at character
-- levels 5, 11 and 17.
--
-- Disclosed geometry (Area of Effect, pp. 179-189, adapted to the 5-foot grid): a Sphere covers
-- the squares within its radius of the chosen square by grid distance; an Emanation the squares
-- within its size of the caster; a Cube from the caster is `size` squares deep away from the
-- caster and centred on its row or column (a corner block on a diagonal); a Cone from the caster
-- covers the squares within its length whose sideways offset is at most half their forward
-- distance; a Line is the rounded straight run of `size / 5` squares toward the aimed square.
-- An area needs an unblocked line from its origin square to a square of the creature; terrain
-- cover between them adds to Dexterity saves; creatures give no cover against an area.

local util = require("rules.util")
local state = require("rules.state")
local grid = require("rules.grid")
local sight = require("rules.sight")
local conditions = require("rules.conditions")
local dice = require("rules.dice")
local damage = require("rules.damage")
local saves = require("rules.saves")
local concentration = require("rules.concentration")
local data = require("data.spells")

local M = {}

M.DATA = data

local function hostile(a, b) return a.info.side ~= b.info.side end

-- The current turn's stamp, for "once per turn" rules.
local function stamp()
    local turn = state.turn()
    if not turn then return "setup" end
    return turn.round .. ":" .. turn.index
end
M.stamp = stamp

-- Whether `view` can cast `id` (a cantrip it knows or a prepared spell).
function M.known(view, id)
    local casting = view.stats.spellcasting
    if not casting then return false end
    return util.contains(casting.cantrips, id) or util.contains(casting.prepared, id)
end

-- The lowest slot level at or above `min_level` with a slot left, or nil.
function M.lowest_slot(view, min_level)
    local slots = view.res.slots or {}
    for level = math.max(1, min_level), #slots do
        if (slots[level] or 0) > 0 then return level end
    end
    return nil
end

local function slot_spent_this_turn(view)
    return view.res.slot_turn == stamp()
end

local function spend_slot(view, level)
    view.res.slots[level] = view.res.slots[level] - 1
    view.res.slot_turn = stamp()
    state.put(view, "res")
end

local function upcast(spell, field, slot)
    if not spell.upcast or not spell.upcast[field] or slot <= spell.level then return 0 end
    return spell.upcast[field] * (slot - spell.level)
end

local function cantrip_dice(caster)
    local level = caster.stats.level or 1
    return (level >= 5 and 1 or 0) + (level >= 11 and 1 or 0) + (level >= 17 and 1 or 0)
end

-- Damage parts of a spell cast with `slot` (0 for a cantrip).
function M.damage_parts(caster, spell, slot)
    local extra = upcast(spell, "dice", slot)
    if spell.cantrip_dice then extra = extra + cantrip_dice(caster) end
    local parts = {}
    for index, part in ipairs(spell.damage or {}) do
        local copy = { dice = { part.dice[1] + (index == 1 and extra or 0), part.dice[2] }, bonus = part.bonus or 0,
            type = part.type }
        if part.add_modifier then copy.bonus = copy.bonus + caster.stats.spellcasting.modifier end
        parts[#parts + 1] = copy
    end
    return parts
end

local function average_of(parts)
    local total = 0
    for _, part in ipairs(parts) do total = total + util.average(part.dice[1], part.dice[2], part.bonus) end
    return total
end

-- Half of rolled parts (a successful save against a "half" spell, Potent Cantrip).
local function halved(rolled)
    local out = {}
    for _, part in ipairs(rolled) do
        out[#out + 1] = { type = part.type, sides = part.sides, faces = part.faces, bonus = part.bonus,
            total = part.total // 2, halved = true }
    end
    return out
end

local function ends_of(spec, caster, target)
    if spec == "end_of_target_next_turn" then return conditions.next_turn(target, "turn_end") end
    if spec == "start_of_caster_next_turn" then return conditions.next_turn(caster, "turn_start") end
    if spec == "end_of_caster_next_turn" then return conditions.next_turn(caster, "turn_end") end
    return nil
end

local function apply_effects(ctx, caster, target, spell_id, spell, effects)
    for _, effect in ipairs(effects or {}) do
        if target.conditions.dead then return end
        if effect.kind == "condition" then
            local opts = { source = caster.id, spell = spell_id, ends = ends_of(effect.ends, caster, target),
                concentration = spell.concentration and caster.id or nil, ends_on_damage = effect.ends_on_damage }
            if effect.repeat_save == "end_of_turn" then
                opts.save = { ability = spell.save.ability, dc = caster.stats.spellcasting.dc, at = "turn_end" }
            end
            if effect.then_save then
                opts.then_save = { condition = effect.then_save.condition, ability = spell.save.ability,
                    dc = caster.stats.spellcasting.dc }
            end
            conditions.add(ctx, target, effect.condition, opts)
        elseif effect.kind == "mark" then
            conditions.add(ctx, target, effect.mark, { source = caster.id, spell = spell_id,
                ends = ends_of(effect.ends, caster, target) })
        elseif effect.kind == "speed_penalty" then
            conditions.add(ctx, target, "chilled", { source = caster.id, spell = spell_id, feet = effect.ft,
                ends = ends_of(effect.ends, caster, target) })
        elseif effect.kind == "push" then
            require("rules.attack").push(ctx, caster, target, effect.ft)
        end
    end
end

---------------------------------------------------------------- reactions and lasting spells

-- Shield (p. 161): +5 AC until the start of the caster's next turn, cast as a Reaction when hit by
-- an attack roll or targeted by Magic Missile. Returns whether it was cast.
function M.react_shield(ctx, view)
    if not M.known(view, "shield") or (view.res.reaction or 0) <= 0 or conditions.incapacitated(view) then
        return false
    end
    if view.conditions.shielded or slot_spent_this_turn(view) then return false end
    local slot = M.lowest_slot(view, data.shield.level)
    if not slot then return false end
    view.res.reaction = 0
    spend_slot(view, slot)
    state.emit(ctx, "spell_cast", { caster = view.id, spell = "shield", name = data.shield.name, level = slot,
        cast = "reaction", slots_left = view.res.slots[slot] })
    conditions.add(ctx, view, "shielded", { source = view.id, spell = "shield", ac_bonus = data.shield.ac_bonus,
        ends = conditions.next_turn(view, "turn_start") })
    return true
end

-- Spirit Guardians (p. 164): casters whose emanation is up.
local function guardians(ctx)
    local out = {}
    for _, view in ipairs(state.all(ctx)) do
        local entry = view.conditions.spirit_guardians
        if entry and not view.conditions.dead then out[#out + 1] = { caster = view, instance = entry.instances[1] } end
    end
    return out
end

-- Extra feet a step into (col, row) costs `mover`: its Speed is halved in a hostile emanation,
-- modelled as every step there costing 5 more feet (disclosed).
function M.guardian_cost(ctx, mover, col, row)
    for _, g in ipairs(guardians(ctx)) do
        if hostile(g.caster, mover) and grid.distance_from(mover, col, row, g.caster) <= g.instance.size then
            return 5
        end
    end
    return 0
end

local function guardian_save(ctx, g, target, why)
    if target.conditions.dead or not hostile(g.caster, target) then return end
    local instance = g.instance
    instance.saved = instance.saved or {}
    local now = stamp()
    if instance.saved[target.id] == now then return end -- once per turn
    instance.saved[target.id] = now
    state.put(g.caster, "conditions")
    local result = saves.roll(ctx, target, "wis", instance.dc, { reason = "spirit_guardians", source = g.caster.id })
    local rolled = dice.parts(g.caster, "damage", instance.parts, 1)
    if result.success then rolled = halved(rolled) end
    state.emit(ctx, "spell_effect", { caster = g.caster.id, spell = "spirit_guardians", target = target.id, why = why,
        saved = result.success })
    damage.apply(ctx, target, rolled, { source = g.caster.id, cause = "spell", spell = "spirit_guardians" })
end

-- After `mover` stepped from `before`: it entered an emanation, or its own emanation reached others.
function M.guardian_entered(ctx, mover, before)
    for _, g in ipairs(guardians(ctx)) do
        local size = g.instance.size
        if g.caster.id == mover.id then
            for _, other in ipairs(state.all(ctx)) do
                if other.id ~= mover.id and hostile(mover, other) then
                    local was = grid.distance_between(before.col, before.row, grid.width(mover.info.size),
                        other.pos.col, other.pos.row, grid.width(other.info.size))
                    if was > size and grid.distance(mover, other) <= size then guardian_save(ctx, g, other, "reached") end
                end
            end
        elseif hostile(g.caster, mover) then
            local was = grid.distance_from(mover, before.col, before.row, g.caster)
            if was > size and grid.distance(mover, g.caster) <= size then guardian_save(ctx, g, mover, "entered") end
        end
    end
end

-- A creature ending its turn in a hostile emanation saves.
function M.guardian_turn_end(ctx, view)
    for _, g in ipairs(guardians(ctx)) do
        if g.caster.id ~= view.id and hostile(g.caster, view) and grid.distance(view, g.caster) <= g.instance.size then
            guardian_save(ctx, g, view, "turn_end")
        end
    end
end

---------------------------------------------------------------- areas

local function sign(n) return n > 0 and 1 or (n < 0 and -1 or 0) end

-- a / b rounded to the nearest integer (b > 0).
local function round_div(a, b) return (2 * a + b) // (2 * b) end

-- The squares of an area: a list of { col, row }, and the origin square.
function M.area(caster, spell, action)
    local shape, n = spell.area.shape, spell.area.size // 5
    local cells, seen = {}, {}
    local function add(col, row)
        local k = grid.key(col, row)
        if not seen[k] then
            seen[k] = true
            cells[#cells + 1] = { col = col, row = row }
        end
    end
    local origin = { col = caster.pos.col, row = caster.pos.row }
    if shape == "sphere" then
        origin = { col = action.point.col, row = action.point.row }
        for dr = -n, n do for dc = -n, n do add(origin.col + dc, origin.row + dr) end end
    elseif shape == "emanation" then
        for dr = -n, n do for dc = -n, n do
            if dc ~= 0 or dr ~= 0 then add(origin.col + dc, origin.row + dr) end
        end end
    else
        local dx, dy = action.toward.col - origin.col, action.toward.row - origin.row
        if dx == 0 and dy == 0 then return nil, origin end
        local ux, uy = sign(dx), sign(dy)
        if shape == "cone" then
            for vy = -n, n do for vx = -n, n do
                local dot = vx * ux + vy * uy
                local cross = math.abs(vx * uy - vy * ux)
                if dot > 0 and 2 * cross <= dot then add(origin.col + vx, origin.row + vy) end
            end end
        elseif shape == "cube" then
            local function span(u)
                if u > 0 then return 1, n end
                if u < 0 then return -n, -1 end
                return -((n - 1) // 2), n // 2
            end
            local x1, x2 = span(ux)
            local y1, y2 = span(uy)
            for vy = y1, y2 do for vx = x1, x2 do add(origin.col + vx, origin.row + vy) end end
        elseif shape == "line" then
            local m = math.max(math.abs(dx), math.abs(dy))
            for i = 1, n do add(origin.col + round_div(i * dx, m), origin.row + round_div(i * dy, m)) end
        end
    end
    return cells, origin
end

-- Creatures in an area, each with the terrain cover between the origin and its best square.
local function in_area(ctx, caster, spell, cells, origin)
    local inside = {}
    for _, cell in ipairs(cells) do inside[grid.key(cell.col, cell.row)] = true end
    local out = {}
    local self_origin = spell.range == "self"
    for _, view in ipairs(state.all(ctx)) do
        if not view.conditions.dead and not (self_origin and view.id == caster.id) then
            local best = nil
            for _, square in ipairs(grid.cells(view.pos.col, view.pos.row, grid.width(view.info.size))) do
                if inside[grid.key(square.col, square.row)] then
                    local cover = "none"
                    if origin.col ~= square.col or origin.row ~= square.row then
                        cover = host.grid.cover(origin.col, origin.row, square.col, square.row)
                    end
                    if cover ~= "total" and (best == nil or grid.COVER_RANK[cover] < grid.COVER_RANK[best]) then
                        best = cover
                    end
                end
            end
            if best then out[#out + 1] = { view = view, cover = best } end
        end
    end
    return out
end

---------------------------------------------------------------- targeting

local function reach_of(spell)
    if spell.range == "touch" then return 5 end
    if spell.range == "self" then return 0 end
    return spell.range
end

-- Whether `target` is a valid single target of `spell` for `caster` now.
local function valid_target(ctx, caster, spell, target)
    if not target then return false, "unknown_target" end
    if target.conditions.dead then return false, "target_dead" end
    if spell.allies then
        if hostile(caster, target) then return false, "not_an_ally" end
    elseif not hostile(caster, target) then
        return false, "invalid_target"
    end
    if target.id ~= caster.id then
        if grid.distance(caster, target) > reach_of(spell) then return false, "out_of_range" end
        if grid.cover(ctx, caster, target, state.all(ctx)) == "total" then return false, "total_cover" end
        if not spell.attack and not sight.can_see(ctx, caster, target) then return false, "unseen_target" end
    end
    if spell.creature_types and not util.contains(spell.creature_types, target.stats.creature_type) then
        return false, "wrong_creature_type"
    end
    return true
end

local function target_list(ctx, caster, spell, action, count)
    local ids = action.targets or (action.target and { action.target }) or {}
    if #ids == 0 then return nil, "no_target" end
    if #ids > count then return nil, "too_many_targets" end
    local views = {}
    for _, id in ipairs(ids) do
        local view = state.get(ctx, id)
        local ok, reason = valid_target(ctx, caster, spell, view)
        if not ok then return nil, reason end
        views[#views + 1] = view
    end
    return views
end

local function distinct(views)
    local seen = {}
    for _, view in ipairs(views) do
        if seen[view.id] then return false end
        seen[view.id] = true
    end
    return true
end

---------------------------------------------------------------- resolution

local function spell_attack(ctx, caster, target, spell_id, spell, slot, from)
    local attack = require("rules.attack")
    local col, row = caster.pos.col, caster.pos.row
    local distance = grid.distance(caster, target)
    if from then
        col, row = from.col, from.row
        distance = grid.distance_between(col, row, 1, target.pos.col, target.pos.row, grid.width(target.info.size))
    end
    local info = { distance = distance, cover = grid.cover(ctx, caster, target, state.all(ctx), col, row) }
    if info.cover == "total" then return nil end
    local spec = { to_hit = caster.stats.spellcasting.attack, mode = spell.attack, name = spell.name,
        attack = spell_id, spell = spell_id, distance = from and distance or nil }
    if spell.attack == "ranged" then spec.range = { reach_of(spell), reach_of(spell) } end
    local result = attack.roll(ctx, caster, target, spec, info)
    local parts = M.damage_parts(caster, spell, slot)
    if result.hit then
        local rolled = dice.parts(caster, "damage", parts, result.critical and 2 or 1)
        result.damage = damage.apply(ctx, target, rolled, { source = caster.id, critical = result.critical,
            cause = "spell", spell = spell_id })
        apply_effects(ctx, caster, target, spell_id, spell, spell.on_hit)
    elseif spell.level == 0 and caster.stats.features.potent_cantrip and #parts > 0 then
        -- Potent Cantrip (Evoker, p. 80): half damage on a miss, no other effect.
        local rolled = halved(dice.parts(caster, "damage", parts, 1))
        state.emit(ctx, "potent_cantrip", { caster = caster.id, target = target.id, spell = spell_id })
        result.damage = damage.apply(ctx, target, rolled, { source = caster.id, cause = "spell", spell = spell_id })
    end
    return result
end

-- One target's save against a spell, with damage rolled once by the caller (`rolled`).
local function save_against(ctx, caster, target, spell_id, spell, rolled, cover)
    local dc = caster.stats.spellcasting.dc
    local opts = { reason = spell_id, source = caster.id }
    if spell.save.ability == "dex" and not spell.save.ignore_cover then opts.cover = cover end
    if spell.immune_condition and conditions.immune(target, spell.immune_condition) then
        local result = { who = target.id, ability = spell.save.ability, dc = dc, reason = spell_id, success = true,
            auto_success = "immune_" .. spell.immune_condition }
        state.emit(ctx, "saving_throw", result)
        return result
    end
    local result = saves.roll(ctx, target, spell.save.ability, dc, opts)
    if rolled and #rolled > 0 then
        local taken = nil
        if not result.success then
            taken = rolled
        elseif spell.save.half then
            taken = halved(rolled)
        elseif spell.level == 0 and caster.stats.features.potent_cantrip then
            state.emit(ctx, "potent_cantrip", { caster = caster.id, target = target.id, spell = spell_id })
            taken = halved(rolled)
        end
        if taken then
            result.damage = damage.apply(ctx, target, taken, { source = caster.id, cause = "spell", spell = spell_id })
        end
    end
    if not result.success then apply_effects(ctx, caster, target, spell_id, spell, spell.on_fail) end
    return result
end

local function heal_amount(caster, spell, slot)
    local count = spell.heal.dice[1] + upcast(spell, "dice", slot)
    local faces = dice.faces(caster, "heal", count, spell.heal.dice[2])
    local amount = util.sum(faces)
    local detail = { spell = spell.name, faces = faces, modifier = 0, disciple_of_life = 0 }
    if spell.heal.add_modifier then
        detail.modifier = caster.stats.spellcasting.modifier
        amount = amount + detail.modifier
    end
    -- Disciple of Life (Life Domain, p. 40): +2 + the slot's level.
    if slot > 0 and caster.stats.features.disciple_of_life then
        detail.disciple_of_life = 2 + slot
        amount = amount + detail.disciple_of_life
    end
    return math.max(0, amount), detail
end

local RESOLVE = {}

function RESOLVE.heal(ctx, caster, _, spell, slot, targets)
    for _, target in ipairs(targets) do
        local amount, detail = heal_amount(caster, spell, slot)
        damage.heal(ctx, target, amount, caster.id, detail)
    end
end

function RESOLVE.buff(ctx, caster, spell_id, spell, _, targets)
    for _, target in ipairs(targets) do
        conditions.add(ctx, target, spell.effect, { source = caster.id, spell = spell_id, ac_bonus = spell.ac_bonus,
            concentration = spell.concentration and caster.id or nil })
    end
end

-- Aid (p. 107): Hit Point maximum and current Hit Points rise by 5 (more with a higher slot).
function RESOLVE.aid(ctx, caster, spell_id, spell, slot, targets)
    local amount = spell.hp_bonus + upcast(spell, "hp", slot)
    for _, target in ipairs(targets) do
        local before = target.health.hp
        target.health.max = target.health.max + amount
        target.health.hp = target.health.hp + amount
        state.put(target, "health")
        conditions.add(ctx, target, "aided", { source = caster.id, spell = spell_id, amount = amount })
        state.emit(ctx, "healed", { who = target.id, source = caster.id, amount = amount, spell = spell.name,
            hp_before = before, hp_after = target.health.hp, max_after = target.health.max })
        if before == 0 then
            target.death = { successes = 0, failures = 0, stable = false }
            state.put(target, "death")
            conditions.remove(ctx, target, "unconscious", "healed")
            conditions.remove(ctx, target, "stable", "healed")
            conditions.remove(ctx, target, "knocked_out", "healed")
        end
    end
end

function RESOLVE.attack(ctx, caster, spell_id, spell, slot, targets)
    for _, target in ipairs(targets) do
        if not target.conditions.dead then spell_attack(ctx, caster, target, spell_id, spell, slot) end
    end
end

function RESOLVE.save(ctx, caster, spell_id, spell, slot, targets)
    local rolled = nil
    if spell.damage then rolled = dice.parts(caster, "damage", M.damage_parts(caster, spell, slot), 1) end
    for _, target in ipairs(targets) do
        save_against(ctx, caster, target, spell_id, spell, rolled, nil)
    end
end

-- Magic Missile (p. 146): every dart hits; a target that casts Shield takes none.
function RESOLVE.darts(ctx, caster, spell_id, spell, slot, targets)
    local shielded = {}
    for _, target in ipairs(targets) do
        if shielded[target.id] == nil then
            shielded[target.id] = target.conditions.shielded ~= nil
                or (target.stats.spellcasting ~= nil and M.react_shield(ctx, target))
        end
    end
    local parts = M.damage_parts(caster, spell, slot)
    for _, target in ipairs(targets) do
        if shielded[target.id] then
            state.emit(ctx, "spell_effect", { caster = caster.id, spell = spell_id, target = target.id,
                blocked_by = "shield" })
        else
            damage.roll_and_apply(ctx, caster, target, parts, { source = caster.id, cause = "spell", spell = spell_id })
        end
    end
end

function RESOLVE.area(ctx, caster, spell_id, spell, slot, _, plan)
    local rolled = nil
    if spell.damage then rolled = dice.parts(caster, "damage", M.damage_parts(caster, spell, slot), 1) end
    for _, entry in ipairs(plan.inside) do
        local target = entry.view
        -- Sleep affects "each creature of your choice": the caster's enemies.
        local chosen = not spell.choose_hostile or hostile(caster, target)
        if chosen and not target.conditions.dead then
            save_against(ctx, caster, target, spell_id, spell, rolled, entry.cover)
        end
    end
end

-- Misty Step (p. 150): teleport up to 30 feet to an unoccupied space you can see.
function RESOLVE.teleport(ctx, caster, spell_id, _, _, _, plan)
    require("rules.movement").teleport(ctx, caster, plan.point.col, plan.point.row, spell_id)
end

-- Spiritual Weapon (p. 165): the force appears and makes one melee spell attack.
function RESOLVE.summon(ctx, caster, spell_id, spell, slot, targets, plan)
    conditions.add(ctx, caster, "spiritual_weapon", { source = caster.id, spell = spell_id, slot = slot,
        col = plan.point.col, row = plan.point.row, concentration = caster.id })
    spell_attack(ctx, caster, targets[1], spell_id, spell, slot, plan.point)
end

function RESOLVE.emanation(ctx, caster, spell_id, spell, slot)
    conditions.add(ctx, caster, spell.effect, { source = caster.id, spell = spell_id, size = spell.area.size,
        dc = caster.stats.spellcasting.dc, parts = M.damage_parts(caster, spell, slot), concentration = caster.id })
end

local function kind_of(spell)
    if spell.heal then return "heal" end
    if spell.hp_bonus then return "aid" end
    if spell.teleport then return "teleport" end
    if spell.summon then return "summon" end
    if spell.area and spell.area.shape == "emanation" then return "emanation" end
    if spell.area then return "area" end
    if spell.darts then return "darts" end
    if spell.attack then return "attack" end
    if spell.save then return "save" end
    if spell.effect then return "buff" end
    return nil
end
M.kind_of = kind_of

local function point_of(action, field)
    local p = action[field]
    if type(p) ~= "table" then return nil end
    local col, row = p.col or p[1], p.row or p[2]
    if math.type(col) ~= "integer" or math.type(row) ~= "integer" then return nil end
    return { col = col, row = row }
end

local function point_in_range(caster, point, feet)
    local distance = grid.distance_between(caster.pos.col, caster.pos.row, grid.width(caster.info.size),
        point.col, point.row, 1)
    if distance > feet then return false, "out_of_range" end
    if not host.grid.line_of_sight(caster.pos.col, caster.pos.row, point.col, point.row) then
        return false, "no_line_of_sight"
    end
    return true, nil, distance
end

-- Check the targets of a cast. Returns a plan { kind, targets, inside, point } or nil, reason.
local function plan_cast(ctx, caster, spell, slot, action)
    local kind = kind_of(spell)
    local plan = { kind = kind, targets = {} }
    if kind == "darts" or (kind == "attack" and spell.rays) then
        local count = (spell.darts or spell.rays) + upcast(spell, spell.darts and "darts" or "rays", slot)
        local targets, reason = target_list(ctx, caster, spell, action, count)
        if not targets then return nil, reason end
        while #targets < count do targets[#targets + 1] = targets[#targets] end
        plan.targets = targets
    elseif kind == "heal" or kind == "aid" or kind == "buff" or kind == "save" or kind == "attack" then
        local count = (spell.targets or 1) + upcast(spell, "targets", slot)
        local targets, reason = target_list(ctx, caster, spell, action, count)
        if not targets then return nil, reason end
        if not distinct(targets) then return nil, "repeated_target" end
        plan.targets = targets
    elseif kind == "area" then
        local field = spell.area.shape == "sphere" and "point" or "toward"
        local point = point_of(action, field)
        if not point then return nil, "no_" .. field end
        if field == "point" then
            local ok, reason = point_in_range(caster, point, reach_of(spell))
            if not ok then return nil, reason end
        end
        local cells, origin = M.area(caster, spell, { point = point, toward = point })
        if not cells then return nil, "no_direction" end
        plan.point = point
        plan.inside = in_area(ctx, caster, spell, cells, origin)
    elseif kind == "teleport" then
        local point = point_of(action, "point")
        if not point then return nil, "no_point" end
        local ok, reason, distance = point_in_range(caster, point, spell.teleport)
        if not ok then return nil, reason end
        if distance == 0 then return nil, "same_square" end
        local occupants = grid.occupants(caster, state.all(ctx))
        local width = grid.width(caster.info.size)
        if not grid.space_open(ctx, point.col, point.row, width) or grid.occupied(point.col, point.row, width, occupants) then
            return nil, "occupied"
        end
        plan.point = point
    elseif kind == "summon" then
        local point = point_of(action, "point")
        if not point then return nil, "no_point" end
        local ok, reason = point_in_range(caster, point, reach_of(spell))
        if not ok then return nil, reason end
        local target = action.target and state.get(ctx, action.target)
        if not target or target.conditions.dead or not hostile(caster, target) then return nil, "invalid_target" end
        if grid.distance_between(point.col, point.row, 1, target.pos.col, target.pos.row, grid.width(target.info.size)) > 5 then
            return nil, "out_of_reach"
        end
        plan.point = point
        plan.targets = { target }
    elseif kind ~= "emanation" then
        return nil, "unsupported_spell"
    end
    return plan
end

-- Cast a spell (the Magic action, or a Bonus Action spell). action: { kind = "cast", spell,
-- level (slot level; default the lowest that fits), target | targets | point | toward }.
-- Returns true, or false and a reason.
function M.cast(ctx, caster, action)
    local spell_id = action.spell
    local spell = data[spell_id]
    if not spell then return false, "unknown_spell" end
    if not M.known(caster, spell_id) then return false, "spell_not_prepared" end
    if conditions.incapacitated(caster) then return false, "incapacitated" end
    local cost = spell.cast
    if cost == "reaction" then return false, "reaction_spell" end
    if (caster.res[cost] or 0) <= 0 then return false, "no_" .. cost end
    local slot = 0
    if spell.level > 0 then
        if slot_spent_this_turn(caster) then return false, "one_slot_per_turn" end
        slot = action.level or M.lowest_slot(caster, spell.level)
        if math.type(slot) ~= "integer" or slot < spell.level then return false, "no_slot" end
        if ((caster.res.slots or {})[slot] or 0) <= 0 then return false, "no_slot" end
    end
    local plan, reason = plan_cast(ctx, caster, spell, slot, action)
    if not plan then return false, reason end

    caster.res[cost] = caster.res[cost] - 1
    if slot > 0 then spend_slot(caster, slot) else state.put(caster, "res") end
    local ids = {}
    for _, target in ipairs(plan.targets) do ids[#ids + 1] = target.id end
    state.emit(ctx, "spell_cast", { caster = caster.id, spell = spell_id, name = spell.name, level = slot,
        cast = cost, targets = ids, point = plan.point, slots_left = slot > 0 and caster.res.slots[slot] or nil })
    -- A spell with a Verbal component ends Hide (p. 183); every spell here has one.
    if caster.conditions.hidden then
        conditions.remove(ctx, caster, "hidden", "cast_spell")
        conditions.remove(ctx, caster, "invisible", "cast_spell", function(i) return i.source == "hide" end)
    end
    if spell.concentration then concentration.start(ctx, caster, spell_id, spell.duration_rounds) end
    RESOLVE[plan.kind](ctx, caster, spell_id, spell, slot, plan.targets, plan)
    return true
end

-- Spiritual Weapon's later turns (p. 165): a Bonus Action moves the force up to 20 feet and
-- repeats the attack. action: { kind = "spiritual_weapon", target, point (optional) }.
function M.spiritual_weapon(ctx, caster, action)
    local entry = caster.conditions.spiritual_weapon
    if not entry then return false, "no_spiritual_weapon" end
    if (caster.res.bonus_action or 0) <= 0 then return false, "no_bonus_action" end
    if conditions.incapacitated(caster) then return false, "incapacitated" end
    local instance = entry.instances[1]
    local spell = data.spiritual_weapon
    local point = point_of(action, "point") or { col = instance.col, row = instance.row }
    if grid.distance_between(instance.col, instance.row, 1, point.col, point.row, 1) > spell.summon_move then
        return false, "too_far"
    end
    local target = action.target and state.get(ctx, action.target)
    if not target or target.conditions.dead or not hostile(caster, target) then return false, "invalid_target" end
    if grid.distance_between(point.col, point.row, 1, target.pos.col, target.pos.row, grid.width(target.info.size)) > 5 then
        return false, "out_of_reach"
    end
    caster.res.bonus_action = caster.res.bonus_action - 1
    state.put(caster, "res")
    instance.col, instance.row = point.col, point.row
    state.put(caster, "conditions")
    state.emit(ctx, "spell_effect", { caster = caster.id, spell = "spiritual_weapon", moved_to = point,
        target = target.id })
    spell_attack(ctx, caster, target, "spiritual_weapon", spell, instance.slot, point)
    return true
end

---------------------------------------------------------------- choices for legal_actions

local function option(spell_id, spell, slot, caster)
    local out = { kind = "cast", spell = spell_id, level = slot, cast = spell.cast }
    if spell.cast == "bonus_action" then out.bonus_action = true end
    if spell.damage then
        local parts = M.damage_parts(caster, spell, slot)
        out.damage_type = parts[1].type
        out.damage = average_of(parts) * (spell.darts or spell.rays or 1)
    end
    return out
end

-- Cast options open to `caster` now: one per sensible target or aim. Misty Step is not listed
-- (rules.apply takes any legal destination).
function M.options(ctx, caster)
    local out = {}
    local casting = caster.stats.spellcasting
    if not casting or conditions.incapacitated(caster) then return out end
    local known = {}
    for _, id in ipairs(casting.cantrips or {}) do known[#known + 1] = id end
    for _, id in ipairs(casting.prepared or {}) do known[#known + 1] = id end
    local everyone = state.all(ctx)
    for _, spell_id in ipairs(known) do
        local spell = data[spell_id]
        local slot = 0
        if spell.level > 0 then slot = (not slot_spent_this_turn(caster)) and M.lowest_slot(caster, spell.level) or nil end
        local kind = kind_of(spell)
        local usable = slot ~= nil and spell.cast ~= "reaction" and (caster.res[spell.cast] or 0) > 0
        if usable and kind ~= "teleport" then
            local function try(fields)
                local action = option(spell_id, spell, slot, caster)
                for key, value in pairs(fields) do action[key] = value end
                if plan_cast(ctx, caster, spell, slot, action) then out[#out + 1] = action end
            end
            if kind == "emanation" then
                if not caster.conditions[spell.effect] then try({}) end
            elseif kind == "area" then
                local field = spell.area.shape == "sphere" and "point" or "toward"
                for _, other in ipairs(everyone) do
                    if hostile(caster, other) and not other.conditions.dead then
                        try({ [field] = { col = other.pos.col, row = other.pos.row }, target = other.id })
                    end
                end
            elseif kind == "aid" or (kind == "buff" and (spell.targets or 1) > 1) then
                local picks = {}
                local count = (spell.targets or 1) + upcast(spell, "targets", slot)
                for _, other in ipairs(everyone) do
                    if #picks < count and not hostile(caster, other) and not other.conditions[spell.effect or "aided"]
                        and valid_target(ctx, caster, spell, other) then
                        picks[#picks + 1] = other.id
                    end
                end
                if #picks > 0 then try({ targets = picks }) end
            else
                for _, other in ipairs(everyone) do
                    local wanted = true
                    if kind == "heal" then wanted = other.health.hp < other.health.max end
                    if kind == "buff" then wanted = not other.conditions[spell.effect] end
                    if wanted then
                        if kind == "summon" then
                            if not caster.conditions.spiritual_weapon then
                                try({ target = other.id, point = { col = other.pos.col, row = other.pos.row } })
                            end
                        elseif spell.darts or spell.rays then
                            try({ targets = { other.id } })
                        else
                            try({ target = other.id })
                        end
                    end
                end
            end
        end
    end
    local weapon = caster.conditions.spiritual_weapon
    if weapon and (caster.res.bonus_action or 0) > 0 then
        local instance = weapon.instances[1]
        local parts = M.damage_parts(caster, data.spiritual_weapon, instance.slot)
        for _, other in ipairs(everyone) do
            if hostile(caster, other) and not other.conditions.dead then
                local d = grid.distance_between(instance.col, instance.row, 1, other.pos.col, other.pos.row,
                    grid.width(other.info.size))
                if d <= data.spiritual_weapon.summon_move then
                    local point = { col = instance.col, row = instance.row }
                    if d > 5 then point = { col = other.pos.col, row = other.pos.row } end
                    out[#out + 1] = { kind = "spiritual_weapon", target = other.id, point = point,
                        damage_type = "force", damage = average_of(parts), bonus_action = true }
                end
            end
        end
    end
    return out
end

return M
