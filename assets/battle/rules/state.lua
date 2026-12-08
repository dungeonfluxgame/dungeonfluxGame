-- ECS access for the rules. Every battle fact lives in ECS components and resources
-- (planning/battle-lua.md); this module only reads and writes them. A `ctx` is made per public
-- rules call and dropped when the call returns: it caches the combatant views read during the
-- call and collects the events the call emits.

local M = {}

-- View field -> component name.
local COMPONENTS = {
    info = "Combatant", pos = "Position", health = "Health", stats = "Stats",
    death = "DeathSaves", conditions = "Conditions", res = "Resources",
}
M.COMPONENTS = COMPONENTS

local RULES = "battle.rules"

function M.new_ctx()
    return { events = {}, views = {}, grid = { open = {}, difficult = {}, water = {}, height = {}, wall = {} }, list = nil }
end

-- Add an event to the feed (host.event), the log (host.log) and this call's result. Every payload
-- carries `kind` = the event name, so the page can draw it without reading other fields.
function M.emit(ctx, name, payload)
    payload = payload or {}
    payload.kind = name
    host.event(name, payload)
    local fields = {}
    for key, value in pairs(payload) do
        local kind = type(value)
        if kind == "string" or kind == "number" or kind == "boolean" then fields[key] = value end
    end
    host.log(name, fields)
    ctx.events[#ctx.events + 1] = { name = name, payload = payload }
end

function M.rules_resource()
    return ecs.get_resource(RULES)
end

function M.set_rules_resource(value)
    ecs.set_resource(RULES, value)
end

function M.entity_of(id)
    local rules = M.rules_resource()
    return rules and rules.index and rules.index[id]
end

-- A combatant view: { id, entity, info, pos, health, stats, death, conditions, res }.
function M.get(ctx, id)
    local view = ctx.views[id]
    if view then return view end
    local entity = M.entity_of(id)
    if not entity then return nil end
    view = { id = id, entity = entity }
    for field, component in pairs(COMPONENTS) do
        view[field] = ecs.get(entity, component) or {}
    end
    ctx.views[id] = view
    return view
end

--- Make `view` the one `ctx` hands out for its id (a caller holding a view read through another
--- context), so hooks run inside `ctx` change the same tables.
function M.adopt(ctx, view)
    if ctx.views[view.id] == view then return end
    ctx.views[view.id] = view
    ctx.list = nil
end

-- Write one component of a view back to the ECS. `field` is a view field name ("health", ...).
function M.put(view, field)
    local component = assert(COMPONENTS[field], "unknown view field " .. tostring(field))
    ecs.set(view.entity, component, view[field])
end

-- Every combatant, in spawn (encounter) order.
function M.all(ctx)
    if ctx.list then return ctx.list end
    local rules = M.rules_resource()
    local list = {}
    for _, id in ipairs((rules and rules.ids) or {}) do
        local view = M.get(ctx, id)
        if view then list[#list + 1] = view end
    end
    ctx.list = list
    return list
end

function M.turn()
    return ecs.get_resource("battle.turn")
end

function M.set_turn(turn)
    ecs.set_resource("battle.turn", turn)
end

return M
