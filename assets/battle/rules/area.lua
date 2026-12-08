-- Areas of effect (SRD 5.2.1 Rules Glossary "Area of Effect" p. 177, Cone and Cube p. 179,
-- Cylinder p. 180, Emanation p. 181, Line p. 184, Sphere p. 187; planning/battle-lua.md "Line of
-- fire and areas of effect"). The engine every area spell, breath weapon and aura uses: a template
-- gives the squares of an area, `affected` the creatures in it, `offers` candidate points of origin
-- with the foes and allies each would catch.
--
-- A square is in an area when the area includes its centre, at its floor height:
-- - Sphere, Cylinder and Emanation measure their size by grid distance (squares count 5 ft,
--   diagonals included, p. 13), with the floor height difference as one more axis (disclosed: the
--   grid's own rule for every radius, so a Sphere is a block of squares). A Cylinder reaches from
--   its origin's floor, less half a square, up to its height; a Sphere and an Emanation reach their
--   size up and down.
-- - Cone and Line are measured in straight lines from the origin, in 3D: a Cone's width at any
--   point equals that point's distance from the origin; a Line covers its width around its axis.
-- - A Cube's origin lies on a face. Aimed (`toward`): the cube starts beside the origin and
--   extends `size` away, centred on it sideways (a corner block on a diagonal), its height centred
--   on the origin's floor. Placed at a point with no aim (Hypnotic Pattern, Slow): the origin is
--   the centre of its bottom face, so the cube is centred on the origin's square and rises `size`
--   from the floor (from half a square below it).
-- A square is left out when every line from the origin to it is blocked: Total Cover between the
-- origin and the square (host.grid.cover3d from a point 0.9 m above the origin's floor, the middle
-- of a Medium figure, to the same height above the square's floor). A Cone's, Cube's or Line's
-- origin square, and an Emanation's source, are not in the area unless the effect says so. A
-- creature is affected when any square of its space is in the area. Creatures give no cover
-- against an area; terrain cover between the origin and a creature's best square adds to its
-- Dexterity save.

local state = require("rules.state")
local grid = require("rules.grid")

local M = {}

M.SHAPES = { cone = true, cube = true, cylinder = true, emanation = true, line = true, sphere = true }

-- The height of an area's origin point and of the points it reaches, above their floors.
M.POINT_M = 0.9

local FEET_PER_METRE = 1 / 0.3048
local EPSILON = 1e-6

local function hostile(a, b) return a.info.side ~= b.info.side end

-- Square centre in feet, with its floor height in feet (nil without a floor).
local function centre(ctx, col, row)
    local floor = grid.height(ctx, col, row)
    if floor == nil then return nil end
    return { x = (col + 0.5) * 5, y = (row + 0.5) * 5, z = floor * FEET_PER_METRE }
end

local function bounds()
    if host.grid.size then
        local cols, rows = host.grid.size()
        return cols, rows
    end
    return 4096, 4096
end

-- The origin point of an area from its spec: a source's space or a square.
local function origin_of(ctx, spec)
    if spec.origin then
        local floor = grid.height(ctx, spec.origin.col, spec.origin.row) or 0
        return { col = spec.origin.col, row = spec.origin.row, width = 1, h = floor }
    end
    local source = spec.source
    local floor = grid.height(ctx, source.pos.col, source.pos.row) or 0
    return { col = source.pos.col, row = source.pos.row, width = grid.width(source.info.size), h = floor }
end

-- The centre of an origin's space in feet.
local function origin_point(origin)
    return { x = (origin.col + origin.width / 2) * 5, y = (origin.row + origin.width / 2) * 5,
        z = origin.h * FEET_PER_METRE }
end

local function in_space(origin, col, row)
    return col >= origin.col and col < origin.col + origin.width and row >= origin.row and row < origin.row + origin.width
end

local function sign(n) return n > 0 and 1 or (n < 0 and -1 or 0) end

-- Whether the area includes the centre point `p` of square (col, row).
local function includes(shape, spec, origin, o, axis, p, col, row)
    local size = spec.size
    local up = p.z - o.z
    if shape == "sphere" or shape == "emanation" or shape == "cylinder" then
        -- The flat grid distance; the height is measured exactly below.
        local dc = math.max(0, origin.col - col, col - (origin.col + origin.width - 1))
        local dr = math.max(0, origin.row - row, row - (origin.row + origin.width - 1))
        if math.max(dc, dr) * 5 > size then return false end
        if shape == "cylinder" then return up >= -2.5 and up <= (spec.height or size) end
        return math.abs(up) <= size + EPSILON
    end
    if shape == "cube" and not axis then
        local n = size // 5
        local low_col, low_row = origin.col - (n - 1) // 2, origin.row - (n - 1) // 2
        if col < low_col or col > low_col + n - 1 or row < low_row or row > low_row + n - 1 then return false end
        return up >= -2.5 and up <= size
    end
    if shape == "cube" then
        local n = size // 5
        local function span(u, start, width)
            if u > 0 then return start + width, start + width + n - 1 end
            if u < 0 then return start - n, start - 1 end
            local low = start + (width - n) // 2
            return low, low + n - 1
        end
        local x1, x2 = span(axis.ux, origin.col, origin.width)
        local y1, y2 = span(axis.uy, origin.row, origin.width)
        if col < x1 or col > x2 or row < y1 or row > y2 then return false end
        return math.abs(up) <= size / 2 + EPSILON
    end
    -- Cone and Line: distance along the axis and away from it.
    local v = { p.x - o.x, p.y - o.y, p.z - o.z }
    local along = v[1] * axis.x + v[2] * axis.y + v[3] * axis.z
    if along <= EPSILON or along > size + EPSILON then return false end
    local ax, ay, az = v[1] - along * axis.x, v[2] - along * axis.y, v[3] - along * axis.z
    local away = math.sqrt(ax * ax + ay * ay + az * az)
    if shape == "cone" then return away <= along / 2 + EPSILON end
    return away <= (spec.width or 5) / 2 + EPSILON
end

--- The squares of an area. spec: { shape, size = feet (radius, length or side), origin = { col,
--- row } (a point of origin on a square) or source = view (an area from a creature: an Emanation,
--- a Cone or Line or Cube from the caster), toward = { col, row } (the aim of a Cone, Line or Cube),
--- height = feet (Cylinder; default its size), width = feet (Line; default 5), include_origin =
--- true (a Cone's, Cube's or Line's origin square, or an Emanation's source, is in the area) }.
--- Returns the area { shape, origin = { col, row, h (metres) }, size_ft, height_ft, width_ft,
--- toward, squares = { { col, row }, ... } }, or nil and a reason.
function M.template(ctx, spec)
    local shape = spec.shape
    if not M.SHAPES[shape] then return nil, "unknown_shape" end
    if math.type(spec.size) ~= "integer" or spec.size <= 0 then return nil, "no_size" end
    if not spec.origin and not spec.source then return nil, "no_origin" end
    local origin = origin_of(ctx, spec)
    local o = origin_point(origin)
    local axis = nil
    if shape == "cone" or shape == "line" or (shape == "cube" and (spec.toward or not spec.origin)) then
        local toward = spec.toward
        if not toward then return nil, "no_direction" end
        if in_space(origin, toward.col, toward.row) then return nil, "no_direction" end
        local floor = grid.height(ctx, toward.col, toward.row) or origin.h
        local dx, dy = (toward.col + 0.5) * 5 - o.x, (toward.row + 0.5) * 5 - o.y
        local dz = floor * FEET_PER_METRE - o.z
        local length = math.sqrt(dx * dx + dy * dy + dz * dz)
        -- The cube's side of the origin: 0 when the aim is level with the origin's space on that axis.
        local function side(aim, start, width)
            if aim >= start and aim < start + width then return 0 end
            return sign(aim - start)
        end
        axis = { x = dx / length, y = dy / length, z = dz / length,
            ux = side(toward.col, origin.col, origin.width), uy = side(toward.row, origin.row, origin.width) }
    end
    local reach = spec.size // 5 + origin.width
    if shape == "cylinder" then reach = math.max(reach, (spec.height or 0) // 5 + 1) end
    local cols, rows = bounds()
    local squares = {}
    local origin_metres = M.POINT_M
    for row = math.max(0, origin.row - reach), math.min(rows - 1, origin.row + reach) do
        for col = math.max(0, origin.col - reach), math.min(cols - 1, origin.col + reach) do
            local own = in_space(origin, col, row)
            local keep = true
            if own and (shape == "cone" or shape == "line" or (shape == "cube" and axis) or shape == "emanation") then
                keep = spec.include_origin == true
            end
            local p = keep and centre(ctx, col, row)
            if p and (own or includes(shape, spec, origin, o, axis, p, col, row)) then
                if own or grid.terrain_cover(origin.col, origin.row, origin_metres, col, row, M.POINT_M) ~= "total" then
                    squares[#squares + 1] = { col = col, row = row }
                end
            end
        end
    end
    return {
        shape = shape, origin = { col = origin.col, row = origin.row, h = origin.h }, size_ft = spec.size,
        height_ft = shape == "cylinder" and (spec.height or spec.size) or nil,
        width_ft = shape == "line" and (spec.width or 5) or nil,
        toward = spec.toward and { col = spec.toward.col, row = spec.toward.row } or nil, squares = squares,
    }
end

--- The creatures an area affects: each living creature with any square of its space in the area
--- (never a spell token, `info.token`).
--- opts: { source = view (the caster), include_source = true (the caster too, when the area
--- covers it: a Sphere centred on itself) }. Returns a list of { view, cover } in the order of
--- state.all, `cover` the terrain cover from the origin to its best square in the area (for a
--- Dexterity save).
function M.affected(ctx, area, opts)
    opts = opts or {}
    local inside = {}
    for _, square in ipairs(area.squares) do inside[grid.key(square.col, square.row)] = true end
    local out = {}
    for _, view in ipairs(state.all(ctx)) do
        local skip = view.conditions.dead or view.info.token
            or (opts.source and view.id == opts.source.id and not opts.include_source)
        if not skip then
            local best = nil
            for _, square in ipairs(grid.space(view)) do
                if inside[grid.key(square.col, square.row)] then
                    local cover = "none"
                    if square.col ~= area.origin.col or square.row ~= area.origin.row then
                        cover = grid.terrain_cover(area.origin.col, area.origin.row, M.POINT_M, square.col, square.row,
                            grid.body_m(view))
                        if cover == "total" then cover = "three_quarters" end
                    end
                    if best == nil or grid.COVER_RANK[cover] < grid.COVER_RANK[best] then best = cover end
                end
            end
            if best then out[#out + 1] = { view = view, cover = best } end
        end
    end
    return out
end

--- The event payload of an area (planning/battle-lua.md "Events"): { shape, origin = { col, row,
--- h }, size_ft, height_ft, width_ft, squares }.
function M.event(area)
    return { shape = area.shape, origin = area.origin, size_ft = area.size_ft, height_ft = area.height_ft,
        width_ft = area.width_ft, squares = area.squares }
end

--- The ids of the creatures in `affected` split by side against `caster`: foes, allies (the caster
--- counts as an ally when it is in the area).
function M.sides(caster, affected)
    local foes, allies = {}, {}
    for _, entry in ipairs(affected) do
        if hostile(caster, entry.view) then foes[#foes + 1] = entry.view.id else allies[#allies + 1] = entry.view.id end
    end
    return foes, allies
end

--- Candidate aims for an area from `caster`. `aim` is "point" (an origin square within `range`
--- feet that the caster sees: each square of a living foe's space and the square between each two
--- foes) or "toward" (a Cone, Line or Cube from the caster: toward each foe and each of the eight
--- directions). `build(point)` returns the spec for one aim. Returns a list of { point | toward,
--- area, affected, foes, allies }, one per aim that catches at least one foe.
function M.offers(ctx, caster, aim, range, build, opts)
    local everyone = state.all(ctx)
    local seen, candidates = {}, {}
    local function add(col, row)
        local k = grid.key(col, row)
        if not seen[k] then
            seen[k] = true
            candidates[#candidates + 1] = { col = col, row = row }
        end
    end
    local foes = {}
    for _, other in ipairs(everyone) do
        if hostile(caster, other) and not other.conditions.dead then foes[#foes + 1] = other end
    end
    for _, foe in ipairs(foes) do
        for _, square in ipairs(grid.space(foe)) do add(square.col, square.row) end
    end
    if aim == "point" then
        for i = 1, #foes do
            for j = i + 1, #foes do
                add((foes[i].pos.col + foes[j].pos.col) // 2, (foes[i].pos.row + foes[j].pos.row) // 2)
            end
        end
    else
        for _, d in ipairs({ { 1, 0 }, { 1, 1 }, { 0, 1 }, { -1, 1 }, { -1, 0 }, { -1, -1 }, { 0, -1 }, { 1, -1 } }) do
            local width = grid.width(caster.info.size)
            add(caster.pos.col + (d[1] > 0 and width or d[1]), caster.pos.row + (d[2] > 0 and width or d[2]))
        end
    end
    local out = {}
    for _, point in ipairs(candidates) do
        local usable = true
        if aim == "point" then
            usable = M.point_in_range(ctx, caster, point, range)
        end
        if usable then
            local area = M.template(ctx, build(point))
            if area then
                local affected = M.affected(ctx, area, { source = caster, include_source = opts and opts.include_source })
                local foe_ids, ally_ids = M.sides(caster, affected)
                if #foe_ids > 0 then
                    out[#out + 1] = { [aim] = point, area = area, affected = affected, foes = foe_ids, allies = ally_ids }
                end
            end
        end
    end
    return out
end

--- Whether `point` (a square) is a point of origin `caster` may choose: within `range` feet (grid
--- distance with heights) and seen from its eyes (disclosed: an unseen point is not offered or
--- accepted, rather than moved to the near side of the obstruction). Returns ok, reason, distance.
function M.point_in_range(ctx, caster, point, range)
    if grid.height(ctx, point.col, point.row) == nil then return false, "no_floor" end
    local distance = grid.distance_between(caster.pos.col, caster.pos.row, grid.width(caster.info.size),
        point.col, point.row, 1)
    if distance > range then return false, "out_of_range" end
    local eye = grid.eye_m(caster)
    local seen = false
    for _, square in ipairs(grid.space(caster)) do
        if (square.col == point.col and square.row == point.row)
            or grid.sees_point(square.col, square.row, eye, point.col, point.row, M.POINT_M) then
            seen = true
            break
        end
    end
    if not seen then return false, "no_line_of_sight" end
    return true, nil, distance
end

return M
