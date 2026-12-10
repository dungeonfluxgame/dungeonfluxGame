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

-- Whether a heavily obscuring zone is magical darkness (Truesight sees through Darkness p. 122,
-- but not through physical heavy obscurement such as Fog Cloud, Cloudkill, Sleet Storm, or
-- Stinking Cloud).
local function is_magical_darkness(zone)
    return zone.darkness == true or zone.spell == "darkness"
end

-- Collect all active Heavily Obscured zones relevant to an observer (`truesight` sees through
-- magical darkness).
local function obscuring_zones(ctx, truesight)
    local zones = {}
    for _, holder in ipairs(state.all(ctx)) do
        for _, status in pairs(holder.conditions) do
            for _, zone in ipairs(type(status) == "table" and status.instances or {}) do
                if zone.heavily_obscured and not (truesight and is_magical_darkness(zone)) then
                    zones[#zones + 1] = zone
                end
            end
        end
    end
    return zones
end

-- Whether the centre-to-centre line from `(from_col, from_row)` to `(to_col, to_row)` passes
-- through any square covered by `zone`.
local function zone_intersects_line(zone, from_col, from_row, to_col, to_row)
    if zone.squares then
        for _, square in ipairs(zone.squares) do
            if grid.intersects(from_col, from_row, to_col, to_row, square.col, square.row) then
                return true
            end
        end
        return false
    end
    if zone.radius == nil or zone.col == nil or zone.row == nil then return false end
    local r_sq = zone.radius // 5
    local min_c = math.max(math.min(from_col, to_col), zone.col - r_sq)
    local max_c = math.min(math.max(from_col, to_col), zone.col + r_sq)
    local min_r = math.max(math.min(from_row, to_row), zone.row - r_sq)
    local max_r = math.min(math.max(from_row, to_row), zone.row + r_sq)
    if min_c > max_c or min_r > max_r then return false end
    for col = min_c, max_c do
        for row = min_r, max_r do
            if grid.distance_between(zone.col, zone.row, 1, col, row, 1) <= zone.radius
                and grid.intersects(from_col, from_row, to_col, to_row, col, row) then
                return true
            end
        end
    end
    return false
end

-- Whether `view` stands in a Heavily Obscured area (Vision and Light p. 16): a creature there
-- can't be seen, and sees nothing outside it, as if Blinded.
function M.obscured(ctx, view, truesight)
    for _, zone in ipairs(obscuring_zones(ctx, truesight)) do
        if inside(zone, view) then return true end
    end
    return false
end

-- Whether every line of sight between `observer` and `target` passes through a Heavily Obscured
-- zone (e.g. Fog Cloud or Darkness standing between the two creatures, Vision and Light p. 16).
function M.obscured_between(ctx, observer, target, truesight)
    local zones = obscuring_zones(ctx, truesight)
    if #zones == 0 then return false end
    for _, from in ipairs(grid.space(observer)) do
        for _, to in ipairs(grid.space(target)) do
            local blocked = false
            for _, zone in ipairs(zones) do
                if zone_intersects_line(zone, from.col, from.row, to.col, to.row) then
                    blocked = true
                    break
                end
            end
            if not blocked then return false end
        end
    end
    return true
end

-- Whether a zone that blocks sight (`blocks_sight`: Wall of Stone, Prismatic Wall) stands between
-- the two creatures' squares.
local function zone_blocks_sight(ctx, observer, target)
    return require("rules.zones").blocks_line(ctx, observer.pos.col, observer.pos.row, target.pos.col, target.pos.row,
        "blocks_sight")
end

-- Senses (Rules Glossary): within its range Blindsight perceives without sight (through darkness,
-- invisibility, obscurement and Blindness), Truesight sees in any darkness and sees invisible
-- creatures. Both still need a line not blocked by Total Cover. Tremorsense does not let a
-- creature see.
function M.can_see(ctx, observer, target)
    if observer.id == target.id then return true end
    if observer.conditions.dead or observer.conditions.unconscious then return false end
    local senses = observer.stats.senses or {}
    local distance = grid.distance(observer, target)
    local blindsight = senses.blindsight and distance <= senses.blindsight
    local truesight = senses.truesight and distance <= senses.truesight
    if blindsight then return grid.line_of_sight(observer, target) and not zone_blocks_sight(ctx, observer, target) end
    if M.obscured(ctx, observer, truesight) or M.obscured(ctx, target, truesight) then return false end
    if M.obscured_between(ctx, observer, target, truesight) then return false end
    if observer.conditions.blinded then return false end
    if target.conditions.invisible and not truesight then return false end
    if not grid.line_of_sight(observer, target) then return false end
    if zone_blocks_sight(ctx, observer, target) then return false end
    if M.lighting() == "darkness" and not truesight then
        local range = observer.stats.senses and observer.stats.senses.darkvision
        if not range or grid.distance(observer, target) > range then return false end
    end
    return true
end

return M
