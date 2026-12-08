-- The rules interface (planning/battle-lua.md "The rules interface"): begin, legal_actions,
-- apply, end_turn, outcome, plus pending() for a move paused on reactions. Each call reads and
-- writes the ECS and keeps nothing between calls.
--
-- Encounter table: { heroes = { {id, name, class, build, level, col, row} or
--   {sheet = <character sheet>, id (default the sheet's id), name, col, row} },
--   monsters = { {id, name, kind, col, row} }, lighting = "bright" | "dim" | "darkness" | "sunlight",
--   surprised = { ids }, surprised_side = "heroes" | "enemies" }.

local util = require("rules.util")
local state = require("rules.state")
local stats = require("rules.stats")
local conditions = require("rules.conditions")
local movement = require("rules.movement")
local reactions = require("rules.reactions")
local initiative = require("rules.initiative")
local outcome = require("rules.outcome")
local turn = require("rules.turn")
local actions = require("rules.actions")
local monsters = require("data.monsters")
local heroes = require("data.heroes")
local sheet = require("rules.sheet")

local M = {}

local LIGHTING = { bright = true, dim = true, darkness = true, sunlight = true }

local function running()
    local battle = ecs.get_resource("battle.state")
    return battle ~= nil and battle.phase == "running"
end

local function check_square(entry, label)
    assert(type(entry.id) == "string" and entry.id ~= "", label .. " needs a string id")
    assert(math.type(entry.col) == "integer" and math.type(entry.row) == "integer",
        label .. " " .. entry.id .. " needs integer col and row")
end

--- Make one combatant entity (no initiative, no turn order). entry = { id, col, row, name, and for
--- heroes sheet | class, build, level; for monsters kind, in_lair, and the overrides hp, ac,
--- summoner, spell (a summoned creature: rules/summons.lua) }. side = "heroes" | "monsters" (or a
--- summoner's side). Returns the entity.
function M.spawn(entry, side)
    local combatant_stats, hp, kind, level, start
    if side == "heroes" and entry.sheet then
        local built, reason = sheet.combatant(entry.sheet)
        assert(built, "hero " .. entry.id .. ": " .. tostring(reason))
        combatant_stats, hp, start = built.stats, built.hp, built.resources
        kind, level = combatant_stats.class, combatant_stats.level
    elseif side == "heroes" and not entry.summoner then
        local class = entry.class or "fighter"
        local build_id = entry.build or heroes.default_build[class]
        local build, class_data
        combatant_stats, build, class_data = stats.hero(class, build_id, entry.level or 1)
        hp = build.hp[combatant_stats.level]
        kind, level = class, combatant_stats.level
        start = stats.starting_resources(combatant_stats, build, class_data, nil)
    else
        assert(monsters[entry.kind], "unknown monster kind " .. tostring(entry.kind))
        combatant_stats = stats.monster(entry.kind)
        hp = monsters[entry.kind].hp
        kind = entry.kind
        combatant_stats.in_lair = entry.in_lair or nil
        if entry.ac then combatant_stats.ac, combatant_stats.base_ac = entry.ac, entry.ac end
        hp = entry.hp or hp
        start = stats.starting_resources(combatant_stats, nil, nil, monsters[entry.kind])
    end
    local entity = ecs.spawn()
    ecs.set(entity, "Combatant", { id = entry.id, name = entry.name or combatant_stats.name or entry.id, side = side,
        kind = kind, level = level, size = combatant_stats.size, player = side == "heroes" and not entry.summoner,
        summoner = entry.summoner, spell = entry.spell })
    ecs.set(entity, "Position", { col = entry.col, row = entry.row })
    ecs.set(entity, "Health", { hp = hp, max = hp, temp = 0 })
    ecs.set(entity, "Stats", combatant_stats)
    ecs.set(entity, "DeathSaves", { successes = 0, failures = 0, stable = false })
    ecs.set(entity, "Conditions", {})
    ecs.set(entity, "Resources", { action = 1, bonus_action = 1, reaction = 1, movement_ft = combatant_stats.speed,
        turn_count = 0, turn = {}, uses = start.uses, slots = start.slots, ammunition = start.ammunition,
        thrown = start.thrown })
    return entity
end

--- A combatant from a character sheet: { stats, hp, uses, slots }, or nil and the reason
--- (rules/sheet.lua).
M.combatant_from_sheet = sheet.combatant

--- Start a battle: spawn the combatants, roll initiative, start the first turn.
function M.begin(encounter)
    assert(type(encounter) == "table", "rules.begin needs an encounter table")
    local lighting = encounter.lighting or "bright"
    assert(LIGHTING[lighting], "unknown lighting " .. tostring(lighting))
    for _, entity in ipairs(ecs.query({ "Combatant" })) do ecs.despawn(entity) end
    local index, ids, seen = {}, {}, {}
    local function add(list, side, label)
        for _, given in ipairs(list or {}) do
            local entry = given
            if given.sheet and given.id == nil then
                entry = util.copy(given)
                entry.id = type(given.sheet) == "table" and given.sheet.id or nil
            end
            check_square(entry, label)
            assert(not seen[entry.id], "duplicate combatant id " .. entry.id)
            seen[entry.id] = true
            index[entry.id] = M.spawn(entry, side)
            ids[#ids + 1] = entry.id
        end
    end
    add(encounter.heroes, "heroes", "hero")
    add(encounter.monsters, "enemies", "monster")
    assert(#ids > 0, "an encounter needs combatants")
    -- Water squares the level data gives the encounter (`water = { { col, row } }`, keyed by the grid key as a string) until the host
    -- reports them (rules/grid.lua M.water).
    local water = {}
    for _, square in ipairs(encounter.water or {}) do
        water[tostring(require("rules.grid").key(square.col or square[1], square.row or square[2]))] = true
    end
    state.set_rules_resource({ index = index, ids = ids, lighting = lighting, water = water })
    local ctx = state.new_ctx()
    local surprised = util.set(encounter.surprised)
    for _, view in ipairs(state.all(ctx)) do
        if encounter.surprised_side and view.info.side == encounter.surprised_side then surprised[view.id] = true end
    end
    state.emit(ctx, "battle_start", { heroes = #(encounter.heroes or {}), monsters = #(encounter.monsters or {}),
        lighting = lighting, seed = encounter.seed, level_id = encounter.level_id })
    local order, by_id = initiative.roll(ctx, state.all(ctx), surprised)
    state.set_turn({ round = 1, order = order, index = 1, active = order[1], initiative = by_id })
    ecs.set_resource("battle.state", { phase = "running" })
    state.emit(ctx, "round_start", { round = 1 })
    turn.round_start(ctx)
    turn.begin(ctx, order[1])
    if state.get(ctx, order[1]).conditions.dead then turn.advance(ctx, order[1]) end
    return true, ctx.events
end

--- The actions `id` may take now: the reaction choices of a paused move, else the active
--- combatant's actions (an empty list for anyone else).
function M.legal_actions(id)
    if not running() then return {} end
    local ctx = state.new_ctx()
    local current = state.turn()
    local pending = current.pending
    if pending and pending.offers and #pending.offers > 0 then return reactions.choices(ctx, id) end
    if current.active ~= id or outcome.decided(ctx) then return {} end
    local view = state.get(ctx, id)
    if not view then return {} end
    return actions.legal(ctx, view)
end

-- A status instance with `one_thing = true` (Cunning Strike's Daze p. 63, Abjure Foes p. 81): on
-- its turn the creature can move, take an action or take a Bonus Action, only one of them. Once it
-- has used one, the other two are gone (event `one_thing_used`).
local ALL_THREE = { "action", "bonus_action", "movement_ft" }
local function one_thing_only(ctx, view, before, action)
    local limits = conditions.instances_with(view, "one_thing")
    if #limits == 0 then return end
    -- `one_thing = true` limits all three; a list limits only those (`{ "action", "bonus_action" }`).
    local keys = {}
    for _, instance in ipairs(limits) do
        for _, key in ipairs(instance.one_thing == true and ALL_THREE or instance.one_thing) do
            if not util.contains(keys, key) then keys[#keys + 1] = key end
        end
    end
    local used = nil
    for _, key in ipairs(keys) do
        if (view.res[key] or 0) < (before[key] or 0) then used = used or key end
    end
    if not used then return end
    local lost = {}
    for _, key in ipairs(keys) do
        if key ~= used and (view.res[key] or 0) > 0 then
            view.res[key] = 0
            lost[#lost + 1] = key
        end
    end
    if #lost == 0 then return end
    state.put(view, "res")
    state.emit(ctx, "one_thing_used", { who = view.id, used = used, lost = lost, action_kind = action.kind })
end

-- Hook action_done: after an action is resolved, the actor's features learn what it spent
-- (`used`: "action", "bonus_action", "reaction"): Blink Steps after the Attack or Magic action,
-- Merge with Shadows ending, Fleet Step after a Bonus Action.
local function action_done(ctx, id, before, action)
    local view = state.get(ctx, id)
    if not view or view.conditions.dead then return end
    local used = {}
    for _, key in ipairs({ "action", "bonus_action", "reaction" }) do
        if (view.res[key] or 0) < (before[key] or 0) then used[#used + 1] = key end
    end
    require("rules.features").run("action_done", ctx, { actor = view, action = action, used = used }, { view })
end

--- Resolve an action. Returns true, events or false, reason.
function M.apply(id, action)
    if not running() then return false, "not_running" end
    if type(action) ~= "table" or type(action.kind) ~= "string" then return false, "bad_action" end
    local ctx = state.new_ctx()
    local view = state.get(ctx, id)
    if not view then return false, "unknown_combatant" end
    if outcome.decided(ctx) then return false, "battle_over" end
    local current = state.turn()
    local pending = current.pending
    if pending and pending.offers and #pending.offers > 0 then
        if pending.offers[1].reactor ~= id then return false, "pending_reaction" end
        local spent = { reaction = view.res.reaction }
        local ok, reason = reactions.respond(ctx, view, action)
        if not ok then return false, reason end
        action_done(ctx, id, spent, action)
        actions.release_grapples(ctx)
        return true, ctx.events
    end
    if action.kind == "decline" then return false, "no_pending_reaction" end
    if current.active ~= id then return false, "not_your_turn" end
    if action.kind == "end_turn" then return M.end_turn(id) end
    if view.conditions.dead then return false, "dead" end
    local handler = actions.HANDLERS[action.kind]
    if not handler then return false, "unknown_action" end
    if conditions.incapacitated(view) and not actions.WHILE_INCAPACITATED[action.kind] then
        return false, "incapacitated"
    end
    local before = { action = view.res.action, bonus_action = view.res.bonus_action, movement_ft = view.res.movement_ft,
        reaction = view.res.reaction }
    local ok, reason = handler(ctx, view, action)
    if not ok then return false, reason end
    action_done(ctx, id, before, action)
    one_thing_only(ctx, view, before, action)
    -- Movement a feature grants "immediately" (Tactical Shift, Remarkable Athlete) lasts until the
    -- combatant does something other than move.
    local turn_state = movement.turn_of(view)
    if action.kind == "move" or turn_state.free_move_new then
        turn_state.free_move_new = nil
        state.put(view, "res")
    else
        movement.clear_free_move(view)
    end
    actions.release_grapples(ctx)
    return true, ctx.events
end

--- End `id`'s turn (open reaction offers are declined) and start the next combatant's turn.
function M.end_turn(id)
    if not running() then return false, "not_running" end
    local ctx = state.new_ctx()
    local current = state.turn()
    if current.active ~= id then return false, "not_your_turn" end
    -- Between turns (a Legendary Action window), declining every offer starts the next turn.
    local between = current.pending and current.pending.between_turns
    reactions.decline_all(ctx)
    if between then
        actions.release_grapples(ctx)
        return true, ctx.events
    end
    current = state.turn()
    if current.pending then
        current.pending = nil
        state.set_turn(current)
    end
    turn.finish(ctx, id)
    -- Legendary Actions (rules/legendary.lua) come right after another creature's turn.
    if not require("rules.legendary").open(ctx, id) then turn.next(ctx) end
    actions.release_grapples(ctx)
    return true, ctx.events
end

--- nil while the fight is on, else { winner = "heroes" | "enemies" | "none", reason }.
function M.outcome()
    if not state.turn() then return nil end
    return outcome.result(state.new_ctx())
end

--- The move paused on reactions, or nil: { mover, reactor, kind, attacks }.
function M.pending()
    local current = state.turn()
    local pending = current and current.pending
    if not pending or not pending.offers or #pending.offers == 0 then return nil end
    local offer = pending.offers[1]
    return { mover = pending.mover, reactor = offer.reactor, kind = offer.kind, attacks = offer.attacks }
end

return M
