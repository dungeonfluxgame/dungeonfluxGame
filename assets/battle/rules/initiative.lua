-- Initiative (SRD 5.2.1 p. 13): a Dexterity check; the GM rolls once for a group of identical
-- creatures; Surprise gives Disadvantage (p. 189); ties keep the encounter's order (the GM's and
-- players' choice, disclosed as `tactical.initiative-ties-input-order`). Invisible (p. 184) gives
-- Advantage; Incapacitated (p. 183) Disadvantage; features change it through the check_roll hook
-- with `initiative = true` (Remarkable Athlete, p. 49).

local state = require("rules.state")
local dice = require("rules.dice")
local conditions = require("rules.conditions")
local features = require("rules.features")

local M = {}

local function modes(ctx, view, surprised)
    local advantage, disadvantage = {}, {}
    if surprised then disadvantage[#disadvantage + 1] = "surprised" end
    if conditions.incapacitated(view) then disadvantage[#disadvantage + 1] = "incapacitated" end
    if view.conditions.invisible then advantage[#advantage + 1] = "invisible" end
    local before = features.run("check_roll", ctx, { checker = view, ability = "dex", initiative = true,
        reason = "initiative", proficient = false, advantage = advantage, disadvantage = disadvantage, bonus = 0 },
        { view }, { view })
    return advantage, disadvantage, before.bonus
end

-- Roll for everyone and order the turns. `surprised` is a set of ids.
function M.roll(ctx, views, surprised)
    local groups = {}
    local results = {}
    for index, view in ipairs(views) do
        local is_surprised = surprised[view.id] == true
        local advantage, disadvantage, extra = modes(ctx, view, is_surprised)
        local group_key = nil
        if view.stats.source == "monster" then
            group_key = view.stats.ref .. "|" .. tostring(is_surprised) .. "|" .. #advantage .. "|" .. #disadvantage
        end
        local roll = group_key and groups[group_key]
        local shared = roll ~= nil
        if not roll then
            roll = dice.d20(view.stats.source == "hero" and view or nil, "initiative", #advantage > 0, #disadvantage > 0)
            if group_key then groups[group_key] = roll end
        end
        local bonus = (view.stats.initiative or 0) + extra
        local exhaustion = 2 * conditions.exhaustion(view)
        results[#results + 1] = {
            id = view.id, index = index, faces = roll.faces, kept = roll.kept, mode = roll.mode, bonus = bonus,
            total = roll.kept + bonus - exhaustion, surprised = is_surprised, shared_roll = shared,
            advantage = advantage, disadvantage = disadvantage,
        }
    end
    table.sort(results, function(a, b)
        if a.total ~= b.total then return a.total > b.total end
        return a.index < b.index
    end)
    local order, by_id = {}, {}
    for position, result in ipairs(results) do
        order[position] = result.id
        by_id[result.id] = { total = result.total, faces = result.faces, kept = result.kept, bonus = result.bonus,
            mode = result.mode, surprised = result.surprised }
        state.emit(ctx, "initiative", {
            who = result.id, faces = result.faces, kept = result.kept, bonus = result.bonus, total = result.total,
            mode = result.mode, advantage = result.advantage, disadvantage = result.disadvantage,
            surprised = result.surprised, shared_roll = result.shared_roll, position = position,
        })
    end
    -- Hook initiative_order (rules/features/HOOKS.md): right after the order is set a feature may
    -- change `order` and the `initiative` totals (Alert's Initiative Swap with a willing ally).
    local before = table.concat(order, ",")
    local hooked = features.run("initiative_order", ctx, { order = order, initiative = by_id, notes = {} }, views)
    if table.concat(hooked.order, ",") ~= before then
        state.emit(ctx, "initiative_order", { order = hooked.order, notes = hooked.notes })
    end
    return hooked.order, hooked.initiative
end

return M
