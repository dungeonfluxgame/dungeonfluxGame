-- Who can see whom (SRD 5.2.1 "Vision and Light", p. 16; Blinded p. 177; Invisible p. 184;
-- Darkvision p. 180). Lighting is the encounter's: "bright", "dim", "darkness" or "sunlight".

local state = require("rules.state")
local grid = require("rules.grid")

local M = {}

function M.lighting()
    local rules = state.rules_resource()
    return rules and rules.lighting or "bright"
end

-- Whether a heavily obscuring zone covers any square of `view`'s space. A zone is any status
-- instance with `heavily_obscured = true` (Fog Cloud p. 133, Darkness p. 128, Stinking Cloud
-- p. 165, Sleet Storm p. 163; the spell's data sets it, not its name) and either `squares`
-- ({ {col, row} }, an area template's) or `col`, `row` and `radius` (feet, grid distance).
local function inside(zone, view)
    if zone.squares then
        for _, cell in ipairs(grid.space(view)) do
            for _, square in ipairs(zone.squares) do
                if square.col == cell.col and square.row == cell.row then return true end
            end
        end
        return false
    end
    return zone.radius ~= nil and grid.distance_between(zone.col, zone.row, 1, view.pos.col, view.pos.row,
        grid.width(view.info.size)) <= zone.radius
end

-- Whether `view` stands in a Heavily Obscured area (Vision and Light p. 16): a creature there
-- can't be seen, and sees nothing outside it, as if Blinded. Disclosed: only the two creatures'
-- squares are checked, not the zones along the line between them.
function M.obscured(ctx, view)
    for _, holder in ipairs(state.all(ctx)) do
        for _, status in pairs(holder.conditions) do
            for _, zone in ipairs(type(status) == "table" and status.instances or {}) do
                if zone.heavily_obscured and inside(zone, view) then return true end
            end
        end
    end
    return false
end

function M.can_see(ctx, observer, target)
    if observer.id == target.id then return true end
    if M.obscured(ctx, observer) or M.obscured(ctx, target) then return false end
    if observer.conditions.dead or observer.conditions.unconscious then return false end
    if observer.conditions.blinded then return false end
    if target.conditions.invisible then return false end
    if not grid.line_of_sight(observer, target) then return false end
    if M.lighting() == "darkness" then
        local range = observer.stats.senses and observer.stats.senses.darkvision
        if not range or grid.distance(observer, target) > range then return false end
    end
    return true
end

return M
