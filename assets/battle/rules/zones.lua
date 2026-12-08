-- Persistent zones: areas a spell leaves behind (Spirit Guardians' emanation, Cloudkill's drifting
-- cloud, Wall of Fire, Spike Growth, Sleet Storm, Hunger of Hadar ...). Owner: agent G; the
-- contract is in rules/features/HOOKS.md, "Spell engines (G)".
--
-- A zone is a status instance on its caster, named "zone_<spell id>", so it ends by itself with the
-- caster's Concentration or at its `ends` turn (rules/conditions.lua) and survives a script reload.
-- Its fields (the data of a spell's `persist`, see below):
--   zone = true, spell, source (caster id), slot, shape = { shape, size, height, width },
--   origin = { col, row } and toward (a placed zone), follows = true (an Emanation that moves with
--   its source), squares = { { col, row } ... } (kept current: rules/sight.lua reads it with
--   `heavily_obscured`), difficult, blocks, triggers = { enter, turn_start, turn_end, per_5ft },
--   once_per_turn (default true), affects = "hostile" (default) | "allies" | "all", parts (damage),
--   save = { ability, half }, dc, effects (on_fail effect list), drift = { ft } (moves away from the
--   caster at the start of the caster's turn), on_cast (the creatures inside are affected at once).
--
-- The spell's data says all that in `persist` (rules/spells.lua kind "persist"), or effect code
-- calls `zones.create` itself. rules/spells.lua calls the turn and movement entry points below from
-- the places that already ran Spirit Guardians (guardian_cost, guardian_entered, guardian_turn_end,
-- follow_command), so no other module needs a change.

local state = require("rules.state")
local grid = require("rules.grid")
local area = require("rules.area")
local conditions = require("rules.conditions")
local damage = require("rules.damage")
local util = require("rules.util")

local M = {}

-- The step cost a wall (a `blocks` zone) adds: more than any Speed, so the square cannot be entered.
M.BLOCKED = 1000

local function status_name(spell_id) return "zone_" .. spell_id end
M.status_name = status_name

local function stamp()
    local turn = state.turn()
    if not turn then return "setup" end
    return turn.round .. ":" .. turn.index
end

local function set_of(squares)
    local set = {}
    for _, square in ipairs(squares) do set[grid.key(square.col, square.row)] = true end
    return set
end

-- Whether a creature of `width` squares standing at (col, row) has any square in `set`.
local function inside_at(set, col, row, width)
    for _, square in ipairs(grid.cells(col, row, width)) do
        if set[grid.key(square.col, square.row)] then return true end
    end
    return false
end

--- Every zone in the fight: a list of { holder = view, name, instance, set } in encounter order.
function M.all(ctx)
    local out = {}
    for _, holder in ipairs(state.all(ctx)) do
        for _, name in ipairs(conditions.present(holder)) do
            if name:sub(1, 5) == "zone_" then
                for _, instance in ipairs(holder.conditions[name].instances or {}) do
                    if instance.zone then
                        out[#out + 1] = { holder = holder, name = name, instance = instance,
                            set = set_of(instance.squares or {}) }
                    end
                end
            end
        end
    end
    return out
end

-- The spec rules/area.lua draws the zone's squares from, for a source standing at `at` (a position,
-- for a zone that follows it) or the zone's own origin.
local function spec_of(rec, holder, at)
    local instance = rec.instance or rec
    local spec = { shape = instance.shape.shape, size = instance.shape.size, height = instance.shape.height,
        width = instance.shape.width, include_origin = instance.include_origin }
    if instance.follows then
        spec.source = { pos = at or holder.pos, info = holder.info }
    else
        spec.origin = instance.origin
        spec.toward = instance.toward
    end
    return spec
end

-- The squares of a zone's shape. A `shell` zone (a ring or a dome: Wall of Force's hemisphere, a Wall of
-- Fire ring) keeps only the outer square-thick band of its Sphere or Cylinder.
local function squares_of(ctx, rec, holder, at)
    local spec = spec_of(rec, holder, at)
    local template = area.template(ctx, spec)
    local squares = template and template.squares or {}
    local instance = rec.instance or rec
    if instance.shell and spec.size > 5 then
        spec.size = spec.size - 5
        local inner = area.template(ctx, spec)
        if inner then
            local drop = set_of(inner.squares)
            local kept = {}
            for _, square in ipairs(squares) do
                if not drop[grid.key(square.col, square.row)] then kept[#kept + 1] = square end
            end
            squares = kept
        end
    end
    return squares
end

-- Recompute and store a zone's squares.
local function refresh(ctx, rec)
    rec.instance.squares = squares_of(ctx, rec, rec.holder)
    rec.set = set_of(rec.instance.squares)
    state.put(rec.holder, "conditions")
end

--- Make a zone for `caster`'s `spell` (a data entry) cast with `slot`. `plan` is the cast's plan
--- from the area check (plan.area = the template, plan.point the origin, plan.inside the creatures in
--- it). `persist` is the zone's data (default `spell.persist`, fields above). Returns the record.
function M.create(ctx, caster, spell, slot, plan, persist)
    persist = persist or spell.persist
    local template = assert(plan.area, "a zone needs the cast's area plan")
    local instance = {
        zone = true, spell = spell.id, source = caster.id, slot = slot,
        shape = { shape = spell.area.shape, size = spell.area.size, height = spell.area.height,
            width = spell.area.width },
        origin = plan.point and { col = plan.point.col, row = plan.point.row } or nil,
        toward = template.toward, follows = persist.follows and true or nil,
        shell = persist.shell, include_origin = persist.include_origin, move = persist.move, silence = persist.silence, antimagic = persist.antimagic,
        blocks_sight = persist.blocks_sight, blocks_effects = persist.blocks_effects,
        squares = template.squares, heavily_obscured = persist.heavily_obscured, difficult = persist.difficult,
        blocks = persist.blocks, blocks_types = persist.blocks_types, blocks_except_types = persist.blocks_except_types,
        triggers = persist.triggers or {}, once_per_turn = persist.once_per_turn,
        affects = persist.affects or "hostile", parts = persist.parts, save = persist.save, dc = persist.dc,
        effects = persist.effects, drift = persist.drift, half_cover = persist.half_cover,
        three_quarters_cover = persist.three_quarters_cover, total_cover = persist.total_cover,
        move_multiplier = persist.move_multiplier,
        concentration = spell.concentration and caster.id or nil,
        ends = (not spell.concentration and spell.duration_rounds) and
            { at = "turn_start", of = caster.id, turn = (caster.res.turn_count or 0) + spell.duration_rounds } or nil,
    }
    local name = status_name(spell.id)
    if persist.shell or persist.include_origin then instance.squares = squares_of(ctx, { instance = instance }, caster) end
    if persist.panel then
        -- A wall of panels with Hit Points (Wall of Stone: 10-ft panels, AC and HP each): a panel is
        -- `squares_per` squares of the wall in order from its origin.
        instance.panels = {}
        local per = persist.panel.squares_per or 2
        for index, square in ipairs(instance.squares) do
            local number = (index - 1) // per + 1
            instance.panels[number] = instance.panels[number] or { hp = persist.panel.hp, ac = persist.panel.ac,
                squares = {} }
            local list = instance.panels[number].squares
            list[#list + 1] = { col = square.col, row = square.row }
        end
        instance.panel_immune = persist.panel.immune
    end
    conditions.add(ctx, caster, name, instance)
    state.emit(ctx, "zone_created", { spell = spell.id, source = caster.id, area = area.event(template) })
    local instances = caster.conditions[name].instances
    local made = instances[#instances]
    return { holder = caster, name = name, instance = made, set = set_of(made.squares) }
end

local function applies(rec, target)
    local instance = rec.instance
    if target.conditions.dead then return false end
    local same = target.info.side == rec.holder.info.side
    if instance.affects == "hostile" then return not same end
    if instance.affects == "allies" then return same end
    return true
end

--- One zone's effect on `target`: `why` is "cast", "entered", "turn_start", "turn_end" or "moved".
--- A creature is affected once per turn by the same zone unless `once_per_turn = false`. The save
--- (if any) and the damage are the caster's spell's (dc, rolled damage, halving), then the zone's
--- `effects` apply on a failure. Effect code may add `zone_trigger(ctx, rec, target, why, result)`.
--- Returns the save result or true, or nil when nothing happened.
function M.trigger(ctx, rec, target, why)
    local instance = rec.instance
    if not applies(rec, target) then return nil end
    -- The spell's code may stop or take over the trigger (`zone_before` returns false: Conjure Elemental).
    local gate = require("rules.spells").def_of(require("rules.spells").DATA[instance.spell])
    if gate and gate.zone_before and gate.zone_before(ctx, rec, target, why) == false then return nil end
    if instance.once_per_turn ~= false then
        instance.once = instance.once or {}
        if instance.once[target.id] == stamp() then return nil end
        instance.once[target.id] = stamp()
        state.put(rec.holder, "conditions")
    end
    local spells = require("rules.spells")
    local spell = spells.DATA[instance.spell]
    local caster = state.get(ctx, instance.source) or rec.holder
    state.emit(ctx, "zone_effect", { spell = instance.spell, source = instance.source, target = target.id, why = why })
    if target.id ~= caster.id then spells.break_time_stop(ctx, caster.id, "affected_other") end
    local rolled = nil
    if instance.parts then
        rolled = spells.roll_damage(ctx, caster, instance.spell, spell, instance.slot or 0, instance.parts, 1)
    end
    local result = true
    if instance.save then
        local like = setmetatable({ save = instance.save, on_fail = instance.effects }, { __index = spell })
        result = spells.save_against(ctx, caster, target, instance.spell, like, rolled, nil, {})
    else
        if rolled and #rolled > 0 then
            damage.apply(ctx, target, rolled, { source = caster.id, cause = "spell", spell = instance.spell })
        end
        spells.apply_effects(ctx, caster, target, instance.spell, instance.effects, {})
    end
    local def = spells.def_of(spell)
    if def and def.zone_trigger then def.zone_trigger(ctx, rec, target, why, result) end
    return result
end

-- Whether a `blocks` zone stops `mover`: every creature, or only `blocks_types`, or all but
-- `blocks_except_types` (Antilife Shell stops the living, not Constructs or Undead).
local function blocks_mover(instance, mover)
    local kind = mover.stats.creature_type
    if instance.blocks_types and not util.contains(instance.blocks_types, kind) then return false end
    if instance.blocks_except_types and util.contains(instance.blocks_except_types, kind) then return false end
    return true
end

--- Extra feet a step into (col, row) costs `mover`: +5 in a `difficult` zone (unless the level already
--- makes the square difficult), and M.BLOCKED in a `blocks` zone (a wall nobody steps into). A hook of rules/movement.lua through spells.guardian_cost.
function M.step_cost(ctx, mover, col, row)
    local extra = 0
    local width = grid.width(mover.info.size)
    for _, rec in ipairs(M.all(ctx)) do
        if inside_at(rec.set, col, row, width) then
            if rec.instance.blocks and blocks_mover(rec.instance, mover) then return M.BLOCKED end
            if rec.instance.difficult and extra == 0 and not grid.difficult(ctx, col, row) then extra = 5 end
        end
    end
    return extra
end

--- After `mover` stepped from `before`: enter and per-5-feet triggers of the zones it walked into,
--- and for a zone that follows `mover` (Spirit Guardians) the creatures the zone now reaches.
function M.entered(ctx, mover, before)
    local width = grid.width(mover.info.size)
    for _, rec in ipairs(M.all(ctx)) do
        local triggers = rec.instance.triggers
        if rec.instance.follows and rec.holder.id == mover.id then
            local old_set = set_of(squares_of(ctx, rec, rec.holder, before))
            refresh(ctx, rec)
            if triggers.enter then
                for _, other in ipairs(state.all(ctx)) do
                    local o_width = grid.width(other.info.size)
                    if other.id ~= mover.id and inside_at(rec.set, other.pos.col, other.pos.row, o_width)
                        and not inside_at(old_set, other.pos.col, other.pos.row, o_width) then
                        M.trigger(ctx, rec, other, "entered")
                    end
                end
            end
        elseif inside_at(rec.set, mover.pos.col, mover.pos.row, width) then
            local was = inside_at(rec.set, before.col, before.row, width)
            if triggers.per_5ft or (triggers.enter and not was) then
                M.trigger(ctx, rec, mover, was and "moved" or "entered")
            end
        end
    end
end

--- Move a placed zone to a new origin (and aim); creatures it newly reaches get the enter trigger.
function M.move(ctx, rec, origin, toward)
    local old = rec.set
    rec.instance.origin = { col = origin.col, row = origin.row }
    rec.instance.toward = toward
    refresh(ctx, rec)
    state.emit(ctx, "zone_moved", { spell = rec.instance.spell, source = rec.instance.source, to = rec.instance.origin })
    if rec.instance.triggers.enter then
        for _, other in ipairs(state.all(ctx)) do
            local w = grid.width(other.info.size)
            if inside_at(rec.set, other.pos.col, other.pos.row, w) and not inside_at(old, other.pos.col, other.pos.row, w) then
                M.trigger(ctx, rec, other, "entered")
            end
        end
    end
end

local function sign(n) return n > 0 and 1 or (n < 0 and -1 or 0) end

--- The square a zone moving from `from` toward `to` reaches when it stops at the first creature's
--- space (Flaming Sphere's ram): the end square, and the creature it ran into (nil when none).
function M.ram_path(ctx, rec, from, to)
    local col, row = from.col, from.row
    while col ~= to.col or row ~= to.row do
        col, row = col + sign(to.col - col), row + sign(to.row - row)
        for _, other in ipairs(state.all(ctx)) do
            if not other.conditions.dead and inside_at(set_of({ { col = col, row = row } }), other.pos.col,
                other.pos.row, grid.width(other.info.size)) then
                return { col = col, row = row }, other
            end
        end
    end
    return { col = col, row = row }, nil
end

--- A zone that ran into `target` affects it at once, whatever it already did this turn.
function M.ram(ctx, rec, target)
    if rec.instance.once then rec.instance.once[target.id] = nil end
    return M.trigger(ctx, rec, target, "rammed")
end

-- A drifting zone (Cloudkill) moves away from its caster at the start of the caster's turn.
local function drift(ctx, rec)
    local instance = rec.instance
    local cols, rows = host.grid.size()
    local steps = (instance.drift.ft or 0) // 5
    local dx, dy = sign(instance.origin.col - rec.holder.pos.col), sign(instance.origin.row - rec.holder.pos.row)
    if dx == 0 and dy == 0 then dx = 1 end
    local col = math.max(0, math.min(cols - 1, instance.origin.col + dx * steps))
    local row = math.max(0, math.min(rows - 1, instance.origin.row + dy * steps))
    M.move(ctx, rec, { col = col, row = row }, instance.toward)
end

--- The start of `view`'s turn: its own drifting zones move, then each zone it stands in with a
--- `turn_start` trigger affects it.
function M.turn_start(ctx, view)
    for _, rec in ipairs(M.all(ctx)) do
        if rec.instance.drift and rec.holder.id == view.id then drift(ctx, rec) end
    end
    for _, rec in ipairs(M.all(ctx)) do
        if rec.instance.triggers.turn_start
            and inside_at(rec.set, view.pos.col, view.pos.row, grid.width(view.info.size)) then
            M.trigger(ctx, rec, view, "turn_start")
        end
    end
end

--- The end of `view`'s turn: each zone it stands in with a `turn_end` trigger affects it.
function M.turn_end(ctx, view)
    for _, rec in ipairs(M.all(ctx)) do
        if rec.instance.triggers.turn_end
            and inside_at(rec.set, view.pos.col, view.pos.row, grid.width(view.info.size)) then
            M.trigger(ctx, rec, view, "turn_end")
        end
    end
end

--- Damage the wall panel standing on `square` (a { col, row } of a zone made with `persist.panel`): the
--- panel loses `amount` Hit Points unless `damage_type` is one it is immune to; at 0 its squares leave the
--- zone (a breach: creatures can pass). Returns the panel's Hit Points left, or nil when no panel is there.
function M.damage_wall(ctx, rec, square, amount, damage_type)
    local instance = rec.instance
    for _, panel in ipairs(instance.panels or {}) do
        for _, own in ipairs(panel.squares) do
            if own.col == square.col and own.row == square.row then
                if util.contains(instance.panel_immune, damage_type) then return panel.hp end
                panel.hp = math.max(0, panel.hp - amount)
                if panel.hp == 0 then
                    local gone = set_of(panel.squares)
                    local kept = {}
                    for _, left in ipairs(instance.squares) do
                        if not gone[grid.key(left.col, left.row)] then kept[#kept + 1] = left end
                    end
                    instance.squares = kept
                    rec.set = set_of(kept)
                    state.emit(ctx, "wall_breached", { spell = instance.spell, source = instance.source,
                        squares = panel.squares })
                end
                state.put(rec.holder, "conditions")
                return panel.hp
            end
        end
    end
    return nil
end

--- Whether a zone with `field` set (`blocks_sight`, `blocks_effects`) stands between two squares: the
--- straight line from (from_col, from_row) to (to_col, to_row) crosses one of its squares (not the two ends).
--- Sight and cover code and spell targeting ask it.
function M.blocks_line(ctx, from_col, from_row, to_col, to_row, field)
    for _, rec in ipairs(M.all(ctx)) do
        if rec.instance[field] then
            for _, square in ipairs(rec.instance.squares or {}) do
                local end_a = square.col == from_col and square.row == from_row
                local end_b = square.col == to_col and square.row == to_row
                if not end_a and not end_b and grid.intersects(from_col, from_row, to_col, to_row, square.col, square.row) then
                    return true
                end
            end
        end
    end
    return false
end

--- Why `caster` cannot cast `spell` where it stands, or nil: "silenced" (a Verbal component inside a
--- `silence` zone: Silence) or "antimagic_field" (any spell inside an `antimagic` zone).
function M.cast_blocked(ctx, caster, spell)
    for _, rec in ipairs(M.all(ctx)) do
        if inside_at(rec.set, caster.pos.col, caster.pos.row, grid.width(caster.info.size)) then
            if rec.instance.antimagic then return "antimagic_field" end
            if rec.instance.silence and util.contains(spell.components, "v") then return "silenced" end
        end
    end
    return nil
end

--- The zone `caster` made with `spell_id` (a record of M.all), or nil.
function M.of(ctx, caster, spell_id)
    for _, rec in ipairs(M.all(ctx)) do
        if rec.instance.source == caster.id and rec.instance.spell == spell_id then return rec end
    end
    return nil
end

--- The creatures a zone covers now (the views in its squares), for effect code and tactics.
function M.occupants(ctx, rec)
    local out = {}
    for _, view in ipairs(state.all(ctx)) do
        if not view.conditions.dead and inside_at(rec.set, view.pos.col, view.pos.row, grid.width(view.info.size)) then
            out[#out + 1] = view
        end
    end
    return out
end

return M
