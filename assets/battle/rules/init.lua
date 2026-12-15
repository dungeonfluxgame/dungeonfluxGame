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

-- What each combatant's Stats were built from, by id: { side, entry (the spawn fields that choose
-- the stat block), base (the Stats as built), base_hp }. M.refresh builds them again after a data
-- reload.
local STAT_SOURCES = "battle.stat_sources"
-- The spawn entry's fields that choose the stat block.
local SOURCE_FIELDS = { "id", "sheet", "class", "build", "level", "kind", "in_lair", "ac", "hp", "summoner", "ally", "duel_spell", "kit" }

local function running()
    local battle = ecs.get_resource("battle.state")
    return battle ~= nil and battle.phase == "running"
end

local function check_square(entry, label)
    assert(type(entry.id) == "string" and entry.id ~= "", label .. " needs a string id")
    assert(math.type(entry.col) == "integer" and math.type(entry.row) == "integer",
        label .. " " .. entry.id .. " needs integer col and row")
end

-- The stat block `entry` names: its Stats, Hit Point maximum, kind, level and starting resources.
local function build(entry, side)
    local combatant_stats, hp, kind, level, start
    if side == "heroes" and entry.sheet then
        local built, reason = sheet.combatant(entry.sheet)
        assert(built, "hero " .. entry.id .. ": " .. tostring(reason))
        combatant_stats, hp, start = built.stats, built.hp, built.resources
        kind, level = combatant_stats.class, combatant_stats.level
    elseif (side == "heroes" or entry.class and not entry.kind) and not entry.summoner and not entry.ally then
        -- A rival adventurer uses a class build. Player control still
        -- comes solely from its side in spawn(), including on reload.
        local class = entry.class or "fighter"
        local build_id = entry.build or heroes.default_build[class]
        local build, class_data
        combatant_stats, build, class_data = stats.hero(class, build_id, entry.level or 1, entry.kit)
        if entry.ac then combatant_stats.ac, combatant_stats.base_ac = entry.ac, entry.ac end
        hp = entry.hp or build.hp[combatant_stats.level]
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
    -- An exhibition duelist has one innate spell, on either team. Preserve the underlying
    -- creature's defences, equipment and normal actions if no safe cast is offered.
    if entry.duel_spell then
        hp = 80
        combatant_stats.duel_spell = entry.duel_spell
        combatant_stats.spellcasting = stats.innate_casting({
            spellcasting = { ability = "int", attack = 8, dc = 16, at_will = { entry.duel_spell } },
        }, combatant_stats.abilities, combatant_stats.proficiency)
        start.slots = {}
    end
    return combatant_stats, hp, kind, level, start
end

--- Make one combatant entity (no initiative, no turn order). entry = { id, col, row, name, and for
--- heroes sheet | class, build, level; for monsters kind, in_lair, and the overrides hp, ac,
--- summoner, spell (a summoned creature: rules/summons.lua) }. side = "heroes" | "monsters" (or a
--- summoner's side). Returns the entity.
function M.spawn(entry, side)
    local combatant_stats, hp, kind, level, start = build(entry, side)
    local source = { side = side, entry = {}, base = util.copy(combatant_stats), base_hp = hp }
    for _, field in ipairs(SOURCE_FIELDS) do source.entry[field] = entry[field] end
    local sources = ecs.get_resource(STAT_SOURCES) or {}
    sources[entry.id] = source
    ecs.set_resource(STAT_SOURCES, sources)
    local entity = ecs.spawn()
    ecs.set(entity, "Combatant", { id = entry.id, name = entry.name or combatant_stats.name or entry.id, side = side,
        kind = kind, level = level, size = combatant_stats.size,
        player = side == "heroes" and not entry.summoner and not entry.ally,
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
    ecs.set_resource(STAT_SOURCES, {})
    ecs.set_resource("battle.reinforcements", encounter.reinforcements or {})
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
    M.publish()
    return true, ctx.events
end

-- Rebuilds one combatant's Stats from `source` (see M.refresh); returns whether anything changed.
local function refresh_one(ctx, id, source)
    local view = state.get(ctx, id)
    if not view then return false end
    source.entry.id = id
    local fresh, hp = build(source.entry, source.side)
    local form = view.res.form
    local own = form and form.stats or view.stats
    local merged = util.copy(fresh)
    for key, value in pairs(own) do
        if not util.same(value, source.base[key]) then merged[key] = value end
    end
    for key in pairs(source.base) do
        if own[key] == nil then merged[key] = nil end
    end
    local delta = hp - source.base_hp
    local changed = not util.same(merged, own) or delta ~= 0
    if changed then
        if form then
            form.stats, form.size = merged, merged.size
            state.put(view, "res")
        else
            view.stats = merged
            view.info.size = merged.size
            state.put(view, "stats")
            state.put(view, "info")
        end
        if delta ~= 0 then
            view.health.max = math.max(1, view.health.max + delta)
            if view.health.hp > 0 then
                view.health.hp = math.max(1, math.min(view.health.max, view.health.hp + delta))
            end
            state.put(view, "health")
        end
        movement.sync(view)
    end
    source.base, source.base_hp = util.copy(fresh), hp
    return changed
end

--- Build every combatant's Stats again from its kind or sheet with the data as it is now (after a
--- live reload of data/ or the stat builders). What the fight changed stays: Hit Points taken,
--- conditions, spent resources, and each Stats field changed since spawn (Dragon Wings' fly
--- speed). A changed Hit Point maximum moves the current Hit Points by as much, never below 1 for
--- a standing creature; a creature at 0 stays at 0. A creature in another shape (rules/forms.lua)
--- gets its own Stats rebuilt for when it reverts. Summoned creatures keep the Stats they were
--- made with. Returns how many combatants changed.
function M.refresh()
    local sources = ecs.get_resource(STAT_SOURCES)
    if not sources then return 0 end
    local ctx = state.new_ctx()
    local changed = 0
    for id, source in pairs(sources) do
        -- A combatant whose block cannot be rebuilt keeps its Stats; the others are refreshed and
        -- the reload stands.
        local ok, result = pcall(refresh_one, ctx, id, source)
        if not ok then
            state.emit(ctx, "stats_refresh_skipped", { who = id, error = tostring(result) })
        elseif result then
            changed = changed + 1
        end
    end
    ecs.set_resource(STAT_SOURCES, sources)
    if changed > 0 then host.log("stats_refreshed", { combatants = changed }) end
    M.publish()
    return changed
end

--- Publish what the page shows of each combatant and only the rules decide, as its `Derived`
--- component: { ac (Armor Class now, with Shield and conditions, without cover), bloodied
--- (state.bloodied) }. Called after each tick, start and data refresh.
function M.publish()
    if not state.rules_resource() then return end
    local ctx = state.new_ctx()
    local attack = require("rules.attack")
    for _, view in ipairs(state.all(ctx)) do
        local shown = { ac = (attack.armor_class(view, "none")), bloodied = state.bloodied(view) }
        if not util.same(ecs.get(view.entity, "Derived"), shown) then ecs.set(view.entity, "Derived", shown) end
    end
end

-- Questions the host asks the rules between ticks (BattleRuntime::query); each reads the battle
-- and changes nothing.
local QUERIES = {}

--- inspect { col, row }: the square seen from the active combatant, as a Medium creature standing
--- there: { from, distance_ft (rules/grid.lua distance), cover (rules/grid.lua cover, only for an
--- open square) }; {} without an active combatant.
function QUERIES.inspect(args)
    local current = state.turn()
    local ctx = state.new_ctx()
    local from = current and current.active and state.get(ctx, current.active)
    if not from then return {} end
    local grid = require("rules.grid")
    local spot = { id = "", pos = { col = args.col, row = args.row }, info = { size = "medium" }, conditions = {} }
    local answer = { from = from.id, distance_ft = grid.distance(from, spot) }
    if grid.open(ctx, args.col, args.row) then answer.cover = grid.cover(ctx, from, spot, state.all(ctx)) end
    return answer
end

--- words { name, payload }: the feed's words for an event (rules/words.lua): { text, detail }.
function QUERIES.words(args)
    local text, detail = require("rules.words").of(args.name, args.payload or {})
    return { text = text, detail = detail }
end

--- The answer to host question `name` with `args` (QUERIES).
function M.query(name, args)
    local answer = QUERIES[name]
    if not answer then error("unknown rules query " .. tostring(name), 2) end
    return answer(args or {})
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

local function find_open_square(ctx, side, width)
    local grid = require("rules.grid")
    local cols, rows = host.grid.size()
    local used = state.all(ctx)
    local mid = math.floor(rows / 2)
    local row_order = { mid }
    for offset = 1, rows do
        if mid - offset >= 0 then row_order[#row_order + 1] = mid - offset end
        if mid + offset <= rows - width then row_order[#row_order + 1] = mid + offset end
    end
    local col_order = {}
    if side == "heroes" then
        for col = 0, cols - width do col_order[#col_order + 1] = col end
    else
        for col = cols - width, 0, -1 do col_order[#col_order + 1] = col end
    end
    for _, col in ipairs(col_order) do
        for _, row in ipairs(row_order) do
            if row >= 0 and row <= rows - width
                and grid.space_open(ctx, col, row, width)
                and not grid.occupied(col, row, width, used)
            then
                return col, row
            end
        end
    end
    return nil, nil
end

--- Add one combatant to a running battle and splice it into initiative order.
--- `side` is "heroes" or "enemies". If `entry.col` or `entry.row` is omitted, an open square is picked.
function M.add_combatant(entry, side)
    assert(type(entry) == "table", "add_combatant needs an entry table")
    side = (side == "heroes" or side == "enemies") and side or "heroes"
    local roster = state.rules_resource()
    assert(roster and roster.index, "battle is not started")
    local copy = util.copy(entry)
    assert(type(copy.id) == "string" and copy.id ~= "", "combatant needs an id")
    assert(not roster.index[copy.id], "duplicate combatant id " .. copy.id)
    local ctx = state.new_ctx()
    if type(copy.col) ~= "number" or type(copy.row) ~= "number" then
        local col, row = find_open_square(ctx, side, 1)
        assert(col ~= nil and row ~= nil, "no open square available for " .. copy.id)
        copy.col, copy.row = col, row
    end
    local entity = M.spawn(copy, side)
    roster.index[copy.id] = entity
    roster.ids[#roster.ids + 1] = copy.id
    state.set_rules_resource(roster)
    ctx.list = nil
    local view = state.get(ctx, copy.id)
    local current = state.turn()
    if current then
        local _, rolled = initiative.roll(ctx, { view }, {})
        local roll = rolled[copy.id]
        local at = 1
        while current.order[at] do
            local existing = current.initiative[current.order[at]]
            if existing and existing.total >= roll.total then
                at = at + 1
            else
                break
            end
        end
        table.insert(current.order, at, copy.id)
        current.initiative[copy.id] = roll
        if current.index and at <= current.index then
            current.index = current.index + 1
        end
        state.set_turn(current)
    end
    M.publish()
    return {
        id = view.id,
        name = view.info.name,
        side = view.info.side,
        col = view.pos.col,
        row = view.pos.row,
        hp = view.health.hp,
        max_hp = view.health.max,
    }
end

--- Remove one combatant from a running battle, cleaning up roster, initiative and hand claims.
function M.remove_combatant(id)
    assert(type(id) == "string" and id ~= "", "remove_combatant needs an id")
    local roster = state.rules_resource()
    assert(roster and roster.index, "battle is not started")
    local entity = roster.index[id]
    assert(entity, "unknown combatant id " .. id)
    ecs.despawn(entity)
    roster.index[id] = nil
    for i = #roster.ids, 1, -1 do
        if roster.ids[i] == id then table.remove(roster.ids, i) end
    end
    state.set_rules_resource(roster)
    local sources = ecs.get_resource(STAT_SOURCES)
    if type(sources) == "table" then
        sources[id] = nil
        ecs.set_resource(STAT_SOURCES, sources)
    end
    local hand_res = ecs.get_resource("battle.hand")
    if type(hand_res) == "table" and type(hand_res.controlled) == "table" and hand_res.controlled[id] ~= nil then
        hand_res.controlled[id] = nil
        ecs.set_resource("battle.hand", hand_res)
    end
    local current = state.turn()
    if current then
        local was_active = current.active == id
        local removed_pos = nil
        for i, cid in ipairs(current.order) do
            if cid == id then
                removed_pos = i
                table.remove(current.order, i)
                break
            end
        end
        if current.initiative then current.initiative[id] = nil end
        if current.pending and (current.pending.mover == id or current.acting == id) then
            current.pending = nil
            current.acting = nil
        end
        if #current.order == 0 then
            current.index = 1
            current.active = nil
            state.set_turn(current)
        elseif was_active then
            local next_idx = removed_pos or current.index or 1
            if next_idx > #current.order then
                next_idx = 1
                current.round = (current.round or 1) + 1
            end
            current.index = next_idx
            current.active = current.order[next_idx]
            state.set_turn(current)
            local ctx = state.new_ctx()
            if not outcome.decided(ctx) then
                turn.begin(ctx, current.active)
            end
        elseif removed_pos and current.index and removed_pos < current.index then
            current.index = current.index - 1
            state.set_turn(current)
        else
            state.set_turn(current)
        end
    end
    M.publish()
    return { id = id, removed = true }
end

return M
